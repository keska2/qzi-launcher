//! Hardware detection, storage, worlds, screenshots, news and launcher updates.

use crate::{
    Res,
    net::{self, Job},
    release,
    store,
    util::*,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::UNIX_EPOCH,
};
use windows_sys::Win32::{
    Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
    Graphics::Gdi::{DISPLAY_DEVICEW, EnumDisplayDevicesW},
    System::{
        Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_ANY, RRF_RT_REG_SZ, RegGetValueW},
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
    },
};

fn from_wide(b: &[u16]) -> String {
    String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())]).trim().to_string()
}

fn registry(root: HKEY, key: &str, value: &str) -> String {
    let mut buf = [0u16; 256];
    let mut size = size_of_val(&buf) as u32;
    // SAFETY: the buffer and its size in bytes belong together and outlive the call.
    let r = unsafe { RegGetValueW(root, wide(key).as_ptr(), wide(value).as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size) };
    if r == 0 { from_wide(&buf) } else { String::new() }
}

fn program_in(command: &str) -> &str {
    command.strip_prefix('"').and_then(|c| c.split('"').next()).unwrap_or(command)
}

/// The installed Modrinth App, which registers itself for `modrinth:` links.
pub fn modrinth_app() -> Option<PathBuf> {
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .iter()
        .map(|root| PathBuf::from(program_in(&registry(*root, r"Software\Classes\modrinth\shell\open\command", ""))))
        .find(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Modrinth App.exe")) && p.is_file())
}

pub fn memory() -> (u64, u64) {
    // SAFETY: an all-zero MEMORYSTATUSEX is valid once dwLength is set.
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        GlobalMemoryStatusEx(&mut m);
        (m.ullTotalPhys >> 20, m.ullAvailPhys >> 20)
    }
}

/// Memory in MB that Windows can still promise to programs, including the page file.
pub fn commit_left() -> u64 {
    // SAFETY: see memory().
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        GlobalMemoryStatusEx(&mut m);
        m.ullAvailPageFile >> 20
    }
}

pub fn total_ram_mb() -> u64 {
    memory().0
}

/// Name, driver version and memory in bytes of the main graphics card.
pub fn adapter() -> (String, String, u64) {
    let name = gpu();
    for i in 0..12 {
        let key = format!(r"SYSTEM\CurrentControlSet\Control\Class\{{4d36e968-e325-11ce-bfc1-08002be10318}}\{i:04}");
        if registry(HKEY_LOCAL_MACHINE, &key, "DriverDesc") == name && !name.is_empty() {
            let (mut v, mut size) = (0u64, 8u32);
            // SAFETY: the value is read into an 8-byte number and its size is passed along.
            let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, wide(&key).as_ptr(), wide("HardwareInformation.qwMemorySize").as_ptr(), RRF_RT_ANY, std::ptr::null_mut(), (&raw mut v).cast(), &mut size) };
            return (name, registry(HKEY_LOCAL_MACHINE, &key, "DriverVersion"), if r == 0 { v } else { 0 });
        }
    }
    (name, String::new(), 0)
}

fn gpu() -> String {
    // SAFETY: an all-zero DISPLAY_DEVICEW is valid once cb is set.
    unsafe {
        let mut first = String::new();
        for i in 0..16 {
            let mut d: DISPLAY_DEVICEW = std::mem::zeroed();
            d.cb = size_of::<DISPLAY_DEVICEW>() as u32;
            if EnumDisplayDevicesW(std::ptr::null(), i, &mut d, 0) == 0 {
                break;
            }
            let name = from_wide(&d.DeviceString);
            // Bit 2: primary device
            if d.StateFlags & 4 != 0 {
                return name;
            }
            if first.is_empty() {
                first = name;
            }
        }
        first
    }
}

/// Rough class used only to scale recommended video settings.
fn tier(gpu: &str, ram: u64, threads: usize) -> &'static str {
    let g = gpu.to_uppercase();
    let number = g.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse::<u32>().ok()).find(|n| *n >= 100).unwrap_or(0);
    let strong = (g.contains("RTX") && number >= 2060) || (g.contains("RADEON RX") && number >= 6600) || g.contains("ARC B") || (g.contains("GTX") && number == 1080);
    let weak = g.is_empty() || g.contains("BASIC") || (g.contains("INTEL") && !g.contains("ARC")) || g.contains("VEGA") || g.contains("RADEON(TM)") || g.contains("GT ") || (g.contains("GTX") && number < 950);
    if weak || ram < 7000 || threads < 4 {
        "low"
    } else if strong && ram > 15000 && threads >= 8 {
        "high"
    } else {
        "mid"
    }
}

