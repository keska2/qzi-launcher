//! Status on Discord: the server, singleplayer or an idle launcher, with buttons to download the launcher and to join.
//! Also the `qzi-launcher://join/<address>` links that the join page opens.

use crate::{Res, servers, store, util::*};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    os::windows::io::AsRawHandle,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
    NetworkManagement::IpHelper::GetExtendedTcpTable,
    System::{Pipes::PeekNamedPipe, Threading::CreateMutexW},
};

/// Application in the Discord developer portal. Its name and icon are what friends see.
const APP: &str = "1587901472916504710";
const INVITE: &str = "https://discord.gg/3HJt32q3ZF";
const RELEASES: &str = "https://github.com/keska2/qzi-launcher/releases/latest";
/// Address of the website without a slash at the end. Discord buttons only open web pages, so joining a server
/// goes through its `join.html`. Until the address is known, the buttons lead to GitHub and to the Discord server.
const SITE: &str = "";
const LINK: &str = "qzi-launcher://join/";

// ── What the player does ───────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
enum Place {
    Menu,
    World,
    Server { address: String, since: u64, seen: bool, lost: u8 },
}

struct Game {
    mc: String,
    pid: u32,
    started: u64,
    place: Place,
}

static GAMES: LazyLock<Mutex<HashMap<String, Game>>> = LazyLock::new(Default::default);
static ENABLED: AtomicBool = AtomicBool::new(false);

pub fn apply(settings: &Value) {
    ENABLED.store(settings["discordStatus"] == true, Relaxed);
}

pub fn started(id: &str, mc: &str, pid: u32) {
    GAMES.lock().unwrap().insert(id.into(), Game { mc: mc.into(), pid, started: now(), place: Place::Menu });
}

pub fn closed(id: &str) {
    GAMES.lock().unwrap().remove(id);
}

/// Called for every line of the game's log.
pub fn log(id: &str, line: &str) {
    if let Some(place) = place_of(line, now())
        && let Some(g) = GAMES.lock().unwrap().get_mut(id)
    {
        g.place = place;
    }
}

/// Only messages of the game itself count. Chat has `[CHAT]` in front, so players cannot fake them.
fn place_of(line: &str, now: u64) -> Option<Place> {
    let text = line.split_once("]: ")?.1.trim();
    if let Some((host, port)) = text.strip_prefix("Connecting to ").and_then(|t| t.rsplit_once(", ")) {
        let host = host.trim_end_matches('.').to_lowercase();
        let port: u16 = port.parse().ok()?;
        servers::parse_address(&host).ok()?;
        let address = if port == 25565 { host } else { format!("{host}:{port}") };
        return Some(Place::Server { address, since: now, seen: false, lost: 0 });
    }
    if text.starts_with("Starting integrated minecraft server") {
        return Some(Place::World);
    }
    let left = ["Stopping singleplayer server", "Stopping server", "Client disconnected with reason"].iter().any(|t| text.starts_with(t));
    left.then_some(Place::Menu)
}

/// Not every version logs that the player left, so the connection of the game decides.
fn settle(place: &mut Place, connected: bool, now: u64) {
    let Place::Server { since, seen, lost, .. } = place else { return };
    if connected {
        (*seen, *lost) = (true, 0);
    } else if *seen {
        *lost += 1;
    }
    if *lost >= 3 || (!*seen && now.saturating_sub(*since) > 60) {
        *place = Place::Menu;
    }
}

/// True while the process has a connection that is not an ordinary web request.
fn connected(pid: u32) -> bool {
    // Rows of numbers: (address family, length of a row, remote address, remote port, state, process)
    [(2u32, 6, 3..4, 4, 0, 5), (23, 14, 6..10, 11, 12, 13)].into_iter().any(|(family, width, address, port, state, owner)| {
        let t = tcp_table(family);
        t.get(1..).unwrap_or(&[]).chunks_exact(width).take(t.first().map_or(0, |n| *n as usize)).any(|r| {
            let port = u16::from_be(r[port] as u16);
            let web = [80, 443].contains(&port);
            // 5 = established. Loopback connections belong to Java and to mods.
            let local = if family == 2 { r[address.start] & 0xff == 127 } else { r[address.clone()] == [0, 0, 0, 1u32.to_be()] };
            r[owner] == pid && r[state] == 5 && !web && !local
        })
    })
}

fn tcp_table(family: u32) -> Vec<u32> {
    let mut size = 0;
    for _ in 0..4 {
        let mut buf = vec![0u32; (size as usize).div_ceil(4) + 64];
        size = (buf.len() * 4) as u32;
        // SAFETY: the buffer has `size` bytes; 4 = TCP_TABLE_OWNER_PID_CONNECTIONS.
        match unsafe { GetExtendedTcpTable(buf.as_mut_ptr().cast(), &mut size, 0, family, 4, 0) } {
            0 => return buf,
            122 => continue, // the table has grown
            _ => break,
        }
    }
    Vec::new()
}

