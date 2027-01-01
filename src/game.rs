//! Installs Minecraft, Java and mod loaders, then starts and watches the game.

use crate::{
    Res, auth, diag, emit,
    net::{self, Job, Task},
    store::{self, shared},
    util::*,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    io::{BufRead, BufReader, Read},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, LazyLock, Mutex},
    thread,
    time::{Duration, Instant},
};

const MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const RUNTIMES: &str = "https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";
const NEOFORGE: &str = "https://maven.neoforged.net/releases/net/neoforged/neoforge";
const FORGE: &str = "https://maven.minecraftforge.net/net/minecraftforge/forge";
const DAY: u64 = 86400;
const NO_WINDOW: u32 = 0x0800_0000;
/// ABOVE_NORMAL_PRIORITY_CLASS
const ABOVE_NORMAL: u32 = 0x8000;

// ── Versions ───────────────────────────────────────────────────────────────

pub fn versions() -> Res<Value> {
    let m = net::get(MANIFEST, 600)?;
    let slim: Vec<_> = list(&m["versions"]).iter().map(|v| json!({"id": v["id"], "type": v["type"], "date": v["releaseTime"]})).collect();
    Ok(json!({"latest": m["latest"], "versions": slim}))
}

fn meta_base(loader: &str) -> &'static str {
    if loader == "quilt" { "https://meta.quiltmc.org/v3/versions/loader" } else { "https://meta.fabricmc.net/v2/versions/loader" }
}

/// NeoForge drops the leading `1.` of old Minecraft versions: 1.21.1 → 21.1.x, 26.4 → 26.4.0.x.
fn neoforge_prefix(mc: &str) -> String {
    match mc.strip_prefix("1.") {
        Some(rest) if rest.contains('.') => format!("{rest}."),
        Some(rest) => format!("{rest}.0."),
        None if mc.matches('.').count() == 1 => format!("{mc}.0."),
        None => format!("{mc}."),
    }
}

pub fn loader_versions(loader: &str, mc: &str) -> Res<Vec<Value>> {
    let mut out: Vec<Value> = match loader {
        "vanilla" => return Ok(vec![]),
        "fabric" | "quilt" => {
            let v = net::get(&format!("{}/{}", meta_base(loader), encode(mc)), 3600).unwrap_or_default();
            list(&v)
                .iter()
                .map(|l| {
                    let ver = l["loader"]["version"].as_str().unwrap_or("");
                    json!({"version": ver, "stable": l["loader"]["stable"].as_bool().unwrap_or(!ver.contains('-'))})
                })
                .collect()
        }
        "neoforge" => {
            let v = net::get("https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge", 3600)?;
            let prefix = neoforge_prefix(mc);
            list(&v["versions"])
                .iter()
                .filter_map(Value::as_str)
                .filter(|s| s.starts_with(&prefix))
                .map(|s| json!({"version": s, "stable": !s.contains("beta") && !s.contains("alpha")}))
                .collect()
        }
        "forge" => {
            let path = store::DATA.join("cache/http/forge.xml");
            let fresh = fs::metadata(&path).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e.as_secs() < 3600));
            if !fresh && let Ok(t) = net::get_text(&format!("{FORGE}/maven-metadata.xml")) {
                fs::create_dir_all(path.parent().unwrap())?;
                fs::write(&path, t)?;
            }
            let xml = fs::read_to_string(&path).map_err(|_| "Could not load the Forge version list.")?;
            let promos = net::get("https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json", 3600).unwrap_or_default();
            let best = promos["promos"][format!("{mc}-recommended")].as_str().unwrap_or("-").to_string();
            xml.split("<version>")
                .skip(1)
                .filter_map(|s| s.split("</version>").next())
                .filter(|s| s.starts_with(&format!("{mc}-")))
                .map(|s| json!({"version": s, "stable": s.split('-').nth(1) == Some(&best)}))
                .collect()
        }
        _ => return Err("Unknown mod loader.".into()),
    };
    out.sort_by(|a, b| natural(b["version"].as_str().unwrap_or(""), a["version"].as_str().unwrap_or("")));
    Ok(out)
}

/// Turns an empty, "latest" or short version (as found in modpacks) into an exact one.
pub fn resolve_loader(loader: &str, mc: &str, want: &str) -> Res<String> {
    if loader == "vanilla" {
        return Ok(String::new());
    }
    let all = loader_versions(loader, mc)?;
    let ids: Vec<&str> = all.iter().filter_map(|v| v["version"].as_str()).collect();
    if !want.is_empty() && want != "latest" {
        let full = format!("{mc}-{want}");
        let hit = ids.iter().find(|v| **v == want || **v == full || v.starts_with(&format!("{full}-")));
        return Ok(hit.map_or(want.to_string(), |v| v.to_string()));
    }
    let stable = all.iter().find(|v| v["stable"] == true).and_then(|v| v["version"].as_str());
    stable.or(ids.first().copied()).map(Into::into).ok_or_else(|| format!("{loader} does not support Minecraft {mc}.").into())
}

fn version_json(mc: &str) -> Res<Value> {
    let find = |m: Value| list(&m["versions"]).iter().find(|v| v["id"] == mc).cloned();
    let entry = match find(net::soon(MANIFEST, 600)?) {
        Some(e) => e,
        None => find(net::get(MANIFEST, 0)?).ok_or_else(|| format!("Minecraft {mc} does not exist."))?,
    };
    // The URL contains the hash of the document, so a cached copy never goes stale.
    net::get(text(&entry, "url")?, 365 * DAY)
}

// ── Metadata helpers ───────────────────────────────────────────────────────

/// Mojang rules: the last match wins; no rules means allowed.
fn allowed(rules: &Value, features: &[&str]) -> bool {
    let Some(rules) = rules.as_array() else { return true };
    rules.iter().fold(false, |ok, r| {
        let os = r["os"]["name"].as_str().is_none_or(|n| n == "windows")
            && r["os"]["arch"].as_str().is_none_or(|a| a == "x86_64")
            && r["os"]["version"].as_str().is_none_or(|v| v.starts_with("^10"));
        let feat = r["features"].as_object().is_none_or(|f| f.iter().all(|(k, v)| *v == Value::Bool(features.contains(&k.as_str()))));
        if os && feat { r["action"] == "allow" } else { ok }
    })
}

fn expand(items: &Value, features: &[&str], vars: &[(&str, String)]) -> Vec<String> {
    let mut out = Vec::new();
    for item in list(items) {
        let value = if item.is_object() { &item["value"] } else { item };
        if allowed(&item["rules"], features) {
            let parts = value.as_array().map_or(std::slice::from_ref(value), Vec::as_slice);
            out.extend(parts.iter().filter_map(Value::as_str).map(|s| fill(s, vars)));
        }
    }
    out
}

