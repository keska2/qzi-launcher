//! Importing and exporting: .mrpack, CurseForge ZIP, QZI archives, local folders and other launchers. Backups too.

use crate::{
    Res, content, emit,
    net::{self, Job, Task},
    store, system,
    util::*,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

/// Hosts the .mrpack specification allows.
const MRPACK_HOSTS: &[&str] = &["https://cdn.modrinth.com/", "https://github.com/", "https://raw.githubusercontent.com/", "https://gitlab.com/"];

/// Never copied, exported or backed up.
fn junk(name: &str) -> bool {
    [".qzi-new", "logs", "crash-reports", ".mixin.out", ".fabric", "natives", "downloads"].contains(&name.split('/').next().unwrap_or(""))
}

pub fn start_import(path: &str) -> Res<Value> {
    let path = PathBuf::from(path);
    let name = path.file_name().ok_or("invalid path")?.to_string_lossy().into_owned();
    if path.is_dir() {
        return crate::launchers::start_folder(&path);
    }
    Ok(json!(net::spawn(format!("Import {name}"), "", move |t| import_archive(t, &path, None, None))))
}

/// Creates a profile from a pack. A failed import leaves nothing behind.
pub fn import_archive(t: &Task, path: &Path, title: Option<&str>, icon: Option<&str>) -> Res<Value> {
    t.step("Reading the archive");
    let mut z = open_zip(path)?;
    let mut created = None;
    let result = if let Ok(index) = zip_text(&mut z, "modrinth.index.json") {
        import_mrpack(t, path, &serde_json::from_str(&index)?, title, &mut created)
    } else if let Ok(m) = zip_text(&mut z, "manifest.json") {
        import_curseforge(t, path, &serde_json::from_str(&m)?, title, &mut created)
    } else if let Ok(m) = zip_text(&mut z, "qzi-profile.json") {
        import_qzi(t, path, &serde_json::from_str(&m)?, &mut created)
    } else {
        Err("This archive is not a modpack. Supported: .mrpack, CurseForge ZIP and QZI Launcher exports.".into())
    };
    match (&result, &created) {
        (Err(_), Some(id)) => drop(fs::remove_dir_all(store::profile_dir(id)?)),
        (Ok(_), Some(id)) => {
            if let Some(url) = icon.filter(|u| u.starts_with("https://")) {
                save_icon(id, url).ok();
            }
        }
        _ => {}
    }
    emit("profiles", Value::Null);
    result
}

fn save_icon(id: &str, url: &str) -> Res<()> {
    let ext = url.rsplit('.').next().filter(|e| ["png", "jpg", "jpeg", "webp", "gif"].contains(e)).unwrap_or("png");
    let tmp = store::DATA.join("cache").join(format!("icon-{}.{ext}", now_ms()));
    let data = net::HTTP.get(url).call()?.body_mut().with_config().limit(5 << 20).read_to_vec()?;
    fs::write(&tmp, data)?;
    store::set_image(id, "icon", &tmp.to_string_lossy())?;
    Ok(fs::remove_file(tmp)?)
}

fn import_mrpack(t: &Task, path: &Path, index: &Value, title: Option<&str>, created: &mut Option<String>) -> Res<Value> {
    if index["game"] != "minecraft" || index["formatVersion"] != 1 {
        return Err("This .mrpack version is not supported.".into());
    }
    let deps = &index["dependencies"];
    let mc = text(deps, "minecraft")?;
    let (loader, want) = [("fabric-loader", "fabric"), ("quilt-loader", "quilt"), ("neoforge", "neoforge"), ("forge", "forge")]
        .iter()
        .find_map(|(k, l)| Some((*l, deps[*k].as_str()?)))
        .unwrap_or(("vanilla", ""));
    let name = title.or(index["name"].as_str()).unwrap_or("Modpack");
    let p = store::create_profile(&name.chars().take(80).collect::<String>(), mc, loader, &crate::game::resolve_loader(loader, mc, want)?)?;
    let id = text(&p, "id")?.to_string();
    *created = Some(id.clone());
    let game = store::game_dir(&id)?;
    let (mut jobs, mut entries) = (Vec::new(), Vec::new());
    for f in list(&index["files"]) {
        if f["env"]["client"] == "unsupported" {
            continue;
        }
        let rel = text(f, "path")?;
        let target = safe_join(&game, rel)?;
        let urls: Vec<String> = list(&f["downloads"]).iter().filter_map(Value::as_str).filter(|u| MRPACK_HOSTS.iter().any(|h| u.starts_with(h))).map(Into::into).collect();
        let url = urls.first().ok_or_else(|| format!("{rel} points to a download server that is not allowed."))?.clone();
        if let Some((project, version)) = url.strip_prefix("https://cdn.modrinth.com/data/").and_then(|u| u.split_once("/versions/")).and_then(|(p, v)| Some((p, v.split('/').next()?))) {
            let kind = match rel.split('/').next() {
                Some("resourcepacks") => "resourcepack",
                Some("shaderpacks") => "shader",
                _ => "mod",
            };
            entries.push(json!({"file": target.file_name().unwrap().to_string_lossy(), "kind": kind, "source": "modrinth", "projectId": project, "versionId": version,
                "version": "", "title": "", "icon": "", "sha1": f["hashes"]["sha1"], "auto": false, "world": null, "at": now()}));
        }
        jobs.push(Job {
            url,
            path: target,
            sha1: Some(text(&f["hashes"], "sha1")?.into()),
            sha512: Some(text(&f["hashes"], "sha512")?.into()),
            sha256: None,
            size: f["fileSize"].as_u64(),
            mirrors: urls[1..].to_vec(),
            cache: true,
        });
    }
    let count = jobs.len();
    t.step(format!("Downloading {count} files"));
    t.fetch(jobs)?;
    t.step("Copying pack settings");
    let mut overrides = 0;
    for prefix in ["overrides/", "client-overrides/"] {
        overrides += extract(path, prefix, &game, &|_| true)?;
    }
    name_entries(&mut entries);
    store::update_profile(&id, |p| p["content"] = json!(entries))?;
    Ok(json!({"profile": id, "files": count, "overrides": overrides, "manual": []}))
}

/// Fills in titles, icons and version numbers for entries known only by their ids.
fn name_entries(entries: &mut [Value]) {
    let ids = |k: &str| -> Vec<String> { entries.iter().filter_map(|e| e[k].as_str().map(Into::into)).collect() };
    let fetch = |route: &str, ids: Vec<String>| -> HashMap<String, Value> {
        ids.chunks(100)
            .filter_map(|c| net::get(&format!("{}/{route}?ids={}", content::MR, encode(&json!(c).to_string())), 3600).ok())
            .flat_map(|v| list(&v).to_vec())
            .filter_map(|v| Some((v["id"].as_str()?.to_string(), v)))
            .collect()
    };
    let (projects, versions) = (fetch("projects", ids("projectId")), fetch("versions", ids("versionId")));
    for e in entries {
        if let Some(p) = projects.get(e["projectId"].as_str().unwrap_or("")) {
            e["title"] = p["title"].clone();
            e["icon"] = p["icon_url"].clone();
        }
        if let Some(v) = versions.get(e["versionId"].as_str().unwrap_or("")) {
            e["version"] = v["version_number"].clone();
        }
    }
}

fn import_curseforge(t: &Task, path: &Path, m: &Value, title: Option<&str>, created: &mut Option<String>) -> Res<Value> {
    if m["manifestType"] != "minecraftModpack" {
        return Err("This ZIP is not a CurseForge modpack.".into());
    }
    let mc = text(&m["minecraft"], "version")?;
    let loaders = list(&m["minecraft"]["modLoaders"]);
    let id = loaders.iter().find(|l| l["primary"] == true).or(loaders.first()).and_then(|l| l["id"].as_str()).unwrap_or("vanilla-");
    let (loader, want) = id.split_once('-').ok_or("unknown mod loader")?;
    let want = want.strip_prefix(&format!("{mc}-")).unwrap_or(want);
    let wanted: Vec<u64> = list(&m["files"]).iter().filter_map(|f| f["fileID"].as_u64()).collect();
    let mut files = Vec::new();
    let mut projects = HashMap::new();
    if !wanted.is_empty() {
        t.step("Asking CurseForge for the files");
        for ids in wanted.chunks(200) {
            files.extend(list(&content::cf_post("/mods/files", &json!({"fileIds": ids}))?).to_vec());
        }
        let ids: Vec<u64> = files.iter().filter_map(|f| f["modId"].as_u64()).collect();
        for ids in ids.chunks(200) {
            for p in list(&content::cf_post("/mods", &json!({"modIds": ids}))?) {
                projects.insert(p["id"].as_u64().unwrap_or(0), p.clone());
            }
        }
        if files.len() < wanted.len() {
            return Err(format!("{} files of this modpack no longer exist on CurseForge.", wanted.len() - files.len()).into());
        }
    }
    let name = title.or(m["name"].as_str()).unwrap_or("Modpack");
    let p = store::create_profile(&name.chars().take(80).collect::<String>(), mc, loader, &crate::game::resolve_loader(loader, mc, want)?)?;
    let id = text(&p, "id")?.to_string();
    *created = Some(id.clone());
    let game = store::game_dir(&id)?;
    let (mut jobs, mut entries, mut manual) = (Vec::new(), Vec::new(), Vec::new());
    for f in &files {
        let v = content::cf_version(f);
        let project = projects.get(&f["modId"].as_u64().unwrap_or(0)).cloned().unwrap_or_default();
        let kind = match project["classId"].as_u64() {
            Some(12) => "resourcepack",
            Some(6552) => "shader",
            _ => "mod",
        };
        let file = safe_name(text(&v["file"], "name")?)?;
        if v["manual"] == true {
            let url = format!("{}/files/{}", project["links"]["websiteUrl"].as_str().unwrap_or("https://www.curseforge.com/minecraft"), f["id"]);
            manual.push(json!({"title": project["name"], "file": file, "url": url, "folder": content::folder(kind)}));
            continue;
        }
        jobs.push(content::job(&v, game.join(content::folder(kind)).join(file))?);
        entries.push(json!({"file": file, "kind": kind, "source": "curseforge", "projectId": v["projectId"], "versionId": v["id"], "version": v["number"],
            "title": project["name"], "icon": project["logo"]["thumbnailUrl"], "sha1": v["file"]["sha1"], "auto": false, "world": null, "at": now()}));
    }
    let count = jobs.len();
    t.step(format!("Downloading {count} files"));
    t.fetch(jobs)?;
    t.step("Copying pack settings");
    let overrides = extract(path, &format!("{}/", m["overrides"].as_str().unwrap_or("overrides")), &game, &|_| true)?;
    store::update_profile(&id, |p| p["content"] = json!(entries))?;
    Ok(json!({"profile": id, "files": count, "overrides": overrides, "manual": manual}))
}

fn import_qzi(t: &Task, path: &Path, m: &Value, created: &mut Option<String>) -> Res<Value> {
    let s = |k: &str| m[k].as_str().unwrap_or("").to_string();
    let p = store::create_profile(&s("name"), &s("mc"), &s("loader"), &s("loaderVersion"))?;
    let id = text(&p, "id")?.to_string();
    *created = Some(id.clone());
    t.step("Extracting the profile");
    let files = extract(path, "minecraft/", &store::game_dir(&id)?, &|_| true)?;
    // Java paths and arguments from someone else's file could start another program, so they are not taken over.
    store::update_profile(&id, |p| {
        for k in ["content", "ram", "width", "height", "boost"] {
            if std::mem::discriminant(&m[k]) == std::mem::discriminant(&p[k]) {
                p[k] = m[k].clone();
            }
        }
    })?;
    Ok(json!({"profile": id, "files": files, "overrides": 0, "manual": []}))
}

// ── Export ─────────────────────────────────────────────────────────────────

pub fn start_export(id: &str, path: &str, format: &str, worlds: bool) -> Res<Value> {
    let p = store::profile(id)?;
    let (id, path, mrpack) = (id.to_string(), PathBuf::from(path), format == "mrpack");
    Ok(json!(net::spawn(format!("Export {}", text(&p, "name")?), &id.clone(), move |t| {
        t.step("Collecting files");
        let tmp = path.with_extension("tmp");
        let r = if mrpack { write_mrpack(t, &id, &tmp, worlds) } else { write_qzi(t, &id, &tmp, worlds) };
        if r.is_err() {
            fs::remove_file(&tmp).ok();
        }
        r?;
        fs::rename(&tmp, &path)?;
        Ok(json!({"path": path}))
    })))
}

/// Hands a copy of the profile to the Modrinth App, which plays with the account signed in there.
pub fn to_modrinth(id: &str) -> Res<Value> {
    let app = system::modrinth_app().ok_or("The Modrinth App is not installed.")?;
    let p = store::profile(id)?;
    let (id, name) = (id.to_string(), text(&p, "name")?.replace(|c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c), " "));
    Ok(json!(net::spawn(format!("Prepare {} for Modrinth App", text(&p, "name")?), &id.clone(), move |t| {
        let dir = store::HOME.join("cache").join("modrinth-app");
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{}.mrpack", name.trim()));
        write_mrpack(t, &id, &path, false)?;
        std::process::Command::new(&app).arg(&path).spawn()?;
        Ok(json!({"path": path}))
    })))
}