pub fn info() -> Value {
    let (total, free) = memory();
    let nt = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let (mut os, build) = (registry(HKEY_LOCAL_MACHINE, nt, "ProductName"), registry(HKEY_LOCAL_MACHINE, nt, "CurrentBuild"));
    // Windows 11 still reports "Windows 10" here.
    if build.parse::<u32>().is_ok_and(|b| b >= 22000) {
        os = os.replace("Windows 10", "Windows 11");
    }
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let gpu = gpu();
    json!({
        "cpu": registry(HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString"), "threads": threads, "gpu": gpu,
        "ram": total, "free": free, "os": format!("{os} (build {build})"), "tier": tier(&gpu, total, threads), "java": crate::game::installed_java(),
        "version": env!("CARGO_PKG_VERSION"), "dataDir": *store::DATA, "programDir": std::env::current_exe().ok().and_then(|e| Some(e.parent()?.to_path_buf()))
    })
}

// ── Storage ────────────────────────────────────────────────────────────────

pub fn storage() -> Value {
    let d = &*store::DATA;
    let profiles: Vec<Value> = store::profiles()
        .iter()
        .filter_map(|p| Some(json!({"id": p["id"], "name": p["name"], "size": dir_size(&store::profile_dir(p["id"].as_str()?).ok()?)})))
        .collect();
    json!({
        "profiles": profiles,
        "parts": [
            {"name": "Game assets", "size": dir_size(&d.join("shared/assets"))},
            {"name": "Libraries and versions", "size": dir_size(&d.join("shared/libraries")) + dir_size(&d.join("shared/versions")) + dir_size(&d.join("shared/loaders")) + dir_size(&d.join("shared/natives"))},
            {"name": "Java", "size": dir_size(&d.join("shared/runtime"))},
            {"name": "Backups", "size": dir_size(&d.join("backups"))},
            {"name": "Download cache", "size": dir_size(&d.join("cache"))}
        ]
    })
}

/// Game versions no profile uses any more, and old logs. Both can be deleted without losing anything a player made.
fn leftovers() -> Vec<(PathBuf, &'static str)> {
    let profiles = store::profiles();
    let used: Vec<&str> = profiles.iter().filter_map(|p| p["mc"].as_str()).collect();
    let mut out: Vec<(PathBuf, &str)> = Vec::new();
    for d in ["shared/versions", "shared/natives"] {
        let dirs = fs::read_dir(store::DATA.join(d)).into_iter().flatten().flatten().map(|f| f.path()).filter(|p| p.is_dir());
        out.extend(dirs.filter(|p| !used.contains(&&*p.file_name().unwrap_or_default().to_string_lossy())).map(|p| (p, "versions")));
    }
    let limit = now().saturating_sub(14 * 86_400);
    for p in &profiles {
        let Ok(game) = store::game_dir(p["id"].as_str().unwrap_or("")) else { continue };
        for d in ["logs", "crash-reports"] {
            let files = fs::read_dir(game.join(d)).into_iter().flatten().flatten().map(|f| f.path());
            out.extend(files.filter(|f| f.is_file() && modified(f) < limit).map(|f| (f, "logs")));
        }
    }
    out
}

fn weight(p: &Path) -> u64 {
    if p.is_dir() { dir_size(p) } else { fs::metadata(p).map_or(0, |m| m.len()) }
}

pub fn unused() -> Value {
    let l = leftovers();
    let sum = |k: &str| {
        let part: Vec<_> = l.iter().filter(|x| x.1 == k).collect();
        json!({"count": part.len(), "size": part.iter().map(|x| weight(&x.0)).sum::<u64>(), "names": part.iter().take(8).map(|x| x.0.file_name().unwrap_or_default().to_string_lossy()).collect::<Vec<_>>()})
    };
    json!({"versions": sum("versions"), "logs": sum("logs")})
}

pub fn remove_unused(kind: &str) -> Res<Value> {
    if net::has_active() || !crate::game::pids().is_empty() {
        return Err("Close the game and wait until all downloads are finished.".into());
    }
    let mut freed = 0;
    for (p, _) in leftovers().into_iter().filter(|x| x.1 == kind) {
        let size = weight(&p);
        if (if p.is_dir() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) }).is_ok() {
            freed += size;
        }
    }
    Ok(json!(freed))
}