fn fill(s: &str, vars: &[(&str, String)]) -> String {
    vars.iter().fold(s.to_string(), |s, (k, v)| s.replace(&format!("${{{k}}}"), v))
}

/// `group:name:version[:classifier][@ext]` → repository path
pub fn maven_path(name: &str) -> Res<String> {
    let (name, ext) = name.split_once('@').unwrap_or((name, "jar"));
    let p: Vec<&str> = name.split(':').collect();
    if p.len() < 3 || p.len() > 4 {
        return Err(format!("unknown library format: {name}").into());
    }
    let tail = p.get(3).map(|c| format!("-{c}")).unwrap_or_default();
    Ok(format!("{}/{}/{}/{}-{}{tail}.{ext}", p[0].replace('.', "/"), p[1], p[2], p[1], p[2]))
}

fn lib_key(name: &str) -> String {
    let p: Vec<&str> = name.split('@').next().unwrap_or("").split(':').collect();
    format!("{}:{}:{}", p.first().unwrap_or(&""), p.get(1).unwrap_or(&""), p.get(3).unwrap_or(&""))
}

struct Loader {
    main: Option<String>,
    args: Value,
    legacy_args: Option<String>,
    libs: Vec<Value>,
}

/// Collects the classpath and download jobs. Installer-made files have an empty URL and are not downloaded.
fn library_jobs(libs: &[Value], jobs: &mut Vec<Job>, natives: &mut Vec<(PathBuf, Vec<String>)>) -> Res<Vec<PathBuf>> {
    let dir = shared().join("libraries");
    let mut cp = Vec::new();
    for lib in libs.iter().filter(|l| allowed(&l["rules"], &[]) && l["clientreq"] != false) {
        let name = text(lib, "name")?;
        let classifier = lib["natives"]["windows"].as_str().map(|c| c.replace("${arch}", "64"));
        if let Some(c) = &classifier {
            let a = &lib["downloads"]["classifiers"][c];
            let (path, job) = if a.is_object() {
                let path = safe_join(&dir, text(a, "path")?)?;
                (path.clone(), Job::mojang(a, path)?)
            } else if lib["downloads"].is_object() {
                continue;
            } else {
                let rel = maven_path(&format!("{name}:{c}"))?;
                (dir.join(&rel), maven_job(lib, &rel, dir.join(&rel)))
            };
            let exclude = list(&lib["extract"]["exclude"]).iter().filter_map(Value::as_str).map(Into::into).collect();
            natives.push((path, exclude));
            jobs.push(job);
        }
        let a = &lib["downloads"]["artifact"];
        if a.is_object() {
            let path = safe_join(&dir, a["path"].as_str().map_or_else(|| maven_path(name), |p| Ok(p.into()))?.as_str())?;
            if !a["url"].as_str().unwrap_or("").is_empty() {
                jobs.push(Job::mojang(a, path.clone())?);
            }
            cp.push(path);
        } else if classifier.is_none() {
            let rel = maven_path(name)?;
            let path = safe_join(&dir, &rel)?;
            // Local files such as the legacy Forge jar were already extracted from the installer.
            if lib["qziLocal"] != true {
                jobs.push(maven_job(lib, &rel, path.clone()));
            }
            cp.push(path);
        }
    }
    let mut seen = HashSet::new();
    cp.retain(|p| seen.insert(p.clone()));
    Ok(cp)
}

fn maven_job(lib: &Value, rel: &str, path: PathBuf) -> Job {
    let base = lib["url"].as_str().unwrap_or("https://libraries.minecraft.net/").replace("http://", "https://").replace("files.minecraftforge.net/maven", "maven.minecraftforge.net");
    let mirrors = ["https://maven.minecraftforge.net/", "https://libraries.minecraft.net/", "https://repo1.maven.org/maven2/"];
    Job {
        url: format!("{}/{rel}", base.trim_end_matches('/')),
        path,
        sha1: lib["sha1"].as_str().map(Into::into),
        size: lib["size"].as_u64(),
        mirrors: mirrors.iter().map(|m| format!("{m}{rel}")).collect(),
        ..Default::default()
    }
}

// ── Checked files ──────────────────────────────────────────────────────────

/// Looking at thousands of game files before every start takes long on slow disks. After a complete check a mark is
/// trusted for a week. A crash or a repair removes all marks.
fn mark(name: &str) -> PathBuf {
    shared().join("checked").join(name)
}

fn trusted(name: &str, want: &str) -> bool {
    let m = mark(name);
    younger(&m, 7 * DAY) && fs::read_to_string(m).is_ok_and(|s| s == want)
}

fn trust(name: &str, want: &str) {
    let m = mark(name);
    fs::create_dir_all(m.parent().unwrap()).and_then(|_| fs::write(m, want)).ok();
}

fn distrust() {
    fs::remove_dir_all(shared().join("checked")).ok();
}

// ── Java ───────────────────────────────────────────────────────────────────

fn install_java(t: &Task, component: &str) -> Res<PathBuf> {
    let dir = shared().join("runtime").join(safe_name(component)?);
    let (exe, name) = (dir.join("bin/java.exe"), format!("java-{component}"));
    if exe.exists() && trusted(&name, component) {
        return Ok(exe);
    }
    let all = net::soon(RUNTIMES, DAY)?;
    let manifest = &all["windows-x64"][component][0]["manifest"];
    let files = net::get(text(manifest, "url").map_err(|_| format!("Mojang does not offer {component} for this computer."))?, 365 * DAY)?;
    let mut jobs = Vec::new();
    for (name, f) in files["files"].as_object().ok_or("invalid Java manifest")? {
        if f["type"] == "file" {
            jobs.push(Job::mojang(&f["downloads"]["raw"], safe_join(&dir, name)?)?);
        }
    }
    t.fetch(jobs)?;
    trust(&name, component);
    Ok(exe)
}

/// Reads the version of a Java installation by asking it.
pub fn java_info(path: &str) -> Res<Value> {
    let exe = Path::new(path);
    let name = exe.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
    if !["java.exe", "javaw.exe"].contains(&name.as_str()) || !exe.is_absolute() || !exe.exists() {
        return Err("Choose java.exe or javaw.exe from a Java installation.".into());
    }
    let out = Command::new(exe.with_file_name("java.exe")).arg("-version").creation_flags(NO_WINDOW).output()?;
    let s = String::from_utf8_lossy(&out.stderr).into_owned();
    let v = s.split('"').nth(1).ok_or("This Java installation does not respond.")?;
    let mut parts = v.split(['.', '-', '+']).filter_map(|p| p.parse::<u64>().ok());
    let first = parts.next().unwrap_or(0);
    Ok(json!({"version": v, "major": if first == 1 { parts.next().unwrap_or(8) } else { first }, "path": path}))
}

