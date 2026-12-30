//! QZI Import: finds profiles of other launchers and copies the player's own files into new QZI profiles.
//!
//! Nothing outside the QZI data folder is ever written. Only known kinds of player files are copied, so account files,
//! tokens and a launcher's own program files are never touched.

use crate::{
    Res, game, mods,
    net::{self, Task},
    packs, store,
    util::*,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    thread,
};

/// Everything found since the start. Pictures of found profiles are only served from here.
static FOUND: Mutex<Vec<Value>> = Mutex::new(Vec::new());
/// Copying several profiles at once would only make a disk slower.
static COPYING: Mutex<()> = Mutex::new(());

/// What can be imported: key and the files or folders that belong to it.
const PARTS: &[(&str, &[&str])] = &[
    ("mods", &["mods"]),
    ("config", &["config", "defaultconfigs", "kubejs", "scripts", "datapacks"]),
    ("worlds", &["saves"]),
    ("resourcepacks", &["resourcepacks", "texturepacks"]),
    ("shaderpacks", &["shaderpacks"]),
    ("screenshots", &["screenshots"]),
    ("servers", &["servers.dat"]),
    ("settings", &["options.txt", "optionsof.txt", "optionsshaders.txt"]),
];

/// Never offered as "other mod data": game files, caches and anything that may belong to an account.
const NOT_DATA: &[&str] = &[
    "logs", "crash-reports", "versions", "libraries", "assets", "natives", "runtime", "bin", "downloads", "resources", "server-resource-packs", "webcache", "webcache2", "launcher", "cache", "caches", "instances", "profiles",
    "patches", "flame", "icons", "backups", "staging", "meta", "debug", "jre", "java", "jarmods", "coremods", "instance", "disabledmods", "jumploader",
];

fn junk(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with('.') || NOT_DATA.contains(&n.as_str()) || ["account", "token", "session", "auth", "launcher", "cache"].iter().any(|w| n.contains(w))
}

// ── SQLite, only to read the Modrinth App database ─────────────────────────

/// `winsqlite3.dll` is part of Windows 10 and 11. `immutable=1` means no locks and no writes next to the database.
fn query(db: &Path, sql: &str) -> Option<Vec<Vec<String>>> {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    type Open = unsafe extern "system" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int;
    type Prepare = unsafe extern "system" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int;
    type One = unsafe extern "system" fn(*mut c_void) -> c_int;
    type Text = unsafe extern "system" fn(*mut c_void, c_int) -> *const c_char;
    let uri: String = db.to_string_lossy().replace('\\', "/").replace('%', "%25").replace('?', "%3f").replace('#', "%23");
    let (uri, sql) = (CString::new(format!("file:///{uri}?immutable=1")).ok()?, CString::new(sql).ok()?);
    // SAFETY: the signatures are those of the public SQLite C interface; every handle is closed before returning.
    unsafe {
        let lib = LoadLibraryW(wide("winsqlite3.dll").as_ptr());
        if lib.is_null() {
            return None;
        }
        macro_rules! f {
            ($n:literal, $t:ty) => {
                std::mem::transmute::<_, $t>(GetProcAddress(lib, concat!($n, "\0").as_ptr())?)
            };
        }
        let (open, prepare) = (f!("sqlite3_open_v2", Open), f!("sqlite3_prepare_v2", Prepare));
        let (step, finalize, close, count, text) = (f!("sqlite3_step", One), f!("sqlite3_finalize", One), f!("sqlite3_close", One), f!("sqlite3_column_count", One), f!("sqlite3_column_text", Text));
        let (mut h, mut st) = (std::ptr::null_mut(), std::ptr::null_mut());
        // 0x41: read only, file name is a URI
        let ok = open(uri.as_ptr(), &mut h, 0x41, std::ptr::null()) == 0 && prepare(h, sql.as_ptr(), -1, &mut st, std::ptr::null_mut()) == 0;
        let mut rows = Vec::new();
        while ok && rows.len() < 10_000 && step(st) == 100 {
            rows.push((0..count(st)).map(|i| Some(text(st, i)).filter(|p| !p.is_null()).map_or(String::new(), |p| CStr::from_ptr(p).to_string_lossy().into_owned())).collect());
        }
        finalize(st);
        close(h);
        ok.then_some(rows)
    }
}

/// Folder name → what the Modrinth App knows about the profile. Two generations of its database exist.
fn modrinth_db(root: &Path) -> HashMap<String, Value> {
    let db = root.join("app.db");
    if !db.is_file() {
        return HashMap::new();
    }
    let new = "SELECT i.path, i.name, i.icon_path, c.game_version, c.loader, c.loader_version, i.last_played, i.submitted_time_played + i.recent_time_played, i.id, '', '' \
        FROM instances i LEFT JOIN instance_content_sets c ON c.id = i.applied_content_set_id";
    let old = "SELECT path, name, icon_path, game_version, mod_loader, mod_loader_version, last_played, submitted_time_played + recent_time_played, '', override_mc_memory_max, override_extra_launch_args FROM profiles";
    // Needs a newer SQLite than some Windows versions have, so it may fail on its own.
    let extra: HashMap<String, Value> =
        query(&db, "SELECT instance_id, json(overrides) FROM instance_launch_overrides").unwrap_or_default().into_iter().filter_map(|r| Some((r[0].clone(), serde_json::from_str(&r[1]).ok()?))).collect();
    let rows = query(&db, new).or_else(|| query(&db, old)).unwrap_or_default();
    rows.into_iter()
        .map(|r| {
            let o = extra.get(&r[8]).cloned().unwrap_or_default();
            let args: Value = serde_json::from_str(&r[10]).unwrap_or_else(|_| o["extra_launch_args"].clone());
            let ram = r[9].parse().ok().or(o["memory"]["maximum"].as_u64()).unwrap_or(0);
            let args: Vec<&str> = list(&args).iter().filter_map(Value::as_str).collect();
            let v = json!({"name": r[1], "icon": r[2], "mc": r[3], "loader": r[4], "loaderVersion": r[5], "lastPlayed": r[6].parse::<u64>().unwrap_or(0),
                "playtime": r[7].parse::<u64>().unwrap_or(0), "ram": ram, "jvmArgs": args.join(" ")});
            (r[0].clone(), v)
        })
        .collect()
}

// ── Recognizing profiles ───────────────────────────────────────────────────

fn guess_from_version(id: &str) -> (String, String, String) {
    let s = String::from;
    for (prefix, loader) in [("fabric-loader-", "fabric"), ("quilt-loader-", "quilt")] {
        if let Some((v, mc)) = id.strip_prefix(prefix).and_then(|r| r.split_once('-')) {
            return (s(mc), s(loader), s(v));
        }
    }
    if let Some((mc, v)) = id.split_once("-forge-").or(id.split_once("-forge")) {
        return (s(mc), s("forge"), s(v));
    }
    if let Some(v) = id.strip_prefix("neoforge-") {
        let mut p = v.split('.');
        let (a, b) = (p.next().unwrap_or(""), p.next().unwrap_or("0"));
        let mc = if a.parse::<u32>().is_ok_and(|n| n >= 26) { format!("{a}.{b}") } else if b == "0" { format!("1.{a}") } else { format!("1.{a}.{b}") };
        return (mc, s("neoforge"), s(v));
    }
    (s(id), s("vanilla"), String::new())
}

