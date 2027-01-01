//! How Minecraft renders, per profile: its own renderer, optimized OpenGL (Sodium) or Vulkan.
//!
//! Older versions get Vulkan from VulkanMod, which replaces Sodium. Since 26.2 Minecraft has a Vulkan renderer of its own,
//! chosen in `options.txt`, and Sodium 0.9 and newer draws with either one. Nothing here influences how the launcher window is drawn; see `render.rs`.

use crate::{
    Res,
    content::{self, Want},
    game, mods,
    net::{self, Task},
    packs, render, store,
    util::*,
};
use serde_json::{Value, json};

const VULKAN: &str = "vulkanmod";

/// Mods that replace or patch the OpenGL renderer. They cannot run next to VulkanMod.
const OPENGL_ONLY: &[&str] = &[
    "sodium", "embeddium", "rubidium", "magnesium", "iris", "oculus", "optifabric", "optifine", "optifinefabric", "canvas", "indium", "nvidium", "sodium-extra", "reeses-sodium-options", "sodiumextra", "reeses_sodium_options", "embeddiumplus",
    "sodiumdynamiclights", "sodiumoptionsapi", "sodium-shadowy-path-blocks", "vulkanite", "voxy",
];
/// Mods that draw the world instead of Minecraft
const REPLACES_RENDERER: &[&str] = &["sodium", "embeddium", "rubidium", "magnesium", "canvas", "optifabric", "optifine", "optifinefabric", "nvidium", "iris", "oculus", VULKAN];

fn is(m: &Value, ids: &[&str]) -> bool {
    m["modId"].as_str().is_some_and(|i| ids.contains(&i))
}

fn name(m: &Value) -> String {
    m["name"].as_str().or(m["file"].as_str()).unwrap_or("A mod").to_string()
}

/// `picked` and every mod that cannot load without one of them.
fn with_dependents<'a>(all: &'a [Value], picked: impl Fn(&Value) -> bool) -> Vec<&'a Value> {
    let mut out: Vec<&Value> = all.iter().filter(|m| m["enabled"] == true && picked(m)).collect();
    loop {
        let ids: Vec<&str> = out.iter().filter_map(|m| m["modId"].as_str()).collect();
        let more: Vec<&Value> = all
            .iter()
            .filter(|m| m["enabled"] == true && !out.iter().any(|o| o["file"] == m["file"]))
            .filter(|m| list(&m["depends"]).iter().filter_map(Value::as_str).any(|d| ids.contains(&d) && OPENGL_ONLY.contains(&d) || d == VULKAN && ids.contains(&d)))
            .collect();
        if more.is_empty() {
            return out;
        }
        out.extend(more);
    }
}

fn installed(id: &str) -> Res<(Value, Vec<Value>)> {
    let p = store::profile(id)?;
    let all = mods::scan(&store::game_dir(id)?.join("mods"), text(&p, "loader")?, list(&p["content"])).0;
    Ok((p, all))
}

/// The reason why a mod must not be active together with what the profile already uses.
pub fn clash(active: &[Value], incoming: &[Value]) -> Option<String> {
    let all: Vec<&Value> = active.iter().filter(|m| m["enabled"] == true).chain(incoming).collect();
    let vulkan = all.iter().find(|m| is(m, &[VULKAN]))?;
    let other = all.iter().find(|m| is(m, OPENGL_ONLY))?;
    let newer = if incoming.iter().any(|m| is(m, &[VULKAN])) { (vulkan, other) } else { (other, vulkan) };
    Some(format!("{} cannot be active together with {}, because both replace the renderer. Choose the renderer in QZI Boost.", name(newer.0), name(newer.1)))
}

/// Checks files before they are enabled.
pub fn check_enable(id: &str, files: &[String]) -> Res<()> {
    let (_, all) = installed(id)?;
    let new: Vec<Value> = all.iter().filter(|m| files.iter().any(|f| m["file"] == f.as_str())).cloned().collect();
    clash(&all, &new).map_or(Ok(()), |e| Err(e.into()))
}

/// Checks a downloaded or dropped jar before it is put into the profile.
pub fn check_add(id: &str, jar: &std::path::Path) -> Res<()> {
    let metas = mods::jar_meta(jar);
    let new: Vec<Value> = list(&metas["metas"]).iter().map(|m| json!({"modId": m["id"], "name": m["name"]})).collect();
    if !new.iter().any(|m| is(m, OPENGL_ONLY) || is(m, &[VULKAN])) {
        return Ok(());
    }
    // An update replaces the same mod, which is no conflict.
    let (_, all) = installed(id)?;
    clash(&all, &new).map_or(Ok(()), |e| Err(e.into()))
}

