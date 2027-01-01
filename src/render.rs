//! Chooses the graphics backend that draws the launcher window and falls back when one does not work.
//!
//! The interface is drawn by WebView2 through ANGLE, which can really render with Vulkan. This has nothing to do with how
//! Minecraft itself renders; that is chosen per profile in `graphics.rs`.

use crate::{Res, store, util::*};
use serde_json::{Value, json};
use std::{
    ffi::{CStr, c_char, c_void},
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

pub const PROBE_FLAG: &str = "--probe-vulkan";
pub const SAFE_FLAG: &str = "--safe-mode";
const NO_WINDOW: u32 = 0x0800_0000;

// ── Vulkan detection ───────────────────────────────────────────────────────

fn version(v: u32) -> String {
    format!("{}.{}.{}", (v >> 22) & 0x7f, (v >> 12) & 0x3ff, v & 0xfff)
}

/// Every vendor packs its driver version differently.
fn driver_version(vendor: u32, v: u32) -> String {
    match vendor {
        0x10de => format!("{}.{:02}", v >> 22, (v >> 14) & 0xff),
        0x8086 => format!("{}.{}", v >> 14, v & 0x3fff),
        _ => version(v),
    }
}

/// Asks the installed Vulkan loader for its graphics cards. `None` when Vulkan is missing or broken.
fn query_vulkan() -> Option<Value> {
    type Any = unsafe extern "system" fn();
    type GetProc = unsafe extern "system" fn(*mut c_void, *const c_char) -> Option<Any>;
    // SAFETY: layouts and signatures follow the Vulkan 1.0 headers. The property buffers are larger than the structures the
    // driver writes (824 and 520 bytes) and aligned to 8 bytes. The instance is destroyed before returning.
    unsafe {
        let lib = LoadLibraryW(wide("vulkan-1.dll").as_ptr());
        if lib.is_null() {
            return None;
        }
        let get: GetProc = std::mem::transmute(GetProcAddress(lib, c"vkGetInstanceProcAddr".as_ptr().cast())?);
        let mut loader = 1 << 22;
        if let Some(f) = get(std::ptr::null_mut(), c"vkEnumerateInstanceVersion".as_ptr()) {
            std::mem::transmute::<Any, unsafe extern "system" fn(*mut u32) -> i32>(f)(&mut loader);
        }
        #[repr(C)]
        struct App(i32, *const c_void, *const c_char, u32, *const c_char, u32, u32);
        #[repr(C)]
        struct Create(i32, *const c_void, u32, *const App, u32, *const c_void, u32, *const c_void);
        let name = c"QZI Launcher".as_ptr();
        let app = App(0, std::ptr::null(), name, 1, name, 1, 1 << 22);
        let info = Create(1, std::ptr::null(), 0, &app, 0, std::ptr::null(), 0, std::ptr::null());
        let mut instance = std::ptr::null_mut();
        let create: unsafe extern "system" fn(*const Create, *const c_void, *mut *mut c_void) -> i32 = std::mem::transmute(get(std::ptr::null_mut(), c"vkCreateInstance".as_ptr())?);
        if create(&info, std::ptr::null(), &mut instance) != 0 {
            return None;
        }
        let list_gpus: unsafe extern "system" fn(*mut c_void, *mut u32, *mut *mut c_void) -> i32 = std::mem::transmute(get(instance, c"vkEnumeratePhysicalDevices".as_ptr())?);
        let props: unsafe extern "system" fn(*mut c_void, *mut u64) = std::mem::transmute(get(instance, c"vkGetPhysicalDeviceProperties".as_ptr())?);
        let memory: unsafe extern "system" fn(*mut c_void, *mut u64) = std::mem::transmute(get(instance, c"vkGetPhysicalDeviceMemoryProperties".as_ptr())?);
        let mut devices = [std::ptr::null_mut(); 16];
        let mut n = 16;
        list_gpus(instance, &mut n, devices.as_mut_ptr());
        let mut gpus = Vec::new();
        for d in &devices[..n.min(16) as usize] {
            let (mut p, mut m) = ([0u64; 256], [0u64; 128]);
            props(*d, p.as_mut_ptr());
            memory(*d, m.as_mut_ptr());
            let (p32, m32) = (p.as_ptr().cast::<u32>(), m.as_ptr().cast::<u32>());
            let (api, driver, vendor, kind) = (*p32, *p32.add(1), *p32.add(2), *p32.add(4));
            // Heaps start at byte 264: size as u64, then flags. Flag 1 means the memory of the card itself.
            let heaps = (0..(*m32.add(65)).min(16) as usize).filter(|i| m[33 + i * 2 + 1] as u32 & 1 != 0).map(|i| m[33 + i * 2]);
            let vram: u64 = heaps.sum();
            let kind = ["Other", "Integrated", "Dedicated", "Virtual", "Software"].get(kind as usize).copied().unwrap_or("Other");
            let minor = ((api >> 22) & 0x7f) * 100 + ((api >> 12) & 0x3ff);
            gpus.push(json!({
                "name": CStr::from_ptr(p32.add(5).cast()).to_string_lossy(), "api": version(api), "minor": minor,
                "driver": driver_version(vendor, driver), "type": kind,
                "vram": vram
            }));
        }
        if let Some(f) = get(instance, c"vkDestroyInstance".as_ptr()) {
            std::mem::transmute::<Any, unsafe extern "system" fn(*mut c_void, *const c_void)>(f)(instance, std::ptr::null());
        }
        gpus.sort_by_key(|g| g["type"] != "Dedicated");
        Some(json!({"loader": version(loader), "gpus": gpus}))
    }
}

pub fn probe_main() {
    use std::io::Write;
    let v = query_vulkan().unwrap_or_else(|| json!({"loader": "", "gpus": []}));
    std::io::stdout().write_all(v.to_string().as_bytes()).ok();
}

/// A broken driver can crash whoever loads it, so the question is asked in a separate process.
fn probe_apart() -> Value {
    let none = json!({"loader": "", "gpus": []});
    if cfg!(test) {
        return query_vulkan().unwrap_or(none);
    }
    let run = || -> Res<Value> {
        let mut c = Command::new(std::env::current_exe()?).arg(PROBE_FLAG).stdout(Stdio::piped()).stderr(Stdio::null()).stdin(Stdio::null()).creation_flags(NO_WINDOW).spawn()?;
        let start = Instant::now();
        while c.try_wait()?.is_none() {
            if start.elapsed() > Duration::from_secs(8) {
                c.kill().ok();
                return Err("no answer".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(serde_json::from_slice(&c.wait_with_output()?.stdout)?)
    };
    run().unwrap_or(none)
}

/// Graphics card and driver. A change of either makes earlier results worthless.
fn adapter() -> &'static (String, String, u64) {
    static A: OnceLock<(String, String, u64)> = OnceLock::new();
    A.get_or_init(crate::system::adapter)
}

static STATE: Mutex<Option<Value>> = Mutex::new(None);

fn file() -> std::path::PathBuf {
    store::HOME.join("render.json")
}

/// What is known about this computer: Vulkan devices, failed backends and an unfinished start.
fn state() -> Value {
    let mut s = STATE.lock().unwrap();
    s.get_or_insert_with(|| {
        let key = format!("{}|{}", adapter().0, adapter().1);
        let saved = store::read_json(&file()).unwrap_or_default();
        if saved["key"] == key.as_str() {
            return saved;
        }
        let v = json!({"key": key, "vulkan": probe_apart(), "failed": [], "starting": ""});
        store::write_json(&file(), &v).ok();
        v
    })
    .clone()
}

fn change(f: impl FnOnce(&mut Value)) {
    let mut v = state();
    f(&mut v);
    store::write_json(&file(), &v).ok();
    *STATE.lock().unwrap() = Some(v);
}

/// The best Vulkan device: `(name, 102 for Vulkan 1.2, …)`.
pub fn vulkan() -> Value {
    state()["vulkan"].clone()
}

pub fn vulkan_level() -> u64 {
    list(&vulkan()["gpus"]).iter().filter(|g| g["type"] != "Software").filter_map(|g| g["minor"].as_u64()).max().unwrap_or(0)
}

// ── Backends ───────────────────────────────────────────────────────────────

/// The wanted backend first, then what is tried when it does not work. ANGLE's OpenGL mode is not offered: WebView2 answers
/// it by drawing in software.
fn pick(wanted: &str, vulkan_ok: bool, failed: &[&str]) -> &'static str {
    let chain: &[&str] = match wanted {
        "software" => &["software"],
        "d3d11" => &["d3d11", "software"],
        "vulkan" => &["vulkan", "d3d11", "software"],
        // Chromium hands frames to Windows (DirectComposition) only with Direct3D 11. With Vulkan every frame is copied.
        _ => &["d3d11", "vulkan", "software"],
    };
    chain.iter().find(|b| (**b != "vulkan" || vulkan_ok) && !failed.contains(b)).map_or("software", |b| match *b {
        "vulkan" => "vulkan",
        "d3d11" => "d3d11",
        _ => "software",
    })
}

struct Active {
    backend: &'static str,
    note: String,
    safe: bool,
    vsync: bool,
    confirmed: String,
}

static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);

/// Called once before the window content is created. Returns the browser arguments for the chosen backend.
pub fn begin(safe: bool) -> String {
    let s = store::settings();
    let mut note = String::new();
    let crashed = state()["starting"].as_str().unwrap_or("").to_string();
    if !crashed.is_empty() {
        // The last start never drew a frame, so its backend is not tried again until the driver changes.
        change(|v| v["failed"].as_array_mut().unwrap().push(json!(crashed)));
        note = format!("{} did not work at the last start, so the launcher now uses another renderer.", title(&crashed));
    }
    let st = state();
    let failed: Vec<&str> = list(&st["failed"]).iter().filter_map(Value::as_str).collect();
    let wanted = if safe { "software" } else { s["renderer"].as_str().unwrap_or("auto") };
    let backend = pick(wanted, vulkan_level() >= 101, &failed);
    let vsync = s["vsync"] != false || safe;
    change(|v| v["starting"] = json!(if backend == "software" { "" } else { backend }));
    *ACTIVE.lock().unwrap() = Some(Active { backend, note, safe, vsync, confirmed: String::new() });
    arguments(backend, vsync)
}

fn title(backend: &str) -> &str {
    match backend {
        "vulkan" => "Vulkan",
        "d3d11" => "Direct3D 11",
        _ => "Software rendering",
    }
}

fn arguments(backend: &str, vsync: bool) -> String {
    // The first part is what wry uses by default; setting own arguments replaces it.
    let mut a = String::from("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection");
    a += match backend {
        "vulkan" => " --use-angle=vulkan",
        "software" => " --use-angle=d3d11-warp --disable-gpu-rasterization",
        _ => " --use-angle=d3d11",
    };
    if !vsync {
        // Frames still follow the monitor's rate. Without that limit the window drew 5000 frames a second and used 2.5 cores.
        a += " --disable-gpu-vsync";
    }
    a
}

/// The interface reports which driver really draws it. A backend that silently became another one counts as failed.
pub fn confirm(renderer: &str) -> Value {
    let mut g = ACTIVE.lock().unwrap();
    let Some(a) = g.as_mut() else { return json!({"note": "", "backend": real(renderer)}) };
    a.confirmed = renderer.chars().take(300).collect();
    let got = real(renderer);
    let (backend, mut note, safe) = (a.backend, std::mem::take(&mut a.note), a.safe);
    drop(g);
    change(|v| {
        v["starting"] = json!("");
        if backend == "vulkan" && got != "vulkan" && !renderer.is_empty() {
            v["failed"].as_array_mut().unwrap().push(json!("vulkan"));
            note = format!("Vulkan was requested, but this computer draws the interface with {}.", title(got));
        }
    });
    json!({"note": note, "backend": got, "safe": safe})
}

fn real(renderer: &str) -> &'static str {
    let r = renderer.to_lowercase();
    if ["swiftshader", "basic render", "llvmpipe", "warp"].iter().any(|s| r.contains(s)) {
        "software"
    } else if r.contains("vulkan") {
        "vulkan"
    } else if r.contains("direct3d") || r.contains("d3d11") {
        "d3d11"
    } else if r.contains("opengl") {
        "opengl"
    } else {
        "software"
    }
}

