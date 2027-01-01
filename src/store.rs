//! Settings and profiles on disk. Every write is atomic and keeps the previous copy as `.bak`.

use crate::{Res, emit, util::*};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

static LOCK: Mutex<()> = Mutex::new(());

/// Fixed location of settings. Not in AppData, so it is easy to find and to back up.
pub static HOME: LazyLock<PathBuf> = LazyLock::new(|| match std::env::var_os("QZI_HOME") {
    Some(p) => p.into(),
    None => std::env::home_dir().unwrap_or_default().join(".qzi-minecraft"),
});

/// Profiles, shared game files and caches. Can be moved in Settings; read once per start.
pub static DATA: LazyLock<PathBuf> = LazyLock::new(|| {
    let dir = settings()["dataDir"].as_str().unwrap_or("").to_string();
    if dir.is_empty() { HOME.clone() } else { dir.into() }
});

pub fn shared() -> PathBuf {
    DATA.join("shared")
}

pub fn write_json(path: &Path, v: &Value) -> Res<()> {
    fs::create_dir_all(path.parent().ok_or("invalid path")?)?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(v)?)?;
    if path.exists() {
        fs::copy(path, path.with_extension("json.bak"))?;
    }
    Ok(fs::rename(tmp, path)?)
}

/// Falls back to the `.bak` copy when the main file is damaged.
pub fn read_json(path: &Path) -> Option<Value> {
    let read = |p: &Path| serde_json::from_slice(&fs::read(p).ok()?).ok();
    read(path).or_else(|| read(&path.with_extension("json.bak")))
}

fn default_settings() -> Value {
    json!({
        "ram": 0, "javaPath": "", "jvmArgs": "", "width": 1280, "height": 720, "fullscreen": false,
        "theme": "dark", "accent": "#f5f5f5", "animations": true, "background": true, "reducedMotion": false, "animSpeed": 1.0, "maxFps": 0,
        "renderer": "auto", "vsync": true, "wallpaper": "", "wallpaperDim": 55, "libraryView": "grid", "order": [],
        "backupEvery": 7, "backupKeep": 3, "pauseWhilePlaying": true, "experimentalGlass": false, "perfRecord": false,
        "speedLimit": 0, "parallel": 16, "dataDir": "", "onLaunch": "minimize", "reopen": true,
        "autoUpdate": true, "updateUrl": "", "discordStatus": true, "badge": true,
        "curseforgeKey": "", "autoBackup": true, "experimental": false,
        "widgets": ["recent", "stats", "news", "updates", "system", "announcements"],
        "wishlist": [], "favoriteMods": [], "activeAccount": "", "collections": []
    })
}

pub fn settings() -> Value {
    let mut s = default_settings();
    if let Some(Value::Object(mut saved)) = read_json(&HOME.join("settings.json")) {
        // Version 1 had a blue accent by default. Colors that were really chosen are kept.
        if !saved.contains_key("renderer") && saved.get("accent") == Some(&json!("#5b8cff")) {
            saved.remove("accent");
        }
        s.as_object_mut().unwrap().extend(saved);
    }
    s
}

pub fn save_settings(patch: &Value) -> Res<Value> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = settings();
    for (k, v) in patch.as_object().ok_or("invalid settings")? {
        let old = s.get(k).ok_or_else(|| format!("unknown setting {k}"))?;
        if std::mem::discriminant(old) != std::mem::discriminant(v) {
            return Err(format!("wrong value type for {k}").into());
        }
        s[k] = v.clone();
    }
    write_json(&HOME.join("settings.json"), &s)?;
    crate::net::apply_limits(&s);
    crate::discord::apply(&s);
    Ok(s)
}

/// Ids come from the UI and from archives, so they must never contain a path.
pub fn profile_dir(id: &str) -> Res<PathBuf> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("invalid profile id".into());
    }
    Ok(DATA.join("profiles").join(id))
}

pub fn game_dir(id: &str) -> Res<PathBuf> {
    Ok(profile_dir(id)?.join("minecraft"))
}

pub fn profile(id: &str) -> Res<Value> {
    read_json(&profile_dir(id)?.join("profile.json")).ok_or_else(|| "This profile no longer exists.".into())
}

pub fn profiles() -> Vec<Value> {
    let mut list: Vec<Value> = fs::read_dir(DATA.join("profiles"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|d| read_json(&d.path().join("profile.json")))
        .map(|mut p| {
            let dir = game_dir(p["id"].as_str().unwrap_or("")).unwrap_or_default().join("mods");
            let mods = fs::read_dir(dir).into_iter().flatten().flatten();
            p["modCount"] = json!(mods.filter(|f| f.path().extension().is_some_and(|e| e == "jar")).count());
            p
        })
        .collect();
    list.sort_by_key(|p| std::cmp::Reverse(p["lastPlayed"].as_u64().unwrap_or(0).max(p["created"].as_u64().unwrap_or(0))));
    list
}

pub fn update_profile(id: &str, f: impl FnOnce(&mut Value)) -> Res<Value> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut p = profile(id)?;
    f(&mut p);
    write_json(&profile_dir(id)?.join("profile.json"), &p)?;
    emit("profiles", Value::Null);
    Ok(p)
}

