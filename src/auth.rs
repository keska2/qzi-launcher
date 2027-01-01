//! Microsoft → Xbox Live → Minecraft sign-in, several accounts, skins and capes.
//! Refresh tokens live in the Windows Credential Manager, access tokens only in memory.

use crate::{
    Res, emit,
    net::{self, Body, HTTP},
    store::{self, HOME},
    system,
    util::*,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    thread::sleep,
    time::{Duration, Instant},
};

use windows_sys::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};

const OAUTH: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0";
const SCOPE: &str = "XboxLive.signin offline_access";
const API: &str = "https://api.minecraftservices.com";

#[derive(Clone)]
pub struct Session {
    pub name: String,
    pub uuid: String,
    pub token: String,
    expires: u64,
}

static SESSIONS: LazyLock<Mutex<HashMap<String, Session>>> = LazyLock::new(Default::default);
/// Raised by a new or cancelled sign-in, so an older one stops polling.
static ATTEMPT: AtomicU64 = AtomicU64::new(0);

/// The launcher's own application ID at Microsoft, the same for every player and not a secret. The registration needs
/// personal accounts and the desktop redirect address http://localhost, and Mojang has to approve it (README).
const CLIENT_ID: &str = "1e22bc0c-f427-4816-b45a-5e2193e7cb84";

fn client_id() -> Res<&'static str> {
    if CLIENT_ID.is_empty() { Err("Microsoft sign-in is not available in this version of QZI Launcher yet.".into()) } else { Ok(CLIENT_ID) }
}

fn field(v: &Value, key: &str) -> Res<String> {
    if let Some(s) = v[key].as_str() {
        return Ok(s.into());
    }
    Err(match v["XErr"].as_u64() {
        Some(2148916233) => "This Microsoft account has no Xbox profile. Create one at xbox.com and try again.".into(),
        Some(2148916235) => "Xbox Live is not available in your country.".into(),
        Some(2148916238) => "This is a child account. An adult has to add it to a Microsoft family first.".into(),
        Some(code) => format!("Xbox Live refused the sign-in (code {code})."),
        None => {
            let why = ["error_description", "errorMessage", "error"].iter().find_map(|k| v[*k].as_str()).unwrap_or("unexpected answer");
            if why.contains("Invalid app registration") {
                "Mojang has not approved QZI Launcher for sign-in yet.".into()
            } else {
                format!("Sign-in failed: {}", why.lines().next().unwrap_or(why))
            }
        }
    }
    .into())
}

fn post(url: &str, body: Body) -> Res<Value> {
    let (status, v) = net::request("POST", url, &[], body)?;
    if v.is_null() { Err(format!("The sign-in server answered with HTTP {status}.").into()) } else { Ok(v) }
}

// ── Account list ───────────────────────────────────────────────────────────

fn load() -> Vec<Value> {
    store::read_json(&HOME.join("accounts.json")).and_then(|v| v.as_array().cloned()).unwrap_or_default()
}

fn save(list: &[Value]) -> Res<()> {
    store::write_json(&HOME.join("accounts.json"), &json!(list))?;
    emit("accounts", Value::Null);
    Ok(())
}

pub fn accounts() -> Value {
    json!({"accounts": load(), "active": store::settings()["activeAccount"], "configured": client_id().is_ok()})
}

pub fn select(uuid: &str) -> Res<Value> {
    if !load().iter().any(|a| a["uuid"] == uuid) {
        return Err("This account no longer exists.".into());
    }
    store::save_settings(&json!({"activeAccount": uuid}))?;
    emit("accounts", Value::Null);
    Ok(accounts())
}

fn secret(uuid: &str) -> Res<keyring::Entry> {
    Ok(keyring::Entry::new("QZI Launcher", &format!("refresh-{uuid}"))?)
}