// ── Duplicate files ────────────────────────────────────────────────────────

/// Identifies a file on its disk. Two names with the same number are already one file.
fn file_index(p: &Path) -> Option<u64> {
    use std::os::windows::io::AsRawHandle;
    let f = fs::File::open(p).ok()?;
    // SAFETY: the handle stays open during the call and the structure is plain data.
    unsafe {
        let mut i: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        (GetFileInformationByHandle(f.as_raw_handle(), &mut i) != 0).then_some((i.nFileIndexHigh as u64) << 32 | i.nFileIndexLow as u64)
    }
}

/// Mods and packs that several profiles hold as separate copies.
fn copies() -> Vec<(u64, Vec<(String, PathBuf)>)> {
    let mut sizes: HashMap<u64, Vec<(String, PathBuf)>> = HashMap::new();
    for p in store::profiles() {
        let id = p["id"].as_str().unwrap_or("").to_string();
        let Ok(game) = store::game_dir(&id) else { continue };
        for d in ["mods", "resourcepacks", "shaderpacks"] {
            for f in fs::read_dir(game.join(d)).into_iter().flatten().flatten().filter(|f| f.file_type().is_ok_and(|t| t.is_file())) {
                let n = f.metadata().map_or(0, |m| m.len());
                if n > 32_768 {
                    sizes.entry(n).or_default().push((p["name"].as_str().unwrap_or("").into(), f.path()));
                }
            }
        }
    }
    let mut out = Vec::new();
    for (size, l) in sizes.into_iter().filter(|x| x.1.len() > 1) {
        let mut same: HashMap<String, Vec<(String, PathBuf)>> = HashMap::new();
        for x in l {
            if let Ok(h) = sha1_file(&x.1) {
                same.entry(h).or_default().push(x);
            }
        }
        out.extend(same.into_values().filter(|l| l.len() > 1 && l.iter().map(|x| file_index(&x.1)).collect::<std::collections::HashSet<_>>().len() > 1).map(|l| (size, l)));
    }
    out.sort_by_key(|(s, l)| std::cmp::Reverse(s * (l.len() as u64 - 1)));
    out
}

fn wasted(size: u64, l: &[(String, PathBuf)]) -> u64 {
    size * (l.iter().map(|x| file_index(&x.1)).collect::<std::collections::HashSet<_>>().len() as u64 - 1)
}

pub fn duplicates() -> Value {
    let l = copies();
    let groups: Vec<Value> = l
        .iter()
        .map(|(size, f)| json!({"name": f[0].1.file_name().unwrap_or_default().to_string_lossy().trim_end_matches(".disabled"), "size": size, "wasted": wasted(*size, f), "profiles": f.iter().map(|x| x.0.clone()).collect::<Vec<_>>()}))
        .collect();
    json!({"wasted": l.iter().map(|(s, f)| wasted(*s, f)).sum::<u64>(), "groups": groups})
}

/// Turns equal copies into hard links: every profile keeps its file, but it is stored once. The content was just compared by hash.
pub fn share_duplicates() -> Res<Value> {
    if net::has_active() || !crate::game::pids().is_empty() {
        return Err("Close the game and wait until all downloads are finished.".into());
    }
    let mut freed = 0;
    for (size, l) in copies() {
        let first = &l[0].1;
        for (_, dup) in l[1..].iter().filter(|x| file_index(&x.1) != file_index(first)) {
            let tmp = dup.with_extension("qzi-link");
            fs::hard_link(first, &tmp).map_err(|_| "This drive does not support shared files. An NTFS drive is needed.")?;
            fs::rename(&tmp, dup)?;
            freed += size;
        }
    }
    Ok(json!(freed))
}

/// Work that may wait: automatic backups, never while the game or a download is running.
pub fn background() {
    loop {
        std::thread::sleep(std::time::Duration::from_secs(120));
        let days = store::settings()["backupEvery"].as_u64().unwrap_or(0);
        for id in crate::packs::due_backups(days) {
            if net::has_active() || !crate::game::pids().is_empty() {
                break;
            }
            let Ok(name) = store::profile(&id).and_then(|p| Ok(text(&p, "name")?.to_string())) else { continue };
            let task = net::spawn(format!("Automatic backup of {name}"), &id.clone(), move |t| {
                t.step("Packing worlds and settings");
                crate::packs::backup(&id, "auto")
            });
            net::wait(task).ok();
        }
    }
}