/// The first thing that looks like a Minecraft version, such as `1.21.1` in `fabric-1.21.1`.
fn version_in(s: &str) -> Option<String> {
    s.split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .map(|p| p.trim_matches('.'))
        .find(|p| {
            let n: Vec<_> = p.split('.').map(|x| x.parse::<u32>().unwrap_or(999)).collect();
            (2..=3).contains(&n.len()) && (n[0] == 1 && (7..100).contains(&n[1]) || (26..100).contains(&n[0]))
        })
        .map(String::from)
}

/// The log of the last session names the exact versions.
fn guess_from_log(dir: &Path) -> (String, String, String) {
    let log = fs::read(dir.join("logs/latest.log")).map(|b| String::from_utf8_lossy(&b[..b.len().min(200_000)]).into_owned()).unwrap_or_default();
    for l in log.lines() {
        if let Some((mc, rest)) = l.split_once("Loading Minecraft ").and_then(|(_, r)| r.split_once(" with ")) {
            let mut w = rest.split(' ');
            let loader = w.next().unwrap_or("").to_lowercase();
            return (mc.into(), loader, w.nth(1).unwrap_or("").into());
        }
        let after = |k: &str| l.split_once(&format!("{k}, ")).and_then(|(_, r)| r.split([',', ']']).next()).map(String::from);
        if let Some(mc) = after("--fml.mcVersion") {
            let neo = after("--fml.neoForgeVersion");
            return (mc, if neo.is_some() { "neoforge" } else { "forge" }.into(), neo.or(after("--fml.forgeVersion")).unwrap_or_default());
        }
    }
    (String::new(), "vanilla".into(), String::new())
}

fn json_file(p: PathBuf) -> Option<Value> {
    let b = fs::read(p).ok()?;
    serde_json::from_slice(b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&b)).ok()
}

/// Seconds since 1970 of `2025-11-03T18:04:05.123Z`. Time zone offsets are ignored: this is only used to sort and show dates.
fn iso(s: &str) -> u64 {
    let n: Vec<i64> = s.split(|c: char| !c.is_ascii_digit()).take(6).filter_map(|p| p.parse().ok()).collect();
    let [y, m, d, h, min, sec] = n[..] else { return 0 };
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let days = y * 365 + y / 4 - y / 100 + y / 400 + (m * 153 + 2) / 5 + d - 1 - 719_468;
    (days * 86_400 + h * 3600 + min * 60 + sec).max(0) as u64
}

/// Launchers store times as text, seconds or milliseconds.
fn when(v: &Value) -> u64 {
    match v.as_f64().or_else(|| v.as_str()?.parse().ok()) {
        Some(n) if n > 1e11 => (n / 1000.0) as u64,
        Some(n) => n as u64,
        None => iso(v.as_str().unwrap_or("")),
    }
}

fn modified(p: &Path) -> u64 {
    fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

/// The kind of a picture by its content, because launchers also store pictures without an extension.
pub fn image_kind(p: &Path) -> Option<&'static str> {
    let mut b = [0; 12];
    std::io::Read::read_exact(&mut fs::File::open(p).ok()?, &mut b).ok()?;
    match b {
        [0x89, b'P', b'N', b'G', ..] => Some("png"),
        [0xff, 0xd8, 0xff, ..] => Some("jpg"),
        [b'G', b'I', b'F', b'8', ..] => Some("gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P'] => Some("webp"),
        _ => None,
    }
}

fn found(launcher: &str, name: &str, game: &Path, (mc, loader, ver): (String, String, String)) -> Value {
    let loader = if ["fabric", "forge", "neoforge", "quilt"].contains(&loader.as_str()) { loader } else { "vanilla".into() };
    let ver = if loader == "vanilla" { String::new() } else { ver };
    json!({"launcher": launcher, "name": name, "path": game, "mc": mc, "loader": loader, "loaderVersion": ver, "icon": "", "lastPlayed": 0, "playtime": 0, "ram": 0, "jvmArgs": ""})
}

fn is_game(dir: &Path) -> bool {
    ["mods", "saves", "options.txt", "resourcepacks"].iter().any(|f| dir.join(f).exists())
}

/// `key=value` files of Prism Launcher, MultiMC and their relatives.
fn ini(p: &Path) -> HashMap<String, String> {
    let s = fs::read_to_string(p).unwrap_or_default();
    s.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim().into(), v.trim().trim_matches('"').replace("\\\"", "\"").replace("\\\\", "\\"))).collect()
}

fn icon_of(candidates: impl IntoIterator<Item = PathBuf>) -> Value {
    json!(candidates.into_iter().find(|p| p.is_file() && image_kind(p).is_some()).unwrap_or_default())
}