pub fn remove(uuid: &str) -> Res<Value> {
    secret(uuid)?.delete_credential().ok();
    SESSIONS.lock().unwrap().remove(uuid);
    let mut l = load();
    l.retain(|a| a["uuid"] != uuid);
    if store::settings()["activeAccount"] == uuid {
        store::save_settings(&json!({"activeAccount": l.first().and_then(|a| a["uuid"].as_str()).unwrap_or("")}))?;
    }
    save(&l)?;
    Ok(accounts())
}

// ── Sign-in ────────────────────────────────────────────────────────────────

pub fn random() -> Res<[u8; 32]> {
    let mut b = [0; 32];
    // SAFETY: Windows writes exactly the given number of bytes into the buffer.
    let status = unsafe { BCryptGenRandom(std::ptr::null_mut(), b.as_mut_ptr(), b.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status == 0 { Ok(b) } else { Err("Windows did not provide random numbers.".into()) }
}

/// Base64 for web addresses, without padding
fn base64url(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    data.chunks(3)
        .flat_map(|c| {
            let n = (c[0] as usize) << 16 | (*c.get(1).unwrap_or(&0) as usize) << 8 | *c.get(2).unwrap_or(&0) as usize;
            (0..=c.len()).map(move |i| ABC[n >> (18 - 6 * i) & 63] as char)
        })
        .collect()
}

/// Waits until the browser comes back to this computer with the answer of Microsoft. Requests without the right `state`
/// are not ours and change nothing.
fn wait_for_browser(l: &TcpListener, state: &str, attempt: u64) -> Res<String> {
    l.set_nonblocking(true)?;
    let deadline = Instant::now() + Duration::from_secs(900);
    while Instant::now() < deadline {
        if ATTEMPT.load(Relaxed) != attempt {
            return Err("Sign-in cancelled.".into());
        }
        let Ok((mut c, _)) = l.accept() else {
            sleep(Duration::from_millis(100));
            continue;
        };
        c.set_nonblocking(false)?;
        c.set_read_timeout(Some(Duration::from_secs(3)))?;
        let mut line = String::new();
        if BufReader::new((&c).take(16_384)).read_line(&mut line).is_err() {
            continue;
        }
        let query = line.split(' ').nth(1).and_then(|p| p.split_once('?')).map_or("", |p| p.1);
        let get = |k: &str| query.split('&').filter_map(|p| p.split_once('=')).find(|p| p.0 == k).map(|p| decode(&p.1.replace('+', " ")));
        let ours = get("state").as_deref() == Some(state);
        let code = get("code").filter(|_| ours);
        let text = match (ours, &code) {
            (false, _) => "Nothing to see here.",
            (_, Some(_)) => "You can close this page and return to QZI Launcher.",
            _ => "Sign-in was not finished. Return to QZI Launcher and try again.",
        };
        let page = format!("<!DOCTYPE html><meta charset=utf-8><title>QZI Launcher</title><body style=\"background:#090909;color:#f5f5f5;font:20px system-ui;display:grid;place-items:center;height:90vh\">{text}");
        write!(c, "HTTP/1.1 {}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", if ours { "200 OK" } else { "404 Not Found" }, page.len()).ok();
        match code {
            Some(code) => return Ok(code),
            None if ours && get("error").as_deref() == Some("access_denied") => return Err("Sign-in cancelled.".into()),
            None if ours => return Err(field(&json!({"error_description": get("error_description")}), "code").unwrap_err()),
            None => {}
        }
    }
    Err("The sign-in took too long. Please try again.".into())
}

/// Authorization code flow with PKCE: the password is typed only on Microsoft's own website, in the player's browser.
///
/// `mail` is only a hint: it fills in the address on Microsoft's page.
pub fn login(mail: &str) -> Res<Value> {
    let client = client_id()?;
    let attempt = ATTEMPT.fetch_add(1, Relaxed) + 1;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let back = format!("http://localhost:{}", listener.local_addr()?.port());
    let (state, verifier) = (base64url(&random()?), base64url(&random()?));
    let url = format!(
        "{OAUTH}/authorize?client_id={client}&response_type=code&redirect_uri={}&scope={}&state={state}&code_challenge={}&code_challenge_method=S256&{}",
        encode(&back), encode(SCOPE), base64url(&Sha256::digest(&verifier)),
        if mail.is_empty() { "prompt=select_account".into() } else { format!("login_hint={}", encode(mail)) }
    );
    emit("login", json!({"url": url}));
    system::open_url(&url)?;
    let code = wait_for_browser(&listener, &state, attempt)?;
    let form = [("client_id", client), ("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", &back), ("code_verifier", &verifier), ("scope", SCOPE)];
    let s = finish(&post(&format!("{OAUTH}/token"), Body::Form(&form))?)?;
    store::save_settings(&json!({"activeAccount": s.uuid}))?;
    emit("accounts", Value::Null);
    Ok(accounts())
}

pub fn cancel_login() -> Value {
    ATTEMPT.fetch_add(1, Relaxed);
    Value::Null
}

fn finish(tokens: &Value) -> Res<Session> {
    let (access, refresh) = (field(tokens, "access_token")?, field(tokens, "refresh_token")?);
    let xbl = post(
        "https://user.auth.xboxlive.com/user/authenticate",
        Body::Json(&json!({
            "Properties": {"AuthMethod": "RPS", "SiteName": "user.auth.xboxlive.com", "RpsTicket": format!("d={access}")},
            "RelyingParty": "http://auth.xboxlive.com", "TokenType": "JWT"
        })),
    )?;
    let xsts = post(
        "https://xsts.auth.xboxlive.com/xsts/authorize",
        Body::Json(&json!({
            "Properties": {"SandboxId": "RETAIL", "UserTokens": [field(&xbl, "Token")?]},
            "RelyingParty": "rp://api.minecraftservices.com/", "TokenType": "JWT"
        })),
    )?;
    let hash = field(&xsts["DisplayClaims"]["xui"][0], "uhs")?;
    let identity = format!("XBL3.0 x={hash};{}", field(&xsts, "Token")?);
    let mc = post(&format!("{API}/authentication/login_with_xbox"), Body::Json(&json!({"identityToken": identity})))?;
    let token = field(&mc, "access_token")?;
    let p = profile(&token)?;
    let s = Session { name: field(&p, "name")?, uuid: field(&p, "id")?, token, expires: now() + mc["expires_in"].as_u64().unwrap_or(3600).saturating_sub(300) };
    secret(&s.uuid)?.set_secret(refresh.as_bytes())?;
    remember(&s, &p)?;
    SESSIONS.lock().unwrap().insert(s.uuid.clone(), s.clone());
    Ok(s)
}

/// Fails with a clear message when the account does not own the game.
fn profile(token: &str) -> Res<Value> {
    match net::request("GET", &format!("{API}/minecraft/profile"), &[("Authorization", &format!("Bearer {token}"))], Body::None)? {
        (200, v) => Ok(v),
        (404, _) => Err("This account does not own Minecraft: Java Edition, or has no player name yet.".into()),
        (s, _) => Err(format!("Minecraft services answered with HTTP {s}.").into()),
    }
}

fn remember(s: &Session, p: &Value) -> Res<()> {
    let active = |v: &Value| list(v).iter().find(|x| x["state"] == "ACTIVE").cloned().unwrap_or_default();
    let skin = active(&p["skins"]);
    let https = |v: &Value| v.as_str().unwrap_or("").replace("http://", "https://");
    let capes: Vec<Value> = list(&p["capes"]).iter().map(|c| json!({"id": c["id"], "name": c["alias"], "url": https(&c["url"]), "active": c["state"] == "ACTIVE"})).collect();
    let entry = json!({"uuid": s.uuid, "name": s.name, "skin": https(&skin["url"]), "slim": skin["variant"] == "SLIM", "capes": capes, "at": now()});
    let mut l = load();
    match l.iter_mut().find(|a| a["uuid"] == s.uuid.as_str()) {
        Some(a) => *a = entry,
        None => l.push(entry),
    }
    save(&l)
}

fn active() -> Option<String> {
    let uuid = store::settings()["activeAccount"].as_str().unwrap_or("").to_string();
    load().iter().any(|a| a["uuid"] == uuid.as_str()).then_some(uuid)
}

pub fn signed_in() -> bool {
    active().is_some()
}

/// The active account with a valid token. None means nobody signed in.
pub fn session() -> Res<Option<Session>> {
    let Some(uuid) = active() else { return Ok(None) };
    // The launcher renews the token at its start, so Play may have to wait for that instead of asking a second time.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = SESSIONS.lock().unwrap().get(&uuid).filter(|s| s.expires > now()) {
        return Ok(Some(s.clone()));
    }
    let refresh = secret(&uuid)?.get_secret().map_err(|_| "Your session is gone. Please sign in again on the Accounts page.")?;
    let refresh = String::from_utf8(refresh)?;
    let form = [("client_id", client_id()?), ("grant_type", "refresh_token"), ("refresh_token", refresh.as_str()), ("scope", SCOPE)];
    let t = post(&format!("{OAUTH}/token"), Body::Form(&form))?;
    if t["error"] == "invalid_grant" {
        return Err("Your session expired. Please sign in again on the Accounts page.".into());
    }
    finish(&t).map(Some)
}

fn need_session() -> Res<Session> {
    session()?.ok_or_else(|| "Sign in with Microsoft first.".into())
}

// ── Skins and capes ────────────────────────────────────────────────────────

pub fn refresh_profile() -> Res<Value> {
    let s = need_session()?;
    remember(&s, &profile(&s.token)?)?;
    Ok(accounts())
}

/// Accepts only PNG files with Minecraft's skin dimensions.
fn check_skin(data: &[u8]) -> Res<()> {
    let size = |i: usize| data.get(i..i + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap()));
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") || data.len() > 1 << 20 {
        return Err("Choose a PNG skin file.".into());
    }
    match (size(16), size(20)) {
        (Some(64), Some(64 | 32)) => Ok(()),
        _ => Err("A Minecraft skin must be 64×64 or 64×32 pixels.".into()),
    }
}

