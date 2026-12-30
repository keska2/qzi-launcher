//! QZI Diagnostics: turns crash reports and logs into explanations and suggested fixes.

use crate::{Res, game, mods, store, util::*};
use serde_json::{Value, json};
use std::{fs, path::PathBuf, time::UNIX_EPOCH};

pub fn latest_crash(id: &str) -> Option<(PathBuf, u64)> {
    let dir = store::game_dir(id).ok()?;
    let reports = fs::read_dir(dir.join("crash-reports")).into_iter().flatten().flatten().map(|f| f.path());
    let jvm = fs::read_dir(&dir).into_iter().flatten().flatten().map(|f| f.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("hs_err_pid")));
    reports
        .chain(jvm)
        .filter_map(|p| {
            let at = fs::metadata(&p).ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
            Some((p, at))
        })
        .max_by_key(|x| x.1)
}

fn read_tail(p: &std::path::Path) -> String {
    let b = fs::read(p).unwrap_or_default();
    String::from_utf8_lossy(&b[b.len().saturating_sub(4 << 20)..]).into_owned()
}

pub fn logs(id: &str) -> Res<Value> {
    let dir = store::game_dir(id)?;
    let mut out = Vec::new();
    for sub in ["logs", "crash-reports"] {
        for f in fs::read_dir(dir.join(sub)).into_iter().flatten().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            if name.ends_with(".log") || name.ends_with(".txt") {
                let at = f.metadata().ok().and_then(|m| m.modified().ok()?.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
                out.push(json!({"file": format!("{sub}/{name}"), "at": at}));
            }
        }
    }
    out.sort_by_key(|l| std::cmp::Reverse(l["at"].as_u64()));
    Ok(json!(out))
}

pub fn read_log(id: &str, file: &str) -> Res<Value> {
    let (dir, name) = file.split_once('/').ok_or("invalid log")?;
    if !["logs", "crash-reports"].contains(&dir) {
        return Err("invalid log".into());
    }
    let s = read_tail(&store::game_dir(id)?.join(dir).join(safe_name(name)?));
    let mut level = "INFO";
    let lines: Vec<Value> = s
        .lines()
        .map(|l| {
            level = game::level_of(l, level);
            json!({"l": level, "t": hide_session(l)})
        })
        .collect();
    Ok(json!(lines))
}

/// Old Minecraft versions write the sign-in token into their log. People share logs.
fn hide_session(line: &str) -> String {
    match line.split_once("Session ID is ") {
        Some((before, _)) => format!("{before}Session ID is hidden)"),
        None => line.into(),
    }
}

fn between<'a>(s: &'a str, a: &str, b: &str) -> Option<&'a str> {
    s.split_once(a)?.1.split_once(b).map(|x| x.0)
}

pub fn analyze(id: &str) -> Res<Value> {
    store::profile(id)?;
    let log = read_tail(&store::game_dir(id)?.join("logs/latest.log"));
    let console: String = list(&game::console(id)).iter().filter_map(|l| l["t"].as_str()).collect::<Vec<_>>().join("\n");
    let crash = latest_crash(id);
    let report = crash.as_ref().map(|c| read_tail(&c.0)).unwrap_or_default();
    // An old report says nothing about the last session.
    let last = store::profile(id)?["lastPlayed"].as_u64().unwrap_or(0);
    let report = if crash.as_ref().is_some_and(|c| c.1 >= last) { report } else { String::new() };
    let installed = mods::mods(id)?;
    let mut found = explain(&format!("{log}\n{console}\n{report}"), &report, list(&installed["mods"]));
    for i in list(&installed["issues"]) {
        let kind = i["kind"].as_str().unwrap_or("");
        let dep = i["dependency"].as_str().unwrap_or("");
        if found.iter().any(|f| !dep.is_empty() && f["actions"].to_string().contains(&format!("\"{dep}\""))) {
            continue;
        }
        let files = i["files"].clone();
        let (title, actions) = match kind {
            "missing" => ("A required mod is missing", json!([{"do": "find", "label": format!("Find {dep}"), "arg": dep}])),
            "duplicate" => ("A mod is installed twice", json!([{"do": "mods", "label": "Open mods"}])),
            "loader" => ("A mod is made for another loader", json!([{"do": "disable", "label": "Disable this mod", "arg": files}])),
            "damaged" => ("A mod file is damaged", json!([{"do": "disable", "label": "Disable this mod", "arg": files}])),
            _ => ("Two mods may not work together", json!([{"do": "mods", "label": "Open mods"}])),
        };
        found.push(json!({"severity": if kind == "conflict" { "warn" } else { "error" }, "title": title, "text": i["text"], "actions": actions}));
    }
    Ok(json!({"findings": found, "crash": crash.filter(|_| !report.is_empty()).map(|c| json!({"file": c.0.file_name().unwrap().to_string_lossy(), "at": c.1}))}))
}

