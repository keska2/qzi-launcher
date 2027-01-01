//! The QZI icon in front of the names of players who use this launcher. It is part of the launcher, not a mod: a small
//! Java agent (folder `ingame`) is started together with Minecraft and asks a list of who is playing.

use crate::{Res, auth, store};
use std::{fs, path::Path};

/// Knows only shortened hashes of Minecraft ids. The source is in the folder `online`.
const ONLINE: &str = "https://qzi-online.qzi-launcher.workers.dev/";

/// Fixed names: the agent finds itself by its file name.
const FILES: [(&str, &[u8]); 3] = [
    ("qzi-ingame.jar", include_bytes!("../ingame/qzi-ingame.jar")),
    ("assets/qzi/font/icon.json", include_bytes!("../ingame/assets/qzi/font/icon.json")),
    ("assets/qzi/textures/font/icon.png", include_bytes!("../ingame/assets/qzi/textures/font/icon.png")),
];

/// The agent knows the names inside these versions only.
pub fn fits(mc: &str, loader: &str) -> bool {
    mc == "1.21.11" && ["fabric", "vanilla"].contains(&loader)
}

/// Java arguments for the next start, empty when the icon cannot or should not be shown.
pub fn args(mc: &str, loader: &str, uuid: &str) -> Vec<String> {
    #[cfg(test)]
    if crate::game::EXTRA.lock().unwrap().iter().any(|a| a == "-Dqzi.off") {
        return vec![];
    }
    if ONLINE.is_empty() || store::settings()["badge"] != true || !fits(mc, loader) {
        return vec![];
    }
    // Minecraft starts without the icon rather than not at all.
    build(&store::shared().join("ingame"), &store::HOME.join("badge.key"), ONLINE, mc, loader, uuid).unwrap_or_default()
}

fn build(dir: &Path, key: &Path, server: &str, mc: &str, loader: &str, uuid: &str) -> Res<Vec<String>> {
    for (name, data) in FILES {
        let to = dir.join(name);
        if fs::read(&to).ok().as_deref() != Some(data) {
            fs::create_dir_all(to.parent().unwrap())?;
            fs::write(to, data)?;
        }
    }
    Ok(vec![
        format!("-javaagent:{}", dir.join(FILES[0].0).display()),
        format!("-Dqzi.names={mc} {loader}"),
        format!("-Dqzi.assets={}", dir.join("assets").display()),
        format!("-Dqzi.online={server}"),
        format!("-Dqzi.id={}", dashed(uuid).ok_or("no Minecraft id")?),
        format!("-Dqzi.key={}", secret(key)?),
    ])
}

/// Only who has it can change the entry of this player while the game runs.
fn secret(file: &Path) -> Res<String> {
    let good = |s: &str| s.len() == 16 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if let Ok(s) = fs::read_to_string(file)
        && good(&s)
    {
        return Ok(s);
    }
    let s: String = auth::random()?[..8].iter().map(|b| format!("{b:02x}")).collect();
    fs::write(file, &s)?;
    Ok(s)
}

fn dashed(uuid: &str) -> Option<String> {
    let h: String = uuid.chars().filter(|c| *c != '-').collect::<String>().to_lowercase();
    (h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_the_agent_only_where_it_fits() {
        assert!(fits("1.21.11", "fabric") && fits("1.21.11", "vanilla") && !fits("1.21.11", "neoforge") && !fits("1.21.1", "fabric"));
        let d = std::env::temp_dir().join(format!("qzi-badge-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let make = |id: &str| build(&d.join("in game"), &d.join("k"), "https://x/", "1.21.11", "fabric", id);
        let a = make("11111111222233334444555555555555").unwrap();
        assert!(a.contains(&"-Dqzi.id=11111111-2222-3333-4444-555555555555".to_string()) && a.contains(&"-Dqzi.names=1.21.11 fabric".to_string()));
        assert_eq!(a, make("11111111-2222-3333-4444-555555555555").unwrap());
        assert!(d.join("in game/assets/qzi/font/icon.json").exists() && d.join("in game/qzi-ingame.jar").exists());
        assert!(make("x").is_err());
        fs::remove_dir_all(&d).unwrap();
    }
}
