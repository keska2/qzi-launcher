#![windows_subsystem = "windows"]

#![recursion_limit = "256"] // for the long list of default settings

mod auth;
mod badge;
mod content;
mod diag;
mod discord;
mod game;
mod graphics;
mod launchers;
mod mods;
mod net;
mod packs;
mod perf;
mod ready;
mod release;
mod render;
mod servers;
mod store;
mod system;
mod tune;
mod util;

use serde_json::{Value, json};
use std::{borrow::Cow, fs, path::PathBuf, sync::{Mutex, OnceLock}, thread};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    platform::windows::WindowBuilderExtWindows,
    window::{Icon, ResizeDirection, Window, WindowBuilder},
};
use wry::{
    DragDropEvent, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows,
    http::{Request, Response},
};

pub type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

enum Msg {
    Script(String),
    Window(String),
}

static PROXY: OnceLock<EventLoopProxy<Msg>> = OnceLock::new();

/// Kept for a moment, because the interface may still be closed when the game crashes.
static CRASH: Mutex<Option<(u64, Value)>> = Mutex::new(None);

fn send(m: Msg) {
    if let Some(p) = PROXY.get() {
        p.send_event(m).ok();
    }
}

/// Tells the interface that something changed.
pub fn emit(event: &str, data: Value) {
    #[cfg(test)]
    tests::EVENTS.lock().unwrap().push(json!([event, data]));
    if event == "crash" {
        *CRASH.lock().unwrap() = Some((util::now(), data.clone()));
    }
    if PROXY.get().is_some() {
        send(Msg::Script(format!("QZI.event({},{})", json!(event), script_safe(&data))));
    }
}

pub fn window_event(name: &str) {
    send(Msg::Window(name.into()));
}