fn skins_file() -> std::path::PathBuf {
    HOME.join("skins/library.json")
}

pub fn skins() -> Vec<Value> {
    store::read_json(&skins_file()).and_then(|v| v.as_array().cloned()).unwrap_or_default()
}

pub fn add_skin(path: &str, name: &str, slim: bool) -> Res<Value> {
    let data = fs::read(path)?;
    check_skin(&data)?;
    let file = format!("{:x}.png", now_ms());
    fs::create_dir_all(HOME.join("skins"))?;
    fs::write(HOME.join("skins").join(&file), data)?;
    let mut l = skins();
    let name: String = name.trim().chars().take(60).collect();
    l.push(json!({"file": file, "name": if name.is_empty() { "Skin".into() } else { name }, "slim": slim}));
    store::write_json(&skins_file(), &json!(l))?;
    Ok(json!(l))
}

pub fn edit_skin(file: &str, name: Option<&str>, slim: Option<bool>, delete: bool) -> Res<Value> {
    let mut l = skins();
    if !l.iter().any(|s| s["file"] == file) {
        return Err("This skin no longer exists.".into());
    }
    if delete {
        l.retain(|s| s["file"] != file);
        fs::remove_file(HOME.join("skins").join(safe_name(file)?)).ok();
    }
    for s in l.iter_mut().filter(|s| s["file"] == file) {
        if let Some(n) = name.filter(|n| !n.trim().is_empty()) {
            s["name"] = json!(n.trim());
        }
        if let Some(v) = slim {
            s["slim"] = json!(v);
        }
    }
    store::write_json(&skins_file(), &json!(l))?;
    Ok(json!(l))
}