fn write_qzi(t: &Task, id: &str, out: &Path, worlds: bool) -> Res<()> {
    let mut z = ZipOut::create(out)?;
    let p = store::profile(id)?;
    let mut meta = json!({});
    for k in ["name", "mc", "loader", "loaderVersion", "content", "ram", "width", "height", "boost"] {
        meta[k] = p[k].clone();
    }
    z.add("qzi-profile.json", meta.to_string().as_bytes())?;
    t.check()?;
    z.add_dir(&store::game_dir(id)?, "minecraft/", &|n| {
        let rel = n.trim_start_matches("minecraft/");
        junk(rel) || (!worlds && ["saves", "screenshots"].contains(&rel))
    })?;
    z.finish()
}

fn write_mrpack(t: &Task, id: &str, out: &Path, worlds: bool) -> Res<()> {
    let p = store::profile(id)?;
    let game = store::game_dir(id)?;
    let mut hashes = HashMap::new();
    for dir in ["mods", "resourcepacks", "shaderpacks"] {
        for f in fs::read_dir(game.join(dir)).into_iter().flatten().flatten().filter(|f| f.path().is_file()) {
            t.check()?;
            hashes.insert(format!("{dir}/{}", f.file_name().to_string_lossy()), sha1_file(&f.path())?);
        }
    }
    // Files known to Modrinth are linked. Everything else goes into the pack itself.
    t.step("Matching files with Modrinth");
    let all: Vec<_> = hashes.values().cloned().collect();
    let known = if all.is_empty() { json!({}) } else { content::mr_post("/version_files", &json!({"hashes": all, "algorithm": "sha1"}))? };
    let mut files = Vec::new();
    for (path, h) in &hashes {
        if let Some(f) = list(&known[h]["files"]).iter().find(|f| f["hashes"]["sha1"] == h.as_str()) {
            files.push(json!({"path": path, "hashes": f["hashes"], "env": {"client": "required", "server": "unsupported"}, "downloads": [f["url"]], "fileSize": f["size"]}));
        }
    }
    let linked: Vec<String> = files.iter().filter_map(|f| f["path"].as_str().map(Into::into)).collect();
    let mut deps = json!({"minecraft": p["mc"]});
    let key = match p["loader"].as_str() {
        Some("fabric") => "fabric-loader",
        Some("quilt") => "quilt-loader",
        Some("forge") => "forge",
        Some("neoforge") => "neoforge",
        _ => "",
    };
    if !key.is_empty() {
        let (v, mc) = (text(&p, "loaderVersion")?, text(&p, "mc")?);
        let v = if key == "forge" { v.strip_prefix(&format!("{mc}-")).unwrap_or(v) } else { v };
        deps[key] = json!(v);
    }
    let index = json!({"formatVersion": 1, "game": "minecraft", "versionId": "1.0.0", "name": p["name"], "files": files, "dependencies": deps});
    let mut z = ZipOut::create(out)?;
    z.add("modrinth.index.json", serde_json::to_string_pretty(&index)?.as_bytes())?;
    t.step("Writing the pack");
    z.add_dir(&game, "overrides/", &|n| {
        let rel = n.trim_start_matches("overrides/");
        // Account-independent files only: no personal server lists or worlds unless asked for.
        junk(rel) || linked.iter().any(|l| l == rel) || ["servers.dat", "servers.dat_old", "usercache.json"].contains(&rel) || (!worlds && ["saves", "screenshots"].contains(&rel))
    })?;
    z.finish()
}

