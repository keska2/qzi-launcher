//! Mod manager and QZI Boost.

use crate::{
    Res,
    content::{self, Want},
    net::{self, Task},
    store,
    util::*,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::{LazyLock, Mutex},
    thread,
};

type MetaCache = HashMap<(String, u64, u64), Value>;
static META: LazyLock<Mutex<MetaCache>> = LazyLock::new(Default::default);

// ── Reading jars ───────────────────────────────────────────────────────────

/// Some mods ship JSON with raw line breaks inside strings.
fn lenient(s: &str) -> Option<Value> {
    serde_json::from_str(s).ok().or_else(|| serde_json::from_str(&s.replace(['\n', '\r', '\t'], " ")).ok())
}

fn fabric_meta(v: &Value) -> Value {
    let keys = |k: &str| v[k].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
    let author = |a: &Value| a.as_str().or(a["name"].as_str()).map(String::from);
    json!({
        "id": v["id"], "name": v["name"].as_str().or(v["id"].as_str()), "version": v["version"], "description": v["description"],
        "authors": list(&v["authors"]).iter().filter_map(author).collect::<Vec<_>>().join(", "),
        "loaders": ["fabric", "quilt"], "depends": keys("depends"), "breaks": v["breaks"], "provides": v["provides"].as_array().cloned().unwrap_or_default()
    })
}

fn quilt_meta(v: &Value) -> Value {
    let q = &v["quilt_loader"];
    let id = |d: &Value| d.as_str().or(d["id"].as_str()).map(|s| s.rsplit(':').next().unwrap_or(s).to_string());
    let required = |d: &&Value| d["optional"] != true && d["unless"].is_null();
    json!({
        "id": q["id"], "name": q["metadata"]["name"].as_str().or(q["id"].as_str()), "version": q["version"], "description": q["metadata"]["description"],
        "authors": q["metadata"]["contributors"].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default(),
        "loaders": ["quilt"], "depends": list(&q["depends"]).iter().filter(required).filter_map(id).collect::<Vec<_>>(), "breaks": {},
        "provides": list(&q["provides"]).iter().filter_map(id).collect::<Vec<_>>()
    })
}

