//! Fewer crashes and fewer stutters without mods: repairs for the next start and video settings for crowded servers.

use crate::{Res, game, store};
use serde_json::{Value, json};
use std::fs;

// ── After a crash ──────────────────────────────────────────────────────────

/// What the next start should do differently, with an explanation for the player.
/// `ram` is the heap in MB of the start that failed, `fixed` means the player chose it.
pub fn cure(log: &str, native: bool, ram: u64, fixed: bool, total: u64, own: &str) -> Option<(&'static str, Value, String)> {
    let has = |keys: &[&str]| keys.iter().any(|k| log.contains(k));
    if !fixed && has(&["OutOfMemoryError: Java heap space", "OutOfMemoryError: GC overhead limit"]) {
        let more = (ram + ram / 2).min(total / 2);
        return (more > ram + 255).then(|| ("ram", json!(more), format!("Minecraft ran out of memory. It gets {more} MB instead of {ram} MB from now on.")));
    }
    if !fixed && has(&["Could not reserve enough space", "insufficient memory for the Java Runtime"]) {
        let less = (ram * 3 / 4).max(1536);
        return (less < ram).then(|| ("ram", json!(less), format!("Windows had too little free memory. Minecraft asks for {less} MB instead of {ram} MB from now on.")));
    }
    if !own.is_empty() && has(&["Unrecognized VM option", "Unrecognized option:", "Conflicting collector combinations", "Error: Could not create the Java Virtual Machine"]) {
        return Some(("badArgs", json!(own), "Java does not accept your own Java arguments. They are left out until you change them.".into()));
    }
    if has(&["zip END header not found", "java.util.zip.ZipException", "Invalid or corrupt jarfile", "error in opening zip file", "Could not find or load main class"]) {
        return Some(("verify", json!(true), "A game file seems to be damaged. All of them are checked and repaired at the next start.".into()));
    }
    if own.is_empty() && has(&["Error occurred during initialization of VM", "Error: Could not create the Java Virtual Machine"]) {
        return Some(("plain", json!(true), "Java did not accept the settings of the launcher. The next start uses the most careful ones.".into()));
    }
    // Crashes inside the driver are explained in Diagnostics; another Java setting does not help there.
    if native && !has(&["nvoglv64", "atio6axx", "atioglxx", "ig9icd64", "ig75icd64", "amdvlk64"]) {
        return Some(("plain", json!(true), "Java itself crashed. The next start uses the most careful Java settings.".into()));
    }
    None
}

/// Mojang's own watchdog writes a report when a mod keeps the game from closing. The player had already quit.
pub fn only_closing(report: &str) -> bool {
    report.contains("Description: Client shutdown") && report.contains("Watchdog")
}

// ── Crowded servers ────────────────────────────────────────────────────────

/// Settings that cost the most when many players are near. `true` means a smaller number is lighter. Last comes Minecraft's own default.
const CROWD: &[(&str, &str, bool, &str)] = &[
    ("renderDistance", "10", true, "12"),
    ("simulationDistance", "5", true, "12"),
    ("entityDistanceScaling", "0.5", true, "1.0"),
    ("biomeBlendRadius", "0", true, "2"),
    ("particles", "2", false, "0"),
    ("entityShadows", "false", false, "true"),
    ("renderClouds", "\"false\"", false, "\"true\""),
];

fn value<'a>(options: &'a str, key: &str) -> Option<&'a str> {
    options.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
}

/// Only settings that become lighter. Values the player already set lower stay.
fn lighter(options: &str) -> Vec<(String, String)> {
    let num = |s: &str| s.trim().parse::<f64>().ok();
    CROWD.iter().filter(|(k, v, smaller, _)| match value(options, k) {
        Some(old) if *smaller => num(old).zip(num(v)).is_some_and(|(o, n)| o > n),
        Some(old) => old != *v,
        None => true,
    }).map(|(k, v, ..)| (k.to_string(), v.to_string())).collect()
}