pub fn installed_java() -> Vec<Value> {
    let mut roots = vec![shared().join("runtime")];
    for base in ["ProgramFiles", "ProgramFiles(x86)"].iter().filter_map(std::env::var_os) {
        roots.extend(["Java", "Eclipse Adoptium", "Amazon Corretto", "Microsoft", "Zulu", "BellSoft"].map(|v| Path::new(&base).join(v)));
    }
    let dirs = roots.iter().flat_map(|r| fs::read_dir(r).into_iter().flatten().flatten());
    dirs.filter_map(|d| {
        let exe = d.path().join("bin/java.exe");
        let release = fs::read_to_string(d.path().join("release")).ok()?;
        let v = release.lines().find_map(|l| l.strip_prefix("JAVA_VERSION="))?.trim_matches('"').to_string();
        exe.exists().then(|| json!({"path": exe, "version": v}))
    })
    .collect()
}

// ── Mod loaders ────────────────────────────────────────────────────────────

fn install_loader(t: &Task, loader: &str, mc: &str, ver: &str, java: &Path, client: &Path) -> Res<Option<Loader>> {
    match loader {
        "vanilla" => Ok(None),
        "fabric" | "quilt" => {
            let v = net::get(&format!("{}/{}/{}/profile/json", meta_base(loader), encode(mc), encode(ver)), 365 * DAY)?;
            Ok(Some(Loader { main: v["mainClass"].as_str().map(Into::into), args: v["arguments"].clone(), legacy_args: None, libs: list(&v["libraries"]).to_vec() }))
        }
        _ => install_forge(t, loader, mc, ver, java, client).map(Some),
    }
}

fn install_forge(t: &Task, loader: &str, mc: &str, ver: &str, java: &Path, client: &Path) -> Res<Loader> {
    safe_name(ver)?;
    let base = if loader == "neoforge" { NEOFORGE } else { FORGE };
    let name = if loader == "neoforge" { "neoforge" } else { "forge" };
    let work = shared().join("loaders").join(format!("{loader}-{ver}"));
    let installer = work.join("installer.jar");
    let libs_dir = shared().join("libraries");
    t.fetch(vec![Job { url: format!("{base}/{ver}/{name}-{ver}-installer.jar"), path: installer.clone(), ..Default::default() }])
        .map_err(|e| format!("The {loader} {ver} installer is not available. Very old Forge versions have no installer. ({e})"))?;
    let mut z = open_zip(&installer)?;
    let profile: Value = serde_json::from_str(&zip_text(&mut z, "install_profile.json")?)?;

    // Forge up to 1.12.2 (old installer format): one jar inside the installer.
    if let Some(info) = profile.get("versionInfo") {
        let install = &profile["install"];
        let main_lib = text(install, "path")?;
        let target = safe_join(&libs_dir, &maven_path(main_lib)?)?;
        let mut data = Vec::new();
        z.by_name(text(install, "filePath")?)?.read_to_end(&mut data)?;
        fs::create_dir_all(target.parent().unwrap())?;
        fs::write(target, data)?;
        let mut libs = list(&info["libraries"]).to_vec();
        for l in &mut libs {
            if l["name"] == main_lib {
                l["qziLocal"] = json!(true);
            }
        }
        return Ok(Loader { main: info["mainClass"].as_str().map(Into::into), args: Value::Null, legacy_args: info["minecraftArguments"].as_str().map(Into::into), libs });
    }

    let version: Value = serde_json::from_str(&zip_text(&mut z, text(&profile, "json")?.trim_start_matches('/'))?)?;
    drop(z);
    let marker = work.join("done.json");
    let fresh = store::read_json(&marker).is_none();
    // Files without an address exist only inside the installer.
    let local = |l: &Value| Some(&l["downloads"]["artifact"]).filter(|a| a["url"] == "").and_then(|a| a["path"].as_str()).map(|p| libs_dir.join(p));
    if fresh || list(&version["libraries"]).iter().filter_map(local).any(|p| !p.exists()) {
        extract(&installer, "maven/", &libs_dir, &|_| true)?;
    }
    if fresh {
        t.step(format!("Preparing {loader} {ver}"));
        extract(&installer, "data/", &work.join("data"), &|_| true)?;
        let mut jobs = Vec::new();
        library_jobs(list(&profile["libraries"]), &mut jobs, &mut Vec::new())?;
        t.fetch(jobs)?;
        run_processors(t, &profile, mc, &work, java, client)?;
        store::write_json(&marker, &json!({"at": now()}))?;
    }
    Ok(Loader {
        main: version["mainClass"].as_str().map(Into::into),
        args: version["arguments"].clone(),
        legacy_args: version["minecraftArguments"].as_str().map(Into::into),
        libs: list(&version["libraries"]).to_vec(),
    })
}

/// Runs the official installer steps (patching the client) for Forge 1.13+ and NeoForge.
fn run_processors(t: &Task, profile: &Value, mc: &str, work: &Path, java: &Path, client: &Path) -> Res<()> {
    let libs = shared().join("libraries");
    let artifact = |s: &str| -> Res<String> {
        Ok(match s.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            Some(m) => safe_join(&libs, &maven_path(m)?)?.to_string_lossy().into_owned(),
            None => s.trim_matches('\'').to_string(),
        })
    };
    let mut vars: HashMap<String, String> = HashMap::from([
        ("SIDE".into(), "client".into()),
        ("MINECRAFT_JAR".into(), client.to_string_lossy().into_owned()),
        ("MINECRAFT_VERSION".into(), mc.into()),
        ("ROOT".into(), work.to_string_lossy().into_owned()),
        ("INSTALLER".into(), work.join("installer.jar").to_string_lossy().into_owned()),
        ("LIBRARY_DIR".into(), libs.to_string_lossy().into_owned()),
    ]);
    for (k, v) in profile["data"].as_object().into_iter().flatten() {
        let v = v["client"].as_str().unwrap_or("");
        let value = match v.strip_prefix('/') {
            Some(rel) => safe_join(work, rel)?.to_string_lossy().into_owned(),
            None => artifact(v)?,
        };
        vars.insert(k.clone(), value);
    }
    let sub = |s: &str| vars.iter().fold(s.to_string(), |s, (k, v)| s.replace(&format!("{{{k}}}"), v));
    let steps: Vec<&Value> = list(&profile["processors"]).iter().filter(|p| p["sides"].as_array().is_none_or(|s| s.contains(&json!("client")))).collect();
    for (i, p) in steps.iter().enumerate() {
        t.check()?;
        t.step(format!("Patching the game ({}/{})", i + 1, steps.len()));
        let jar = libs.join(maven_path(text(p, "jar")?)?);
        let manifest = zip_text(&mut open_zip(&jar)?, "META-INF/MANIFEST.MF")?;
        let main = manifest.lines().find_map(|l| l.strip_prefix("Main-Class:")).ok_or("installer step has no main class")?.trim().to_string();
        let mut cp = vec![jar];
        for c in list(&p["classpath"]).iter().filter_map(Value::as_str) {
            cp.push(libs.join(maven_path(c)?));
        }
        let args = list(&p["args"]).iter().filter_map(Value::as_str).map(|a| artifact(&sub(a))).collect::<Res<Vec<_>>>()?;
        let out = Command::new(java).arg("-cp").arg(std::env::join_paths(&cp)?).arg(main).args(args).current_dir(work).creation_flags(NO_WINDOW).output()?;
        if !out.status.success() {
            let log = [out.stdout, out.stderr].concat();
            fs::write(work.join("error.log"), &log)?;
            let last = String::from_utf8_lossy(&log).lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
            return Err(format!("The mod loader installer failed: {last}").into());
        }
        for (file, want) in p["outputs"].as_object().into_iter().flatten() {
            let file = artifact(&sub(file))?;
            if sha1_file(Path::new(&file))? != artifact(&sub(want.as_str().unwrap_or("")))? {
                return Err("The patched game file is damaged. Please retry.".into());
            }
        }
    }
    Ok(())
}