fn toml_meta(s: &str, loader: &str) -> Option<Value> {
    let v: Value = serde_json::to_value(toml::from_str::<toml::Table>(s).ok()?).ok()?;
    let m = v["mods"].get(0)?;
    let id = m["modId"].as_str()?;
    let needs = |d: &&Value| d["mandatory"] == true || d["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("required"));
    let client = |d: &&Value| d["side"].as_str().is_none_or(|s| s != "SERVER");
    Some(json!({
        "id": id, "name": m["displayName"].as_str().unwrap_or(id), "version": m["version"], "description": m["description"].as_str().unwrap_or("").trim(),
        "authors": m["authors"].as_str().or(v["authors"].as_str()).unwrap_or(""), "loaders": [loader],
        "depends": list(&v["dependencies"][id]).iter().filter(needs).filter(client).filter_map(|d| d["modId"].as_str()).collect::<Vec<_>>(),
        "breaks": {}, "provides": list(&v["mods"]).iter().skip(1).filter_map(|m| m["modId"].as_str()).collect::<Vec<_>>()
    }))
}

fn read_jar<R: std::io::Read + std::io::Seek>(z: &mut zip::ZipArchive<R>, deep: bool) -> Value {
    let mut metas: Vec<Value> = Vec::new();
    if let Some(v) = zip_text(z, "fabric.mod.json").ok().and_then(|s| lenient(&s)) {
        metas.push(fabric_meta(&v));
    }
    if let Some(v) = zip_text(z, "quilt.mod.json").ok().and_then(|s| lenient(&s)) {
        metas.push(quilt_meta(&v));
    }
    for (file, loader) in [("META-INF/neoforge.mods.toml", "neoforge"), ("META-INF/mods.toml", "forge")] {
        if let Some(v) = zip_text(z, file).ok().and_then(|s| toml_meta(&s, loader)) {
            metas.push(v);
        }
    }
    if metas.is_empty()
        && let Some(v) = zip_text(z, "mcmod.info").ok().and_then(|s| lenient(&s))
    {
        let m = v.get(0).or(v["modList"].get(0)).cloned().unwrap_or_default();
        metas.push(json!({"id": m["modid"], "name": m["name"], "version": m["version"], "description": m["description"],
            "authors": list(&m["authorList"]).iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "), "loaders": ["forge"], "depends": [], "breaks": {}, "provides": []}));
    }
    // A jar may support several loaders; every description is kept so the right one can be picked later.
    let mut inner = Vec::new();
    if deep {
        let names: Vec<String> = z.file_names().filter_map(|n| Some(n.ok()?.into_owned())).filter(|n| n.ends_with(".jar") && (n.starts_with("META-INF/jars/") || n.starts_with("META-INF/jarjar/"))).collect();
        for n in names {
            let mut data = Vec::new();
            let ok = z.by_name(&n).is_ok_and(|f| std::io::Read::read_to_end(&mut std::io::Read::take(f, 64 << 20), &mut data).is_ok());
            if ok && let Ok(mut nested) = zip::ZipArchive::new(std::io::Cursor::new(data)) {
                for m in list(&read_jar(&mut nested, false)["metas"]) {
                    inner.push(m["id"].clone());
                    inner.extend(list(&m["provides"]).to_vec());
                }
            }
        }
    }
    let manifest = zip_text(z, "META-INF/MANIFEST.MF").unwrap_or_default();
    let version = manifest.lines().find_map(|l| l.strip_prefix("Implementation-Version:")).unwrap_or("").trim().to_string();
    for m in &mut metas {
        if m["version"].as_str().is_none_or(|v| v.contains("${")) {
            m["version"] = json!(version);
        }
    }
    json!({"metas": metas, "inner": inner})
}

pub fn jar_meta(path: &Path) -> Value {
    let m = fs::metadata(path).ok();
    let time = m.as_ref().and_then(|m| m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
    let key = (path.to_string_lossy().into_owned(), m.map_or(0, |m| m.len()), time);
    if let Some(v) = META.lock().unwrap().get(&key) {
        return v.clone();
    }
    let v = open_zip(path).map(|mut z| read_jar(&mut z, true)).unwrap_or_else(|_| json!({"metas": [], "inner": [], "damaged": true}));
    META.lock().unwrap().insert(key, v.clone());
    v
}

/// Ids provided by the game or the loader itself.
const BUILTIN: &[&str] = &["minecraft", "java", "fabricloader", "fabric-loader", "quilt_loader", "quilt_base", "forge", "neoforge", "mixinextras", "fml", "mcp", "javafml", "lowcodefml"];

const CONFLICTS: &[(&str, &str, &str)] = &[
    ("vulkanmod", "sodium", "VulkanMod and Sodium both replace the renderer. Choose one in QZI Boost."),
    ("vulkanmod", "iris", "Iris shaders need OpenGL and do not work with VulkanMod."),
    ("sodium", "optifabric", "Sodium and OptiFine both replace the renderer."),
    ("sodium", "optifine", "Sodium and OptiFine both replace the renderer."),
    ("sodium", "embeddium", "Both are the same kind of renderer. Keep only one."),
    ("embeddium", "rubidium", "Both are ports of Sodium. Keep only one."),
    ("lithium", "canary", "Canary is a port of Lithium. Keep only one."),
    ("lithium", "radium", "Radium is a port of Lithium. Keep only one."),
    ("starlight", "scalablelux", "Both replace the light engine. Keep only one."),
];

pub fn mods(id: &str) -> Res<Value> {
    let p = store::profile(id)?;
    let loader = text(&p, "loader")?;
    let (mut out, issues) = scan(&store::game_dir(id)?.join("mods"), loader, list(&p["content"]));
    for m in &mut out {
        for k in ["depends", "breaks", "provides", "inner"] {
            m.as_object_mut().unwrap().remove(k);
        }
    }
    Ok(json!({"mods": out, "issues": issues, "updates": p["updates"]}))
}

/// Reads every jar of a mods folder and looks for problems.
pub fn scan(dir: &Path, loader: &str, content: &[Value]) -> (Vec<Value>, Vec<Value>) {
    let files: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().map(|f| f.path()).filter(|p| p.is_file()).collect();
    let metas: Vec<Value> = thread::scope(|s| {
        let parts: Vec<_> = files.chunks(files.len().div_ceil(8).max(1)).map(|c| s.spawn(move || c.iter().map(|f| jar_meta(f)).collect::<Vec<_>>())).collect();
        parts.into_iter().flat_map(|t| t.join().unwrap_or_default()).collect()
    });
    let mut out = Vec::new();
    for (path, meta) in files.iter().zip(&metas) {
        let raw = path.file_name().unwrap().to_string_lossy().into_owned();
        let enabled = raw.ends_with(".jar");
        let Some(file) = raw.strip_suffix(".disabled").or(enabled.then_some(raw.as_str())).filter(|f| f.ends_with(".jar")) else { continue };
        let ms = list(&meta["metas"]);
        let fits = |m: &&Value| list(&m["loaders"]).iter().any(|l| l == loader);
        let m = ms.iter().find(fits).or(ms.first()).cloned().unwrap_or_default();
        let c = content.iter().find(|c| c["kind"] == "mod" && c["file"] == file).cloned().unwrap_or_default();
        out.push(json!({
            "file": file, "enabled": enabled, "size": fs::metadata(path).map_or(0, |m| m.len()), "modId": m["id"],
            "name": c["title"].as_str().filter(|t| !t.is_empty()).or(m["name"].as_str()).unwrap_or(file), "version": m["version"].as_str().or(c["version"].as_str()),
            "description": m["description"], "authors": m["authors"], "icon": c["icon"], "source": c["source"], "projectId": c["projectId"],
            "rollback": c["previous"]["version"], "auto": c["auto"], "added": c["at"], "wrongLoader": !ms.is_empty() && !ms.iter().any(|m| fits(&m)),
            "damaged": meta["damaged"] == true, "loaders": m["loaders"], "depends": m["depends"], "breaks": m["breaks"], "provides": m["provides"], "inner": meta["inner"]
        }));
    }
    out.sort_by_key(|m| m["name"].as_str().unwrap_or("").to_lowercase());
    let issues = issues(&out, loader);
    (out, issues)
}

fn issues(mods: &[Value], loader: &str) -> Vec<Value> {
    let on: Vec<&Value> = mods.iter().filter(|m| m["enabled"] == true).collect();
    let mut ids: HashMap<&str, Vec<&Value>> = HashMap::new();
    let mut have: HashSet<&str> = BUILTIN.iter().copied().collect();
    for m in &on {
        if let Some(id) = m["modId"].as_str() {
            ids.entry(id).or_default().push(m);
            have.insert(id);
        }
        have.extend(list(&m["provides"]).iter().chain(list(&m["inner"])).filter_map(Value::as_str));
    }
    let mut out = Vec::new();
    let mut push = |kind: &str, text: String, files: Vec<&Value>, dep: &str| {
        out.push(json!({"kind": kind, "text": text, "files": files.iter().map(|m| m["file"].clone()).collect::<Vec<_>>(), "dependency": dep}));
    };
    for (id, group) in &ids {
        if group.len() > 1 {
            push("duplicate", format!("{} is installed {} times.", group[0]["name"].as_str().unwrap_or(id), group.len()), group.clone(), "");
        }
    }
    let name = |m: &Value| m["name"].as_str().unwrap_or("A mod").to_string();
    for m in &on {
        if m["damaged"] == true {
            push("damaged", format!("{} is damaged and cannot be opened.", name(m)), vec![m], "");
        }
        if m["wrongLoader"] == true {
            let l: Vec<&str> = list(&m["loaders"]).iter().filter_map(Value::as_str).collect();
            push("loader", format!("{} is made for {}, but this profile uses {loader}.", name(m), l.join(" / ")), vec![m], "");
            continue;
        }
        for d in list(&m["depends"]).iter().filter_map(Value::as_str) {
            // Fabric API modules are bundled inside Fabric API, so report the mod a player can actually install.
            let missing = !have.contains(d);
            if missing {
                let real = if d == "fabric" || (d.starts_with("fabric-") && d.ends_with(|c: char| c.is_ascii_digit())) { "fabric-api" } else { d };
                push("missing", format!("{} needs {real}, which is not installed.", name(m)), vec![m], real);
            }
        }
        for b in m["breaks"].as_object().into_iter().flatten().filter(|(k, v)| have.contains(k.as_str()) && !BUILTIN.contains(&k.as_str()) && (**v == json!("*"))) {
            push("conflict", format!("{} is not compatible with {}.", name(m), b.0), vec![m], "");
        }
    }
    for (a, b, why) in CONFLICTS {
        if let (Some(x), Some(y)) = (ids.get(a), ids.get(b)) {
            push("conflict", why.to_string(), vec![x[0], y[0]], "");
        }
    }
    out.sort_by_key(|i| i["text"].to_string());
    out.dedup_by_key(|i| i["text"].to_string());
    out
}

// ── Changing mods ──────────────────────────────────────────────────────────

fn mod_paths(id: &str, file: &str) -> Res<(std::path::PathBuf, std::path::PathBuf)> {
    let dir = store::game_dir(id)?.join("mods");
    let file = safe_name(file)?;
    Ok((dir.join(file), dir.join(format!("{file}.disabled"))))
}

pub fn toggle(id: &str, files: &[String], enabled: bool) -> Res<Value> {
    store::ensure_stopped(id)?;
    if enabled {
        crate::graphics::check_enable(id, files)?;
    }
    set_enabled(id, files, enabled)?;
    Ok(Value::Null)
}

pub fn set_enabled(id: &str, files: &[String], enabled: bool) -> Res<()> {
    for f in files {
        let (on, off) = mod_paths(id, f)?;
        let (from, to) = if enabled { (off, on) } else { (on, off) };
        if from.exists() {
            fs::rename(from, to)?;
        }
    }
    Ok(())
}

/// Works for mods, resource packs and shaders.
pub fn remove(id: &str, kind: &str, files: &[String]) -> Res<Value> {
    store::ensure_stopped(id)?;
    let dir = store::game_dir(id)?.join(content::folder(kind));
    for f in files {
        let f = safe_name(f)?;
        for p in [dir.join(f), dir.join(format!("{f}.disabled"))] {
            if p.is_dir() { fs::remove_dir_all(p)? } else if p.exists() { fs::remove_file(p)? }
        }
    }
    store::update_profile(id, |p| {
        p["content"].as_array_mut().unwrap().retain(|c| !(c["kind"] == kind && files.iter().any(|f| c["file"] == f.as_str())));
        if let Some(u) = p["updates"].as_array_mut() {
            u.retain(|u| !files.iter().any(|f| u["file"] == f.as_str()));
        }
    })?;
    Ok(Value::Null)
}

pub fn add_local(id: &str, kind: &str, paths: &[String]) -> Res<Value> {
    store::ensure_stopped(id)?;
    let dir = store::game_dir(id)?.join(content::folder(kind));
    fs::create_dir_all(&dir)?;
    let ext = if kind == "mod" { "jar" } else { "zip" };
    for p in paths.iter().map(Path::new) {
        if p.extension().is_none_or(|e| !e.eq_ignore_ascii_case(ext)) {
            return Err(format!("Only .{ext} files can be added here.").into());
        }
        open_zip(p)?;
        if kind == "mod" {
            crate::graphics::check_add(id, p)?;
        }
        let to = dir.join(p.file_name().unwrap());
        // The old file may be shared with other profiles, so it is replaced and never written into.
        if to != *p && to.exists() {
            fs::remove_file(&to)?;
        }
        fs::copy(p, to)?;
    }
    Ok(Value::Null)
}

pub fn files(id: &str, kind: &str) -> Res<Value> {
    let p = store::profile(id)?;
    let dir = store::game_dir(id)?.join(content::folder(kind));
    let mut out: Vec<Value> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|f| f.path().is_dir() || f.path().extension().is_some_and(|e| e == "zip"))
        .map(|f| {
            let name = f.file_name().to_string_lossy().into_owned();
            let c = list(&p["content"]).iter().find(|c| c["kind"] == kind && c["file"] == name.as_str()).cloned().unwrap_or_default();
            json!({"file": name, "name": c["title"].as_str().filter(|t| !t.is_empty()).unwrap_or(&name), "icon": c["icon"], "version": c["version"], "source": c["source"],
                "projectId": c["projectId"], "size": if f.path().is_dir() { dir_size(&f.path()) } else { f.metadata().map_or(0, |m| m.len()) }})
        })
        .collect();
    out.sort_by_key(|m| m["name"].as_str().unwrap_or("").to_lowercase());
    Ok(json!(out))
}

/// Swaps the current file with the one kept from the last update. Calling it again returns to the newer one.
pub fn rollback(id: &str, file: &str) -> Res<Value> {
    store::ensure_stopped(id)?;
    let p = store::profile(id)?;
    let cur = list(&p["content"]).iter().find(|c| c["kind"] == "mod" && c["file"] == file).cloned().ok_or("This mod was not installed by the launcher.")?;
    let mut prev = cur["previous"].clone();
    let old = safe_name(text(&prev, "file").map_err(|_| "There is no older version to return to.")?)?.to_string();
    let keep = store::profile_dir(id)?.join("rollback");
    let ((on, off), (old_on, old_off)) = (mod_paths(id, file)?, mod_paths(id, &old)?);
    let (current, target) = if on.exists() { (on, old_on) } else { (off, old_off) };
    if !keep.join(&old).exists() {
        return Err("The older version was deleted from disk.".into());
    }
    let tmp = keep.join(format!("{file}.swap"));
    fs::rename(&current, &tmp)?;
    if let Err(e) = fs::rename(keep.join(&old), target) {
        fs::rename(tmp, current)?;
        return Err(e.into());
    }
    fs::rename(tmp, keep.join(file))?;
    let mut flat = cur.clone();
    flat.as_object_mut().unwrap().remove("previous");
    prev["previous"] = flat;
    store::update_profile(id, |p| {
        for c in p["content"].as_array_mut().unwrap() {
            if c["kind"] == "mod" && c["file"] == file {
                *c = prev.clone();
            }
        }
    })?;
    Ok(Value::Null)
}

pub fn open_config(id: &str, mod_id: &str) -> Res<Value> {
    let dir = store::game_dir(id)?.join("config");
    let norm = |s: &str| s.to_lowercase().replace(['-', '_'], "");
    let want = norm(mod_id);
    let hit = fs::read_dir(&dir).into_iter().flatten().flatten().find(|f| want.len() > 1 && norm(&f.file_name().to_string_lossy()).starts_with(&want));
    let f = hit.ok_or("This mod has no configuration file yet. Start the game once to create it.")?;
    let exe = if f.path().is_dir() { "explorer.exe" } else { "notepad.exe" };
    std::process::Command::new(exe).arg(f.path()).spawn()?;
    Ok(Value::Null)
}

// ── Updates ────────────────────────────────────────────────────────────────

/// Finds newer versions for the same Minecraft version and loader. Also recognizes jars that were added by hand.
pub fn check_updates(id: &str) -> Res<Value> {
    let p = store::profile(id)?;
    let (mc, loader) = (text(&p, "mc")?.to_string(), text(&p, "loader")?.to_string());
    if loader == "vanilla" {
        return Ok(json!([]));
    }
    let dir = store::game_dir(id)?.join("mods");
    let mut hashes: HashMap<String, String> = HashMap::new();
    for f in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        let file = name.strip_suffix(".disabled").unwrap_or(&name).to_string();
        if file.ends_with(".jar") {
            hashes.insert(sha1_file(&f.path())?, file);
        }
    }
    let all: Vec<&String> = hashes.keys().collect();
    let mut updates = Vec::new();
    let mut linked: Vec<Value> = Vec::new();
    if !all.is_empty() {
        let known = content::mr_post("/version_files", &json!({"hashes": all, "algorithm": "sha1"}))?;
        let loaders = if loader == "quilt" { vec!["quilt", "fabric"] } else { vec![loader.as_str()] };
        let newest = content::mr_post("/version_files/update", &json!({"hashes": all, "algorithm": "sha1", "loaders": loaders, "game_versions": [mc]}))?;
        let ids: Vec<&str> = known.as_object().into_iter().flat_map(|o| o.values()).filter_map(|v| v["project_id"].as_str()).collect();
        let projects = if ids.is_empty() { json!([]) } else { net::get(&format!("{}/projects?ids={}", content::MR, encode(&json!(ids).to_string())), 3600).unwrap_or_default() };
        for (hash, file) in &hashes {
            let cur = &known[hash];
            if !cur.is_object() {
                continue;
            }
            let project = list(&projects).iter().find(|q| q["id"] == cur["project_id"]).cloned().unwrap_or_default();
            if !list(&p["content"]).iter().any(|c| c["kind"] == "mod" && c["file"] == file.as_str()) {
                linked.push(json!({"file": file, "kind": "mod", "source": "modrinth", "projectId": cur["project_id"], "versionId": cur["id"], "version": cur["version_number"],
                    "title": project["title"], "icon": project["icon_url"], "sha1": hash, "auto": false, "world": null, "at": now()}));
            }
            let new = &newest[hash];
            let newer = new["id"] != cur["id"] && new["date_published"].as_str() > cur["date_published"].as_str();
            // Never move from a stable release to a beta.
            let stable = new["version_type"] == "release" || cur["version_type"] != "release";
            if new.is_object() && newer && stable {
                updates.push(json!({"file": file, "title": project["title"], "icon": project["icon_url"], "from": cur["version_number"], "to": new["version_number"],
                    "source": "modrinth", "projectId": cur["project_id"], "versionId": new["id"]}));
            }
        }
    }
    for c in list(&p["content"]).iter().filter(|c| c["source"] == "curseforge" && c["kind"] == "mod") {
        let present = hashes.values().any(|f| c["file"] == f.as_str());
        if !present || updates.iter().any(|u| u["file"] == c["file"]) {
            continue;
        }
        let Ok(found) = content::versions("curseforge", text(c, "projectId")?, "mod", &mc, &loader) else { continue };
        if let Some(v) = content::best(found)
            && v["id"].as_str().and_then(|s| s.parse::<u64>().ok()) > c["versionId"].as_str().and_then(|s| s.parse().ok())
            && content::compatible(&v, "mod", &mc, &loader)
        {
            updates.push(json!({"file": c["file"], "title": c["title"], "icon": c["icon"], "from": c["version"], "to": v["number"], "source": "curseforge",
                "projectId": c["projectId"], "versionId": v["id"]}));
        }
    }
    updates.sort_by_key(|u| u["title"].to_string());
    store::update_profile(id, |p| {
        p["content"].as_array_mut().unwrap().extend(linked);
        p["updates"] = json!(updates);
        p["updatesAt"] = json!(now());
    })?;
    Ok(json!(updates))
}

pub fn update(id: &str, files: Vec<String>) -> Res<Value> {
    store::ensure_stopped(id)?;
    let p = store::profile(id)?;
    let id = id.to_string();
    Ok(json!(net::spawn(format!("Update mods in {}", text(&p, "name")?), &id.clone(), move |t| {
        t.step("Checking for updates");
        let all = check_updates(&id)?;
        let pick: Vec<&Value> = list(&all).iter().filter(|u| files.is_empty() || files.iter().any(|f| u["file"] == f.as_str())).collect();
        if pick.is_empty() {
            return Ok(json!({"installed": []}));
        }
        if store::settings()["autoBackup"] == true {
            t.step("Backing up mods");
            crate::packs::backup(&id, "mods")?;
        }
        let s = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
        let wants = pick.iter().map(|u| Want { source: s(u, "source"), project: s(u, "projectId"), version: Some(s(u, "versionId")), kind: "mod".into() }).collect();
        let r = content::install(t, &id, wants, None)?;
        let done: Vec<Value> = pick.iter().map(|u| u["file"].clone()).collect();
        store::update_profile(&id, |p| {
            if let Some(u) = p["updates"].as_array_mut() {
                u.retain(|u| !done.contains(&u["file"]));
            }
        })?;
        Ok(r)
    })))
}

// ── QZI Boost ──────────────────────────────────────────────────────────────

struct Boost {
    slug: &'static str,
    name: &'static str,
    area: &'static str,
    what: &'static str,
    /// m = Maximum FPS, b = Balanced, q = Visual Quality, l = Low-End PC
    presets: &'static str,
    /// Skipped when one of these is available for the profile, because it does the same job.
    instead_of: &'static [&'static str],
    experimental: bool,
}

const fn b(slug: &'static str, name: &'static str, area: &'static str, what: &'static str, presets: &'static str, instead_of: &'static [&'static str], experimental: bool) -> Boost {
    Boost { slug, name, area, what, presets, instead_of, experimental }
}

const CATALOG: &[Boost] = &[
    b("sodium", "Sodium", "FPS", "Replaces the world renderer. The largest FPS gain on most computers.", "mbql", &[], false),
    b("embeddium", "Embeddium", "FPS", "Sodium-based renderer for Forge versions without Sodium.", "mbql", &["sodium"], false),
    b("lithium", "Lithium", "CPU", "Faster game logic, mob AI and physics without changing behavior.", "mbql", &[], false),
    b("ferrite-core", "FerriteCore", "Memory", "Stores block models and states in less memory.", "mbql", &[], false),
    b("immediatelyfast", "ImmediatelyFast", "FPS", "Faster drawing of the HUD, text, particles and entities.", "mbql", &[], false),
    b("modernfix", "ModernFix", "Startup", "Shorter loading times and lower memory use.", "mbql", &[], false),
    b("modernfix-mvus", "ModernFix-mVUS", "Startup", "ModernFix for Minecraft versions the original does not support.", "mbql", &["modernfix"], false),
    b("entityculling", "Entity Culling", "FPS", "Skips mobs and chests hidden behind walls.", "mbql", &[], false),
    b("moreculling", "More Culling", "FPS", "Skips more hidden block faces, such as leaves.", "mbl", &[], false),
    b("dynamic-fps", "Dynamic FPS", "Background", "Lowers FPS while the game is in the background.", "mbql", &[], false),
    b("krypton", "Krypton", "Network", "Faster multiplayer network code.", "mbl", &[], false),
    b("scalablelux", "ScalableLux", "Chunks", "Faster light calculation while chunks load.", "mbl", &[], false),
    b("starlight", "Starlight", "Chunks", "Rewritten light engine for older versions.", "mbl", &["scalablelux"], false),
    b("noisium", "Noisium", "Chunks", "Faster world generation.", "ml", &["c2me-fabric"], false),
    b("ebe", "Enhanced Block Entities", "FPS", "Draws chests, signs and beds as normal blocks.", "ml", &[], false),
    b("badoptimizations", "BadOptimizations", "CPU", "Removes small repeated calculations outside of rendering.", "mbl", &[], false),
    b("lazydfu", "LazyDFU", "Startup", "Faster start of Minecraft 1.13 to 1.19.3.", "mbl", &["modernfix"], false),
    b("c2me-fabric", "C2ME", "Chunks", "Loads chunks on several CPU cores. Alpha quality: back up your worlds.", "", &[], true),
];

const PRESETS: &[(&str, char)] = &[("max", 'm'), ("balanced", 'b'), ("quality", 'q'), ("lowend", 'l')];

/// What Boost would do in this profile. Checks real availability for its Minecraft version and loader.
pub fn boost_plan(id: &str, preset: &str) -> Res<Value> {
    let p = store::profile(id)?;
    let (mc, loader) = (text(&p, "mc")?.to_string(), text(&p, "loader")?.to_string());
    let hw = crate::system::info();
    let off: Vec<&str> = list(&p["boost"]["disabled"]).iter().filter_map(Value::as_str).collect();
    let tag = PRESETS.iter().find(|x| x.0 == preset).map(|x| x.1);
    let experimental = store::settings()["experimental"] == true;
    let found: Vec<Res<Option<Value>>> = if loader == "vanilla" {
        CATALOG.iter().map(|_| Ok(None)).collect()
    } else {
        thread::scope(|s| {
            let t: Vec<_> = CATALOG.iter().map(|c| s.spawn(|| match content::versions("modrinth", c.slug, "mod", &mc, &loader) {
                Ok(v) => Ok(content::best(v)),
                Err(e) if e.to_string().contains("404") => Ok(None),
                Err(e) => Err(e),
            })).collect();
            t.into_iter().map(|t| t.join().unwrap_or_else(|_| Err("check failed".into()))).collect()
        })
    };
    let vulkan = p["renderer"]["mode"] == "vulkan" && p["renderer"]["native"] != true;
    if let Some(Err(e)) = found.iter().find(|f| f.is_err()) {
        return Err(e.to_string().into());
    }
    let available: HashSet<&str> = CATALOG.iter().zip(&found).filter(|(_, f)| matches!(f, Ok(Some(_)))).map(|(c, _)| c.slug).collect();
    let dir = store::game_dir(id)?.join("mods");
    let mut items = Vec::new();
    for (c, f) in CATALOG.iter().zip(&found) {
        let Ok(f) = f else { continue };
        if c.experimental && !experimental {
            continue;
        }
        let project = f.as_ref().map(|v| v["projectId"].clone()).unwrap_or_default();
        let entry = list(&p["content"]).iter().find(|e| e["kind"] == "mod" && e["projectId"] == project && project.is_string());
        let file = entry.and_then(|e| e["file"].as_str());
        let enabled = file.is_some_and(|f| dir.join(f).exists());
        // C2ME replaces Noisium only when the player chose C2ME.
        let redundant = c.instead_of.iter().find(|r| available.contains(*r) && (**r != "c2me-fabric" || (experimental && !off.contains(r))));
        let selected = match preset {
            "custom" | "" => enabled,
            _ => tag.is_some_and(|t| c.presets.contains(t)) && !off.contains(&c.slug),
        };
        let replaced = vulkan && ["sodium", "embeddium"].contains(&c.slug);
        let reason = match (f, redundant) {
            _ if replaced => "Not used: VulkanMod renders this profile".to_string(),
            (None, _) if loader == "vanilla" => "This profile has no mod loader".to_string(),
            (None, _) => format!("No version for Minecraft {mc} on {loader}"),
            (_, Some(r)) => format!("Not needed: {} does the same job", CATALOG.iter().find(|c| c.slug == *r).map_or(*r, |c| c.name)),
            _ => String::new(),
        };
        let usable = f.is_some() && redundant.is_none() && !replaced;
        items.push(json!({"slug": c.slug, "name": c.name, "area": c.area, "what": c.what, "usable": usable, "reason": reason, "selected": usable && selected,
            "installed": file.is_some(), "enabled": enabled, "file": file, "experimental": c.experimental, "version": f.as_ref().map(|v| v["number"].clone())}));
    }
    let tier = hw["tier"].as_str().unwrap_or("mid");
    Ok(json!({"items": items, "options": video_options(preset, tier), "recommended": match tier { "low" => "lowend", "high" => "quality", _ => "balanced" },
        "tier": tier, "ram": crate::game::auto_ram(crate::system::total_ram_mb(), loader != "vanilla"), "loader": loader}))
}

/// Real Minecraft video settings for the preset, scaled to the hardware.
fn video_options(preset: &str, tier: &str) -> Vec<Value> {
    let t = match tier {
        "low" => 0,
        "high" => 2,
        _ => 1,
    };
    let (render, sim, vsync, fps, particles, shadows, blend, entities) = match preset {
        "max" => ([6, 8, 12][t], [5, 5, 8][t], false, 260, 1, false, 0, "0.75"),
        "lowend" => ([4, 6, 8][t], 5, false, 60, 2, false, 0, "0.5"),
        "quality" => ([10, 16, 24][t], [6, 8, 12][t], true, 120, 0, true, 2, "1.0"),
        "balanced" => ([8, 10, 16][t], [5, 6, 10][t], false, 120, 0, true, 1, "1.0"),
        _ => return vec![],
    };
    let o = |k: &str, label: &str, v: String, shown: &str| json!({"key": k, "label": label, "value": v, "shown": if shown.is_empty() { v.clone() } else { shown.to_string() }});
    let on = |b: bool| if b { "On" } else { "Off" };
    vec![
        o("renderDistance", "Render distance", render.to_string(), &format!("{render} chunks")),
        o("simulationDistance", "Simulation distance", sim.to_string(), &format!("{sim} chunks")),
        o("enableVsync", "VSync", vsync.to_string(), on(vsync)),
        o("maxFps", "Frame limit", fps.to_string(), if fps == 260 { "Unlimited" } else { "" }),
        o("particles", "Particles", particles.to_string(), ["All", "Decreased", "Minimal"][particles]),
        o("entityShadows", "Entity shadows", shadows.to_string(), on(shadows)),
        o("biomeBlendRadius", "Biome blend", blend.to_string(), ["Off", "3×3", "5×5"][blend]),
        o("entityDistanceScaling", "Entity distance", entities.into(), &format!("{}%", (entities.parse::<f64>().unwrap_or(1.0) * 100.0) as u32)),
    ]
}

pub fn boost_apply(id: &str, preset: &str, slugs: Vec<String>, options: bool) -> Res<Value> {
    store::ensure_stopped(id)?;
    let p = store::profile(id)?;
    let (id, preset) = (id.to_string(), preset.to_string());
    Ok(json!(net::spawn(format!("QZI Boost for {}", text(&p, "name")?), &id.clone(), move |t: &Task| {
        t.step("Checking compatible optimizations");
        let plan = boost_plan(&id, &preset)?;
        let (mut wants, mut on, mut off) = (Vec::new(), Vec::new(), Vec::new());
        for i in list(&plan["items"]) {
            let slug = i["slug"].as_str().unwrap_or("");
            let wanted = preset != "vanilla" && i["usable"] == true && slugs.iter().any(|s| s == slug);
            let file = i["file"].as_str().map(String::from);
            match (wanted, file) {
                (true, Some(f)) => on.push(f),
                (true, None) => wants.push(Want { source: "modrinth".into(), project: slug.into(), version: None, kind: "mod".into() }),
                (false, Some(f)) => off.push(f),
                _ => {}
            }
        }
        // Turned-off optimizations are disabled, not deleted.
        set_enabled(&id, &off, false)?;
        toggle(&id, &on, true)?;
        let r = if wants.is_empty() { json!({"installed": [], "manual": [], "skipped": []}) } else { content::install(t, &id, wants, None)? };
        if options && preset != "vanilla" {
            let o: Vec<(String, String)> = list(&plan["options"]).iter().filter_map(|o| Some((o["key"].as_str()?.into(), o["value"].as_str()?.into()))).collect();
            crate::game::set_options(&id, &o)?;
        }
        let tag = PRESETS.iter().find(|x| x.0 == preset).map(|x| x.1);
        let disabled: Vec<&str> = CATALOG.iter().filter(|c| tag.is_some_and(|t| c.presets.contains(t)) && !slugs.iter().any(|s| s == c.slug)).map(|c| c.slug).collect();
        let usable: Vec<&str> = list(&plan["items"]).iter().filter(|i| i["usable"] == true).filter_map(|i| i["slug"].as_str()).collect();
        let disabled: Vec<&str> = disabled.into_iter().filter(|d| usable.contains(d)).collect();
        store::update_profile(&id, |p| p["boost"] = json!({"preset": preset, "disabled": disabled}))?;
        Ok(r)
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(id: &str, file: &str, deps: Value) -> Value {
        json!({"enabled": true, "modId": id, "name": id, "file": file, "depends": deps, "provides": [], "inner": [], "breaks": {}, "loaders": ["fabric"], "wrongLoader": false})
    }

    #[test]
    fn finds_duplicates_missing_dependencies_and_conflicts() {
        let mods = [m("a", "a1.jar", json!(["minecraft", "lib"])), m("a", "a2.jar", json!([])), m("sodium", "s.jar", json!(["fabric-rendering-v1"])), m("embeddium", "e.jar", json!([]))];
        let kinds: Vec<String> = issues(&mods, "fabric").iter().map(|i| format!("{}:{}", i["kind"].as_str().unwrap(), i["dependency"].as_str().unwrap())).collect();
        for want in ["duplicate:", "missing:lib", "missing:fabric-api", "conflict:"] {
            assert!(kinds.iter().any(|k| k == want), "{want} not in {kinds:?}");
        }
        assert_eq!(kinds.len(), 4);
        let mut bundled = m("api", "api.jar", json!([]));
        bundled["inner"] = json!(["lib"]);
        assert!(issues(&[mods[0].clone(), bundled], "fabric").is_empty());
    }

    #[test]
    fn reads_forge_metadata() {
        let t = "[[mods]]\nmodId=\"x\"\nversion=\"1\"\ndisplayName=\"X\"\n[[dependencies.x]]\nmodId=\"y\"\nmandatory=true\n[[dependencies.x]]\nmodId=\"z\"\ntype=\"optional\"";
        let v = toml_meta(t, "forge").unwrap();
        assert_eq!(v["name"], "X");
        assert_eq!(v["depends"], json!(["y"]));
    }

    #[test]
    fn replacements_refer_to_catalog_entries() {
        for c in CATALOG {
            assert!(c.instead_of.iter().all(|r| CATALOG.iter().any(|x| x.slug == *r)), "{}", c.slug);
        }
    }
}