/// Uploads a library skin to the active account.
pub fn apply_skin(file: &str) -> Res<Value> {
    let s = need_session()?;
    let skin = skins().into_iter().find(|s| s["file"] == file).ok_or("This skin no longer exists.")?;
    let data = fs::read(HOME.join("skins").join(safe_name(file)?))?;
    check_skin(&data)?;
    let edge = format!("qzi{:x}", now_ms());
    let variant = if skin["slim"] == true { "slim" } else { "classic" };
    let mut body = format!("--{edge}\r\nContent-Disposition: form-data; name=\"variant\"\r\n\r\n{variant}\r\n--{edge}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"skin.png\"\r\nContent-Type: image/png\r\n\r\n").into_bytes();
    body.extend(data);
    body.extend(format!("\r\n--{edge}--\r\n").as_bytes());
    HTTP.post(format!("{API}/minecraft/profile/skins"))
        .header("Authorization", format!("Bearer {}", s.token))
        .header("Content-Type", format!("multipart/form-data; boundary={edge}"))
        .send(&body)
        .map_err(|e| format!("Minecraft did not accept the skin ({e})."))?;
    refresh_profile()
}

/// An empty id hides the cape.
pub fn set_cape(id: &str) -> Res<Value> {
    let s = need_session()?;
    let url = format!("{API}/minecraft/profile/capes/active");
    let auth = format!("Bearer {}", s.token);
    let head = [("Authorization", auth.as_str())];
    let body = json!({"capeId": id});
    let (status, _) = if id.is_empty() { net::request("DELETE", &url, &head, Body::None)? } else { net::request("PUT", &url, &head, Body::Json(&body))? };
    if status >= 300 {
        return Err(format!("Minecraft did not accept the cape (HTTP {status}).").into());
    }
    refresh_profile()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skin_files_are_checked() {
        let png = |w: u32, h: u32| [b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".as_slice(), &w.to_be_bytes(), &h.to_be_bytes()].concat();
        assert!(check_skin(&png(64, 64)).is_ok());
        assert!(check_skin(&png(64, 32)).is_ok());
        assert!(check_skin(&png(128, 128)).is_err());
        assert!(check_skin(b"MZ").is_err());
    }

    #[test]
    fn sign_in_errors_are_readable() {
        assert!(field(&json!({"XErr": 2148916238u64}), "Token").unwrap_err().to_string().contains("child"));
        assert_eq!(field(&json!({"Token": "x"}), "Token").unwrap(), "x");
    }

    /// Uses a throwaway entry in the real Windows Credential Manager.
    #[test]
    fn tokens_survive_in_the_credential_manager() {
        let e = secret("self-test").unwrap();
        e.set_secret(b"abc").unwrap();
        assert_eq!(secret("self-test").unwrap().get_secret().unwrap(), b"abc");
        e.delete_credential().unwrap();
        assert!(secret("self-test").unwrap().get_secret().is_err());
    }

    #[test]
    fn browser_answers_are_checked() {
        // Example from RFC 7636, appendix B
        assert_eq!(base64url(&Sha256::digest("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk")), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_ne!(random().unwrap(), random().unwrap());
        let run = |paths: &'static [&'static str]| {
            let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = l.local_addr().unwrap().port();
            let t = std::thread::spawn(move || {
                paths.iter().map(|p| {
                    let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
                    write!(c, "GET {p} HTTP/1.1\r\n\r\n").unwrap();
                    let mut answer = String::new();
                    c.read_to_string(&mut answer).ok();
                    answer
                }).collect::<Vec<_>>()
            });
            (wait_for_browser(&l, "s1", ATTEMPT.load(Relaxed)).map_err(|e| e.to_string()), t.join().unwrap())
        };
        let (code, pages) = run(&["/favicon.ico", "/?code=evil&state=other", "/?code=a%2Fb&state=s1"]);
        assert_eq!(code.unwrap(), "a/b");
        assert!(pages[1].starts_with("HTTP/1.1 404") && pages[2].contains("close this page"));
        assert_eq!(run(&["/?error=access_denied&state=s1"]).0.unwrap_err(), "Sign-in cancelled.");
        assert!(run(&["/?error=server_error&error_description=Try+later&state=s1"]).0.unwrap_err().contains("Try later"));
    }
}