// ── Install and launch ─────────────────────────────────────────────────────

struct Ready {
    java: PathBuf,
    meta: Value,
    loader: Option<Loader>,
    classpath: Vec<PathBuf>,
    natives: PathBuf,
    assets_dir: PathBuf,
}

/// Downloads whatever is missing. Safe to repeat: finished files are skipped, so it also resumes interrupted installs.
fn prepare(t: &Task, id: &str) -> Res<Ready> {
    let p = store::profile(id)?;
    let (mc, loader) = (text(&p, "mc")?.to_string(), text(&p, "loader")?.to_string());
    safe_name(&mc)?;
    t.step("Checking versions");
    let meta = version_json(&mc)?;
    let mut ver = p["loaderVersion"].as_str().unwrap_or("").to_string();
    if loader != "vanilla" && ver.is_empty() {
        ver = resolve_loader(&loader, &mc, "")?;
        store::update_profile(id, |p| p["loaderVersion"] = json!(ver))?;
    }

    t.step("Checking Java");
    let custom = [&p["javaPath"], &store::settings()["javaPath"]].iter().find_map(|v| v.as_str().filter(|s| !s.is_empty()).map(PathBuf::from));
    let java = match custom {
        Some(j) if j.exists() => j.with_file_name("java.exe"),
        Some(j) => return Err(format!("The selected Java does not exist: {}", j.display()).into()),
        None => install_java(t, meta["javaVersion"]["component"].as_str().unwrap_or("jre-legacy"))?,
    };

    t.step(format!("Downloading Minecraft {mc}"));
    let client = shared().join("versions").join(&mc).join(format!("{mc}.jar"));
    t.fetch(vec![Job::mojang(&meta["downloads"]["client"], client.clone())?])?;
    let loader = install_loader(t, &loader, &mc, &ver, &java, &client)?;

    t.step("Downloading libraries");
    let (mut jobs, mut native_jars) = (Vec::new(), Vec::new());
    let own = loader.as_ref().map_or(&[][..], |l| &l.libs);
    let keys: HashSet<String> = own.iter().filter_map(|l| l["name"].as_str()).map(lib_key).collect();
    let base: Vec<Value> = list(&meta["libraries"]).iter().filter(|l| l["name"].as_str().is_none_or(|n| l["natives"].is_object() || !keys.contains(&lib_key(n)))).cloned().collect();
    let mut classpath = library_jobs(own, &mut jobs, &mut native_jars)?;
    classpath.extend(library_jobs(&base, &mut jobs, &mut native_jars)?);
    classpath.push(client);

    // Assets: the game reads the index itself, so it has to exist before the objects.
    let (assets, index_id) = (shared().join("assets"), text(&meta["assetIndex"], "id")?);
    let index_path = assets.join("indexes").join(format!("{}.json", safe_name(index_id)?));
    if let Some(f) = meta["logging"]["client"]["file"].as_object() {
        let f = Value::Object(f.clone());
        jobs.push(Job::mojang(&f, assets.join("log_configs").join(safe_name(text(&f, "id")?)?))?);
    }
    t.fetch(vec![Job::mojang(&meta["assetIndex"], index_path.clone())?])?;
    let (known, sum) = (format!("assets-{index_id}"), text(&meta["assetIndex"], "sha1")?);
    let index = if trusted(&known, sum) { json!({"objects": {}}) } else { serde_json::from_slice(&fs::read(index_path)?)? };
    let objects = index["objects"].as_object().ok_or("The asset index is empty.")?;
    let object = |hash: &str| assets.join("objects").join(&hash[..2]).join(hash);
    for a in objects.values() {
        let hash = text(a, "hash")?;
        if hash.len() != 40 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("The asset index is damaged.".into());
        }
        jobs.push(Job {
            url: format!("https://resources.download.minecraft.net/{}/{hash}", &hash[..2]),
            path: object(hash),
            sha1: Some(hash.into()),
            size: a["size"].as_u64(),
            ..Default::default()
        });
    }
    t.step("Downloading game files");
    t.fetch(jobs)?;

    // Before 1.7.10 the game expects assets under their real names.
    let mut assets_dir = assets.clone();
    if index["virtual"] == true || index["map_to_resources"] == true {
        assets_dir = if index["map_to_resources"] == true { store::game_dir(id)?.join("resources") } else { assets.join("virtual").join(index_id) };
        for (name, a) in objects {
            let to = safe_join(&assets_dir, name)?;
            if fs::metadata(&to).map_or(0, |m| m.len()) != a["size"].as_u64().unwrap_or(0) {
                fs::create_dir_all(to.parent().unwrap())?;
                fs::copy(object(text(a, "hash")?), to)?;
            }
        }
    } else if !objects.is_empty() {
        trust(&known, sum);
    }
    let natives = shared().join("natives").join(&mc);
    fs::create_dir_all(&natives)?;
    for (jar, exclude) in native_jars {
        let mark = natives.join(format!(".{}", jar.file_name().unwrap_or_default().to_string_lossy()));
        if !mark.exists() {
            extract(&jar, "", &natives, &|n| !n.starts_with("META-INF/") && !exclude.iter().any(|e| n.starts_with(e.as_str())))?;
            fs::write(mark, "")?;
        }
    }
    store::update_profile(id, |p| p["installed"] = json!(true))?;
    Ok(Ready { java, meta, loader, classpath, natives, assets_dir })
}