/// Adds `blocked` to search results that would replace the renderer a second time.
pub fn mark_blocked(id: &str, hits: &mut [Value]) {
    let Ok((_, all)) = installed(id) else { return };
    for h in hits.iter_mut().filter(|h| h["kind"] == "mod") {
        if let Some(why) = clash(&all, &[json!({"modId": h["slug"], "name": h["title"]})]) {
            h["blocked"] = json!(why);
        }
    }
}

/// Whether this Minecraft version brings its own Vulkan renderer. `None` means that its files are not here yet.
fn native(mc: &str) -> Option<bool> {
    if mc.starts_with("1.") || !mc.starts_with(|c: char| c.is_ascii_digit()) {
        return Some(false);
    }
    let jar = store::shared().join("versions").join(mc).join(format!("{mc}.jar"));
    Some(open_zip(&jar).ok()?.by_name("net/minecraft/client/PreferredGraphicsApi.class").is_ok())
}

fn mode(p: &Value) -> &str {
    p["renderer"]["mode"].as_str().unwrap_or("custom")
}

pub fn plan(id: &str) -> Res<Value> {
    let (p, all) = installed(id)?;
    let (mc, loader) = (text(&p, "mc")?, text(&p, "loader")?);
    let level = render::vulkan_level();
    let gpu = list(&render::vulkan()["gpus"]).first().cloned().unwrap_or_default();
    let native = native(mc);
    let on = |ids: &[&str]| all.iter().any(|m| m["enabled"] == true && is(m, ids));
    let names = |l: Vec<&Value>| l.iter().map(|m| json!({"file": m["file"], "name": name(m)})).collect::<Vec<_>>();
    let found = |slug: &str| -> Res<Option<Value>> {
        if loader == "vanilla" {
            return Ok(None);
        }
        Ok(content::best(content::versions("modrinth", slug, "mod", mc, loader)?))
    };

    // What the profile uses right now, looking at the real files and not only at the last choice.
    let options = std::fs::read_to_string(store::game_dir(id)?.join("options.txt")).unwrap_or_default();
    let chosen = options.lines().find_map(|l| l.strip_prefix("preferredGraphicsBackend:")).unwrap_or("").trim_matches('"').to_string();
    // Since 26.4 the game takes Vulkan when nothing else was chosen.
    let by_itself = ["", "default"].contains(&chosen.as_str()) && natural(mc, "26.4").is_ge() && level >= 102;
    let current = if on(&[VULKAN]) || (native == Some(true) && (chosen == "vulkan" || by_itself)) {
        "vulkan"
    } else if on(&["sodium", "embeddium", "rubidium"]) || (native == Some(true) && chosen == "opengl") {
        "opengl"
    } else if on(REPLACES_RENDERER) || mode(&p) == "custom" && p["renderer"].is_object() {
        "custom"
    } else {
        "default"
    };

    let mut vulkan = json!({"key": "vulkan", "title": "Vulkan", "problems": [], "notes": [], "install": [], "disable": []});
    let mut problems = Vec::new();
    let mut notes = Vec::new();
    if level == 0 {
        problems.push("No graphics card with a Vulkan driver was found. Install the newest graphics driver.".to_string());
    } else if level < 102 {
        problems.push(format!("Vulkan 1.2 is needed. This driver supports Vulkan {}.", gpu["api"].as_str().unwrap_or("an older version")));
    }
    match native {
        Some(true) => {
            notes.push(format!("Minecraft {mc} has its own Vulkan renderer. It is switched on in the game options and needs no mod."));
            if on(&["iris"]) {
                notes.push("Some shader packs may not work with Vulkan yet. Go back to OpenGL if the picture looks wrong.".into());
            }
        }
        None => problems.push("This Minecraft version may have its own Vulkan renderer. Start or install the profile once, so the launcher can check.".into()),
        Some(false) if loader == "vanilla" => problems.push("Vulkan needs VulkanMod, which runs on Fabric. This profile has no mod loader.".into()),
        Some(false) if !["fabric", "quilt"].contains(&loader) => problems.push(format!("VulkanMod is made for Fabric and does not run on {loader}.")),
        Some(false) => {
            match found(VULKAN)? {
                Some(v) => vulkan["install"] = json!([format!("VulkanMod {}", v["number"].as_str().unwrap_or(""))]),
                None => problems.push(format!("VulkanMod has no version for Minecraft {mc}.")),
            }
            vulkan["disable"] = json!(names(with_dependents(&all, |m| is(m, OPENGL_ONLY))));
            notes.push("Shader packs do not work with VulkanMod, because they need Iris or OptiFine.".into());
            if loader == "quilt" {
                notes.push("VulkanMod is tested by its authors on Fabric, not on Quilt.".into());
            }
        }
    }
    let mut opengl = json!({"key": "opengl", "title": "OpenGL", "problems": [], "notes": [], "install": [], "disable": names(with_dependents(&all, |m| is(m, &[VULKAN])))});
    let mut sodium = None;
    for slug in ["sodium", "embeddium"] {
        if sodium.is_none()
            && let Some(v) = found(slug)?
        {
            sodium = Some(slug);
            if !on(&[slug]) {
                opengl["install"] = json!([format!("{} {}", if slug == "sodium" { "Sodium" } else { "Embeddium" }, v["number"].as_str().unwrap_or(""))]);
            }
        }
    }
    if native == Some(true) && sodium == Some("sodium") {
        notes.push("Sodium draws with Vulkan too, so it stays active.".into());
        vulkan["install"] = opengl["install"].clone();
        vulkan["renderer"] = json!("sodium");
    } else if native == Some(false) {
        vulkan["renderer"] = json!(VULKAN);
    }
    vulkan["problems"] = json!(problems);
    vulkan["notes"] = json!(notes);
    if sodium.is_none() && native == Some(true) {
        opengl["notes"] = json!(["There is no Sodium for this version yet, so Minecraft's own OpenGL renderer is used."]);
    } else if sodium.is_none() {
        opengl["problems"] = json!([if loader == "vanilla" { "Sodium needs a mod loader such as Fabric.".to_string() } else { format!("Neither Sodium nor Embeddium has a version for Minecraft {mc} on {loader}.") }]);
    }
    opengl["renderer"] = json!(sodium);
    let note: &[&str] = if native == Some(true) { &["This Minecraft version decides by itself between Vulkan and OpenGL."] } else { &[] };
    let default = json!({"key": "default", "title": "Default Minecraft renderer", "problems": [], "notes": note, "install": [], "disable": names(with_dependents(&all, |m| is(m, REPLACES_RENDERER)))});
    let custom = json!({"key": "custom", "title": "Custom", "problems": [], "notes": ["You choose the rendering mods yourself. The launcher still refuses combinations that cannot work."], "install": [], "disable": []});
    Ok(json!({"current": current, "native": native, "options": [default, opengl, vulkan, custom], "gpu": gpu, "level": level, "verified": p["renderer"]["verified"], "failed": p["renderer"]["failed"]}))
}