/// Recognizes one instance folder by the file its launcher keeps in it.
fn inspect(dir: &Path) -> Res<Value> {
    let folder = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let mut out;
    if let Some(pack) = json_file(dir.join("mmc-pack.json")) {
        let version = |uid: &str| list(&pack["components"]).iter().find(|c| c["uid"] == uid).and_then(|c| c["version"].as_str()).map(String::from);
        let (loader, ver) = [("net.fabricmc.fabric-loader", "fabric"), ("org.quiltmc.quilt-loader", "quilt"), ("net.neoforged", "neoforge"), ("net.minecraftforge", "forge")]
            .iter()
            .find_map(|(u, l)| Some((l.to_string(), version(u)?)))
            .unwrap_or(("vanilla".into(), String::new()));
        let cfg = ini(&dir.join("instance.cfg"));
        let get = |k: &str| cfg.get(k).cloned().unwrap_or_default();
        let game = ["minecraft", ".minecraft"].iter().map(|d| dir.join(d)).find(|d| d.is_dir()).ok_or("This instance has no game folder.")?;
        let name = cfg.get("name").filter(|n| !n.is_empty()).unwrap_or(&folder);
        out = found("MultiMC", name, &game, (version("net.minecraft").unwrap_or_default(), loader, ver));
        let icons = dir.parent().and_then(Path::parent).unwrap_or(dir).join("icons");
        let key = get("iconKey");
        out["icon"] = icon_of(["", ".png", ".jpg", ".jpeg", ".gif", ".webp"].map(|e| icons.join(format!("{key}{e}"))).into_iter().chain([game.join("icon.png")]));
        out["lastPlayed"] = json!(when(&json!(get("lastLaunchTime"))));
        out["playtime"] = json!(get("totalTimePlayed").parse::<u64>().unwrap_or(0));
        if get("OverrideMemory") == "true" {
            out["ram"] = json!(get("MaxMemAlloc").parse::<u64>().unwrap_or(0));
        }
        if get("OverrideJavaArgs") == "true" {
            out["jvmArgs"] = json!(get("JvmArgs"));
        }
    } else if let Some(i) = json_file(dir.join("minecraftinstance.json")) {
        let mc = i["gameVersion"].as_str().or(i["baseModLoader"]["minecraftVersion"].as_str()).unwrap_or("").to_string();
        let (loader, ver) = i["baseModLoader"]["name"].as_str().unwrap_or("vanilla-").split_once('-').map(|(l, v)| (l.to_string(), v.to_string())).unwrap_or_default();
        let ver = ver.trim_end_matches(&format!("-{mc}")).to_string();
        out = found("CurseForge App", i["name"].as_str().unwrap_or(&folder), dir, (mc, loader, ver));
        out["icon"] = icon_of([dir.join("profileImage").join(s(&i["profileImagePath"])), PathBuf::from(s(&i["profileImagePath"])), dir.join("icon.png")]);
        out["lastPlayed"] = json!(when(&i["lastPlayed"]));
        out["playtime"] = json!(i["timePlayed"].as_u64().unwrap_or(0));
        if i["isMemoryOverride"] == true {
            out["ram"] = json!(i["allocatedMemory"].as_u64().unwrap_or(0));
        }
        out["jvmArgs"] = json!(s(&i["javaArgsOverride"]));
    } else if let Some(i) = json_file(dir.join("instance.json")).filter(|i| i["game_configuration"].is_object()) {
        let c = &i["game_configuration"];
        let l = &c["version"]["modloaders"][0];
        let v = (s(&c["version"]["release"]), s(&l["type"]).to_lowercase(), s(&l["version"]));
        let v = (v.0.clone(), v.1, v.2.trim_start_matches(&format!("{}-", v.0)).to_string());
        out = found("GDLauncher", i["name"].as_str().unwrap_or(&folder), &dir.join("instance"), v);
        out["icon"] = icon_of([dir.join(s(&i["icon"]))]);
        out["lastPlayed"] = json!(when(&i["last_played"]));
        out["playtime"] = json!(i["seconds_played"].as_u64().unwrap_or(0));
        out["ram"] = json!(c["memory"]["max_mb"].as_u64().unwrap_or(0));
        out["jvmArgs"] = json!(s(&c["extra_java_args"]));
    } else if let Some(i) = json_file(dir.join("instance.json")).filter(|i| i["launcher"].is_object()) {
        let l = &i["launcher"];
        let v = &l["loaderVersion"];
        let mc = s(&i["id"]);
        let ver = s(&v["version"]).trim_start_matches(&format!("{mc}-")).to_string();
        out = found("ATLauncher", l["name"].as_str().unwrap_or(&folder), dir, (mc, s(&v["type"]).to_lowercase(), ver));
        out["icon"] = icon_of([dir.join("instance.png")]);
        out["lastPlayed"] = json!(when(&l["lastPlayed"]));
        out["ram"] = json!(l["maximumMemory"].as_u64().unwrap_or(0));
        out["jvmArgs"] = json!(s(&l["javaArguments"]));
    } else if let Some(i) = json_file(dir.join("instance.json")).filter(|i| i["mcVersion"].is_string()) {
        let mc = s(&i["mcVersion"]);
        let mut loader = i["modLoader"].as_str().and_then(|l| l.split_once('-')).map(|(l, v)| (l.to_lowercase(), v.trim().to_string()));
        for f in [".ftbapp/version.json", "version.json"] {
            loader = loader.or_else(|| {
                let v = json_file(dir.join(f))?;
                let t = list(&v["targets"]).iter().find(|t| ["neoforge", "forge", "fabric", "quilt"].contains(&t["name"].as_str().unwrap_or("")))?;
                Some((s(&t["name"]), s(&t["version"])))
            });
        }
        let (l, v) = loader.unwrap_or_default();
        out = found("FTB App", i["name"].as_str().unwrap_or(&folder), dir, (mc.clone(), l, v.trim_start_matches(&format!("{mc}-")).into()));
        out["icon"] = icon_of([dir.join("folder.jpg"), dir.join("logo.png")]);
        out["lastPlayed"] = json!(when(&i["lastPlayed"]));
        out["playtime"] = json!(i["totalPlayTime"].as_u64().unwrap_or(0));
        out["ram"] = json!(i["memory"].as_u64().unwrap_or(0));
        out["jvmArgs"] = json!(s(&i["jvmArgs"]));
    } else if let Some(i) = json_file(dir.join("config.json")).filter(|i| i["loader"]["mcVersion"].is_string()) {
        let l = &i["loader"];
        let mc = s(&l["mcVersion"]);
        out = found("GDLauncher", &folder, dir, (mc.clone(), s(&l["loaderType"]), s(&l["loaderVersion"]).trim_start_matches(&format!("{mc}-")).into()));
        out["lastPlayed"] = json!(when(&i["lastPlayed"]));
        out["playtime"] = json!(i["timePlayed"].as_u64().unwrap_or(0) * 60);
        out["icon"] = icon_of([dir.join(s(&i["background"]))]);
    } else if is_game(dir) {
        out = found("Game folder", if folder == ".minecraft" { "Minecraft" } else { &folder }, dir, guess_from_log(dir));
        out["icon"] = icon_of([dir.join("icon.png")]);
    } else {
        return Err("This folder does not look like a Minecraft folder.".into());
    }
    let game = PathBuf::from(s(&out["path"]));
    if !game.is_dir() {
        return Err("The game folder of this profile no longer exists.".into());
    }
    if out["lastPlayed"] == 0 {
        out["lastPlayed"] = json!(modified(&game.join("logs/latest.log")));
    }
    Ok(out)
}

fn children(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().map(|d| d.path()).filter(|p| p.is_dir()).collect();
    v.sort();
    v
}

/// The official launcher keeps many profiles in one file. Several of them may share one game folder.
fn official(root: &Path) -> Vec<Value> {
    let mut out = Vec::new();
    let manifest = json_file(root.join("versions/version_manifest_v2.json")).unwrap_or_default();
    for file in ["launcher_profiles.json", "launcher_profiles_microsoft_store.json"] {
        let Some(v) = json_file(root.join(file)) else { continue };
        for p in v["profiles"].as_object().into_iter().flat_map(|o| o.values()) {
            let last = when(&p["lastUsed"]);
            let kind = p["type"].as_str().unwrap_or("");
            if last < 86_400 && kind.starts_with("latest") {
                continue; // created by the launcher, never played
            }
            let id = p["lastVersionId"].as_str().unwrap_or("");
            let id = match id {
                "latest-release" => manifest["latest"]["release"].as_str().unwrap_or(""),
                "latest-snapshot" => manifest["latest"]["snapshot"].as_str().unwrap_or(""),
                id => id,
            };
            let game = p["gameDir"].as_str().map_or(root.to_path_buf(), PathBuf::from);
            if !is_game(&game) {
                continue;
            }
            let mut v = guess_from_version(id);
            if v.1 == "vanilla" && version_in(id).as_deref() != Some(id) {
                // A custom version, for example from an OptiFine installer, names the version it is based on.
                let base = safe_name(id).ok().and_then(|n| json_file(root.join("versions").join(n).join(format!("{n}.json"))));
                v.0 = base.and_then(|b| b["inheritsFrom"].as_str().map(String::from)).unwrap_or(v.0);
            }
            if v.0.is_empty() {
                v = guess_from_log(&game);
            }
            let name = p["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(match kind {
                "latest-release" => "Latest release",
                "latest-snapshot" => "Latest snapshot",
                _ => id,
            });
            let mut o = found("Minecraft Launcher", name, &game, v);
            o["lastPlayed"] = json!(last);
            o["jvmArgs"] = json!(p["javaArgs"].as_str().unwrap_or(""));
            o["shared"] = json!(true);
            out.push(o);
        }
    }
    if out.is_empty() && is_game(root) {
        out.extend(inspect(root).ok().map(|mut v| {
            (v["launcher"], v["shared"]) = (json!("Minecraft Launcher"), json!(true));
            v
        }));
    }
    out
}