// ── Backups ────────────────────────────────────────────────────────────────

fn backup_dir(id: &str) -> Res<PathBuf> {
    store::profile_dir(id)?;
    Ok(store::DATA.join("backups").join(id))
}

const AUTO_FILES: &[&str] = &["options.txt", "servers.dat"];

fn add_files(z: &mut ZipOut, game: &Path, names: &[&str]) -> Res<()> {
    for n in names.iter().filter(|n| game.join(n).is_file()) {
        z.add(&format!("minecraft/{n}"), fs::File::open(game.join(n))?)?;
    }
    Ok(())
}

/// Profiles that were played since their last automatic backup, when that is older than the chosen number of days.
pub fn due_backups(days: u64) -> Vec<String> {
    let old = |id: &str| -> u64 { backups(id).map_or(0, |b| list(&b).iter().filter(|b| b["what"] == "auto").filter_map(|b| b["at"].as_u64()).max().unwrap_or(0)) };
    store::profiles()
        .iter()
        .filter_map(|p| {
            let (id, played) = (p["id"].as_str()?, p["lastPlayed"].as_u64()?);
            let last = old(id);
            // Imported profiles carry the date of the other launcher and wait until they were played here.
            let here = played > p["created"].as_u64().unwrap_or(0);
            (days > 0 && here && played > last && now().saturating_sub(last) >= days * 86_400).then(|| id.to_string())
        })
        .collect()
}

