//! Reads the files of a profile ahead of time, which matters most on hard disks.

use crate::{game, store, util::*};
use serde_json::json;
use std::{
    collections::HashMap,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Media::Audio::{IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, eMultimedia, eRender},
        System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
    },
    core::Interface,
};

/// Reads the last played profile soon after the launcher opened.
pub fn run() {
    thread::sleep(Duration::from_secs(2));
    if let Some(id) = last_played()
        && game::pids().is_empty()
    {
        warm(&id);
    }
}

fn last_played() -> Option<String> {
    let p = store::profiles().into_iter().filter(|p| p["installed"] == true).max_by_key(|p| p["lastPlayed"].as_u64())?;
    (p["lastPlayed"].as_u64()? > 0).then(|| p["id"].as_str().map(Into::into))?
}

static WARMED: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Default::default);

/// Remembers what the last start needed.
pub fn remember(id: &str, java: &Path, classpath: &[PathBuf]) {
    let home = java.ancestors().nth(2).unwrap_or(java);
    let mut l: Vec<PathBuf> = ["lib/modules", "bin/server/jvm.dll", "lib/rt.jar"].iter().map(|f| home.join(f)).filter(|f| f.exists()).collect();
    l.extend_from_slice(classpath);
    if let Ok(dir) = store::profile_dir(id)
        && store::read_json(&dir.join("start.json")).is_none_or(|old| old != json!(l))
    {
        store::write_json(&dir.join("start.json"), &json!(l)).ok();
    }
}

/// Reads the files once from beginning to end, so Windows keeps them in memory. A hard disk is many times faster
/// this way than when the game picks thousands of small pieces.
pub fn warm(id: &str) -> usize {
    if WARMED.lock().unwrap().insert(id.into(), Instant::now()).is_some_and(|t| t.elapsed().as_secs() < 600) {
        return 0;
    }
    let (Ok(dir), Ok(game)) = (store::profile_dir(id), store::game_dir(id)) else { return 0 };
    let mut files: Vec<PathBuf> = list(&store::read_json(&dir.join("start.json")).unwrap_or_default()).iter().filter_map(|f| f.as_str().map(Into::into)).collect();
    let mut mods = Vec::new();
    // Fabric and Quilt keep the translated game and the jars inside of mods in their own folder.
    for d in [".fabric", ".quilt", "mods"] {
        jars(&game.join(d), &mut mods);
    }
    mods.sort();
    files.extend(mods);
    // Never more than a quarter of the free memory.
    let mut left = (crate::system::memory().1 << 20) as usize / 4;
    let (mut buf, mut done) = (vec![0u8; 1 << 20], 0);
    for f in files {
        let Ok(mut f) = File::open(f) else { continue };
        while let Ok(n @ 1..) = f.read(&mut buf) {
            done += n;
            left = left.saturating_sub(n);
            if left == 0 {
                return done;
            }
        }
    }
    done
}

/// All jar files below a folder.
fn jars(dir: &Path, out: &mut Vec<PathBuf>) {
    for f in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = f.path();
        if f.file_type().is_ok_and(|t| t.is_dir()) {
            jars(&p, out);
        } else if p.extension().is_some_and(|e| e == "jar") {
            out.push(p);
        }
    }
}

// ── Sound left off by the first 1.1.0 ──────────────────────────────────────

/// That build muted a game it kept in the background, and Windows remembers the mute switch for each program.
fn mark() -> PathBuf {
    store::HOME.join("muted")
}

fn unmute(pid: u32) -> windows::core::Result<bool> {
    let mut any = false;
    // SAFETY: COM is started on this thread first; every interface is released when it is dropped.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let m: IAudioSessionManager2 = all.GetDefaultAudioEndpoint(eRender, eMultimedia)?.Activate(CLSCTX_ALL, None)?;
        let list = m.GetSessionEnumerator()?;
        for i in 0..list.GetCount()? {
            let c = list.GetSession(i)?.cast::<IAudioSessionControl2>()?;
            if c.GetProcessId().unwrap_or(0) == pid {
                c.cast::<ISimpleAudioVolume>()?.SetMute(false, std::ptr::null())?;
                any = true;
            }
        }
    }
    Ok(any)
}

/// The sound session appears while the game loads.
pub fn restore_sound(pid: u32) {
    if mark().exists() {
        thread::spawn(move || {
            for _ in 0..180 {
                thread::sleep(Duration::from_secs(1));
                if unmute(pid).unwrap_or(false) {
                    fs::remove_file(mark()).ok();
                    return;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_jars_in_subfolders() {
        let d = std::env::temp_dir().join(format!("qzi-jars-{}", std::process::id()));
        fs::create_dir_all(d.join("a/b")).unwrap();
        for f in ["x.jar", "a/b/y.jar", "a/z.txt"] {
            fs::write(d.join(f), "1").unwrap();
        }
        let mut out = Vec::new();
        jars(&d, &mut out);
        fs::remove_dir_all(&d).unwrap();
        assert_eq!(out.len(), 2);
    }
}