/// Folders where Lunar Client keeps what the player added. Everything else in its folder is left alone.
fn lunar(root: &Path) -> Vec<Value> {
    fn walk(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
        if is_game(dir) {
            out.push(dir.into());
        } else if depth > 0 {
            children(dir).iter().for_each(|d| walk(d, depth - 1, out));
        }
    }
    let mut dirs = Vec::new();
    for d in ["profiles", "offline/multiver"] {
        walk(&root.join(d), 4, &mut dirs);
    }
    let mut out = Vec::new();
    for d in dirs {
        let rel = d.strip_prefix(root).unwrap_or(&d).to_string_lossy().replace('\\', "/");
        let nice = |mc: &str| {
            let part = rel.split('/').skip(1).find(|p| version_in(p).is_none() && !["lunar", "multiver"].contains(p));
            format!("Lunar {}{}", part.map(|p| format!("{p} ")).unwrap_or_default(), mc).trim().to_string()
        };
        // Mods are often sorted into folders such as mods/fabric-1.21.1.
        let versions: Vec<PathBuf> = children(&d.join("mods")).into_iter().filter(|m| m.file_name().is_some_and(|n| version_in(&n.to_string_lossy()).is_some())).collect();
        let whole = if versions.is_empty() { vec![d.join("mods")] } else { versions };
        for m in whole {
            let mc = m.file_name().and_then(|n| version_in(&n.to_string_lossy())).or(version_in(&rel)).unwrap_or(guess_from_log(&d).0);
            let jars = fs::read_dir(&m).into_iter().flatten().flatten().any(|f| f.path().extension().is_some_and(|e| e == "jar"));
            let mut o = found("Lunar Client", &nice(&mc), &d, (mc, if jars { "fabric" } else { "vanilla" }.into(), String::new()));
            o["modsDir"] = json!(m);
            o["restricted"] = json!(true);
            o["lastPlayed"] = json!(modified(&d.join("logs/latest.log")).max(modified(&d.join("options.txt"))));
            out.push(o);
        }
    }
    out
}

struct Roots {
    roaming: PathBuf,
    local: PathBuf,
    home: PathBuf,
}

fn named(launcher: &str, dirs: Vec<PathBuf>) -> Vec<Value> {
    dirs.iter()
        .flat_map(|d| children(d))
        .filter_map(|d| inspect(&d).ok())
        .map(|mut v| {
            v["launcher"] = json!(launcher);
            v
        })
        .collect()
}

fn modrinth(root: &Path) -> Vec<Value> {
    let db = modrinth_db(root);
    let mut out = named("Modrinth App", vec![root.join("profiles")]);
    for v in &mut out {
        let folder = Path::new(v["path"].as_str().unwrap_or("")).file_name().unwrap_or_default().to_string_lossy().into_owned();
        let Some(d) = db.get(&folder) else { continue };
        for k in ["name", "mc", "loader", "loaderVersion", "playtime", "ram", "jvmArgs"] {
            v[k] = d[k].clone();
        }
        v["icon"] = icon_of([PathBuf::from(d["icon"].as_str().unwrap_or(""))]);
        v["lastPlayed"] = json!(v["lastPlayed"].as_u64().max(d["lastPlayed"].as_u64()));
    }
    out
}

fn search(r: &Roots) -> Vec<Value> {
    let (a, l, h) = (&r.roaming, &r.local, &r.home);
    let mut all = Vec::new();
    for d in ["ModrinthApp", "com.modrinth.theseus"] {
        all.extend(modrinth(&a.join(d)));
    }
    all.extend(lunar(&h.join(".lunarclient")));
    // MultiMC is unpacked wherever the player likes; these are the usual places. Others can be chosen by hand.
    for (name, roots) in [
        ("Prism Launcher", vec![a.join("PrismLauncher"), l.join("Programs/PrismLauncher"), h.join("scoop/persist/prismlauncher")]),
        ("PolyMC", vec![a.join("PolyMC")]),
        ("MultiMC", vec![a.join("MultiMC"), h.join("MultiMC"), h.join("Desktop/MultiMC"), h.join("Downloads/MultiMC"), h.join("Documents/MultiMC"), PathBuf::from("C:/MultiMC"), PathBuf::from("C:/Program Files/MultiMC")]),
    ] {
        let dirs = roots.iter().flat_map(|r| {
            let custom = ["prismlauncher.cfg", "polymc.cfg", "multimc.cfg"].iter().find_map(|c| ini(&r.join(c)).remove("InstanceDir")).filter(|d| !d.is_empty()).unwrap_or("instances".into());
            [r.join(custom)]
        });
        all.extend(named(name, dirs.collect()));
    }
    all.extend(named("CurseForge App", vec![h.join("curseforge/minecraft/Instances"), h.join("Documents/Curse/Minecraft/Instances"), h.join("Twitch/Minecraft/Instances")]));
    all.extend(official(&a.join(".minecraft")));
    all.extend(named("ATLauncher", vec![a.join("ATLauncher/instances"), h.join("ATLauncher/instances"), h.join("Desktop/ATLauncher/instances"), h.join("Downloads/ATLauncher/instances"), l.join("ATLauncher/instances")]));
    all.extend(named("GDLauncher", vec![a.join("gdlauncher_carbon/data/instances"), a.join("gdlauncher_next/instances")]));
    all.extend(named("FTB App", vec![l.join(".ftba/instances"), h.join(".ftba/instances"), a.join(".ftba/instances")]));
    all.extend(named("Technic Launcher", vec![a.join(".technic/modpacks")]));
    all
}

/// Size and mod count take a moment on a slow disk, so profiles are measured in parallel.
fn measure(mut all: Vec<Value>) -> Value {
    let known: Vec<Value> = store::profiles().iter().map(|p| p["origin"]["path"].clone()).collect();
    let mut seen = Vec::new();
    all.retain(|v| {
        let key = json!([v["path"], v["name"], v["mc"], v["modsDir"]]);
        !seen.contains(&key) && { seen.push(key); true }
    });
    thread::scope(|s| {
        for part in all.chunks_mut(4) {
            s.spawn(|| {
                for v in part {
                    let game = PathBuf::from(v["path"].as_str().unwrap_or(""));
                    let dir = v["modsDir"].as_str().map_or(game.join("mods"), PathBuf::from);
                    let jars = fs::read_dir(dir).into_iter().flatten().flatten().filter(|f| f.file_name().to_string_lossy().trim_end_matches(".disabled").ends_with(".jar")).count();
                    v["mods"] = json!(jars);
                    v["size"] = json!(collect(v, None).iter().map(|f| f.size).sum::<u64>());
                    v["imported"] = json!(known.contains(&v["path"]));
                }
            });
        }
    });
    all.sort_by_key(|v| std::cmp::Reverse(v["lastPlayed"].as_u64()));
    // Keys stay valid for the whole session: a later search must never make an old key mean another profile.
    let mut found = FOUND.lock().unwrap();
    for (i, v) in all.iter_mut().enumerate() {
        v["key"] = json!(found.len() + i);
    }
    found.extend(all.iter().cloned());
    json!(all)
}