/// True when the window content never reported a drawn frame. Marks the backend as failed, so a restart uses the next one.
pub fn give_up() -> bool {
    let g = ACTIVE.lock().unwrap();
    let stuck = g.as_ref().filter(|a| a.confirmed.is_empty() && a.backend != "software").is_some();
    drop(g);
    stuck
}

/// A normal exit before the first frame is not a failure.
pub fn end() {
    if state()["starting"] != "" {
        change(|v| v["starting"] = json!(""));
    }
}

pub fn info() -> Value {
    let st = state();
    let g = ACTIVE.lock().unwrap();
    let a = adapter();
    let s = store::settings();
    let (backend, renderer, safe, vsync) = g.as_ref().map_or(("", "", false, true), |a| (a.backend, a.confirmed.as_str(), a.safe, a.vsync));
    let failed: Vec<&str> = list(&st["failed"]).iter().filter_map(Value::as_str).collect();
    let next = pick(s["renderer"].as_str().unwrap_or("auto"), list(&st["vulkan"]["gpus"]).iter().any(|g| g["type"] != "Software" && g["minor"].as_u64() >= Some(101)), &failed);
    json!({"chosen": backend, "backend": if renderer.is_empty() { backend } else { real(renderer) }, "renderer": renderer, "vulkan": st["vulkan"], "failed": failed, "gpu": a.0, "driver": a.1, "vram": a.2,
        "safe": safe, "restart": !safe && !backend.is_empty() && (next != backend || (s["vsync"] != false) != vsync)})
}