// ── What friends see ───────────────────────────────────────────────────────

/// Home servers are usually reached by a bare IP address, which nobody wants to publish.
fn public(address: &str) -> bool {
    let host = address.split(':').next().unwrap_or("");
    let end = host.rsplit('.').next().unwrap_or("");
    host.contains('.') && end.len() > 1 && end.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-') && !["local", "lan", "home", "internal", "localhost"].contains(&end) || end.starts_with("xn--") && host.contains('.')
}

fn activity(game: Option<(&Place, &str, u64)>, opened: u64, site: &str) -> Value {
    let download = json!({"label": "Download launcher", "url": if site.is_empty() { RELEASES } else { site }});
    let (details, state, start, join) = match game {
        None => ("In the launcher".into(), "Idle".into(), opened, None),
        Some((place, mc, started)) => {
            let version = format!("Minecraft {mc}");
            match place {
                Place::Menu => ("In the main menu".into(), version, started, None),
                Place::World => ("Singleplayer".into(), version, started, None),
                Place::Server { address, since, .. } if public(address) => (format!("Playing on {}", address.chars().take(100).collect::<String>()), version, *since, Some(format!("{site}/join.html?s={}&v={}", encode(address), encode(mc)))),
                Place::Server { since, .. } => ("Playing on a private server".into(), version, *since, None),
            }
        }
    };
    let second = match join.filter(|u| !site.is_empty() && u.len() <= 512) {
        Some(url) => json!({"label": "Join server", "url": url}),
        None => json!({"label": "Join Discord", "url": INVITE}),
    };
    json!({"details": details, "state": state, "timestamps": {"start": start}, "buttons": [download, second]})
}

// ── Discord ────────────────────────────────────────────────────────────────

struct Pipe(fs::File);

impl Pipe {
    fn open(names: &[String]) -> Option<Self> {
        let mut p = Self(names.iter().find_map(|n| fs::OpenOptions::new().read(true).write(true).open(n).ok())?);
        p.send(0, &json!({"v": 1, "client_id": APP}))?;
        // Discord answers with READY, or closes the pipe when it does not accept the application.
        p.receive()?;
        Some(p)
    }

    fn send(&mut self, op: u32, v: &Value) -> Option<()> {
        let body = v.to_string();
        let mut frame = op.to_le_bytes().to_vec();
        frame.extend((body.len() as u32).to_le_bytes());
        frame.extend(body.as_bytes());
        self.0.write_all(&frame).ok()
    }

    /// The next message. Answers pings; ends when Discord says goodbye.
    fn receive(&mut self) -> Option<Value> {
        loop {
            let mut head = [0; 8];
            self.0.read_exact(&mut head).ok()?;
            let (op, len) = (u32::from_le_bytes(head[..4].try_into().ok()?), u32::from_le_bytes(head[4..].try_into().ok()?));
            if len > 1 << 20 {
                return None;
            }
            let mut body = vec![0; len as usize];
            self.0.read_exact(&mut body).ok()?;
            let v = serde_json::from_slice(&body).unwrap_or(Value::Null);
            match op {
                1 => return Some(v),
                3 => self.send(4, &v)?,
                2 => return None,
                _ => {}
            }
        }
    }

    /// `None` removes the status.
    fn show(&mut self, activity: Option<&Value>) -> Option<()> {
        let nonce = now_ms().to_string();
        self.send(1, &json!({"cmd": "SET_ACTIVITY", "nonce": nonce, "args": {"pid": std::process::id(), "activity": activity}}))?;
        while self.receive()?["nonce"] != nonce.as_str() {}
        Some(())
    }

    /// Reads what Discord sent on its own. Fails when Discord was closed.
    fn alive(&mut self) -> Option<()> {
        loop {
            let mut waiting = 0;
            // SAFETY: the handle is open and only the number of waiting bytes is asked for.
            let ok = unsafe { PeekNamedPipe(self.0.as_raw_handle().cast(), std::ptr::null_mut(), 0, std::ptr::null_mut(), &mut waiting, std::ptr::null_mut()) };
            if ok == 0 {
                return None;
            }
            if waiting < 8 {
                return Some(());
            }
            self.receive()?;
        }
    }
}