pub fn clear_cache() -> Res<Value> {
    if net::has_active() {
        return Err("Wait until all downloads are finished.".into());
    }
    let dir = store::DATA.join("cache");
    let size = dir_size(&dir);
    fs::remove_dir_all(&dir).ok();
    Ok(json!(size))
}

/// Set while Minecraft files are copied and until the restart, because a world played now would stay in the old folder.
pub static MOVING: AtomicBool = AtomicBool::new(false);

/// Copies everything to a new folder and switches to it after a restart. The old folder stays as it is.
pub fn move_data(to: &str) -> Res<Value> {
    let to = PathBuf::from(to).join("QZI Minecraft");
    let from = store::DATA.clone();
    if to.starts_with(&from) || to.exists() {
        return Err("Choose another folder. This one is inside the current data folder or already contains launcher data.".into());
    }
    if net::has_active() || !list(&crate::game::running()).is_empty() {
        return Err("Close the game and wait for downloads to finish first.".into());
    }
    Ok(json!(net::spawn("Move Minecraft folder", "", move |t| {
        MOVING.store(true, Relaxed);
        t.step("Copying files");
        let r = ["profiles", "shared", "backups"].iter().filter(|d| from.join(d).exists()).try_for_each(|d| {
            t.check()?;
            copy_dir(&from.join(d), &to.join(d), &|_| false)
        });
        if let Err(e) = r {
            fs::remove_dir_all(&to).ok();
            MOVING.store(false, Relaxed);
            return Err(e);
        }
        store::save_settings(&json!({"dataDir": to})).inspect_err(|_| MOVING.store(false, Relaxed))?;
        Ok(json!({"restart": true, "old": from}))
    })))
}

// ── Worlds and screenshots ─────────────────────────────────────────────────

fn modified(p: &Path) -> u64 {
    fs::metadata(p).ok().and_then(|m| m.modified().ok()?.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

pub fn worlds(id: &str) -> Res<Value> {
    let mut out: Vec<Value> = fs::read_dir(store::game_dir(id)?.join("saves"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|w| w.path().join("level.dat").exists())
        .map(|w| json!({"name": w.file_name().to_string_lossy(), "size": dir_size(&w.path()), "at": modified(&w.path().join("level.dat")), "icon": w.path().join("icon.png").exists()}))
        .collect();
    out.sort_by_key(|w| std::cmp::Reverse(w["at"].as_u64()));
    Ok(json!(out))
}

pub fn screenshots(id: &str) -> Value {
    let all = store::profiles();
    let mut out: Vec<Value> = all
        .iter()
        .filter(|p| id.is_empty() || p["id"] == id)
        .flat_map(|p| {
            let dir = store::game_dir(p["id"].as_str().unwrap_or("")).unwrap_or_default().join("screenshots");
            let files: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "png")).collect();
            files.into_iter().map(|f| json!({"profile": p["id"], "profileName": p["name"], "file": f.file_name().to_string_lossy(), "at": modified(&f.path())}))
        })
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse(s["at"].as_u64()));
    Value::Array(out)
}

pub fn delete_screenshot(id: &str, file: &str) -> Res<Value> {
    fs::remove_file(store::game_dir(id)?.join("screenshots").join(safe_name(file)?))?;
    Ok(Value::Null)
}

pub fn open_folder(id: &str, sub: &str) -> Res<Value> {
    let mut dir = if id == ":program" { std::env::current_exe()?.parent().ok_or("invalid path")?.to_path_buf() } else if id.is_empty() { store::DATA.clone() } else { store::game_dir(id)? };
    if !sub.is_empty() {
        dir = safe_join(&dir, sub)?;
    }
    fs::create_dir_all(&dir)?;
    Command::new("explorer.exe").arg(dir).spawn()?;
    Ok(Value::Null)
}

/// Only web links. Anything else could start a program.
pub fn open_url(url: &str) -> Res<Value> {
    if !(url.starts_with("https://") || url.starts_with("http://")) || url.contains(['"', '\n', '\r', ' ']) {
        return Err("This link cannot be opened.".into());
    }
    Command::new("rundll32.exe").args(["url.dll,FileProtocolHandler", url]).spawn()?;
    Ok(Value::Null)
}

// ── News and updates ───────────────────────────────────────────────────────