/// Forgets earlier failures and looks at the graphics driver again.
pub fn retry() -> Value {
    change(|v| {
        v["failed"] = json!([]);
        v["vulkan"] = probe_apart();
    });
    info()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falls_back_in_order() {
        assert_eq!(pick("auto", true, &[]), "d3d11");
        assert_eq!(pick("auto", true, &["d3d11"]), "vulkan");
        assert_eq!(pick("vulkan", true, &[]), "vulkan");
        assert_eq!(pick("auto", false, &[]), "d3d11");
        assert_eq!(pick("vulkan", true, &["vulkan"]), "d3d11");
        assert_eq!(pick("vulkan", true, &["vulkan", "d3d11"]), "software");
        assert_eq!(pick("d3d11", true, &[]), "d3d11");
        assert_eq!(pick("software", true, &[]), "software");
    }

    #[test]
    fn names_the_real_renderer() {
        assert_eq!(real("ANGLE (NVIDIA, Vulkan 1.3.280 (NVIDIA GeForce GTX 960 (0x00001401)), NVIDIA-560.94)"), "vulkan");
        assert_eq!(real("ANGLE (NVIDIA, NVIDIA GeForce GTX 960 (0x00001401) Direct3D11 vs_5_0 ps_5_0, D3D11)"), "d3d11");
        // Software renderers must never be shown as Vulkan, although SwiftShader calls itself that.
        assert_eq!(real("ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device (Subzero)), SwiftShader driver)"), "software");
        assert_eq!(real("ANGLE (Microsoft, Microsoft Basic Render Driver Direct3D11 vs_5_0 ps_5_0)"), "software");
    }

    #[test]
    fn driver_versions() {
        assert_eq!(driver_version(0x10de, (560 << 22) | (94 << 14)), "560.94");
        assert_eq!(version((1 << 22) | (3 << 12) | 280), "1.3.280");
    }
}