pub fn crowd(id: &str, on: bool) -> Res<Value> {
    store::ensure_stopped(id)?;
    store::update_profile(id, |p| p["crowd"] = json!(on))?;
    apply_crowd(id)?;
    store::profile(id)
}

/// Brings options.txt in line with the switch. Does nothing when that was done before, so later changes in the game stay.
pub fn apply_crowd(id: &str) -> Res<()> {
    let p = store::profile(id)?;
    let (on, was) = (p["crowd"] == true, p["crowdOld"].is_object());
    if on == was {
        return Ok(());
    }
    let options = fs::read_to_string(store::game_dir(id)?.join("options.txt")).unwrap_or_default();
    if on {
        let new = lighter(&options);
        let old: serde_json::Map<String, Value> = new.iter().map(|(k, _)| (k.clone(), json!(value(&options, k)))).collect();
        game::set_options(id, &new)?;
        store::update_profile(id, |p| p["crowdOld"] = Value::Object(old))?;
    } else {
        // A setting that was changed in the game since then belongs to the player.
        let back: Vec<(String, String)> = p["crowdOld"].as_object().unwrap().iter().filter_map(|(k, v)| {
            let (_, ours, _, default) = *CROWD.iter().find(|c| c.0 == k)?;
            let same = value(&options, k).is_some_and(|x| x == ours || x.parse::<f64>().ok().zip(ours.parse::<f64>().ok()).is_some_and(|(a, b)| a == b));
            same.then(|| (k.clone(), v.as_str().unwrap_or(default).to_string()))
        }).collect();
        game::set_options(id, &back)?;
        store::update_profile(id, |p| p["crowdOld"] = Value::Null)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crashes_have_cures() {
        let c = |log: &str, native, ram, fixed, own: &str| cure(log, native, ram, fixed, 16384, own).map(|c| (c.0, c.1));
        assert_eq!(c("java.lang.OutOfMemoryError: Java heap space", false, 4096, false, ""), Some(("ram", json!(6144))));
        assert_eq!(c("java.lang.OutOfMemoryError: Java heap space", false, 8192, false, ""), None);
        assert_eq!(c("java.lang.OutOfMemoryError: Java heap space", false, 4096, true, ""), None);
        assert_eq!(c("Could not reserve enough space for object heap", false, 4096, false, ""), Some(("ram", json!(3072))));
        assert_eq!(c("Unrecognized VM option 'X'", false, 4096, false, "-XX:+X"), Some(("badArgs", json!("-XX:+X"))));
        assert_eq!(c("java.util.zip.ZipException: zip END header not found", false, 4096, false, ""), Some(("verify", json!(true))));
        assert_eq!(c("# C  [nvoglv64.dll+0x1]", true, 4096, false, ""), None);
        assert_eq!(c("# V  [jvm.dll+0x1]", true, 4096, false, ""), Some(("plain", json!(true))));
        assert_eq!(c("Error occurred during initialization of VM\nZGC is not supported", false, 4096, false, ""), Some(("plain", json!(true))));
        assert_eq!(c("java.lang.NullPointerException", false, 4096, false, ""), None);
    }

    #[test]
    fn a_slow_exit_is_no_crash() {
        assert!(only_closing("Description: Client shutdown\n\njava.lang.Error: Watchdog"));
        assert!(!only_closing("Description: Rendering overlay"));
    }

    #[test]
    fn crowds_only_make_settings_lighter() {
        let l = lighter("renderDistance:22\nsimulationDistance:4\nentityDistanceScaling:0.5\nparticles:2\nentityShadows:true\nrenderClouds:\"false\"\nbiomeBlendRadius:2\n");
        let l: Vec<_> = l.iter().map(|(k, v)| format!("{k}={v}")).collect();
        assert_eq!(l, ["renderDistance=10", "biomeBlendRadius=0", "entityShadows=false"]);
    }
}