pub fn apply(id: &str, choice: &str) -> Res<Value> {
    store::ensure_stopped(id)?;
    if !["default", "opengl", "vulkan", "custom"].contains(&choice) {
        return Err("Unknown renderer.".into());
    }
    let p = store::profile(id)?;
    let (id, choice) = (id.to_string(), choice.to_string());
    Ok(json!(net::spawn(format!("Change renderer of {}", text(&p, "name")?), &id.clone(), move |t| switch(t, &id, &choice))))
}

fn switch(t: &Task, id: &str, choice: &str) -> Res<Value> {
    t.step("Checking compatibility");
    let plan = plan(id)?;
    let o = list(&plan["options"]).iter().find(|o| o["key"] == choice).cloned().unwrap_or_default();
    if let Some(why) = list(&o["problems"]).first().and_then(Value::as_str) {
        return Err(why.into());
    }
    t.step("Backing up mods");
    packs::backup(id, "mods")?;
    let native = plan["native"] == true;
    let before = store::profile(id)?;
    let files = |v: &Value| list(v).iter().filter_map(|m| m["file"].as_str().map(String::from)).collect::<Vec<_>>();
    let off = files(&o["disable"]);
    mods::set_enabled(id, &off, false)?;
    let mut installed_ = json!({"installed": [], "manual": [], "skipped": []});
    if choice != "custom" {
        // Mods that were only turned off for the previous renderer come back.
        let back: Vec<String> = list(&before["renderer"]["disabled"]).iter().filter_map(|f| f.as_str().map(String::from)).filter(|f| !off.contains(f)).collect();
        if let Some(slug) = o["renderer"].as_str() {
            let (_, all) = self::installed(id)?;
            let r = (|| -> Res<()> {
                match all.iter().find(|m| is(m, &[slug])) {
                    Some(m) => mods::set_enabled(id, &[text(m, "file")?.to_string()], true)?,
                    None => installed_ = content::install(t, id, vec![Want { source: "modrinth".into(), project: slug.into(), version: None, kind: "mod".into() }], None)?,
                }
                Ok(())
            })();
            if let Err(e) = r {
                mods::set_enabled(id, &off, true)?; // nothing was replaced, so the profile stays as it was
                return Err(e);
            }
        }
        if choice == "opengl" {
            mods::set_enabled(id, &back, true)?;
        }
        if native {
            let v = if choice == "vulkan" { "\"vulkan\"" } else if choice == "opengl" { "\"opengl\"" } else { "\"default\"" };
            game::set_options(id, &[("preferredGraphicsBackend".into(), v.into())])?;
        }
    }
    store::update_profile(id, |p| {
        let kept = if choice == "vulkan" { json!(off) } else if choice == "opengl" || choice == "custom" { json!([]) } else { json!(off) };
        p["renderer"] = json!({"mode": choice, "disabled": kept, "native": native, "verified": choice != "vulkan", "failed": false});
    })?;
    Ok(installed_)
}