/// JSON allows two characters that older script parsers treat as line breaks.
fn script_safe(v: &Value) -> String {
    v.to_string().replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

fn main() {
    let flag = |f: &str| std::env::args().any(|a| a == f);
    if flag(render::PROBE_FLAG) {
        return render::probe_main();
    }
    if discord::open_link() {
        return;
    }
    let args = render::begin(flag(render::SAFE_FLAG));
    net::apply_limits(&store::settings());
    let event_loop = EventLoopBuilder::<Msg>::with_user_event().build();
    PROXY.set(event_loop.create_proxy()).ok();
    let icon = Icon::from_rgba(include_bytes!("../assets/icon-64.rgba").to_vec(), 64, 64).ok();
    let window = WindowBuilder::new()
        .with_title("QZI Launcher")
        .with_inner_size(LogicalSize::new(1240.0, 780.0))
        .with_min_inner_size(LogicalSize::new(880.0, 580.0))
        .with_decorations(false)
        .with_undecorated_shadow(true)
        .with_window_icon(icon)
        .build(&event_loop)
        .expect("could not create the window");
    // Browser data stays inside the launcher folder.
    let mut context = WebContext::new(Some(store::HOME.join("webview")));
    // After a restart the previous browser process may need a moment to let go of its folder.
    let begun = std::time::Instant::now();
    let first = loop {
        match create_view(&window, &mut context, &args) {
            Err(_) if begun.elapsed().as_secs() < 6 => thread::sleep(std::time::Duration::from_millis(300)),
            r => break r,
        }
    };
    let mut view = match first {
        Ok(v) => Some(v),
        Err(e) => {
            rfd::MessageDialog::new()
                .set_title("QZI Launcher")
                .set_description(format!("The Microsoft Edge WebView2 Runtime is missing or damaged. Install it from microsoft.com/edge/webview2 and start the launcher again.\n\n{e}"))
                .show();
            return;
        }
    };
    thread::spawn(system::background);
    // Signing in takes several requests. Done now, Play does not have to wait for them.
    thread::spawn(|| {
        thread::sleep(std::time::Duration::from_millis(1500));
        auth::session().ok();
    });
    discord::apply(&store::settings());
    thread::spawn(discord::run);
    thread::spawn(ready::run);
    // A backend that shows nothing at all is replaced without the user having to do anything.
    thread::spawn(|| {
        thread::sleep(std::time::Duration::from_secs(30));
        if render::give_up() {
            window_event("restart.failed");
        }
    });
    let mut maximized = window.is_maximized();
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                render::end();
                *flow = ControlFlow::Exit;
            }
            Event::WindowEvent { event: WindowEvent::Resized(_), .. } => {
                // Dragging an edge sends this for every pixel.
                if window.is_maximized() != maximized
                    && let Some(v) = &view
                {
                    maximized = !maximized;
                    v.evaluate_script(&format!("window.QZI&&QZI.event('maximized',{maximized})")).ok();
                }
            }
            Event::UserEvent(Msg::Script(s)) => {
                if let Some(v) = &view {
                    v.evaluate_script(&s).ok();
                }
            }
            Event::UserEvent(Msg::Window(name)) => match name.as_str() {
                "drag" => drop(window.drag_window()),
                "minimize" => window.set_minimized(true),
                "show" if view.is_some() => {
                    window.set_minimized(false);
                    window.set_focus();
                }
                "maximize" => window.set_maximized(!window.is_maximized()),
                "close" | "quit" => {
                    render::end();
                    *flow = ControlFlow::Exit;
                }
                // "failed" keeps the mark of an unfinished start, so the next one uses another backend.
                "restart" | "restart.safe" | "restart.failed" => {
                    if name != "restart.failed" {
                        render::end();
                    }
                    if let Ok(exe) = std::env::current_exe() {
                        std::process::Command::new(exe).args((name == "restart.safe").then_some(render::SAFE_FLAG)).spawn().ok();
                    }
                    view = None;
                    *flow = ControlFlow::Exit;
                }
                "launched" => match store::settings()["onLaunch"].as_str() {
                    Some("minimize") => window.set_minimized(true),
                    // Closes the whole interface and frees its memory. A small process stays to track playtime and crashes.
                    Some("close") => {
                        window.set_visible(false);
                        view = None;
                    }
                    _ => {}
                },
                "closed" => {
                    let reopen = store::settings()["reopen"] == true;
                    if view.is_none() {
                        if !reopen {
                            *flow = ControlFlow::Exit;
                            return;
                        }
                        view = create_view(&window, &mut context, &args).ok();
                        maximized = false; // the new page has to be told again
                        window.set_visible(true);
                    }
                    if reopen {
                        window.set_minimized(false);
                        window.set_focus();
                    }
                }
                edge => {
                    let dir = match edge {
                        "n" => ResizeDirection::North,
                        "s" => ResizeDirection::South,
                        "e" => ResizeDirection::East,
                        "w" => ResizeDirection::West,
                        "ne" => ResizeDirection::NorthEast,
                        "nw" => ResizeDirection::NorthWest,
                        "se" => ResizeDirection::SouthEast,
                        "sw" => ResizeDirection::SouthWest,
                        _ => return,
                    };
                    window.drag_resize_window(dir).ok();
                }
            },
            _ => {}
        }
    });
}

fn create_view(window: &Window, context: &mut WebContext, args: &str) -> wry::Result<WebView> {
    let light = store::settings()["theme"] == "light";
    WebViewBuilder::new_with_web_context(context)
        .with_additional_browser_args(args)
        .with_asynchronous_custom_protocol("qzi".into(), |_, req, responder| {
            thread::spawn(move || responder.respond(serve(&req)));
        })
        .with_url("qzi://localhost/")
        .with_background_color(if light { (238, 238, 238, 255) } else { (9, 9, 9, 255) })
        .with_ipc_handler(|req| handle_ipc(req.body()))
        // The interface never leaves its own page; links open in the normal browser.
        .with_navigation_handler(|url| url.starts_with("http://qzi.localhost") || url.starts_with("https://qzi.localhost") || url.starts_with("qzi://localhost"))
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_drag_drop_handler(|e| {
            match e {
                DragDropEvent::Enter { .. } => emit("drag", json!(true)),
                DragDropEvent::Leave => emit("drag", json!(false)),
                DragDropEvent::Drop { paths, .. } => emit("drop", json!(paths)),
                _ => {}
            }
            true
        })
        .with_devtools(cfg!(debug_assertions))
        .with_general_autofill_enabled(false)
        .build(window)
}