fn roots() -> Roots {
    let dir = |k: &str| std::env::var_os(k).map(PathBuf::from).unwrap_or_default();
    Roots { roaming: dir("APPDATA"), local: dir("LOCALAPPDATA"), home: std::env::home_dir().unwrap_or_default() }
}

pub fn detect() -> Value {
    measure(search(&roots()))
}

/// Accounts used in other launchers: player name, UUID and, where it is saved, the e-mail address for Microsoft's page.
/// Tokens are never taken over: Microsoft binds them to the launcher that received them.
fn accounts_in(r: &Roots) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut add = |launcher: &str, name: &str, uuid: &str, mail: &str| {
        let uuid = uuid.replace('-', "").to_lowercase();
        if name.is_empty() || uuid.len() != 32 {
            return;
        }
        let mail = if mail.contains('@') { mail } else { "" };
        match out.iter_mut().find(|a| a["uuid"] == uuid.as_str()) {
            Some(a) if a["mail"] == "" => a["mail"] = json!(mail),
            Some(_) => {}
            None => out.push(json!({"name": name, "uuid": uuid, "launcher": launcher, "mail": mail})),
        }
    };
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    for row in query(&r.roaming.join("ModrinthApp/app.db"), "SELECT username, uuid FROM minecraft_users").unwrap_or_default() {
        add("Modrinth App", &row[0], &row[1], "");
    }
    for (launcher, file) in [
        ("Minecraft Launcher", r.roaming.join(".minecraft/launcher_accounts.json")),
        ("Minecraft Launcher", r.roaming.join(".minecraft/launcher_accounts_microsoft_store.json")),
        ("Lunar Client", r.home.join(".lunarclient/settings/game/accounts.json")),
    ] {
        let v = store::read_json(&file).unwrap_or_default();
        for a in v["accounts"].as_object().into_iter().flat_map(|o| o.values()) {
            add(launcher, &text(&a["minecraftProfile"]["name"]), &text(&a["minecraftProfile"]["id"]), &text(&a["username"]));
        }
    }
    for (launcher, dir) in [("Prism Launcher", "PrismLauncher"), ("MultiMC", "MultiMC")] {
        let v = store::read_json(&r.roaming.join(dir).join("accounts.json")).unwrap_or_default();
        for a in list(&v["accounts"]).iter().filter(|a| a["type"] == "MSA") {
            add(launcher, &text(&a["profile"]["name"]), &text(&a["profile"]["id"]), "");
        }
    }
    out
}

pub fn accounts() -> Value {
    json!(accounts_in(&roots()))
}

/// A folder chosen by hand: one profile, or the main folder of a launcher.
pub fn open(path: &str) -> Res<Value> {
    let p = Path::new(path);
    if !p.is_dir() {
        return Err("This folder does not exist.".into());
    }
    if path.to_lowercase().contains(".lunarclient") {
        let root = p.ancestors().find(|a| a.file_name().is_some_and(|n| n.eq_ignore_ascii_case(".lunarclient"))).unwrap_or(p);
        let mut l = lunar(root);
        l.retain(|v| v["path"].as_str().is_some_and(|d| Path::new(d).starts_with(p) || p.starts_with(d)));
        return if l.is_empty() { Err("No mods, worlds or settings of yours were found in this Lunar Client folder.".into()) } else { Ok(measure(l)) };
    }
    let mut all = if p.join("app.db").is_file() { modrinth(p) } else { Vec::new() };
    if all.is_empty() && p.join("launcher_profiles.json").is_file() {
        all = official(p);
    }
    if all.is_empty() {
        all.extend(inspect(p).ok());
    }
    for sub in ["instances", "profiles", "Instances", "data/instances", ""] {
        if all.is_empty() {
            all = children(&p.join(sub)).iter().filter_map(|d| inspect(d).ok()).collect();
        }
    }
    if all.is_empty() {
        return Err("No Minecraft profile was found in this folder. Choose the folder of a profile or the main folder of a launcher.".into());
    }
    Ok(measure(all))
}

pub fn icon(key: &str) -> Res<PathBuf> {
    let i: usize = key.parse()?;
    let p = FOUND.lock().unwrap().get(i).and_then(|v| v["icon"].as_str()).map(PathBuf::from).ok_or("no picture")?;
    image_kind(&p).map(|_| p).ok_or_else(|| "not an image".into())
}

// ── Preview and copying ────────────────────────────────────────────────────

struct Item {
    from: PathBuf,
    /// Path inside the new profile, with forward slashes
    to: String,
    size: u64,
    part: String,
}

fn walk(dir: &Path, to: &str, part: &str, out: &mut Vec<Item>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let to = format!("{to}/{name}");
        // Linked folders could lead anywhere, so only real folders are followed.
        match e.file_type() {
            Ok(t) if t.is_dir() => walk(&e.path(), &to, part, out),
            _ if name == "session.lock" => {}
            _ => {
                if let Ok(m) = fs::metadata(e.path()).map(|m| (m.is_file(), m.len()))
                    && m.0
                {
                    out.push(Item { from: e.path(), to, size: m.1, part: part.into() });
                }
            }
        }
    }
}

/// Mods of a proprietary launcher are taken only when they are ordinary Fabric mods the player added.
fn own_mod(path: &Path) -> bool {
    let m = mods::jar_meta(path);
    let ours = ["lunar", "ichor", "genesis", "moonsworth"];
    list(&m["metas"]).iter().any(|m| m["loaders"][0] == "fabric" && {
        let s = format!("{} {}", m["id"].as_str().unwrap_or(""), m["authors"].as_str().unwrap_or("")).to_lowercase();
        !ours.iter().any(|o| s.contains(o))
    })
}

