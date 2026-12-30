//! Live measurements for the QZI Performance page. Nothing runs unless the page asks for a sample.

use crate::{Res, game, store, util::*};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, FILETIME},
    Storage::FileSystem::GetDiskFreeSpaceExW,
    System::{
        Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
        Performance::{PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW},
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX},
        Threading::{GetProcessTimes, GetSystemTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    },
};

#[derive(Default)]
struct State {
    /// Windows performance query and its counters: GPU engines, GPU memory. Handles are kept as numbers, because pointers are not `Send`.
    query: usize,
    counters: [usize; 2],
    system: (u64, u64),
    cpu: HashMap<u32, u64>,
    at: Option<Instant>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn ticks(t: FILETIME) -> u64 {
    (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64
}

fn processes() -> Vec<(u32, u32, String)> {
    let mut out = Vec::new();
    // SAFETY: the entry is valid once dwSize is set; the snapshot is closed afterwards.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e);
        while ok != 0 {
            let end = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
            out.push((e.th32ProcessID, e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..end]).to_lowercase()));
            ok = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    out
}

/// CPU time in 100 ns steps and private memory in bytes
fn usage(pid: u32) -> Option<(u64, u64)> {
    // SAFETY: all structures are plain data that Windows fills; the handle is closed.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let [mut a, mut b, mut k, mut u]: [FILETIME; 4] = std::mem::zeroed();
        let mut m: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        let ok = GetProcessTimes(h, &mut a, &mut b, &mut k, &mut u) != 0 && GetProcessMemoryInfo(h, (&raw mut m).cast::<PROCESS_MEMORY_COUNTERS>(), size_of_val(&m) as u32) != 0;
        CloseHandle(h);
        ok.then(|| (ticks(k) + ticks(u), m.PrivateUsage as u64))
    }
}

fn counter(c: usize) -> Vec<(String, f64)> {
    let (mut bytes, mut n) = (0, 0);
    // SAFETY: the first call only asks for the size; the buffer is 8-byte aligned and at least that large, and the names
    // it points to live inside the same buffer.
    unsafe {
        PdhGetFormattedCounterArrayW(c as _, PDH_FMT_DOUBLE, &mut bytes, &mut n, std::ptr::null_mut());
        if bytes == 0 {
            return Vec::new();
        }
        let mut buf = vec![0u64; bytes as usize / 8 + 1];
        let p = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        if PdhGetFormattedCounterArrayW(c as _, PDH_FMT_DOUBLE, &mut bytes, &mut n, p) != 0 {
            return Vec::new();
        }
        std::slice::from_raw_parts(p, n as usize)
            .iter()
            .map(|i| {
                let len = (0..).take_while(|k| *i.szName.add(*k) != 0).count();
                (String::from_utf16_lossy(std::slice::from_raw_parts(i.szName, len)), i.FmtValue.Anonymous.doubleValue)
            })
            .collect()
    }
}

/// Load per kind of engine; like Task Manager, the busiest kind counts. Names look like `pid_12_luid_…_engtype_3D`.
fn gpu_load(engines: &[(String, f64)], pids: Option<&HashSet<u32>>) -> f64 {
    let mut kinds: HashMap<&str, f64> = HashMap::new();
    for (name, v) in engines {
        let pid = name.strip_prefix("pid_").and_then(|r| r.split('_').next()).and_then(|p| p.parse::<u32>().ok()).unwrap_or(0);
        if pids.is_none_or(|p| p.contains(&pid)) {
            *kinds.entry(name.split("engtype_").nth(1).unwrap_or("")).or_default() += v;
        }
    }
    kinds.values().fold(0.0, |a: f64, b| a.max(*b)).min(100.0)
}