// ── Local files for the interface ──────────────────────────────────────────

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' https: data: blob:; connect-src 'self'; font-src 'self'";

fn serve(req: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let path = util::decode(req.uri().path());
    let (kind, body): (&str, Cow<'static, [u8]>) = match path.as_str() {
        "/" => ("text/html; charset=utf-8", Cow::Borrowed(include_bytes!("../ui/index.html"))),
        "/app.css" => ("text/css; charset=utf-8", Cow::Borrowed(include_bytes!("../ui/app.css"))),
        "/app.js" => ("text/javascript; charset=utf-8", Cow::Borrowed(include_bytes!("../ui/app.js"))),
        "/pages.js" => ("text/javascript; charset=utf-8", Cow::Borrowed(include_bytes!("../ui/pages.js"))),
        "/skin.js" => ("text/javascript; charset=utf-8", Cow::Borrowed(include_bytes!("../ui/skin.js"))),
        "/library.js" => ("text/javascript; charset=utf-8", Cow::Borrowed(include_bytes!("../ui/library.js"))),
        "/tools.js" => ("text/javascript; charset=utf-8", Cow::Borrowed(include_bytes!("../ui/tools.js"))),
        "/icon.png" => ("image/png", Cow::Borrowed(include_bytes!("../assets/icon-256.png"))),
        p => match local_file(p).and_then(|f| Ok((mime(&f), fs::read(f)?))) {
            Ok((m, b)) => (m, Cow::Owned(b)),
            Err(_) => return Response::builder().status(404).body(Cow::Borrowed(&b""[..])).unwrap(),
        },
    };
    Response::builder().header("Content-Type", kind).header("Content-Security-Policy", CSP).header("X-Content-Type-Options", "nosniff").body(body).unwrap()
}

fn mime(p: &std::path::Path) -> &'static str {
    match launchers::image_kind(p) {
        Some("jpg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        _ => "image/png",
    }
}

/// Only pictures from a few known places are readable for the interface.
fn local_file(path: &str) -> Res<PathBuf> {
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let file = match parts[..] {
        ["profile", id, name] => store::profile_dir(id)?.join(util::safe_name(name)?),
        ["screenshot", id, name] => store::game_dir(id)?.join("screenshots").join(util::safe_name(name)?),
        ["world", id, world] => store::game_dir(id)?.join("saves").join(util::safe_name(world)?).join("icon.png"),
        ["wallpaper", name] if name.starts_with("wallpaper-") => store::HOME.join(util::safe_name(name)?),
        ["found", key] => return launchers::icon(key),
        ["skin", name] => store::HOME.join("skins").join(util::safe_name(name)?),
        // Mojang's texture server sends no CORS header, which WebGL needs, so skins go through the launcher.
        ["texture", hash] if hash.len() <= 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) => {
            let p = store::DATA.join("cache/textures").join(format!("{hash}.png"));
            if !p.exists() {
                let data = net::HTTP.get(format!("https://textures.minecraft.net/texture/{hash}")).call()?.body_mut().with_config().limit(1 << 20).read_to_vec()?;
                fs::create_dir_all(p.parent().unwrap())?;
                fs::write(&p, data)?;
            }
            p
        }
        _ => return Err("unknown path".into()),
    };
    let ok = file.extension().and_then(|e| e.to_str()).is_some_and(|e| ["png", "jpg", "jpeg", "webp", "gif"].contains(&e));
    if ok { Ok(file) } else { Err("not an image".into()) }
}

// ── Commands ───────────────────────────────────────────────────────────────

fn handle_ipc(body: &str) {
    let Ok(m) = serde_json::from_str::<Value>(body) else { return };
    let cmd = m["cmd"].as_str().unwrap_or("").to_string();
    if cmd == "window" {
        return window_event(m["args"]["do"].as_str().unwrap_or(""));
    }
    thread::spawn(move || {
        let r = std::panic::catch_unwind(|| dispatch(&cmd, &m["args"])).unwrap_or_else(|_| Err("Internal error.".into()));
        let (ok, v) = match r {
            Ok(v) => (true, v),
            Err(e) => (false, json!(util::say(&*e))),
        };
        send(Msg::Script(format!("QZI.reply({},{ok},{})", m["id"].as_u64().unwrap_or(0), script_safe(&v))));
    });
}