pub fn create_profile(name: &str, mc: &str, loader: &str, loader_version: &str) -> Res<Value> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err("Enter a profile name of up to 80 characters.".into());
    }
    if !["vanilla", "fabric", "forge", "neoforge", "quilt"].contains(&loader) {
        return Err("Unknown mod loader.".into());
    }
    let slug: String = name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let slug = slug.trim_matches('-').chars().take(32).collect::<String>();
    let id = format!("{}-{:x}", if slug.is_empty() { "profile" } else { &slug }, now_ms());
    let p = json!({
        "id": id, "name": name, "mc": mc, "loader": loader, "loaderVersion": loader_version,
        "ram": 0, "javaPath": "", "jvmArgs": "", "width": 0, "height": 0, "fullscreen": null,
        "icon": "", "banner": "", "favorite": false, "collection": "", "created": now(), "lastPlayed": 0,
        "playtime": 0, "content": [], "boost": {"preset": "", "disabled": []}, "installed": false
    });
    for d in ["mods", "resourcepacks", "shaderpacks", "saves", "screenshots", "config"] {
        fs::create_dir_all(game_dir(&id)?.join(d))?;
    }
    write_json(&profile_dir(&id)?.join("profile.json"), &p)?;
    emit("profiles", Value::Null);
    Ok(p)
}

const EDITABLE: &[&str] = &[
    "name", "mc", "loader", "loaderVersion", "ram", "javaPath", "jvmArgs", "width", "height", "fullscreen", "favorite",
    "collection", "boost",
];

pub fn edit_profile(id: &str, patch: &Value) -> Res<Value> {
    ensure_stopped(id)?;
    let patch = patch.as_object().ok_or("invalid profile")?.clone();
    if patch.get("name").is_some_and(|n| n.as_str().is_none_or(|s| s.trim().is_empty())) {
        return Err("The profile name cannot be empty.".into());
    }
    update_profile(id, |p| {
        for (k, v) in patch {
            if EDITABLE.contains(&k.as_str()) {
                if ["mc", "loader", "loaderVersion"].contains(&k.as_str()) && p[&k] != v {
                    p["installed"] = json!(false);
                }
                p[&k] = v;
            }
        }
    })
}

pub fn ensure_stopped(id: &str) -> Res<()> {
    if crate::game::is_running(id) { Err("Close the game before changing this profile.".into()) } else { Ok(()) }
}

pub fn duplicate_profile(id: &str) -> Res<Value> {
    let src = profile(id)?;
    let s = |k: &str| src[k].as_str().unwrap_or("").to_string();
    let name: String = format!("{} (copy)", s("name")).chars().take(80).collect();
    let new = create_profile(&name, &s("mc"), &s("loader"), &s("loaderVersion"))?;
    let new_id = new["id"].as_str().unwrap().to_string();
    copy_dir(&profile_dir(id)?, &profile_dir(&new_id)?, &|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("profile.json")))?;
    update_profile(&new_id, |p| {
        let keep = [p["id"].clone(), p["name"].clone(), p["created"].clone()];
        *p = src;
        p["origin"] = Value::Null;
        [p["id"], p["name"], p["created"]] = keep;
        p["playtime"] = json!(0);
        p["lastPlayed"] = json!(0);
    })
}

pub fn delete_profile(id: &str) -> Res<Value> {
    ensure_stopped(id)?;
    profile(id)?;
    fs::remove_dir_all(profile_dir(id)?)?;
    emit("profiles", Value::Null);
    Ok(Value::Null)
}

/// Copies a picture for the launcher background; an empty path removes it.
pub fn set_wallpaper(source: &str) -> Res<Value> {
    let old = settings()["wallpaper"].as_str().unwrap_or("").to_string();
    let mut name = String::new();
    if !source.is_empty() {
        let ext = crate::launchers::image_kind(Path::new(source)).ok_or("Choose a PNG, JPG, WEBP or GIF image.")?;
        if fs::metadata(source)?.len() > 40 << 20 {
            return Err("The image must be smaller than 40 MB.".into());
        }
        name = format!("wallpaper-{:x}.{ext}", now_ms());
        fs::copy(source, HOME.join(&name))?;
    }
    let s = save_settings(&json!({"wallpaper": name}))?;
    if old.starts_with("wallpaper-") && safe_name(&old).is_ok() {
        fs::remove_file(HOME.join(old)).ok();
    }
    Ok(s)
}

/// Copies a picture into the profile. `slot` is `icon` or `banner`; an empty path resets it.
pub fn set_image(id: &str, slot: &str, source: &str) -> Res<Value> {
    if !["icon", "banner"].contains(&slot) {
        return Err("invalid image slot".into());
    }
    let mut file = String::new();
    if !source.is_empty() {
        let src = Path::new(source);
        let ext = crate::launchers::image_kind(src).ok_or("Choose a PNG, JPG, WEBP or GIF image.")?;
        if fs::metadata(src)?.len() > 20 << 20 {
            return Err("The image must be smaller than 20 MB.".into());
        }
        file = format!("{slot}-{:x}.{ext}", now_ms());
        fs::copy(src, profile_dir(id)?.join(&file))?;
    }
    let old = profile(id)?[slot].as_str().unwrap_or("").to_string();
    let p = update_profile(id, |p| p[slot] = json!(file))?;
    if old.starts_with(slot) && old != file {
        fs::remove_file(profile_dir(id)?.join(old)).ok();
    }
    Ok(p)
}