pub fn install(id: &str) -> Res<Value> {
    let p = store::profile(id)?;
    let id = id.to_string();
    Ok(json!(net::spawn(format!("Install {}", text(&p, "name")?), &id.clone(), move |t| prepare(t, &id).map(|_| Value::Null))))
}

/// Deletes shared files that belong to this version and downloads them again. Never touches user files.
pub fn repair(id: &str, only_libraries: bool) -> Res<Value> {
    store::ensure_stopped(id)?;
    let p = store::profile(id)?;
    let id = id.to_string();
    Ok(json!(net::spawn(format!("Repair {}", text(&p, "name")?), &id.clone(), move |t| {
        let bad = verify(t, &id, only_libraries)?;
        prepare(t, &id)?;
        Ok(json!({"repaired": bad}))
    })))
}

/// Removes every damaged file, so the next preparation downloads it again.
fn verify(t: &Task, id: &str, only_libraries: bool) -> Res<usize> {
    let p = store::profile(id)?;
    let (mc, ver) = (text(&p, "mc")?.to_string(), format!("{}-{}", text(&p, "loader")?, p["loaderVersion"].as_str().unwrap_or("")));
    t.step("Verifying files");
    distrust();
    let meta = version_json(&mc)?;
    let mut jobs = Vec::new();
    library_jobs(list(&meta["libraries"]), &mut jobs, &mut Vec::new())?;
    jobs.push(Job::mojang(&meta["downloads"]["client"], shared().join("versions").join(&mc).join(format!("{mc}.jar")))?);
    let mut bad = 0;
    let mut verify = |path: &Path, want: &str| {
        if path.exists() && (only_libraries || !sha1_file(path).is_ok_and(|h| h == want)) {
            bad += 1;
            fs::remove_file(path).ok();
        }
    };
    for j in &jobs {
        t.check()?;
        verify(&j.path, j.sha1.as_deref().unwrap_or(""));
    }
    if !only_libraries {
        let index = store::read_json(&shared().join("assets/indexes").join(format!("{}.json", text(&meta["assetIndex"], "id")?))).unwrap_or_default();
        for a in index["objects"].as_object().into_iter().flat_map(|o| o.values()) {
            t.check()?;
            let h = a["hash"].as_str().filter(|h| h.len() == 40).unwrap_or("0000000000000000000000000000000000000000");
            verify(&shared().join("assets/objects").join(&h[..2]).join(h), h);
        }
    }
    fs::remove_dir_all(shared().join("natives").join(&mc)).ok();
    fs::remove_dir_all(shared().join("loaders").join(safe_name(&ver)?)).ok();
    Ok(bad)
}

pub struct Running {
    pub child: Arc<Mutex<Child>>,
    pub pid: u32,
    pub started: u64,
    /// Closed with the Stop button, so it is not a crash.
    pub stopped: bool,
}

pub static RUNNING: LazyLock<Mutex<HashMap<String, Running>>> = LazyLock::new(Default::default);
/// The profile whose console is open. Other output is only kept, because sending it slows the interface down.
static WATCHED: Mutex<String> = Mutex::new(String::new());
static LOGS: LazyLock<Mutex<HashMap<String, VecDeque<Value>>>> = LazyLock::new(Default::default);
const LOG_LINES: usize = 20_000;

/// More Java arguments for the measurement in main.rs.
#[cfg(test)]
pub static EXTRA: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn is_running(id: &str) -> bool {
    RUNNING.lock().unwrap().contains_key(id)
}

pub fn running() -> Value {
    RUNNING.lock().unwrap().iter().map(|(id, r)| json!({"id": id, "started": r.started})).collect()
}

pub fn pids() -> Vec<u32> {
    RUNNING.lock().unwrap().values().map(|r| r.pid).collect()
}

pub fn stop(id: &str) -> Res<Value> {
    if let Some(r) = RUNNING.lock().unwrap().get_mut(id) {
        r.child.lock().unwrap().kill()?;
        r.stopped = true;
    }
    Ok(Value::Null)
}

pub fn console(id: &str) -> Value {
    let logs = LOGS.lock().unwrap();
    *WATCHED.lock().unwrap() = id.into();
    logs.get(id).map_or(json!([]), |l| l.iter().cloned().collect())
}

pub fn leave_console() -> Value {
    WATCHED.lock().unwrap().clear();
    Value::Null
}

pub fn clear_console(id: &str) -> Value {
    LOGS.lock().unwrap().remove(id);
    Value::Null
}

/// Recommended heap: a quarter of the memory, more for modded games, never above half.
pub fn auto_ram(total_mb: u64, modded: bool) -> u64 {
    (total_mb / 4).clamp(1024, if modded { 6144 } else { 4096 }).max(if modded { 3072 } else { 2048 }).min(total_mb / 2).max(1024)
}