pub fn news() -> Res<Value> {
    let base = "https://launchercontent.mojang.com";
    let v = net::get(&format!("{base}/v2/news.json"), 3600)?;
    let java = |e: &&Value| e["category"].as_str().is_some_and(|c| c.contains("Java"));
    let item = |e: &Value| {
        let img = e["newsPageImage"]["url"].as_str().or(e["playPageImage"]["url"].as_str()).unwrap_or("");
        json!({"title": e["title"], "text": e["text"], "date": e["date"], "tag": e["tag"], "image": if img.is_empty() { String::new() } else { format!("{base}{img}") }, "url": e["readMoreLink"]})
    };
    Ok(list(&v["entries"]).iter().filter(java).take(8).map(item).collect())
}

pub const CHANGELOG: &str = include_str!("../CHANGELOG.md");

/// The newest version: from the GitHub releases, or from the manifest at the address in Settings.
/// Manifest: `{version, url, sha512, size, notes, announcements: [{title, text, date}]}`
fn latest(ttl: u64) -> Res<Option<Value>> {
    let own = store::settings()["updateUrl"].as_str().unwrap_or("").trim().to_string();
    let m = if own.is_empty() {
        let Some(m) = release::newest(&net::get(release::RELEASES, ttl)?) else { return Ok(None) };
        m
    } else {
        net::get(&own, ttl)?
    };
    text(&m, "version")?;
    Ok(Some(m))
}

pub fn check_update() -> Res<Value> {
    let current = env!("CARGO_PKG_VERSION");
    let Some(m) = latest(300)? else { return Ok(json!({"current": current, "available": false})) };
    let v = text(&m, "version")?;
    Ok(json!({"current": current, "version": v, "available": natural(v, current).is_gt(), "notes": m["notes"], "announcements": m["announcements"]}))
}

/// Downloads the installer, verifies it and starts it. Only runs after the user pressed the update button.
pub fn install_update() -> Res<Value> {
    let m = latest(0)?.ok_or("No valid update is available.")?;
    let (v, url) = (text(&m, "version")?.to_string(), text(&m, "url")?.to_string());
    let sum = |k: &str, len: usize| m[k].as_str().filter(|s| s.len() == len).map(String::from);
    let (sha256, sha512) = (sum("sha256", 64), sum("sha512", 128));
    if !natural(&v, env!("CARGO_PKG_VERSION")).is_gt() || (sha256.is_none() && sha512.is_none()) {
        return Err("No valid update is available.".into());
    }
    if !list(&crate::game::running()).is_empty() {
        return Err("Close Minecraft before updating the launcher.".into());
    }
    // The launcher closes for the update, which would cut an installation or a backup in half.
    if net::has_active() {
        return Err("Wait until the running downloads are finished, then update.".into());
    }
    let size = m["size"].as_u64();
    Ok(json!(net::spawn(format!("Launcher update {v}"), "", move |t| {
        t.step("Downloading the update");
        let path = store::HOME.join("update").join("QZI-Launcher-Setup.exe");
        fs::remove_file(&path).ok();
        t.fetch(vec![Job { url: url.clone(), path: path.clone(), sha256: sha256.clone(), sha512: sha512.clone(), size, ..Default::default() }])?;
        let dir = std::env::current_exe()?.parent().ok_or("invalid path")?.to_path_buf();
        Command::new(path).arg("/update").arg(dir).spawn()?;
        crate::window_event("quit");
        Ok(Value::Null)
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_classes() {
        assert_eq!(tier("NVIDIA GeForce GTX 960", 16300, 8), "mid");
        assert_eq!(tier("NVIDIA GeForce RTX 4070", 32000, 16), "high");
        assert_eq!(tier("Intel(R) UHD Graphics 620", 8000, 8), "low");
        assert_eq!(tier("AMD Radeon(TM) Graphics", 16000, 12), "low");
        assert!(total_ram_mb() > 512);
    }

    #[test]
    fn only_web_links_open() {
        for bad in ["file:///C:/x.exe", "calc.exe", "javascript:alert(1)", "https://a b", "ms-settings:"] {
            assert!(open_url(bad).is_err());
        }
    }

    #[test]
    fn program_from_registry_command() {
        assert_eq!(program_in(r#""D:\A b\Modrinth App.exe" "%1""#), r"D:\A b\Modrinth App.exe");
        assert_eq!(program_in(""), "");
    }
}