/// Every file an import would copy. `parts` limits it; without it everything importable is listed.
fn collect(v: &Value, parts: Option<&[String]>) -> Vec<Item> {
    let game = PathBuf::from(v["path"].as_str().unwrap_or(""));
    let want = |k: &str| parts.is_none_or(|p| p.iter().any(|x| x == k));
    let mut out = Vec::new();
    for (key, names) in PARTS {
        if !want(key) {
            continue;
        }
        for n in *names {
            let from = match (*n, v["modsDir"].as_str()) {
                ("mods", Some(d)) => PathBuf::from(d),
                _ => game.join(n),
            };
            // Minecraft renamed this folder in 1.6.
            let to = if *n == "texturepacks" { "resourcepacks" } else { n };
            if from.is_dir() {
                walk(&from, to, key, &mut out);
            } else if let Ok(m) = fs::metadata(&from) {
                out.push(Item { from, to: to.into(), size: m.len(), part: key.to_string() });
            }
        }
    }
    if v["restricted"] == true {
        out.retain(|i| i.part != "mods" || i.to.ends_with(".jar") && own_mod(&i.from));
    } else if v["shared"] != true && want("other") {
        for d in children(&game) {
            let n = d.file_name().unwrap_or_default().to_string_lossy().into_owned();
            if !junk(&n) && !PARTS.iter().any(|p| p.1.contains(&n.as_str())) {
                walk(&d, &n, "other", &mut out);
            }
        }
    }
    out
}

/// Keeps arguments that tune the game. Memory has its own setting, and agents or class paths would load other programs.
fn clean_args(args: &str) -> (String, Vec<String>, u64) {
    let (mut keep, mut dropped, mut ram) = (Vec::new(), Vec::new(), 0);
    let mut skip = false;
    for a in game::split_args(args) {
        if std::mem::take(&mut skip) {
            continue;
        }
        if let Some(m) = a.strip_prefix("-Xmx") {
            let n: u64 = m.trim_end_matches(|c: char| c.is_ascii_alphabetic()).parse().unwrap_or(0);
            ram = match m.chars().last().map(|c| c.to_ascii_lowercase()) {
                Some('g') => n * 1024,
                Some('k') => n / 1024,
                Some('m') => n,
                _ => n >> 20,
            };
        } else if a.starts_with("-Xms") || a.starts_with("-Xmn") {
        } else if ["-cp", "-classpath", "-jar"].contains(&a.as_str()) || a.starts_with('@') || a.starts_with("-javaagent") || a.starts_with("-agent") || a.starts_with("-Xbootclasspath") || !a.starts_with('-') {
            skip = a == "-cp" || a == "-classpath" || a == "-jar";
            dropped.push(a);
        } else {
            keep.push(if a.contains(' ') { format!("\"{a}\"") } else { a });
        }
    }
    (keep.join(" "), dropped, ram)
}

fn by_key(key: &Value) -> Res<Value> {
    let i = key.as_u64().ok_or("Search for profiles again.")? as usize;
    FOUND.lock().unwrap().get(i).cloned().ok_or_else(|| "Search for profiles again.".into())
}

/// What would be imported, and what may not work afterwards.
pub fn preview(key: &Value) -> Res<Value> {
    let v = by_key(key)?;
    let files = collect(&v, None);
    let mut parts: Vec<Value> = Vec::new();
    for f in &files {
        let i = parts.iter().position(|p| p["key"] == f.part.as_str()).unwrap_or_else(|| {
            parts.push(json!({"key": f.part, "files": 0, "size": 0, "names": []}));
            parts.len() - 1
        });
        let p = &mut parts[i];
        p["files"] = json!(p["files"].as_u64().unwrap() + 1);
        p["size"] = json!(p["size"].as_u64().unwrap() + f.size);
        let mut s = f.to.split('/');
        let name = match f.part.as_str() { "worlds" | "resourcepacks" | "shaderpacks" => s.nth(1), _ => s.next() }.unwrap_or("");
        if ["worlds", "resourcepacks", "shaderpacks", "other"].contains(&f.part.as_str()) && !list(&p["names"]).iter().any(|n| n == name) {
            p["names"].as_array_mut().unwrap().push(json!(name));
        }
    }
    let game = PathBuf::from(text(&v, "path")?);
    let options = fs::read_to_string(game.join("options.txt")).unwrap_or_default();
    let keys = options.lines().filter(|l| l.starts_with("key_")).count();
    if keys > 0 {
        parts.push(json!({"key": "keybinds", "files": keys, "size": 0, "names": []}));
    }
    let (args, dropped, xmx) = clean_args(v["jvmArgs"].as_str().unwrap_or(""));
    let ram = v["ram"].as_u64().filter(|r| *r > 0).unwrap_or(xmx);
    if ram > 0 || !args.is_empty() {
        parts.push(json!({"key": "java", "files": 0, "size": 0, "names": [], "ram": ram, "args": args}));
    }

    let mut notes: Vec<Value> = Vec::new();
    let mut note = |level: &str, text: String| notes.push(json!({"level": level, "text": text}));
    let (mc, loader) = (text(&v, "mc")?, text(&v, "loader")?);
    if mc.is_empty() {
        note("choose", "The Minecraft version could not be recognized. Choose it before importing.".into());
    } else {
        match game::resolve_loader(loader, mc, v["loaderVersion"].as_str().unwrap_or("")) {
            Ok(_) => note("ok", format!("Minecraft {mc}{} is available.", if loader == "vanilla" { String::new() } else { format!(" with {}", match loader.as_ref() { "neoforge" => "NeoForge", "forge" => "Forge", "quilt" => "Quilt", _ => "Fabric" }) })),
            Err(e) => note("bad", format!("Minecraft {mc} with {loader} cannot be installed: {e}")),
        }
    }
    if v["imported"] == true {
        note("warn", "This profile was imported before. Importing again creates a second copy.".into());
    }
    let has_mods = files.iter().any(|f| f.part == "mods");
    if has_mods {
        let dir = v["modsDir"].as_str().map_or(game.join("mods"), PathBuf::from);
        let (list_, issues) = mods::scan(&dir, loader, &[]);
        let n = |k: &str| list_.iter().filter(|m| m[k] == true).count();
        let off = list_.len() - n("enabled");
        if off > 0 {
            note("info", format!("{off} disabled mods stay disabled."));
        }
        if loader == "vanilla" && !list_.is_empty() {
            note("warn", "This profile has mods but no mod loader. They will not load.".into());
        } else {
            for i in issues.iter().take(12) {
                note("warn", i["text"].as_str().unwrap_or("").into());
            }
            if issues.len() > 12 {
                note("warn", format!("{} more problems are listed in the mod manager after importing.", issues.len() - 12));
            }
        }
    }
    if v["restricted"] == true {
        note("info", "Only your own Fabric mods, packs, worlds and settings are imported. Lunar Client's built-in mods, cosmetics and account data belong to Lunar Client and are not copied.".into());
        let skipped = fs::read_dir(v["modsDir"].as_str().unwrap_or("")).into_iter().flatten().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "jar") && !own_mod(&f.path())).count();
        if skipped > 0 {
            note("info", format!("{skipped} files in the mods folder are not ordinary Fabric mods and are left out."));
        }
    }
    if v["shared"] == true {
        note("info", "This launcher keeps all its profiles in one folder, so worlds and packs may belong to several versions.".into());
    }
    if !dropped.is_empty() {
        note("info", format!("Java arguments that load other programs are not imported: {}", dropped.join(" ")));
    }
    let max = crate::system::total_ram_mb();
    if ram > max / 4 * 3 {
        note("warn", format!("{ram} MB of memory is too much for this computer. It will be limited to {} MB.", max / 4 * 3));
    }
    for f in ["launcher_accounts.json", "accounts.json"] {
        if game.join(f).exists() {
            note("info", "Account files are never imported. Sign in again in QZI Launcher.".into());
            break;
        }
    }
    Ok(json!({"key": key, "parts": parts, "notes": notes, "size": files.iter().map(|f| f.size).sum::<u64>(), "files": files.len()}))
}