/// `what`: `profile`, `mods`, `auto` or `world:<name>`
pub fn backup(id: &str, what: &str) -> Res<Value> {
    let dir = backup_dir(id)?;
    let label = what.replace(':', "@");
    safe_name(&label)?;
    let path = dir.join(format!("{}~{label}.zip", now()));
    let tmp = path.with_extension("tmp");
    let game = store::game_dir(id)?;
    let mut z = ZipOut::create(&tmp)?;
    z.add("profile.json", store::profile(id)?.to_string().as_bytes())?;
    match what.split_once(':') {
        Some(("world", w)) => z.add_dir(&game.join("saves").join(safe_name(w)?), &format!("minecraft/saves/{w}/"), &|n| n.ends_with("session.lock"))?,
        _ if what == "mods" => {
            for d in ["mods", "config"] {
                z.add_dir(&game.join(d), &format!("minecraft/{d}/"), &|_| false)?;
            }
            add_files(&mut z, &game, &["options.txt"])?;
        }
        // Everything that cannot be downloaded again
        _ if what == "auto" => {
            for d in ["saves", "config"] {
                z.add_dir(&game.join(d), &format!("minecraft/{d}/"), &|n| n.ends_with("session.lock"))?;
            }
            add_files(&mut z, &game, AUTO_FILES)?;
        }
        _ => z.add_dir(&game, "minecraft/", &|n| junk(n.trim_start_matches("minecraft/")) || n.ends_with("session.lock"))?,
    }
    z.finish()?;
    fs::rename(tmp, &path)?;
    // Automatic backups are pruned; full backups made by the user are never deleted.
    for (kind, keep) in [("~mods.zip", 5), ("~auto.zip", store::settings()["backupKeep"].as_u64().unwrap_or(3).max(1) as usize)] {
        let mut old: Vec<_> = fs::read_dir(&dir)?.flatten().map(|f| f.path()).filter(|p| p.to_string_lossy().ends_with(kind)).collect();
        old.sort();
        for p in old.iter().rev().skip(keep) {
            fs::remove_file(p).ok();
        }
    }
    Ok(json!(path))
}