// ── Recovery ───────────────────────────────────────────────────────────────

/// Goes back to OpenGL without any download, so it also works offline.
fn revert(id: &str) -> Res<()> {
    let (p, all) = installed(id)?;
    let vulkan: Vec<String> = with_dependents(&all, |m| is(m, &[VULKAN])).iter().filter_map(|m| m["file"].as_str().map(String::from)).collect();
    mods::set_enabled(id, &vulkan, false)?;
    let back: Vec<String> = list(&p["renderer"]["disabled"]).iter().filter_map(|f| f.as_str().map(String::from)).collect();
    mods::set_enabled(id, &back, true)?;
    if p["renderer"]["native"] == true {
        game::set_options(id, &[("preferredGraphicsBackend".into(), "\"opengl\"".into())])?;
    }
    store::update_profile(id, |p| p["renderer"] = json!({"mode": if back.is_empty() { "default" } else { "opengl" }, "disabled": [], "native": p["renderer"]["native"], "verified": true, "failed": true}))?;
    Ok(())
}

/// The driver may have changed since Vulkan was chosen.
pub fn before_start(id: &str) -> Res<Option<String>> {
    let p = store::profile(id)?;
    if mode(&p) == "vulkan" && render::vulkan_level() < 102 {
        revert(id)?;
        return Ok(Some(format!("Vulkan is no longer available on this computer, so {} uses OpenGL again.", text(&p, "name")?)));
    }
    Ok(None)
}

/// Called when the game closed. Returns a message when the renderer was switched back.
pub fn after_exit(id: &str, crashed: bool, seconds: u64) -> Option<String> {
    let p = store::profile(id).ok()?;
    if mode(&p) != "vulkan" || p["renderer"]["verified"] == true {
        return None;
    }
    if !crashed && seconds < 15 {
        return None; // stopped before anything could be learned
    }
    if !crashed || seconds > 120 {
        store::update_profile(id, |p| p["renderer"]["verified"] = json!(true)).ok();
        return None;
    }
    revert(id).ok()?;
    Some("Minecraft crashed before Vulkan had worked once in this profile. The profile was switched back to OpenGL. You can try Vulkan again in QZI Boost.".into())
}

pub fn revert_now(id: &str) -> Res<Value> {
    store::ensure_stopped(id)?;
    packs::backup(id, "mods")?;
    revert(id)?;
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(id: &str, on: bool, deps: Value) -> Value {
        json!({"modId": id, "name": id, "file": format!("{id}.jar"), "enabled": on, "depends": deps})
    }

    #[test]
    fn renderers_never_run_together() {
        let sodium = [m("sodium", true, json!([])), m("lithium", true, json!([]))];
        let vulkan = [m(VULKAN, true, json!([]))];
        assert!(clash(&sodium, &vulkan).unwrap().starts_with("vulkanmod cannot"));
        assert!(clash(&vulkan, &sodium[..1]).unwrap().starts_with("sodium cannot"));
        assert!(clash(&vulkan, &sodium[1..]).is_none());
        assert!(clash(&[m("sodium", false, json!([]))], &vulkan).is_none());
    }

    #[test]
    fn dependents_are_disabled_too() {
        let all = [m("sodium", true, json!([])), m("addon", true, json!(["sodium"])), m("lithium", true, json!(["fabric-api"])), m("fabric-api", true, json!([]))];
        let l: Vec<_> = with_dependents(&all, |m| is(m, OPENGL_ONLY)).iter().map(|m| m["modId"].as_str().unwrap().to_string()).collect();
        assert_eq!(l, ["sodium", "addon"]);
    }
}