/// `items`: `[{key, name, mc, loader, loaderVersion, parts}]`. Every profile becomes a task of its own.
pub fn start(items: &Value) -> Res<Value> {
    let mut ids = Vec::new();
    for i in list(items) {
        let mut v = by_key(&i["key"])?;
        for k in ["name", "mc", "loader", "loaderVersion"] {
            if let Some(s) = i[k].as_str() {
                v[k] = json!(s);
            }
        }
        if text(&v, "mc")?.is_empty() {
            return Err(format!("Choose the Minecraft version of “{}” first.", text(&v, "name")?).into());
        }
        let parts: Vec<String> = list(&i["parts"]).iter().filter_map(|p| p.as_str().map(Into::into)).collect();
        ids.push(net::spawn(format!("Import {}", text(&v, "name")?), "", move |t| run(t, &v, &parts)));
    }
    Ok(json!(ids))
}

fn run(t: &Task, v: &Value, parts: &[String]) -> Res<Value> {
    t.step("Checking versions");
    let (mc, loader) = (text(v, "mc")?, text(v, "loader")?);
    let ver = game::resolve_loader(loader, mc, v["loaderVersion"].as_str().unwrap_or(""))?;
    t.step("Waiting for another import");
    let _one = COPYING.lock().unwrap_or_else(|e| e.into_inner());
    t.check()?;
    t.step("Reading files");
    let name: String = text(v, "name")?.chars().take(80).collect();
    let files = collect(v, Some(parts));
    let size: u64 = files.iter().map(|f| f.size).sum();
    let p = store::create_profile(&name, mc, loader, &ver)?;
    let id = text(&p, "id")?.to_string();
    let r = copy(t, v, parts, &files, &id);
    if r.is_err() {
        fs::remove_dir_all(store::profile_dir(&id)?).ok(); // only the unfinished copy
    }
    let problems = r?;
    if let Some(kind) = v["icon"].as_str().map(PathBuf::from).and_then(|p| image_kind(&p).map(|_| p)) {
        store::set_image(&id, "icon", &kind.to_string_lossy()).ok();
    }
    if files.iter().any(|f| f.part == "mods") {
        t.step("Recognizing mods");
        mods::check_updates(&id).ok(); // offline: mods are recognized at the next update check
    }
    Ok(json!({"profile": id, "manual": [], "imported": v["launcher"], "files": files.len() - problems.len(), "size": size, "problems": problems}))
}

fn copy(t: &Task, v: &Value, parts: &[String], files: &[Item], id: &str) -> Res<Vec<Value>> {
    let want = |k: &str| parts.iter().any(|p| p == k);
    let to = store::game_dir(id)?;
    t.step("Copying files");
    t.expect(files.iter().map(|f| f.size).sum(), files.len());
    let mut problems = Vec::new();
    let mut shown = std::time::Instant::now();
    for f in files {
        t.check()?;
        let dst = safe_join(&to, &f.to)?;
        fs::create_dir_all(dst.parent().unwrap())?;
        if let Err(e) = fs::copy(&f.from, &dst) {
            if matches!(e.raw_os_error(), Some(39 | 112)) {
                return Err(e.into());
            }
            // One locked file must not stop a whole import; it is listed in the report.
            problems.push(json!({"file": f.to, "error": say(&e)}));
        }
        t.advance(f.size);
        if shown.elapsed().as_millis() > 200 {
            crate::emit("task", t.json());
            shown = std::time::Instant::now();
        }
    }
    let from = PathBuf::from(text(v, "path")?);
    let options = fs::read_to_string(from.join("options.txt")).unwrap_or_default();
    if want("settings") != want("keybinds") && !options.is_empty() {
        let lines: Vec<&str> = options.lines().filter(|l| l.starts_with("version:") || l.starts_with("key_") == want("keybinds")).collect();
        fs::write(to.join("options.txt"), lines.join("\n") + "\n")?;
    }
    let (args, _, xmx) = clean_args(v["jvmArgs"].as_str().unwrap_or(""));
    let max = crate::system::total_ram_mb() / 4 * 3;
    store::update_profile(id, |p| {
        if want("java") {
            p["jvmArgs"] = json!(args);
            p["ram"] = json!(v["ram"].as_u64().filter(|r| *r > 0).unwrap_or(xmx).min(max));
        }
        p["lastPlayed"] = v["lastPlayed"].clone();
        p["playtime"] = v["playtime"].clone();
        p["origin"] = json!({"launcher": v["launcher"], "path": v["path"], "at": now()});
    })?;
    Ok(problems)
}