pub fn explain(all: &str, report: &str, mods: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut add = |severity: &str, title: &str, text: String, actions: Value| {
        if !out.iter().any(|f| f["text"] == text.as_str()) {
            out.push(json!({"severity": severity, "title": title, "text": text, "actions": actions}));
        }
    };
    let has = |keys: &[&str]| keys.iter().any(|k| all.contains(k));
    let repair = || json!({"do": "repair", "label": "Repair game files"});
    let name_of = |id: &str| mods.iter().find(|m| m["modId"] == id).map(|m| (m["name"].as_str().unwrap_or(id).to_string(), m["file"].clone()));

    if has(&["java.lang.OutOfMemoryError", "Could not reserve enough space", "insufficient memory for the Java Runtime"]) {
        let too_much = has(&["Could not reserve enough space", "insufficient memory for the Java Runtime"]);
        add(
            "error",
            if too_much { "Not enough free memory" } else { "Minecraft ran out of memory" },
            if too_much { "Your computer could not give the game the memory it asked for. Close other programs or lower the memory of this profile.".into() } else { "The game needed more memory than this profile allows. Raise the memory limit, or lower the render distance.".to_string() },
            json!([{"do": "settings", "label": "Change memory"}]),
        );
    }
    if has(&["UnsupportedClassVersionError", "compiled by a more recent version of the Java Runtime", "requires version 17 or later of 'OpenJDK", "Unsupported class file major version"]) {
        add("error", "Wrong Java version", "The selected Java does not fit this Minecraft version or one of its mods. The launcher can choose the right one.".into(), json!([{"do": "resetJava", "label": "Use the right Java"}]));
    }
    if has(&["Unrecognized VM option", "Unrecognized option:", "Conflicting collector combinations", "Invalid maximum heap size"]) {
        add("error", "Java arguments are not valid", "One of your custom Java arguments is not supported, so the game could not start.".into(), json!([{"do": "resetArgs", "label": "Remove custom arguments"}]));
    }
    for l in all.lines() {
        // Fabric and Quilt
        if l.contains("requires") && (l.contains("which is missing") || l.contains("which is disabled")) {
            let who = between(l, "Mod '", "'").unwrap_or("A mod");
            let clause = l.split(" requires ").nth(1).unwrap_or("").split(", which").next().unwrap_or("");
            let dep = between(clause, "(", ")").or(clause.rsplit(" of ").next()).unwrap_or("").trim_matches(['\'', ' ']).to_string();
            if !dep.is_empty() {
                add("error", "A required mod is missing", format!("{who} needs {dep}."), json!([{"do": "find", "label": format!("Find {dep}"), "arg": dep}]));
            }
        } else if l.contains("Mod '") && l.contains("requires") && l.contains("but only the wrong version is present") {
            let who = between(l, "Mod '", "'").unwrap_or("A mod");
            let need = between(l, "requires ", ", but").unwrap_or("another version of a mod");
            add("error", "A mod has the wrong version", format!("{who} needs {need}."), json!([{"do": "updates", "label": "Check for updates"}]));
        }
        // Forge and NeoForge
        if l.contains("Mod ID: '") && l.contains("Requested by: '") {
            let (dep, who) = (between(l, "Mod ID: '", "'").unwrap_or(""), between(l, "Requested by: '", "'").unwrap_or("A mod"));
            let missing = l.contains("[MISSING]");
            add(
                "error",
                if missing { "A required mod is missing" } else { "A mod has the wrong version" },
                format!("{who} needs {dep} {}.", between(l, "Expected range: '", "'").unwrap_or("")),
                if ["minecraft", "forge", "neoforge"].contains(&dep) { json!([{"do": "updates", "label": "Check for updates"}]) } else { json!([{"do": "find", "label": format!("Find {dep}"), "arg": dep}]) },
            );
        }
        // Mixin problems name the mod that caused them.
        if (l.contains("Mixin apply") && l.contains("failed")) || l.contains("InvalidInjectionException") || l.contains("MixinTransformerError") {
            if let Some(id) = l.split("from mod ").nth(1).and_then(|s| s.split([' ', ']', ',', ')', ':']).next()).filter(|m| *m != "(unknown)")
                && let Some((name, file)) = name_of(id)
            {
                add("error", "A mod could not change the game", format!("{name} does not work with this Minecraft version or with another mod."),
                    json!([{"do": "disable", "label": format!("Disable {name}"), "arg": [file]}, {"do": "updates", "label": "Check for updates"}]));
            }
        }
    }
    if has(&["FML will not run in demo mode", "DEMO MODE DETECTED"]) {
        add("error", "This Forge version needs an account", "Old Forge versions do not run in demo mode. Sign in with Microsoft to use this profile.".into(), json!([{"do": "accounts", "label": "Go to Accounts"}]));
    }
    if has(&["DuplicateModsFoundException", "Duplicate mod", "Found duplicate mods"]) {
        add("error", "A mod is installed twice", "Two files contain the same mod. Keep only the newer one.".into(), json!([{"do": "mods", "label": "Open mods"}]));
    }
    if has(&["ig9icd64", "ig75icd64", "atio6axx.dll", "atioglxx.dll", "nvoglv64.dll", "amdvlk64.dll"]) && has(&["EXCEPTION_ACCESS_VIOLATION", "Problematic frame"]) {
        add("error", "The graphics driver crashed", "The crash happened inside your graphics driver, not in Minecraft. Install the newest driver from NVIDIA, AMD or Intel. If you use shaders, turn them off.".into(), json!([]));
    }
    if has(&["Pixel format not accelerated", "WGL: The driver does not appear to support OpenGL", "GLFW error 65543", "GLFW error 65542", "Failed to create window"]) {
        add("error", "OpenGL is not available", "Windows could not start 3D graphics. Install the driver of your graphics card. This also happens over Remote Desktop.".into(), json!([]));
    }
    if has(&["zip END header not found", "java.util.zip.ZipException", "Invalid or corrupt jarfile", "Could not find or load main class", "ClassNotFoundException: net.minecraft.client.main.Main", "error in opening zip file"]) {
        add("error", "Game files are damaged", "At least one file is incomplete. Repairing downloads it again. Your worlds and settings are not touched.".into(), json!([repair(), {"do": "libraries", "label": "Reinstall libraries"}]));
    }
    if has(&["UnsatisfiedLinkError", "Failed to locate library: lwjgl"]) {
        add("error", "A system library could not be loaded", "The native files of the game are missing or blocked by security software.".into(), json!([{"do": "libraries", "label": "Reinstall libraries"}]));
    }
    if has(&["There is not enough space on the disk", "No space left on device"]) {
        add("error", "The disk is full", "Free some space and start the game again. Storage in Settings shows what the launcher uses.".into(), json!([]));
    }
    if has(&["Exception reading .", "Failed to load level", "level.dat", "Couldn't load chunk"]) && report.contains("level") && report.contains("Exception") {
        add("warn", "A world may be damaged", "The crash happened while reading a world. If it happens again, restore a backup of that world.".into(), json!([{"do": "backups", "label": "Open backups"}]));
    }
    // Last resort: mods that appear in the stack trace.
    if !report.is_empty() && !out.iter().any(|f| f["severity"] == "error") {
        let trace: String = report.lines().filter(|l| l.trim_start().starts_with("at ")).take(60).collect::<Vec<_>>().join("\n").to_lowercase();
        let suspects: Vec<&Value> = mods.iter().filter(|m| m["enabled"] == true && m["modId"].as_str().is_some_and(|id| id.len() > 3 && id != "minecraft" && trace.contains(&format!(".{}.", id.replace('-', ""))))).take(3).collect();
        let what = report.lines().find_map(|l| l.strip_prefix("Description: ")).unwrap_or("Unexpected error");
        if suspects.is_empty() {
            out.push(json!({"severity": "error", "title": "Minecraft crashed", "text": format!("Minecraft reports: “{what}”. The cause is not clear. If it keeps happening, disable half of your mods to find the one responsible."), "actions": [{"do": "log", "label": "View the report"}, repair()]}));
        } else {
            let names: Vec<&str> = suspects.iter().filter_map(|m| m["name"].as_str()).collect();
            let files: Vec<&Value> = suspects.iter().map(|m| &m["file"]).collect();
            out.push(json!({"severity": "error", "title": "A mod probably caused the crash", "text": format!("Minecraft reports: “{what}”. These mods were involved: {}. This is an estimate, not proof.", names.join(", ")),
                "actions": [{"do": "disable", "label": "Disable them", "arg": files}, {"do": "updates", "label": "Check for updates"}, {"do": "log", "label": "View the report"}]}));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(log: &str, report: &str, mods: &[Value]) -> Vec<String> {
        explain(log, report, mods).iter().map(|f| f["title"].as_str().unwrap().to_string()).collect()
    }

    #[test]
    fn session_ids_are_hidden() {
        assert_eq!(hide_session("[INFO]: (Session ID is token:abc:def)"), "[INFO]: (Session ID is hidden)");
        assert_eq!(hide_session("[INFO]: Setting user: Player"), "[INFO]: Setting user: Player");
    }

    #[test]
    fn explains_common_problems() {
        assert_eq!(titles("java.lang.OutOfMemoryError: Java heap space", "", &[]), ["Minecraft ran out of memory"]);
        assert_eq!(titles("java.lang.UnsupportedClassVersionError: x", "", &[]), ["Wrong Java version"]);
        assert!(titles("[main/INFO]: all good", "", &[]).is_empty());
        let f = explain("\t - Mod 'Iris' (iris) 1.8 requires any version of sodium, which is missing!", "", &[]);
        assert_eq!(f[0]["actions"][0]["arg"], "sodium");
        let f = explain("\tMod ID: 'jei', Requested by: 'addon', Expected range: '[15,)', Actual version: '[MISSING]'", "", &[]);
        assert_eq!(f[0]["actions"][0]["arg"], "jei");
    }

    #[test]
    fn names_suspects_only_as_estimate() {
        let mods = [json!({"modId": "coolmod", "name": "Cool Mod", "file": "cool.jar", "enabled": true})];
        let r = "Description: Ticking entity\n\tat dev.coolmod.Thing.tick(Thing.java:1)";
        let f = explain(r, r, &mods);
        assert_eq!(f[0]["actions"][0]["arg"], json!(["cool.jar"]));
        assert!(f[0]["text"].as_str().unwrap().contains("estimate"));
    }
}