fn dispatch(cmd: &str, a: &Value) -> Res<Value> {
    let s = |k: &str| a[k].as_str().unwrap_or("");
    let strings = |k: &str| -> Vec<String> { util::list(&a[k]).iter().filter_map(|v| v.as_str().map(Into::into)).collect() };
    let id = s("id");
    Ok(match cmd {
        // Start and settings
        "boot" => json!({"modrinth": system::modrinth_app().is_some(), "settings": store::settings(), "profiles": store::profiles(), "accounts": auth::accounts(), "tasks": net::tasks(), "running": game::running(), "version": env!("CARGO_PKG_VERSION"),
            "crash": CRASH.lock().unwrap().take().filter(|c| c.0 + 30 > util::now()).map(|c| c.1)}),
        "settings.set" => store::save_settings(a)?,
        "wallpaper" => store::set_wallpaper(s("path"))?,
        "system" => system::info(),
        "render.ok" => render::confirm(s("renderer")),
        "render.info" => render::info(),
        "render.retry" => render::retry(),
        "perf" => perf::sample()?,
        "perf.stop" => perf::stop(),
        "unused" => system::unused(),
        "unused.remove" => system::remove_unused(s("kind"))?,
        "duplicates" => system::duplicates(),
        "duplicates.share" => system::share_duplicates()?,
        "storage" => system::storage(),
        "cache.clear" => system::clear_cache()?,
        "data.move" => system::move_data(s("path"))?,
        "java.check" => game::java_info(s("path"))?,
        "news" => system::news()?,
        "update.check" => system::check_update()?,
        "update.install" => system::install_update()?,
        "changelog" => json!(system::CHANGELOG),
        "open.url" => system::open_url(s("url"))?,
        "open.folder" => system::open_folder(id, s("sub"))?,
        "pick" => pick(a),
        "save.text" => save_text(a)?,
        // Versions and profiles
        "versions" => game::versions()?,
        "loaders" => json!(game::loader_versions(s("loader"), s("mc"))?),
        "profiles" => json!(store::profiles()),
        "profile.create" => {
            let (mc, loader) = (s("mc"), s("loader"));
            let ver = game::resolve_loader(loader, mc, s("loaderVersion"))?;
            store::create_profile(s("name"), mc, loader, &ver)?
        }
        "profile.edit" => store::edit_profile(id, &a["patch"])?,
        "profile.image" => store::set_image(id, s("slot"), s("path"))?,
        "profile.duplicate" => store::duplicate_profile(id)?,
        "profile.delete" => store::delete_profile(id)?,
        "profile.install" => game::install(id)?,
        "profile.repair" => game::repair(id, a["libraries"] == true)?,
        "import" => packs::start_import(s("path"))?,
        "import.detect" => launchers::detect(),
        "import.open" => launchers::open(s("path"))?,
        "import.preview" => launchers::preview(&a["key"])?,
        "import.start" => launchers::start(&a["items"])?,
        "to.modrinth" => packs::to_modrinth(id)?,
        "export" => packs::start_export(id, s("path"), s("format"), a["worlds"] == true)?,
        "backup.create" => {
            let (id, what) = (id.to_string(), s("what").to_string());
            json!(net::spawn("Create backup", &id.clone(), move |t| {
                t.step("Packing files");
                packs::backup(&id, &what)
            }))
        }
        "backup.list" => packs::backups(id)?,
        "backup.restore" => packs::restore(id, s("file"))?,
        "backup.delete" => packs::delete_backup(id, s("file"))?,
        // Game
        "launch" => game::launch(id, a["server"].as_str().map(Into::into), a["safe"] == true)?,
        "stop" => game::stop(id)?,
        "running" => game::running(),
        "join" => discord::join(),
        "console" => game::console(id),
        "console.leave" => game::leave_console(),
        "console.clear" => game::clear_console(id),
        "logs" => diag::logs(id)?,
        "log.read" => diag::read_log(id, s("file"))?,
        "diagnose" => diag::analyze(id)?,
        // Content
        "search" => content::search(a)?,
        "categories" => content::categories(s("source"), s("kind"))?,
        "project" => content::project(s("source"), id)?,
        "project.versions" => json!(content::versions(s("source"), id, s("kind"), s("mc"), s("loader"))?),
        "changelog.version" => content::changelog(s("source"), s("project"), s("version"))?,
        "install" => content::start_install(a)?,
        // Mods
        "mods" => mods::mods(id)?,
        "mods.toggle" => mods::toggle(id, &strings("files"), a["enabled"] == true)?,
        "mods.remove" => mods::remove(id, s("kind"), &strings("files"))?,
        "mods.add" => mods::add_local(id, s("kind"), &strings("paths"))?,
        "mods.updates" => mods::check_updates(id)?,
        "mods.update" => mods::update(id, strings("files"))?,
        "mods.rollback" => mods::rollback(id, s("file"))?,
        "mods.config" => mods::open_config(id, s("modId"))?,
        "files" => mods::files(id, s("kind"))?,
        "renderer.plan" => graphics::plan(id)?,
        "renderer.apply" => graphics::apply(id, s("choice"))?,
        "crowd" => tune::crowd(id, a["on"] == true)?,
        "renderer.revert" => graphics::revert_now(id)?,
        "boost.plan" => mods::boost_plan(id, s("preset"))?,
        "boost.apply" => mods::boost_apply(id, s("preset"), strings("slugs"), a["options"] == true)?,
        // Worlds, screenshots, servers
        "worlds" => system::worlds(id)?,
        "screenshots" => system::screenshots(id),
        "screenshot.delete" => system::delete_screenshot(id, s("file"))?,
        "servers" => json!(servers::all()),
        "server.save" => servers::save(a)?,
        "server.remove" => servers::remove(id)?,
        "server.ping" => servers::ping(s("address"))?,
        // Downloads
        "tasks" => net::tasks(),
        "task" => net::task_action(a["id"].as_u64().unwrap_or(0), s("do"))?,
        // Accounts and skins
        "accounts" => auth::accounts(),
        "login" => auth::login(s("mail"))?,
        "accounts.found" => launchers::accounts(),
        "login.cancel" => auth::cancel_login(),
        "account.select" => auth::select(id)?,
        "account.remove" => auth::remove(id)?,
        "account.refresh" => auth::refresh_profile()?,
        "skins" => json!(auth::skins()),
        "skin.add" => auth::add_skin(s("path"), s("name"), a["slim"] == true)?,
        "skin.edit" => auth::edit_skin(s("file"), a["name"].as_str(), a["slim"].as_bool(), a["delete"] == true)?,
        "skin.apply" => auth::apply_skin(s("file"))?,
        "cape.set" => auth::set_cape(id)?,
        _ => return Err(format!("unknown command {cmd}").into()),
    })
}