pub fn split_args(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted, mut any) = (Vec::new(), String::new(), false, false);
    for c in s.chars() {
        match c {
            '"' => (quoted, any) = (!quoted, true),
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

/// `safe` starts the same version and loader in a separate folder without mods, worlds or packs.
pub fn launch(id: &str, server: Option<String>, safe: bool) -> Res<Value> {
    if is_running(id) {
        return Err("This profile is already running.".into());
    }
    if crate::system::MOVING.load(std::sync::atomic::Ordering::Relaxed) {
        return Err("Your Minecraft files are being moved. Play again after the launcher has restarted.".into());
    }
    if let Some(s) = &server {
        crate::servers::parse_address(s)?;
    }
    let name = text(&store::profile(id)?, "name")?.to_string();
    if !safe && let Some(note) = crate::graphics::before_start(id)? {
        emit("notice", json!(note));
    }
    let (id, begun) = (id.to_string(), Instant::now());
    Ok(json!(net::spawn(format!("Launch {name}{}", if safe { " in Safe Mode" } else { "" }), &id.clone(), move |t| {
        if is_running(&id) {
            return Err("This profile is already running.".into());
        }
        // Mojang requires a signed-in owner of the game before it starts. Only the test build may use the official demo.
        if !auth::signed_in() && !cfg!(test) {
            return Err("Sign in with Microsoft to play.".into());
        }
        let warm = id.clone();
        thread::spawn(move || crate::ready::warm(&warm));
        if store::profile(&id)?["heal"]["verify"] == true {
            verify(t, &id, false)?;
            store::update_profile(&id, |p| p["heal"]["verify"] = json!(false))?;
        }
        if !safe {
            crate::tune::apply_crowd(&id)?;
        }
        // Both mostly wait for other computers. A first installation is long, so there the sign-in must work before it.
        let (account, ready) = if store::profile(&id)?["installed"] == true {
            thread::scope(|s| {
                let account = s.spawn(auth::session);
                let ready = prepare(t, &id);
                t.step("Signing in");
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>((account.join().unwrap_or_else(|_| Err("Internal error.".into()))?, ready?))
            })?
        } else {
            t.step("Signing in");
            (auth::session()?, prepare(t, &id)?)
        };
        if account.is_none() && !cfg!(test) {
            return Err("Sign in with Microsoft to play.".into());
        }
        t.check()?;
        t.step("Starting the game");
        start_game(&id, ready, account, server.as_deref(), safe)?;
        push_log(&id, vec![line("INFO", &format!("QZI Launcher: Minecraft was started {:.1} s after Play", begun.elapsed().as_secs_f32()))]);
        Ok(json!({"launched": id}))
    })))
}

/// Heap in MB for the next start.
pub fn memory_of(id: &str) -> Res<u64> {
    let (p, s) = (store::profile(id)?, store::settings());
    let total = crate::system::total_ram_mb();
    let modded = p["loader"] != "vanilla" && p["modCount"].as_u64().unwrap_or_else(|| list(&p["content"]).len() as u64) > 60;
    Ok(match p["ram"].as_u64().filter(|v| *v > 0).or(s["ram"].as_u64()).unwrap_or(0) {
        0 => p["heal"]["ram"].as_u64().unwrap_or_else(|| auto_ram(total, modded)),
        n => n.clamp(512, total),
    })
}

/// The player can see the game from now on.
fn shown(id: &str, mc: &str) -> Res<()> {
    let (pid, started) = RUNNING.lock().unwrap().get(id).map(|r| (r.pid, r.started)).ok_or("The game closed.")?;
    let p = store::update_profile(id, |p| p["lastPlayed"] = json!(started))?;
    crate::discord::started(id, if mc.is_empty() { text(&p, "mc")? } else { mc }, pid);
    emit("running", running());
    crate::window_event("launched");
    if store::settings()["pauseWhilePlaying"] == true {
        net::hold(true);
    }
    Ok(())
}

fn start_game(id: &str, r: Ready, account: Option<auth::Session>, server: Option<&str>, safe: bool) -> Res<()> {
    let (p, s) = (store::profile(id)?, store::settings());
    let normal = store::game_dir(id)?;
    let game = if safe { store::profile_dir(id)?.join("safe") } else { normal.clone() };
    fs::create_dir_all(&game)?;
    if safe {
        // Controls and servers come along. The renderer goes back to OpenGL.
        for f in ["options.txt", "servers.dat"] {
            fs::copy(normal.join(f), game.join(f)).ok();
        }
        let o = fs::read_to_string(game.join("options.txt")).unwrap_or_default();
        let keep = |l: &&str| !["preferredGraphicsBackend:", "fullscreen:", "resourcePacks:"].iter().any(|k| l.starts_with(k));
        fs::write(game.join("options.txt"), o.lines().filter(keep).collect::<Vec<_>>().join("\n") + "\n")?;
    }
    let pick = |k: &str| p[k].as_u64().filter(|v| *v > 0).or(s[k].as_u64()).unwrap_or(0);
    let heal = &p["heal"];
    // Java ends at once when Windows cannot promise the whole heap. A smaller one still starts.
    let ram = memory_of(id)?;
    let ram = ram.min(crate::system::commit_left().saturating_sub(1024).max(1024));
    let full = !safe && (p["fullscreen"].as_bool().or(s["fullscreen"].as_bool()) == Some(true));
    if !safe && p["wantsFullscreen"] == true {
        // An earlier 1.1.0 switched fullscreen off for a game in the background.
        set_options(id, &[("fullscreen".into(), "true".into())])?;
        store::update_profile(id, |p| p["wantsFullscreen"] = json!(false))?;
    }
    let str_of = |p: &Path| p.to_string_lossy().into_owned();
    let acc = |f: fn(&auth::Session) -> &str, d: &str| account.as_ref().map_or(d.to_string(), |a| f(a).to_string());
    let (uuid, token) = (acc(|a| &a.uuid, "00000000000000000000000000000000"), acc(|a| &a.token, "0"));
    let assets = shared().join("assets");
    let mc = text(&r.meta, "id")?;
    let vars = [
        ("auth_player_name", acc(|a| &a.name, "Player")),
        ("auth_uuid", uuid.clone()),
        ("auth_access_token", token.clone()),
        ("auth_session", format!("token:{token}:{uuid}")),
        ("auth_xuid", String::new()),
        ("clientid", String::new()),
        ("user_type", "msa".into()),
        ("user_properties", "{}".into()),
        ("version_name", mc.into()),
        ("version_type", r.meta["type"].as_str().unwrap_or("release").into()),
        ("game_directory", str_of(&game)),
        ("assets_root", str_of(&assets)),
        ("game_assets", str_of(&r.assets_dir)),
        ("assets_index_name", text(&r.meta["assetIndex"], "id")?.into()),
        ("natives_directory", str_of(&r.natives)),
        ("library_directory", str_of(&shared().join("libraries"))),
        ("classpath_separator", ";".into()),
        ("launcher_name", "QZI-Launcher".into()),
        ("launcher_version", env!("CARGO_PKG_VERSION").into()),
        ("classpath", std::env::join_paths(&r.classpath)?.to_string_lossy().into_owned()),
        ("quickPlayMultiplayer", server.unwrap_or("").into()),
    ];
    let args = &r.meta["arguments"];
    let quick = args.to_string().contains("quickPlayMultiplayer");
    let mut features = Vec::new();
    if account.is_none() {
        features.push("is_demo_user");
    }
    if server.is_some() && quick {
        features.push("is_quick_play_multiplayer");
    }

    let mut cmd = Command::new(r.java.with_file_name("javaw.exe"));
    // A little more than other programs, so a busy computer does not make the game stutter.
    cmd.current_dir(&game).creation_flags(NO_WINDOW | if heal["plain"] == true { 0 } else { ABOVE_NORMAL });
    // Settings used by the official launcher. Measured on a real profile: class data sharing, a larger -Xms and priority do not shorten the start.
    cmd.args([format!("-Xmx{ram}M"), format!("-Xms{}M", ram.min(1024))]);
    let own = p["jvmArgs"].as_str().filter(|a| !a.trim().is_empty()).or(s["jvmArgs"].as_str()).unwrap_or("");
    let own = if heal["badArgs"] == own { "" } else { own };
    // Java refuses to start with two garbage collectors, so the player's choice replaces ours.
    let gc = split_args(own).iter().any(|a| a.starts_with("-XX:+Use") && a.ends_with("GC"));
    cmd.arg("-XX:+UnlockExperimentalVMOptions");
    // From 26.1 on Mojang starts the game with ZGC, whose pauses stay below a millisecond. It needs some spare memory.
    let zgc = heal["plain"] != true && ram >= 3072 && args["default-user-jvm"].to_string().contains("-XX:+UseZGC");
    if !gc && zgc {
        cmd.args(["-XX:+UseZGC", "-XX:+UseStringDeduplication"]);
    } else if !gc {
        cmd.args(["-XX:+UseG1GC", "-XX:G1NewSizePercent=20", "-XX:G1ReservePercent=20", "-XX:MaxGCPauseMillis=50", "-XX:G1HeapRegionSize=32M"]);
    }
    if r.meta["javaVersion"]["majorVersion"].as_u64() >= Some(25) && p["javaPath"] == "" && s["javaPath"] == "" && heal["plain"] != true {
        cmd.arg("-XX:+UseCompactObjectHeaders");
    }
    // Versions without the fixed Log4j need Mojang's safe logging configuration.
    let xml = r.meta["complianceLevel"] == 0 && r.meta["logging"]["client"].is_object();
    if xml {
        let l = &r.meta["logging"]["client"];
        let file = assets.join("log_configs").join(text(&l["file"], "id")?);
        cmd.arg(text(l, "argument")?.replace("${path}", &file.to_string_lossy()));
        cmd.arg("-Dlog4j2.formatMsgNoLookups=true");
    }
    let l = r.loader.as_ref();
    if args["jvm"].is_array() {
        cmd.args(expand(&args["jvm"], &features, &vars));
    } else {
        cmd.arg(format!("-Djava.library.path={}", r.natives.display()));
        cmd.args(["-XX:HeapDumpPath=MojangTricksIntelDriversForPerformance_javaw.exe_minecraft.exe.heapdump", "-cp", &vars.iter().find(|v| v.0 == "classpath").unwrap().1]);
    }
    if let Some(l) = l {
        cmd.args(expand(&l.args["jvm"], &features, &vars));
    }
    // After a crash of Java itself the next start goes without everything that is not needed.
    if !safe && heal["plain"] != true {
        cmd.args(crate::badge::args(mc, p["loader"].as_str().unwrap_or(""), &uuid));
    }
    cmd.args(split_args(own));
    #[cfg(test)]
    cmd.args(EXTRA.lock().unwrap().iter());
    cmd.arg(l.and_then(|l| l.main.as_deref()).or(r.meta["mainClass"].as_str()).ok_or("missing main class")?);
    match l.and_then(|l| l.legacy_args.as_deref()).or(r.meta["minecraftArguments"].as_str()) {
        Some(a) => {
            cmd.args(a.split_whitespace().map(|a| fill(a, &vars)));
            if account.is_none() {
                cmd.arg("--demo");
            }
        }
        None => drop(cmd.args(expand(&args["game"], &features, &vars))),
    }
    if let Some(l) = l {
        cmd.args(expand(&l.args["game"], &features, &vars));
    }
    if let (Some(sv), false) = (server, quick) {
        let (host, port) = crate::servers::parse_address(sv)?;
        cmd.args(["--server", &host, "--port", &port.to_string()]);
    }
    if full {
        cmd.arg("--fullscreen");
    } else {
        cmd.args(["--width", &pick("width").max(320).to_string(), "--height", &pick("height").max(240).to_string()]);
    }

    let started = now();
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    LOGS.lock().unwrap().insert(id.into(), VecDeque::new());
    push_log(id, vec![line("INFO", &format!("QZI Launcher: Minecraft {mc}, {} MB memory, {} mod loader", ram, p["loader"].as_str().unwrap_or("no")))]);
    crate::ready::remember(id, &r.java, &r.classpath);
    let pid = child.id();
    let (out, err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    for (stream, xml) in [(Box::new(out) as Box<dyn Read + Send>, xml), (Box::new(err), false)] {
        let (id, secret) = (id.to_string(), token.clone());
        thread::spawn(move || read_log(&id, stream, xml, &secret));
    }
    let child = Arc::new(Mutex::new(child));
    RUNNING.lock().unwrap().insert(id.into(), Running { child: child.clone(), pid, started, stopped: false });
    crate::ready::restore_sound(pid);
    shown(id, mc)?;
    let (id, name, own) = (id.to_string(), text(&p, "name")?.to_string(), own.to_string());
    let fixed = pick("ram") > 0;
    thread::spawn(move || {
        let status = loop {
            if let Ok(Some(st)) = child.lock().unwrap().try_wait() {
                break st;
            }
            thread::sleep(Duration::from_millis(500));
        };
        thread::sleep(Duration::from_millis(400));
        let (started, stopped) = {
            let mut all = RUNNING.lock().unwrap();
            let Some(r) = all.remove(&id) else { return };
            (r.started, r.stopped)
        };
        crate::discord::closed(&id);
        store::update_profile(&id, |p| p["playtime"] = json!(p["playtime"].as_u64().unwrap_or(0) + now().saturating_sub(started))).ok();
        let report = diag::latest_crash(&id).filter(|(_, at)| *at >= started);
        let native = report.as_ref().is_some_and(|(p, _)| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("hs_err")));
        let report = report.map(|(p, _)| String::from_utf8_lossy(&fs::read(p).unwrap_or_default()).into_owned());
        let closing = report.as_deref().is_some_and(crate::tune::only_closing);
        push_log(&id, vec![line("INFO", &format!("QZI Launcher: the game closed ({status})"))]);
        emit("running", running());
        let crashed = !stopped && !closing && (!status.success() || report.is_some());
        if closing {
            push_log(&id, vec![line("WARN", "QZI Launcher: a mod kept the game from closing, so Minecraft ended itself. This is not a crash of your world")]);
        }
        let recovered = if safe { None } else { crate::graphics::after_exit(&id, crashed, now().saturating_sub(started)) };
        if crashed {
            distrust();
            let text = LOGS.lock().unwrap().get(&id).into_iter().flatten().filter_map(|l| l["t"].as_str()).collect::<Vec<_>>().join("\n") + report.as_deref().unwrap_or("");
            let cure = if safe || recovered.is_some() { None } else { crate::tune::cure(&text, native, ram, fixed, crate::system::total_ram_mb(), &own) };
            let recovered = recovered.or(cure.map(|(key, value, why)| {
                store::update_profile(&id, |p| p["heal"][key] = value).ok();
                why
            }));
            emit("crash", json!({"id": id, "name": name, "code": status.code(), "recovered": recovered, "safe": safe}));
        }
        if RUNNING.lock().unwrap().is_empty() {
            net::hold(false);
            crate::window_event("closed");
        }
    });
    Ok(())
}

// ── Console ────────────────────────────────────────────────────────────────

fn line(level: &str, text: &str) -> Value {
    json!({"l": level, "t": text})
}

fn push_log(id: &str, lines: Vec<Value>) {
    let watched = {
        let mut logs = LOGS.lock().unwrap();
        let log = logs.entry(id.into()).or_default();
        log.extend(lines.iter().cloned());
        let extra = log.len().saturating_sub(LOG_LINES);
        log.drain(..extra);
        *WATCHED.lock().unwrap() == id
    };
    if watched {
        emit("log", json!({"id": id, "lines": lines}));
    }
}

pub fn level_of(s: &str, previous: &str) -> &'static str {
    for (tag, level) in [("/FATAL]", "FATAL"), ("/ERROR]", "ERROR"), ("/WARN]", "WARN"), ("/INFO]", "INFO"), ("/DEBUG]", "DEBUG"), ("/TRACE]", "DEBUG")] {
        if s.contains(tag) {
            return level;
        }
    }
    let t = s.trim_start();
    if t.starts_with("at ") || t.starts_with("Caused by:") || t.starts_with("Exception in") || t.contains("Exception: ") || t.contains("Error: ") {
        return "ERROR";
    }
    // Continuation lines keep the level of the message they belong to.
    match previous {
        "ERROR" if s.starts_with(['\t', ' ', '-']) => "ERROR",
        "WARN" if s.starts_with(['\t', ' ', '-']) => "WARN",
        _ => "INFO",
    }
}

fn read_log(id: &str, stream: Box<dyn Read + Send>, xml: bool, secret: &str) {
    let (tx, rx) = std::sync::mpsc::channel::<Value>();
    let owner = id.to_string();
    // Lines are sent in batches, so a chatty mod cannot flood the interface.
    let sender = thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            thread::sleep(Duration::from_millis(150));
            let mut batch = vec![first];
            batch.extend(rx.try_iter().take(2000));
            push_log(&owner, batch);
        }
    });
    let mut reader = BufReader::new(stream);
    let mut raw = Vec::new();
    let (mut level, mut prefix) = ("INFO".to_string(), String::new());
    while reader.read_until(b'\n', &mut raw).is_ok_and(|n| n > 0) {
        let mut s = String::from_utf8_lossy(&raw).trim_end().to_string();
        raw.clear();
        if secret.len() > 8 {
            s = s.replace(secret, "[hidden]");
        }
        if xml {
            if s.contains("<log4j:Event ") {
                let attr = |k: &str| s.split(&format!("{k}=\"")).nth(1).and_then(|v| v.split('"').next()).unwrap_or("").to_string();
                level = attr("level");
                prefix = format!("[{}/{level}]: ", attr("thread"));
                continue;
            }
            let t = s.trim();
            if t.starts_with("</log4j:Event") || t.is_empty() {
                continue;
            }
            let start = t.starts_with("<log4j:Message>");
            s = s.replace("]]>", "").replace("</log4j:Message>", "").replace("</log4j:Throwable>", "");
            s = s.split("<![CDATA[").last().unwrap_or("").to_string();
            if start {
                s = format!("{prefix}{s}");
            }
        } else {
            level = level_of(&s, &level).into();
        }
        crate::discord::log(id, &s);
        if tx.send(line(&level, &s)).is_err() {
            break;
        }
    }
    drop(tx);
    sender.join().ok();
}