pub fn backups(id: &str) -> Res<Value> {
    let mut out: Vec<Value> = fs::read_dir(backup_dir(id)?)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| {
            let name = f.file_name().into_string().ok()?;
            let (at, what) = name.strip_suffix(".zip")?.split_once('~')?;
            Some(json!({"file": name, "at": at.parse::<u64>().ok()?, "what": what.replace('@', ":"), "size": f.metadata().ok()?.len()}))
        })
        .collect();
    out.sort_by_key(|b| std::cmp::Reverse(b["at"].as_u64()));
    Ok(json!(out))
}

/// Replaces what the backup contains. The current state is backed up first.
pub fn restore(id: &str, file: &str) -> Res<Value> {
    store::ensure_stopped(id)?;
    let path = backup_dir(id)?.join(safe_name(file)?);
    let what = file.trim_end_matches(".zip").split_once('~').ok_or("invalid backup")?.1.replace('@', ":");
    let saved: Value = serde_json::from_str(&zip_text(&mut open_zip(&path)?, "profile.json")?)?;
    let game = store::game_dir(id)?;
    let world = what.strip_prefix("world:").map(|w| safe_name(w).map(String::from)).transpose()?;
    // Extract next to the profile first, so a damaged backup cannot destroy anything.
    let fresh = store::profile_dir(id)?.join("restore.tmp");
    fs::remove_dir_all(&fresh).ok();
    extract(&path, "minecraft/", &fresh, &|_| true)?;
    if world.as_ref().is_none_or(|w| game.join("saves").join(w).exists()) {
        backup(id, &what)?;
    }
    let swap = |rel: &str| -> Res<()> {
        let (from, to) = (fresh.join(rel), game.join(rel));
        if to.is_dir() { fs::remove_dir_all(&to)? } else if to.exists() { fs::remove_file(&to)? }
        if from.exists() {
            fs::create_dir_all(to.parent().unwrap())?;
            fs::rename(from, to)?;
        }
        Ok(())
    };
    match (&world, what.as_str()) {
        (Some(w), _) => swap(&format!("saves/{w}"))?,
        (_, "mods" | "auto") => {
            let parts: &[&str] = if what == "mods" { &["mods", "config"] } else { &["saves", "config"] };
            parts.iter().try_for_each(|d| swap(d))?;
            // Older backups do not contain these files, which is no reason to delete them.
            AUTO_FILES.iter().filter(|f| fresh.join(f).exists()).try_for_each(|f| swap(f))?;
        }
        _ => {
            fs::remove_dir_all(&game).ok();
            fs::rename(&fresh, &game)?;
        }
    }
    fs::remove_dir_all(&fresh).ok();
    if world.is_none() && what != "auto" {
        store::update_profile(id, |p| {
            for k in ["content", "mc", "loader", "loaderVersion", "boost", "renderer"] {
                p[k] = saved[k].clone();
            }
            p["installed"] = json!(false);
        })?;
    }
    Ok(json!(what))
}

pub fn delete_backup(id: &str, file: &str) -> Res<Value> {
    fs::remove_file(backup_dir(id)?.join(safe_name(file)?))?;
    Ok(Value::Null)
}

/// The launcher's own folder must not be imported into itself.
pub fn reject_reserved(path: &Path) -> Res<()> {
    if path.starts_with(store::DATA.join("profiles")) { Err("This folder already belongs to QZI Launcher.".into()) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_archives_are_rejected() {
        let dir = std::env::temp_dir().join(format!("qzi-zip-{}", now_ms()));
        let file = dir.join("evil.zip");
        let mut z = ZipOut::create(&file).unwrap();
        z.add("overrides/../../evil.txt", &b"x"[..]).unwrap();
        z.finish().unwrap();
        assert!(extract(&file, "overrides/", &dir.join("out/game"), &|_| true).is_err());
        assert!(!dir.join("evil.txt").exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