/// Windows file dialogs. Returns a list of paths; empty when cancelled.
fn pick(a: &Value) -> Value {
    let mut d = rfd::FileDialog::new().set_title(a["title"].as_str().unwrap_or("QZI Launcher"));
    let ext: Vec<&str> = util::list(&a["ext"]).iter().filter_map(Value::as_str).collect();
    if !ext.is_empty() {
        d = d.add_filter(a["label"].as_str().unwrap_or("Files"), &ext);
    }
    let one = |p: Option<PathBuf>| p.into_iter().collect::<Vec<_>>();
    json!(match a["mode"].as_str() {
        Some("folder") => one(d.pick_folder()),
        Some("many") => d.pick_files().unwrap_or_default(),
        Some("save") => one(d.set_file_name(a["name"].as_str().unwrap_or("file")).save_file()),
        _ => one(d.pick_file()),
    })
}

/// Saves a text through a dialog, so the interface cannot choose the path itself.
fn save_text(a: &Value) -> Res<Value> {
    let p = rfd::FileDialog::new().set_file_name(a["name"].as_str().unwrap_or("log.txt")).add_filter("Text", &["txt", "log"]).save_file();
    if let Some(p) = &p {
        fs::write(p, a["text"].as_str().unwrap_or(""))?;
    }
    Ok(json!(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub static EVENTS: Mutex<Vec<Value>> = Mutex::new(Vec::new());

    /// Serves the real interface and backend to a normal browser for testing: QZI_PORT=8123
    #[test]
    #[ignore]
    fn web() {
        use std::io::{BufRead, BufReader, Read, Write};
        net::apply_limits(&store::settings());
        let shim = "window.ipc={postMessage(m){fetch('/rpc',{method:'POST',body:m}).then(r=>r.json()).then(r=>r&&QZI.reply(...r))}};setInterval(()=>fetch('/events').then(r=>r.json()).then(l=>l.forEach(e=>QZI.event(...e))),400);";
        let l = std::net::TcpListener::bind(("127.0.0.1", std::env::var("QZI_PORT").unwrap().parse::<u16>().unwrap())).unwrap();
        for s in l.incoming().flatten() {
            thread::spawn(move || {
                let mut r = BufReader::new(s.try_clone().unwrap());
                let (mut first, mut len) = (String::new(), 0);
                r.read_line(&mut first).unwrap();
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).unwrap_or(0) < 3 { break }
                    if let Some(n) = h.to_lowercase().strip_prefix("content-length:") { len = n.trim().parse().unwrap() }
                }
                let mut body = vec![0; len];
                r.read_exact(&mut body).unwrap();
                let path = first.split(' ').nth(1).unwrap_or("/").to_string();
                let (kind, out) = match path.as_str() {
                    "/events" => ("application/json".to_string(), json!(std::mem::take(&mut *EVENTS.lock().unwrap())).to_string().into_bytes()),
                    "/dev.js" => ("text/javascript".into(), shim.into()),
                    "/rpc" => {
                        let m: Value = serde_json::from_slice(&body).unwrap();
                        let r = dispatch(m["cmd"].as_str().unwrap(), &m["args"]);
                        let v = match r { Ok(v) => json!([m["id"], true, v]), Err(e) => json!([m["id"], false, util::say(&*e)]) };
                        ("application/json".into(), (if m["cmd"] == "window" { Value::Null } else { v }).to_string().into_bytes())
                    }
                    p => {
                        // Reads the interface from disk, so changes show up without compiling.
                        if let Ok(b) = fs::read(format!("ui/{}", if p == "/" { "index.html" } else { &p[1..] })) {
                            let b = if p == "/" { String::from_utf8(b).unwrap().replace("<script src=\"/app.js", "<script src=\"/dev.js\"></script><script src=\"/app.js").into_bytes() } else { b };
                            (if p.ends_with(".js") { "text/javascript" } else if p.ends_with(".css") { "text/css" } else { "text/html" }.to_string(), b)
                        } else {
                            let res = serve(&Request::builder().uri(format!("http://qzi.localhost{p}")).body(vec![]).unwrap());
                            (res.headers().get("Content-Type").map_or("text/plain".into(), |v| v.to_str().unwrap().to_string()), res.body().to_vec())
                        }
                    }
                };
                let mut s = s;
                s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Security-Policy: {CSP}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", out.len()).as_bytes()).ok();
                s.write_all(&out).ok();
            });
        }
    }

    #[test]
    fn interface_cannot_read_other_files() {
        for bad in ["/profile/../x.png", "/profile/a/profile.json", "/screenshot/a/..\\..\\x.png", "/skin/library.json", "/etc", "/profile/a/b/c.png"] {
            assert!(local_file(bad).is_err(), "{bad}");
        }
    }

    /// Starts QZI_ID with different Java arguments and closes it again. Opens real game windows, takes about 4 minutes.
    #[test]
    #[ignore]
    fn starts() {
        use std::time::{Duration, Instant};
        use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE};
        unsafe extern "system" fn close(w: windows_sys::Win32::Foundation::HWND, pid: isize) -> i32 {
            let (mut p, mut n) = (0u32, [0u16; 16]);
            unsafe {
                GetWindowThreadProcessId(w, &mut p);
                let l = GetClassNameW(w, n.as_mut_ptr(), 16).max(0) as usize;
                if p as isize == pid && String::from_utf16_lossy(&n[..l]) == "GLFW30" {
                    PostMessageW(w, WM_CLOSE, 0, 0);
                }
            }
            1
        }
        let id = std::env::var("QZI_ID").unwrap();
        let rounds = std::env::var("QZI_ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(5);
        let sets: [(&str, Vec<String>); 2] = [("icons", vec![]), ("no icons", vec!["-Dqzi.off".into()])];
        let t = Instant::now();
        let read = ready::warm(&id);
        println!("read ahead: {} MB in {:.1} s", read >> 20, t.elapsed().as_secs_f32());
        for (round, n) in [0, 0, 1, 1, 0].into_iter().take(rounds).enumerate() {
            let (name, args) = &sets[n];
            *game::EXTRA.lock().unwrap() = args.clone();
            let t = Instant::now();
            net::wait(dispatch("launch", &json!({"id": id})).unwrap().as_u64().unwrap()).unwrap();
            let process = t.elapsed().as_secs_f32();
            let find = |what: &str| util::list(&game::console(&id)).iter().filter_map(|l| l["t"].as_str()).find(|l| l.contains(what)).map(Into::<String>::into);
            while find("Sound engine started").is_none() && game::is_running(&id) && t.elapsed().as_secs() < 150 {
                thread::sleep(Duration::from_millis(50));
            }
            let sound = t.elapsed().as_secs_f32();
            // The icons are looked up 15 seconds after the game collected its files.
            thread::sleep(Duration::from_secs(20));
            println!("{}{name}: process {process:.1} s, sound engine {sound:.1} s, alive {}, {}", if round == 0 { "(first, does not count) " } else { "" }, game::is_running(&id), find("Game took").unwrap_or_default());
            for l in util::list(&game::console(&id)).iter().filter_map(|l| l["t"].as_str()).filter(|l| l.contains("[cds") || l.contains("[QZI]") || l.contains("SharedArchive")).take(5) {
                println!("  {l}");
            }
            let fine = n == 1 || find("[QZI] Icons are ready").is_some();
            let c = Instant::now();
            for n in 0..1200 {
                if n % 100 == 0 {
                    for pid in game::pids() {
                        unsafe { EnumWindows(Some(close), pid as isize) };
                    }
                }
                if !game::is_running(&id) {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
            println!("  closed after {:.1} s, still running: {}", c.elapsed().as_secs_f32(), game::is_running(&id));
            assert!(fine, "no icons");
            if game::is_running(&id) || sound > 140.0 {
                break;
            }
        }
    }

    /// Runs real commands against real services: QZI_RPC='[["cmd", {args}], …]'. "$" becomes the last profile id.
    #[test]
    #[ignore]
    fn rpc() {
        net::apply_limits(&store::settings());
        let calls: Value = serde_json::from_str(&std::env::var("QZI_RPC").unwrap()).unwrap();
        let mut last = std::env::var("QZI_ID").unwrap_or_default();
        for c in util::list(&calls) {
            let cmd = c[0].as_str().unwrap();
            let args: Value = serde_json::from_str(&c[1].to_string().replace("\"$\"", &json!(last).to_string())).unwrap();
            let t = std::time::Instant::now();
            let tasks = ["install", "import", "export", "to.modrinth", "launch", "backup.create", "boost.apply", "renderer.apply", "mods.update", "profile.install", "profile.repair"];
            let r = dispatch(cmd, &args).and_then(|v| match v.as_u64() {
                Some(id) if tasks.contains(&cmd) => net::wait(id),
                _ => Ok(v),
            });
            if let Ok(v) = &r {
                if let Some(id) = v["profile"].as_str().or(v["id"].as_str().filter(|_| cmd.starts_with("profile"))) {
                    last = id.into();
                }
            }
            let out = match &r {
                Ok(v) => format!("OK {v}"),
                Err(e) => format!("ERR {e}"),
            };
            println!("### {cmd} [{:.1}s] {}", t.elapsed().as_secs_f32(), out.chars().take(c[2].as_u64().unwrap_or(600) as usize).collect::<String>());
            if let Some(secs) = c[3].as_u64() {
                thread::sleep(std::time::Duration::from_secs(secs));
            }
        }
    }
}