/// A folder dropped onto the window or chosen in the file dialog.
pub fn start_folder(path: &Path) -> Res<Value> {
    packs::reject_reserved(path)?;
    Ok(json!({"found": open(&path.to_string_lossy())?}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_guessing() {
        let g = |s: &str| {
            let (a, b, c) = guess_from_version(s);
            format!("{a}|{b}|{c}")
        };
        assert_eq!(g("fabric-loader-0.16.0-1.21.1"), "1.21.1|fabric|0.16.0");
        assert_eq!(g("1.20.1-forge-47.4.0"), "1.20.1|forge|47.4.0");
        assert_eq!(g("neoforge-21.1.200"), "1.21.1|neoforge|21.1.200");
        assert_eq!(g("1.21.11"), "1.21.11|vanilla|");
        assert_eq!(version_in("fabric-1.21.1").unwrap(), "1.21.1");
        assert_eq!(version_in("v1_8 26.1").unwrap(), "26.1");
        assert!(version_in("lunar").is_none());
    }

    #[test]
    fn times() {
        assert_eq!(iso("2025-11-03T18:04:05.123Z"), 1_762_193_045);
        assert_eq!(iso("1970-01-01T00:00:00Z"), 0);
        assert_eq!(when(&json!(1_762_193_045_000u64)), 1_762_193_045);
        assert_eq!(when(&json!("1762193045000")), 1_762_193_045);
    }

    #[test]
    fn java_arguments() {
        let (keep, dropped, ram) = clean_args("-Xmx6G -Xms512M -XX:+UseZGC -javaagent:C:/x.jar -cp evil.jar \"-Da=b c\"");
        assert_eq!(keep, "-XX:+UseZGC \"-Da=b c\"");
        assert_eq!(dropped, ["-javaagent:C:/x.jar", "-cp"]);
        assert_eq!(ram, 6144);
    }

    /// Builds small copies of real launcher folders and checks what is recognized in them.
    #[test]
    fn finds_profiles_of_every_launcher() {
        let base = std::env::temp_dir().join(format!("qzi-launchers-{}", now_ms()));
        let put = |p: &str, s: &str| {
            let p = base.join(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, s).unwrap();
        };
        let jar = |p: &str, meta: &str| {
            let mut z = ZipOut::create(&base.join(p)).unwrap();
            z.add("fabric.mod.json", meta.as_bytes()).unwrap();
            z.finish().unwrap();
        };
        put("r/PrismLauncher/instances/A/mmc-pack.json", r#"{"components":[{"uid":"net.minecraft","version":"1.20.1"},{"uid":"net.minecraftforge","version":"47.4.0"}]}"#);
        put("r/PrismLauncher/instances/A/instance.cfg", "[General]\nname=Prism pack\nOverrideMemory=true\nMaxMemAlloc=5000\nOverrideJavaArgs=true\nJvmArgs=-XX:+UseZGC\nlastLaunchTime=1762193045000\ntotalTimePlayed=99\n");
        put("r/PrismLauncher/instances/A/.minecraft/options.txt", "fov:0\n");
        put("h/curseforge/minecraft/Instances/B/minecraftinstance.json", r#"{"name":"Curse pack","gameVersion":"1.21.1","baseModLoader":{"name":"neoforge-21.1.200"},"lastPlayed":"2025-11-03T18:04:05.123Z"}"#);
        put("r/ATLauncher/instances/C/instance.json", r#"{"id":"1.20.1","launcher":{"name":"AT pack","loaderVersion":{"type":"Fabric","version":"0.16.0"},"maximumMemory":4096}}"#);
        put("r/gdlauncher_carbon/data/instances/D/instance.json", r#"{"name":"GD pack","last_played":"2025-11-03T18:04:05Z","seconds_played":7,"game_configuration":{"version":{"release":"1.21.1","modloaders":[{"type":"Quilt","version":"0.27.0"}]},"memory":{"min_mb":1,"max_mb":3000}}}"#);
        put("r/gdlauncher_carbon/data/instances/D/instance/options.txt", "");
        put("l/.ftba/instances/E/instance.json", r#"{"name":"FTB pack","mcVersion":"1.20.1","modLoader":"forge-47.4.0","memory":6000,"totalPlayTime":5}"#);
        put("r/.minecraft/launcher_profiles.json", r#"{"profiles":{"x":{"name":"Mine","type":"custom","lastVersionId":"1.20.1-OptiFine_HD","lastUsed":"2025-11-03T18:04:05.123Z","javaArgs":"-Xmx3G"},"y":{"name":"","type":"latest-snapshot","lastVersionId":"latest-snapshot","lastUsed":"1970-01-01T00:00:00.000Z"}}}"#);
        put("r/.minecraft/versions/1.20.1-OptiFine_HD/1.20.1-OptiFine_HD.json", r#"{"inheritsFrom":"1.20.1"}"#);
        put("r/.minecraft/options.txt", "");
        put("r/.minecraft/launcher_accounts.json", "secret");
        put("h/.lunarclient/settings/game/accounts.json", "secret");
        put("h/.lunarclient/profiles/lunar/1.21/options.txt", "key_key.jump:key.keyboard.space\nfov:1\n");
        jar("h/.lunarclient/profiles/lunar/1.21/mods/fabric-1.21.1/own.jar", r#"{"id":"mymod","name":"Mine","version":"1"}"#);
        jar("h/.lunarclient/profiles/lunar/1.21/mods/fabric-1.21.1/client.jar", r#"{"id":"lunar-core","name":"Lunar","version":"1"}"#);
        let all = search(&Roots { roaming: base.join("r"), local: base.join("l"), home: base.join("h") });
        let get = |l: &str| all.iter().find(|v| v["launcher"] == l).unwrap_or_else(|| panic!("{l} not found"));
        let brief = |l: &str| ["name", "mc", "loader", "loaderVersion"].map(|k| get(l)[k].as_str().unwrap().to_string()).join("|");
        assert_eq!(brief("Prism Launcher"), "Prism pack|1.20.1|forge|47.4.0");
        assert_eq!((&get("Prism Launcher")["ram"], &get("Prism Launcher")["lastPlayed"]), (&json!(5000), &json!(1_762_193_045)));
        assert_eq!(brief("CurseForge App"), "Curse pack|1.21.1|neoforge|21.1.200");
        assert_eq!(brief("ATLauncher"), "AT pack|1.20.1|fabric|0.16.0");
        assert_eq!(brief("GDLauncher"), "GD pack|1.21.1|quilt|0.27.0");
        assert_eq!(brief("FTB App"), "FTB pack|1.20.1|forge|47.4.0");
        assert_eq!(brief("Minecraft Launcher"), "Mine|1.20.1|vanilla|");
        assert_eq!(all.iter().filter(|v| v["launcher"] == "Minecraft Launcher").count(), 1);
        assert_eq!(brief("Lunar Client"), "Lunar 1.21.1|1.21.1|fabric|");
        // Only the player's own mod is taken, and never an account file.
        let files: Vec<String> = all.iter().flat_map(|v| collect(v, None)).map(|f| f.to).collect();
        assert!(files.contains(&"mods/own.jar".to_string()) && !files.iter().any(|f| f.contains("client.jar") || f.contains("accounts")), "{files:?}");
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn account_files_are_never_data() {
        for n in ["launcher_accounts", "msa_tokens", "webcache2", ".git", "logs", "Sessions"] {
            assert!(junk(n), "{n}");
        }
        assert!(!junk("journeymap") && !junk("schematics"));
    }

    #[test]
    fn keys_are_never_reused() {
        let one = |n: &str| measure(vec![json!({"name": n, "path": format!("Z:/none/{n}"), "lastPlayed": 0})])[0]["key"].clone();
        let (a, b) = (one("a"), one("b"));
        assert_ne!(a, b);
        assert_eq!(by_key(&a).unwrap()["name"], "a");
        assert_eq!(by_key(&b).unwrap()["name"], "b");
    }

    #[test]
    fn accounts_come_without_tokens() {
        let base = std::env::temp_dir().join(format!("qzi-accounts-{}", now_ms()));
        let put = |p: &str, v: Value| {
            let f = base.join(p);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, v.to_string()).unwrap();
        };
        let (a, b) = ("0123456789abcdef0123456789abcdef", "fedcba98-7654-3210-fedc-ba9876543210");
        put("r/.minecraft/launcher_accounts.json", json!({"accounts": {"x": {"accessToken": "SECRET", "username": "a@example.com", "minecraftProfile": {"name": "Alex", "id": a}}, "empty": {}}}));
        put("r/PrismLauncher/accounts.json", json!({"accounts": [{"type": "MSA", "msa": {"refresh_token": "SECRET"}, "profile": {"name": "Alex", "id": a}}, {"type": "MSA", "profile": {"name": "Steve", "id": b}}, {"type": "Offline", "profile": {"name": "Off", "id": b}}]}));
        let l = accounts_in(&Roots { roaming: base.join("r"), local: base.join("l"), home: base.join("h") });
        fs::remove_dir_all(&base).ok();
        assert_eq!(l.len(), 2, "{l:?}");
        assert_eq!((l[0]["name"].as_str(), l[0]["mail"].as_str()), (Some("Alex"), Some("a@example.com")));
        assert_eq!(l[1]["uuid"], b.replace('-', ""));
        assert!(!json!(l).to_string().contains("SECRET"));
    }
}