/// Runs as long as the launcher.
pub fn run() {
    let names: Vec<String> = (0..10).map(|i| format!(r"\\.\pipe\discord-ipc-{i}")).collect();
    let opened = now();
    let (mut pipe, mut shown) = (None::<Pipe>, Value::Null);
    let (mut tried, mut sent) = (None::<Instant>, None::<Instant>);
    let passed = |t: Option<Instant>, s: u64| t.is_none_or(|t| t.elapsed().as_secs() >= s);
    loop {
        thread::sleep(Duration::from_secs(2));
        take_over();
        if !ENABLED.load(Relaxed) {
            if let Some(mut p) = pipe.take() {
                p.show(None);
            }
            continue;
        }
        let new = {
            let mut games = GAMES.lock().unwrap();
            for g in games.values_mut().filter(|g| matches!(g.place, Place::Server { .. })) {
                settle(&mut g.place, connected(g.pid), now());
            }
            activity(games.values().max_by_key(|g| g.started).map(|g| (&g.place, g.mc.as_str(), g.started)), opened, SITE)
        };
        if pipe.as_mut().is_some_and(|p| p.alive().is_none()) {
            pipe = None;
        }
        if pipe.is_none() && passed(tried, 15) {
            tried = Some(Instant::now());
            pipe = Pipe::open(&names);
            shown = Value::Null;
        }
        // Discord accepts five changes in 20 seconds.
        if let Some(p) = &mut pipe
            && new != shown
            && passed(sent, 4)
        {
            sent = Some(Instant::now());
            if p.show(Some(&new)).is_some() { shown = new } else { pipe = None }
        }
    }
}

// ── Links that join a server ───────────────────────────────────────────────

static JOIN: Mutex<Option<Value>> = Mutex::new(None);

/// Any web page can open such a link, so it only names a server. The player chooses a profile before anything starts.
fn parse_link(link: &str) -> Res<Value> {
    let rest = link.strip_prefix(LINK).ok_or("This link cannot be opened.")?;
    let (address, query) = rest.split_once('?').unwrap_or((rest, ""));
    let address = decode(address.trim_end_matches('/'));
    servers::parse_address(&address)?;
    let version = query.split('&').find_map(|q| q.strip_prefix("v=")).unwrap_or("");
    let version = if version.len() <= 32 && version.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b)) { version } else { "" };
    Ok(json!({"address": address, "mc": version}))
}

/// Handles a link from the command line. Returns true when a launcher that is already open takes it over.
pub fn open_link() -> bool {
    let name: Vec<u16> = "Local\\QZI Launcher".encode_utf16().chain([0]).collect();
    // SAFETY: the name ends with a zero. The handle stays open on purpose: it marks this launcher as running.
    let other = unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        !h.is_null() && GetLastError() == ERROR_ALREADY_EXISTS
    };
    let Some(link) = std::env::args().skip(1).find(|a| a.starts_with("qzi-launcher:")) else { return false };
    let Ok(join) = parse_link(&link) else { return other };
    if other {
        return store::write_json(&store::HOME.join("join.json"), &json!({"at": now(), "join": join})).is_ok();
    }
    *JOIN.lock().unwrap() = Some(join);
    false
}

/// Picks up a link that another launcher process left behind.
fn take_over() {
    let path = store::HOME.join("join.json");
    if !path.exists() {
        return;
    }
    let v = store::read_json(&path).unwrap_or_default();
    fs::remove_file(&path).ok();
    fs::remove_file(path.with_extension("json.bak")).ok();
    if v["at"].as_u64().is_some_and(|t| t + 30 > now()) && v["join"]["address"].as_str().is_some_and(|a| servers::parse_address(a).is_ok()) {
        *JOIN.lock().unwrap() = Some(v["join"].clone());
        crate::window_event("show");
        crate::emit("join", Value::Null);
    }
}