// ── options.txt ────────────────────────────────────────────────────────────

/// Changes selected video settings and keeps every other line of `options.txt`.
pub fn set_options(id: &str, changes: &[(String, String)]) -> Res<()> {
    let path = store::game_dir(id)?.join("options.txt");
    let old = fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<String> = old.lines().filter(|l| !changes.iter().any(|(k, _)| l.starts_with(&format!("{k}:")))).map(Into::into).collect();
    lines.extend(changes.iter().map(|(k, v)| format!("{k}:{v}")));
    fs::create_dir_all(path.parent().unwrap())?;
    Ok(fs::write(path, lines.join("\n") + "\n")?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_and_arguments() {
        let args = json!([
            "--name", "${n}",
            {"rules": [{"action": "allow", "features": {"is_demo_user": true}}], "value": "--demo"},
            {"rules": [{"action": "allow", "features": {"has_custom_resolution": true}}], "value": ["--width", "1"]},
            {"rules": [{"action": "allow", "os": {"name": "osx"}}], "value": ["-XstartOnFirstThread"]},
            {"rules": [{"action": "allow"}, {"action": "disallow", "os": {"name": "windows"}}], "value": "no"},
        ]);
        assert_eq!(expand(&args, &["is_demo_user"], &[("n", "Ala".into())]), ["--name", "Ala", "--demo"]);
        assert_eq!(expand(&args, &[], &[("n", "Ala".into())]), ["--name", "Ala"]);
    }

    #[test]
    fn maven_names() {
        assert_eq!(maven_path("a.b:c:1").unwrap(), "a/b/c/1/c-1.jar");
        assert_eq!(maven_path("a.b:c:1:slim@txt").unwrap(), "a/b/c/1/c-1-slim.txt");
        assert!(maven_path("broken").is_err());
    }

    #[test]
    fn neoforge_versions() {
        assert_eq!(neoforge_prefix("1.21.1"), "21.1.");
        assert_eq!(neoforge_prefix("1.21"), "21.0.");
        assert_eq!(neoforge_prefix("26.4"), "26.4.0.");
        assert_eq!(neoforge_prefix("26.4.1"), "26.4.1.");
    }

    #[test]
    fn memory_and_arguments() {
        assert_eq!(auto_ram(16384, false), 4096);
        assert_eq!(auto_ram(4096, true), 2048);
        assert_eq!(split_args(r#"-Da="x y"  -Xss1M"#), ["-Da=x y", "-Xss1M"]);
    }

    #[test]
    fn marks_belong_to_one_index() {
        trust("test-mark", "a");
        assert!(trusted("test-mark", "a"));
        assert!(!trusted("test-mark", "b") && !trusted("test-other", "a"));
        distrust();
        assert!(!trusted("test-mark", "a"));
    }

    #[test]
    fn log_levels() {
        assert_eq!(level_of("[12:00:00] [main/WARN]: x", "INFO"), "WARN");
        assert_eq!(level_of("\tat net.minecraft.X", "INFO"), "ERROR");
        assert_eq!(level_of("[12:00:00] [main/INFO]: ok", "ERROR"), "INFO");
    }
}