pub fn sample() -> Res<Value> {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = g.get_or_insert_with(|| {
        let mut s = State::default();
        // SAFETY: handles are written by Windows and closed in `stop`.
        unsafe {
            let mut q = std::ptr::null_mut();
            if PdhOpenQueryW(std::ptr::null(), 0, &mut q) == 0 {
                s.query = q as usize;
                for (i, path) in [r"\GPU Engine(*)\Utilization Percentage", r"\GPU Adapter Memory(*)\Dedicated Usage"].iter().enumerate() {
                    let mut c = std::ptr::null_mut();
                    if PdhAddEnglishCounterW(q, wide(path).as_ptr(), 0, &mut c) == 0 {
                        s.counters[i] = c as usize;
                    }
                }
            }
        }
        s
    });
    // SAFETY: plain output structures; the query handle belongs to this state.
    let (idle, total) = unsafe {
        if s.query != 0 {
            PdhCollectQueryData(s.query as _);
        }
        let [mut i, mut k, mut u]: [FILETIME; 3] = std::mem::zeroed();
        GetSystemTimes(&mut i, &mut k, &mut u);
        (ticks(i), ticks(k) + ticks(u))
    };
    let first = s.at.is_none();
    let secs = s.at.replace(Instant::now()).map_or(1.0, |t| t.elapsed().as_secs_f64()).max(0.05);
    let (di, dt) = (idle.saturating_sub(s.system.0), total.saturating_sub(s.system.1).max(1));
    s.system = (idle, total);
    let cpu = if first { 0.0 } else { (1.0 - di as f64 / dt as f64).clamp(0.0, 1.0) * 100.0 };

    let all = processes();
    let me = std::process::id();
    let mut ours = HashSet::from([me]);
    for _ in 0..3 {
        ours.extend(all.iter().filter(|p| p.2 == "msedgewebview2.exe" && ours.contains(&p.1)).map(|p| p.0).collect::<Vec<_>>());
    }
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
    let before = std::mem::take(&mut s.cpu);
    let mut group = |pids: &HashSet<u32>| {
        let (mut load, mut mem) = (0.0, 0);
        for pid in pids {
            let Some((t, m)) = usage(*pid) else { continue };
            mem += m;
            load += before.get(pid).map_or(0.0, |b| t.saturating_sub(*b) as f64 / 1e7 / secs / threads * 100.0);
            s.cpu.insert(*pid, t);
        }
        (load, mem)
    };
    let (cpu_ui, ram_ui) = group(&ours);
    let games: HashSet<u32> = game::pids().into_iter().collect();
    let (cpu_game, ram_game) = group(&games);
    let engines = if s.counters[0] != 0 { counter(s.counters[0]) } else { Vec::new() };
    let vram: f64 = if s.counters[1] != 0 { counter(s.counters[1]).iter().map(|c| c.1).sum() } else { 0.0 };
    let (mut free, mut disk) = (0, 0);
    // The data folder may not exist before the first profile; the drive is what counts.
    let dir = store::DATA.ancestors().find(|p| p.is_dir()).unwrap_or(&store::DATA);
    // SAFETY: the path is a null-terminated string and both numbers outlive the call.
    unsafe { GetDiskFreeSpaceExW(wide(&dir.to_string_lossy()).as_ptr(), &mut free, &mut disk, std::ptr::null_mut()) };
    let (ram_total, ram_free) = crate::system::memory();
    Ok(json!({
        "cpu": cpu, "ram": (ram_total - ram_free) << 20, "ramTotal": ram_total << 20, "gpu": if engines.is_empty() { Value::Null } else { json!(gpu_load(&engines, None)) }, "vram": vram,
        "launcher": {"cpu": cpu_ui, "ram": ram_ui, "gpu": gpu_load(&engines, Some(&ours))},
        "game": if games.is_empty() { Value::Null } else { json!({"cpu": cpu_game, "ram": ram_game, "gpu": gpu_load(&engines, Some(&games))}) },
        "diskFree": free, "diskTotal": disk
    }))
}

pub fn stop() -> Value {
    if let Some(s) = STATE.lock().unwrap_or_else(|e| e.into_inner()).take().filter(|s| s.query != 0) {
        // SAFETY: closes the query opened in `sample`, which also frees its counters.
        unsafe { PdhCloseQuery(s.query as _) };
    }
    Value::Null
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busiest_engine_counts() {
        let e = |n: &str, v: f64| (n.to_string(), v);
        let l = [e("pid_1_luid_0_phys_0_eng_0_engtype_3D", 30.0), e("pid_2_luid_0_phys_0_eng_0_engtype_3D", 20.0), e("pid_1_luid_0_phys_0_eng_1_engtype_Copy", 10.0)];
        assert_eq!(gpu_load(&l, None), 50.0);
        assert_eq!(gpu_load(&l, Some(&HashSet::from([1]))), 30.0);
    }

    #[test]
    fn measures_this_computer() {
        sample().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(150));
        let v = sample().unwrap();
        assert!(v["ram"].as_u64().unwrap() > 0 && v["launcher"]["ram"].as_u64().unwrap() > 0 && v["diskTotal"].as_u64().unwrap() > 0, "{v}");
        stop();
    }
}