pub fn join() -> Value {
    JOIN.lock().unwrap().take().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_place_from_the_log() {
        let server = |a: &str| Some(Place::Server { address: a.into(), since: 5, seen: false, lost: 0 });
        for (line, place) in [
            ("[12:00:00] [Render thread/INFO]: Connecting to Play.Example.com., 25565", server("play.example.com")),
            ("[12:00:00] [Server Connector #1/INFO] [minecraft/ConnectScreen]: Connecting to a.example.com, 25570", server("a.example.com:25570")),
            ("[12:00:00] [Server thread/INFO]: Starting integrated minecraft server version 1.21.11", Some(Place::World)),
            ("[12:00:00] [Server thread/INFO]: Stopping singleplayer server as player logged out", Some(Place::Menu)),
            ("[12:00:00] [Render thread/WARN]: Client disconnected with reason: Disconnected", Some(Place::Menu)),
            ("[12:00:00] [Render thread/INFO]: [CHAT] <Bob> ]: Connecting to evil.example.com, 25565", None),
            ("[12:00:00] [Render thread/INFO]: Connecting to the database, please wait", None),
            ("Connecting to a.example.com, 25565", None),
        ] {
            assert_eq!(place_of(line, 5), place, "{line}");
        }
    }

    #[test]
    fn leaves_the_server_with_the_connection() {
        let new = || Place::Server { address: "a.example.com".into(), since: 0, seen: false, lost: 0 };
        let mut p = new();
        for (on, there) in [(false, true), (true, true), (false, true), (false, true), (true, true), (false, true), (false, true), (false, false)] {
            settle(&mut p, on, 10);
            assert_eq!(p != Place::Menu, there);
        }
        let mut p = new();
        settle(&mut p, false, 61);
        assert_eq!(p, Place::Menu);
    }

    #[test]
    fn sees_connections_of_a_process() {
        let me = std::process::id();
        assert!(!connected(me.wrapping_add(1)));
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let _c = std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let port = l.local_addr().unwrap().port().to_be() as u32;
        let t = tcp_table(2);
        // Wine does not know the owner and says 0.
        assert!(t[1..].chunks_exact(6).take(t[0] as usize).any(|r| r[4] == port && r[0] == 5 && [0, me].contains(&r[5])), "{t:?}");
    }

    #[test]
    fn statuses_and_buttons() {
        let at = |a: &str| Place::Server { address: a.into(), since: 7, seen: true, lost: 0 };
        let show = |p: &Place, site: &str| activity(Some((p, "1.21.11", 3)), 1, site);
        let a = show(&at("play.example.com:25570"), "https://qzi.example");
        assert_eq!((&a["details"], &a["state"], &a["timestamps"]["start"]), (&json!("Playing on play.example.com:25570"), &json!("Minecraft 1.21.11"), &json!(7)));
        assert_eq!(a["buttons"], json!([{"label": "Download launcher", "url": "https://qzi.example"}, {"label": "Join server", "url": "https://qzi.example/join.html?s=play.example.com%3A25570&v=1.21.11"}]));
        // Without the website, and for servers that must stay private, the second button opens the Discord server.
        for (p, site) in [(at("play.example.com"), ""), (at("192.168.0.5"), "https://qzi.example"), (at("83.12.4.5:25570"), "https://qzi.example"), (at("localhost"), "https://qzi.example"), (Place::World, "https://qzi.example")] {
            let a = show(&p, site);
            assert_eq!(a["buttons"][1], json!({"label": "Join Discord", "url": INVITE}));
            assert!(site.is_empty() || !a.to_string().contains("83.12"), "{a}");
        }
        assert_eq!(activity(None, 1, "")["state"], "Idle");
    }

    #[test]
    fn links_only_name_a_server() {
        assert_eq!(parse_link("qzi-launcher://join/play.example.com%3A25570/?v=1.21.11").unwrap(), json!({"address": "play.example.com:25570", "mc": "1.21.11"}));
        assert_eq!(parse_link("qzi-launcher://join/a.example.com?v=%22--x").unwrap()["mc"], "");
        for bad in ["qzi-launcher://run/a.example.com", "qzi-launcher://join/", "qzi-launcher://join/--demo", "qzi-launcher://join/a b", "qzi-launcher://join/a%22b"] {
            assert!(parse_link(bad).is_err(), "{bad}");
        }
    }

    /// A stand-in for Discord on its own pipe: answers the greeting, sends a ping, then confirms the status.
    #[test]
    fn talks_to_discord() {
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW};
        let name = format!(r"\\.\pipe\qzi-test-{}", std::process::id());
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: a new duplex byte pipe that belongs to the file from here on.
        let server = unsafe {
            let h = CreateNamedPipeW(wide.as_ptr(), 3, 0, 1, 4096, 4096, 0, std::ptr::null());
            fs::File::from_raw_handle(h.cast())
        };
        let discord = thread::spawn(move || {
            // SAFETY: waits for the client on the pipe created above.
            unsafe { ConnectNamedPipe(server.as_raw_handle().cast(), std::ptr::null_mut()) };
            let mut p = Pipe(server);
            let read = |p: &mut Pipe| {
                let mut head = [0; 8];
                p.0.read_exact(&mut head).unwrap();
                let mut body = vec![0; u32::from_le_bytes(head[4..].try_into().unwrap()) as usize];
                p.0.read_exact(&mut body).unwrap();
                (head[0], serde_json::from_slice::<Value>(&body).unwrap())
            };
            let hello = read(&mut p);
            p.send(1, &json!({"evt": "READY"})).unwrap();
            let set = read(&mut p);
            p.send(3, &json!("ping")).unwrap();
            p.send(1, &json!({"nonce": set.1["nonce"], "evt": null})).unwrap();
            (hello, set, read(&mut p))
        });
        let mut p = Pipe::open(&[name]).unwrap();
        p.alive().unwrap();
        p.show(Some(&json!({"state": "Idle"}))).unwrap();
        let (hello, set, pong) = discord.join().unwrap();
        assert_eq!((hello.0, &hello.1["client_id"]), (0, &json!(APP)));
        assert_eq!((set.0, &set.1["args"]["activity"]["state"]), (1, &json!("Idle")));
        assert_eq!(pong, (4, json!("ping")));
        assert!(p.alive().is_none());
    }
}
