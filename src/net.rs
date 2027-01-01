//! HTTP client, response cache and the download manager.

use crate::{Res, emit, store, util::*};
use serde_json::{Value, json};
use sha1::Digest;
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{Read, Write},
    path::PathBuf,
    sync::{
        Arc, Condvar, LazyLock, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed},
        mpsc::{Receiver, RecvTimeoutError, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};

const CANCELLED: &str = "Cancelled";

pub static HTTP: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .user_agent(concat!("qzi-minecraft/", env!("CARGO_PKG_VERSION")))
        .https_only(!cfg!(test))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .max_idle_connections(48)
        .max_idle_connections_per_host(32)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(Duration::from_secs(60)))
        .build()
        .into()
});

pub enum Body<'a> {
    None,
    Json(&'a Value),
    Form(&'a [(&'a str, &'a str)]),
}

/// One JSON request. Honors rate limits (429) and retries server errors. Returns status and body.
pub fn request(method: &str, url: &str, headers: &[(&str, &str)], body: Body) -> Res<(u16, Value)> {
    for attempt in 0..4u64 {
        let mut b = ureq::http::Request::builder().method(method).uri(url).header("Accept", "application/json");
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        let sent = match &body {
            Body::None => HTTP.configure_request(b.body(())?).http_status_as_error(false).build().pipe(|r| HTTP.run(r)),
            Body::Json(v) => {
                let r = b.header("Content-Type", "application/json").body(serde_json::to_vec(v)?)?;
                HTTP.configure_request(r).http_status_as_error(false).build().pipe(|r| HTTP.run(r))
            }
            Body::Form(f) => {
                let s = f.iter().map(|(k, v)| format!("{}={}", encode(k), encode(v))).collect::<Vec<_>>().join("&");
                let r = b.header("Content-Type", "application/x-www-form-urlencoded").body(s)?;
                HTTP.configure_request(r).http_status_as_error(false).build().pipe(|r| HTTP.run(r))
            }
        };
        let mut res = match sent {
            Ok(r) => r,
            Err(_) if attempt < 2 && method == "GET" => {
                thread::sleep(Duration::from_millis(400 << attempt));
                continue;
            }
            Err(e) => return Err(friendly(&e)),
        };
        let status = res.status().as_u16();
        if (status == 429 || (status >= 500 && method == "GET")) && attempt < 3 {
            let header = |n: &str| res.headers().get(n).and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
            let wait = header("retry-after").or(header("x-ratelimit-reset")).unwrap_or(1 << attempt);
            thread::sleep(Duration::from_secs(wait.clamp(1, 60)));
            continue;
        }
        let bytes = match res.body_mut().with_config().limit(64 << 20).read_to_vec() {
            Ok(b) => b,
            Err(_) if attempt < 3 && method == "GET" => continue,
            Err(e) => return Err(e.into()),
        };
        return Ok((status, serde_json::from_slice(&bytes).unwrap_or(Value::Null)));
    }
    Err("The server is busy. Try again in a minute.".into())
}

trait Pipe: Sized {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}
impl<T> Pipe for T {}

fn friendly(e: &ureq::Error) -> Box<dyn std::error::Error + Send + Sync> {
    match e {
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed | ureq::Error::Timeout(_) | ureq::Error::Io(_) => {
            "No connection to the server. Check your internet connection.".into()
        }
        e => e.to_string().into(),
    }
}

fn cache_file(url: &str) -> PathBuf {
    store::DATA.join("cache/http").join(sha1_hex(url.as_bytes()) + ".json")
}

pub fn get_with(url: &str, headers: &[(&str, &str)], ttl: u64) -> Res<Value> {
    let path = cache_file(url);
    let read = || fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    if younger(&path, ttl)
        && let Some(v) = read()
    {
        return Ok(v);
    }
    match request("GET", url, headers, Body::None) {
        Ok((200, v)) => {
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(&path, serde_json::to_vec(&v)?).ok();
            Ok(v)
        }
        Ok((404, _)) => Err("Not found (404).".into()),
        // A stale copy keeps installed profiles launchable offline.
        Ok((s, _)) => read().ok_or_else(|| format!("The server answered with HTTP {s}.").into()),
        Err(e) => read().ok_or(e),
    }
}

pub fn get(url: &str, ttl: u64) -> Res<Value> {
    get_with(url, &[], ttl)
}

/// Answers from the cache whatever its age, so a start never waits for a server. An old copy is renewed for the next time.
pub fn soon(url: &'static str, ttl: u64) -> Res<Value> {
    let path = cache_file(url);
    let Some(v) = fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()) else { return get(url, ttl) };
    if !younger(&path, ttl) {
        thread::spawn(move || get(url, ttl).ok());
    }
    Ok(v)
}

pub fn get_text(url: &str) -> Res<String> {
    Ok(HTTP.get(url).call()?.body_mut().read_to_string()?)
}

// â”€â”€ Bandwidth limit â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

static LIMIT: AtomicU64 = AtomicU64::new(0);
static PARALLEL: AtomicUsize = AtomicUsize::new(16);
static BUCKET: LazyLock<Mutex<Instant>> = LazyLock::new(|| Mutex::new(Instant::now()));

pub fn apply_limits(s: &Value) {
    LIMIT.store(s["speedLimit"].as_u64().unwrap_or(0) * 1024, Relaxed);
    PARALLEL.store(s["parallel"].as_u64().unwrap_or(16).clamp(1, 32) as usize, Relaxed);
}

fn throttle(bytes: usize) {
    let limit = LIMIT.load(Relaxed);
    if limit > 0 {
        let until = {
            let mut next = BUCKET.lock().unwrap();
            *next = (*next).max(Instant::now()) + Duration::from_secs_f64(bytes as f64 / limit as f64);
            *next
        };
        thread::sleep(until.saturating_duration_since(Instant::now()));
    }
}

const STALL: Duration = Duration::from_secs(20);

/// Reads on its own thread, because a socket read cannot be interrupted when the server goes silent.
fn chunks(mut from: impl Read + Send + 'static) -> Receiver<std::io::Result<Vec<u8>>> {
    let (tx, rx) = sync_channel(4);
    thread::spawn(move || {
        loop {
            let mut buf = vec![0; 1 << 16];
            let r = from.read(&mut buf).map(|n| {
                buf.truncate(n);
                buf
            });
            let last = r.as_ref().map_or(true, |b| b.is_empty());
            if matches!(&r, Ok(b) if b.is_empty()) || tx.send(r).is_err() || last {
                break;
            }
        }
    });
    rx
}

// â”€â”€ Tasks â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

type Work = Arc<dyn Fn(&Task) -> Res<Value> + Send + Sync>;

pub struct Task {
    id: u64,
    title: String,
    profile: String,
    /// Work in the background that is not shown in the interface
    quiet: bool,
    work: Work,
    info: Mutex<Info>,
    paused: AtomicBool,
    /// Paused by the launcher while Minecraft runs
    held: AtomicBool,
    cancelled: AtomicBool,
    bytes: AtomicU64,
    total: AtomicU64,
    files: AtomicUsize,
    file_total: AtomicUsize,
    active: Mutex<HashMap<String, (u64, u64)>>,
}

struct Info {
    state: &'static str,
    step: String,
    error: String,
    result: Value,
    last: (Instant, u64),
    speed: f64,
}

static TASKS: Mutex<Vec<Arc<Task>>> = Mutex::new(Vec::new());
static SLOTS: (Mutex<usize>, Condvar) = (Mutex::new(2), Condvar::new());
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Queues work. Two tasks run at once; the rest wait their turn.
pub fn spawn(title: impl Into<String>, profile: &str, work: impl Fn(&Task) -> Res<Value> + Send + Sync + 'static) -> u64 {
    let task = Arc::new(create(title.into(), profile, false, Arc::new(work)));
    TASKS.lock().unwrap().push(task.clone());
    emit("task", task.json());
    let id = task.id;
    start(task);
    id
}

fn create(title: String, profile: &str, quiet: bool, work: Work) -> Task {
    Task {
        id: NEXT_ID.fetch_add(1, Relaxed),
        title,
        profile: profile.into(),
        quiet,
        work,
        info: Mutex::new(Info { state: "queued", step: String::new(), error: String::new(), result: Value::Null, last: (Instant::now(), 0), speed: 0.0 }),
        paused: AtomicBool::new(false),
        held: AtomicBool::new(false),
        cancelled: AtomicBool::new(false),
        bytes: AtomicU64::new(0),
        total: AtomicU64::new(0),
        files: AtomicUsize::new(0),
        file_total: AtomicUsize::new(0),
        active: Default::default(),
    }
}

fn start(task: Arc<Task>) {
    thread::spawn(move || {
        let mut free = SLOTS.0.lock().unwrap();
        while *free == 0 && !task.cancelled.load(Relaxed) {
            free = SLOTS.1.wait_timeout(free, Duration::from_millis(300)).unwrap().0;
        }
        let took = *free > 0;
        *free -= took as usize;
        drop(free);
        task.set("running", "Starting");
        let work = task.work.clone();
        let result = task.check().and_then(|_| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&task))).unwrap_or_else(|_| Err("Internal error. Please retry.".into()))
        });
        if took {
            *SLOTS.0.lock().unwrap() += 1;
            SLOTS.1.notify_one();
        }
        {
            let mut i = task.info.lock().unwrap();
            i.speed = 0.0;
            match result {
                Ok(v) => (i.state, i.result) = ("done", v),
                Err(_) if task.cancelled.load(Relaxed) => i.state = "cancelled",
                Err(e) => (i.state, i.error) = ("failed", say(&*e)),
            }
        }
        task.active.lock().unwrap().clear();
        emit("task", task.json());
        emit("profiles", Value::Null);
    });
}

/// Downloads that are already running wait while the game runs. Tasks started later are not affected.
pub fn hold(on: bool) {
    let all: Vec<_> = TASKS.lock().unwrap().iter().filter(|t| ["queued", "running", "paused"].contains(&t.info.lock().unwrap().state)).cloned().collect();
    for t in all {
        t.held.store(on, Relaxed);
        emit("task", t.json());
    }
}

pub fn tasks() -> Value {
    TASKS.lock().unwrap().iter().rev().map(|t| t.json()).collect()
}

pub fn has_active() -> bool {
    TASKS.lock().unwrap().iter().any(|t| ["queued", "running", "paused"].contains(&t.info.lock().unwrap().state))
}

pub fn task_action(id: u64, action: &str) -> Res<Value> {
    let mut all = TASKS.lock().unwrap();
    if action == "clear" {
        all.retain(|t| ["queued", "running", "paused"].contains(&t.info.lock().unwrap().state));
        return Ok(Value::Null);
    }
    let t = all.iter().find(|t| t.id == id).ok_or("This download no longer exists.")?.clone();
    drop(all);
    match action {
        "pause" => t.paused.store(true, Relaxed),
        "resume" => {
            t.paused.store(false, Relaxed);
            t.held.store(false, Relaxed);
        }
        "cancel" => {
            t.held.store(false, Relaxed);
            t.cancelled.store(true, Relaxed);
            t.paused.store(false, Relaxed);
        }
        "retry" => {
            let mut i = t.info.lock().unwrap();
            if !["failed", "cancelled"].contains(&i.state) {
                return Err("This task is still running.".into());
            }
            (i.state, i.error) = ("queued", String::new());
            drop(i);
            t.cancelled.store(false, Relaxed);
            for n in [&t.bytes, &t.total] {
                n.store(0, Relaxed);
            }
            t.files.store(0, Relaxed);
            t.file_total.store(0, Relaxed);
            start(t.clone());
        }
        _ => return Err("unknown action".into()),
    }
    let s = t.json();
    emit("task", s.clone());
    Ok(s)
}

#[derive(Clone, Default)]
pub struct Job {
    pub url: String,
    pub path: PathBuf,
    pub sha1: Option<String>,
    pub sha512: Option<String>,
    pub sha256: Option<String>,
    pub size: Option<u64>,
    /// Other places to try when `url` fails.
    pub mirrors: Vec<String>,
    /// Keep a copy in the shared cache, so another profile does not download it again.
    pub cache: bool,
}

impl Job {
    /// Builds a job from a Mojang-style `{url, sha1, size}` object.
    pub fn mojang(v: &Value, path: PathBuf) -> Res<Self> {
        Ok(Self { url: text(v, "url")?.into(), path, sha1: Some(text(v, "sha1")?.into()), size: v["size"].as_u64(), ..Default::default() })
    }

    /// Size is enough: only verified files ever get their final name.
    fn present(&self) -> bool {
        fs::metadata(&self.path).is_ok_and(|m| self.size.is_none_or(|s| s == m.len()))
    }

    fn cache_path(&self) -> Option<PathBuf> {
        let h = self.sha1.as_ref().filter(|h| self.cache && h.len() == 40)?;
        Some(store::DATA.join("cache/files").join(&h[..2]).join(h))
    }
}

impl Task {
    fn set(&self, state: &'static str, step: &str) {
        let mut i = self.info.lock().unwrap();
        i.state = state;
        i.step = step.into();
        drop(i);
        self.tell();
    }

    pub fn step(&self, step: impl AsRef<str>) {
        self.set("running", step.as_ref());
    }

    fn tell(&self) {
        if !self.quiet {
            emit("task", self.json());
        }
    }

    pub fn json(&self) -> Value {
        let bytes = self.bytes.load(Relaxed);
        let mut i = self.info.lock().unwrap();
        let dt = i.last.0.elapsed().as_secs_f64();
        if dt > 0.7 {
            let now = bytes.saturating_sub(i.last.1) as f64 / dt;
            i.speed = if i.speed == 0.0 { now } else { i.speed * 0.6 + now * 0.4 };
            i.last = (Instant::now(), bytes);
        }
        let held = self.held.load(Relaxed);
        let paused = (held || self.paused.load(Relaxed)) && i.state == "running";
        let total = self.total.load(Relaxed);
        let active: Vec<_> = self.active.lock().unwrap().iter().take(6).map(|(n, (d, t))| json!({"name": n, "done": d, "total": t})).collect();
        json!({
            "id": self.id, "title": self.title, "profile": self.profile, "step": i.step, "held": held, "error": i.error, "result": i.result,
            "state": if paused { "paused" } else { i.state }, "bytes": bytes, "total": total, "speed": i.speed,
            "eta": if i.speed > 1.0 && total > bytes { ((total - bytes) as f64 / i.speed) as u64 } else { 0 },
            "files": self.files.load(Relaxed), "fileTotal": self.file_total.load(Relaxed), "active": active
        })
    }

    /// Progress of work that is not a download.
    pub fn expect(&self, bytes: u64, files: usize) {
        self.total.store(bytes, Relaxed);
        self.file_total.store(files, Relaxed);
    }

    pub fn advance(&self, bytes: u64) {
        self.bytes.fetch_add(bytes, Relaxed);
        self.files.fetch_add(1, Relaxed);
    }

    /// Blocks while paused and fails once cancelled.
    pub fn check(&self) -> Res<()> {
        while (self.paused.load(Relaxed) || self.held.load(Relaxed)) && !self.cancelled.load(Relaxed) {
            thread::sleep(Duration::from_millis(150));
        }
        if self.cancelled.load(Relaxed) { Err(CANCELLED.into()) } else { Ok(()) }
    }

    pub fn fetch(&self, mut jobs: Vec<Job>) -> Res<()> {
        jobs.retain(|j| !j.present());
        // Two assets may share one hash, which means one file on disk.
        jobs.sort_by(|a, b| a.path.cmp(&b.path));
        jobs.dedup_by(|a, b| a.path == b.path);
        if jobs.is_empty() {
            return self.check();
        }
        self.file_total.fetch_add(jobs.len(), Relaxed);
        self.total.fetch_add(jobs.iter().filter_map(|j| j.size).sum(), Relaxed);
        // Large files first, so one big jar does not trail at the end.
        jobs.sort_by_key(|j| std::cmp::Reverse(j.size.unwrap_or(u64::MAX)));
        let (next, finished) = (AtomicUsize::new(0), AtomicBool::new(false));
        let worker = || -> Res<()> {
            while let Some(j) = jobs.get(next.fetch_add(1, Relaxed)) {
                if let Err(e) = self.download(j) {
                    next.store(jobs.len(), Relaxed);
                    return Err(e);
                }
                self.files.fetch_add(1, Relaxed);
            }
            Ok(())
        };
        thread::scope(|s| {
            s.spawn(|| {
                while !finished.load(Relaxed) {
                    self.tell();
                    thread::sleep(Duration::from_millis(250));
                }
            });
            let threads: Vec<_> = (0..PARALLEL.load(Relaxed).min(jobs.len())).map(|_| s.spawn(worker)).collect();
            let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap_or_else(|_| Err("Download thread failed.".into()))).collect();
            finished.store(true, Relaxed);
            results.into_iter().collect()
        })
    }

    fn download(&self, j: &Job) -> Res<()> {
        self.check()?;
        fs::create_dir_all(j.path.parent().ok_or("invalid path")?)?;
        let cached = j.cache_path();
        if let Some(c) = &cached
            && c.exists()
            && Some(sha1_file(c)?) == j.sha1
        {
            fs::copy(c, &j.path)?;
            self.bytes.fetch_add(j.size.unwrap_or(0), Relaxed);
            return Ok(());
        }
        let name = j.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut part = j.path.clone().into_os_string();
        part.push(format!(".{}.part", self.id));
        let part = PathBuf::from(part);
        fs::remove_file(&part).ok();
        let len = |p: &PathBuf| fs::metadata(p).map_or(0, |m| m.len());
        // A bad connection breaks large files again and again, so only tries that bring nothing new count.
        let (mut last, mut tries, mut best) = (String::new(), 0, 0);
        while tries < 4 {
            for url in std::iter::once(&j.url).chain(&j.mirrors) {
                let r = self.stream(j, url, &name, &part);
                self.active.lock().unwrap().remove(&name);
                match r {
                    Ok(()) => {
                        if j.size.is_none() {
                            self.total.fetch_add(len(&j.path), Relaxed);
                        }
                        if let Some(c) = cached {
                            fs::create_dir_all(c.parent().unwrap())?;
                            fs::copy(&j.path, c).ok();
                        }
                        return Ok(());
                    }
                    Err(e) => {
                        if let Err(e) = self.check() {
                            self.discard(&part);
                            return Err(e);
                        }
                        last = say(&*e);
                        if len(&part) > best {
                            (best, tries) = (len(&part), 0);
                        }
                    }
                }
            }
            thread::sleep(Duration::from_millis(250 << tries));
            tries += 1;
        }
        self.discard(&part);
        Err(format!("Could not download {name}: {last}").into())
    }

    /// Removes an unfinished file and takes its bytes out of the progress.
    fn discard(&self, part: &PathBuf) {
        self.bytes.fetch_sub(fs::metadata(part).map_or(0, |m| m.len()), Relaxed);
        fs::remove_file(part).ok();
    }

    fn stream(&self, j: &Job, url: &str, name: &str, part: &PathBuf) -> Res<()> {
        let sha1 = match (&j.sha1, j.sha512.as_ref().or(j.sha256.as_ref())) {
            (Some(s), _) => Some(s.clone()),
            (None, Some(_)) => None,
            // Maven repositories publish the checksum next to the file.
            (None, None) => Some(get_text(&format!("{url}.sha1"))?.split_whitespace().next().unwrap_or("").to_string()),
        };
        // Continues an interrupted file. The checksum at the end covers all of it.
        let mut have = fs::metadata(part).map_or(0, |m| m.len());
        // Large files may take longer than a normal answer; `chunks` notices a dead connection instead.
        let mut req = HTTP.get(url).config().timeout_recv_body(None).build();
        if have > 0 {
            req = req.header("Range", format!("bytes={have}-")).header("Accept-Encoding", "identity");
        }
        let res = match req.call() {
            Ok(r) => r,
            Err(e) => {
                if matches!(e, ureq::Error::StatusCode(416)) {
                    self.discard(part);
                }
                return Err(friendly(&e));
            }
        };
        let resumed = res.headers().get("content-range").and_then(|v| v.to_str().ok()).is_some_and(|v| v.starts_with(&format!("bytes {have}-")));
        if have > 0 && !(res.status() == 206 && resumed) {
            self.discard(part);
            if res.status() == 206 {
                return Err("the server sent the wrong part of the file".into());
            }
            have = 0;
        }
        let size = j.size.or(res.body().content_length().map(|n| n + have)).unwrap_or(0);
        let (mut h1, mut h2, mut h5) = (sha1::Sha1::new(), sha2::Sha256::new(), sha2::Sha512::new());
        if have > 0 {
            let mut old = File::open(part)?;
            let mut buf = vec![0; 1 << 16];
            loop {
                let n = old.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                h1.update(&buf[..n]);
                h2.update(&buf[..n]);
                h5.update(&buf[..n]);
            }
        }
        self.active.lock().unwrap().insert(name.into(), (have, size));
        let mut out = fs::OpenOptions::new().create(true).append(true).open(part)?;
        let chunks = chunks(res.into_body().into_reader());
        loop {
            self.check()?;
            let buf = match chunks.recv_timeout(STALL) {
                Ok(b) => b?,
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => return Err("the connection stopped responding".into()),
            };
            throttle(buf.len());
            out.write_all(&buf)?;
            h1.update(&buf);
            if j.sha256.is_some() {
                h2.update(&buf);
            }
            if j.sha512.is_some() {
                h5.update(&buf);
            }
            self.bytes.fetch_add(buf.len() as u64, Relaxed);
            self.active.lock().unwrap().entry(name.into()).or_insert((0, size)).0 += buf.len() as u64;
        }
        drop(out);
        let bad1 = sha1.is_some_and(|s| !s.eq_ignore_ascii_case(&hex(&h1.finalize())));
        let bad5 = j.sha512.as_ref().is_some_and(|s| !s.eq_ignore_ascii_case(&hex(&h5.finalize())));
        let bad2 = j.sha256.as_ref().is_some_and(|s| !s.eq_ignore_ascii_case(&hex(&h2.finalize())));
        if bad1 || bad2 || bad5 {
            self.discard(part);
            return Err("the file is damaged (checksum mismatch)".into());
        }
        Ok(fs::rename(part, &j.path)?)
    }
}

pub fn wait(id: u64) -> Res<Value> {
    loop {
        let t = TASKS.lock().unwrap().iter().find(|t| t.id == id).cloned().ok_or("This task was removed from the list.")?;
        let v = t.json();
        match v["state"].as_str().unwrap() {
            "done" => return Ok(v["result"].clone()),
            "failed" | "cancelled" => return Err(format!("{}: {}", v["step"], v["error"]).into()),
            _ => thread::sleep(Duration::from_millis(100)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sends one block, then goes silent like a dead connection.
    struct Silent(bool);
    impl Read for Silent {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if std::mem::replace(&mut self.0, true) {
                thread::sleep(Duration::from_secs(5));
            }
            buf[..3].copy_from_slice(b"abc");
            Ok(3)
        }
    }

    /// The server breaks the connection every 50 KB, more often than the number of tries.
    #[test]
    fn continues_broken_downloads() {
        let data: Vec<u8> = (0..500_000u32).map(|i| (i % 251) as u8).collect();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", server.local_addr().unwrap());
        let body = data.clone();
        thread::spawn(move || {
            for c in server.incoming() {
                let mut c = c.unwrap();
                let (mut head, mut b) = (Vec::new(), [0]);
                while !head.ends_with(b"\r\n\r\n") && c.read(&mut b).unwrap() > 0 {
                    head.push(b[0]);
                }
                let head = String::from_utf8(head).unwrap().to_lowercase();
                let from: usize = head.split("range: bytes=").nth(1).map_or(0, |r| r.split('-').next().unwrap().parse().unwrap());
                let status = if from > 0 { format!("206 Partial Content\r\nContent-Range: bytes {from}-{}/{}", body.len() - 1, body.len()) } else { "200 OK".into() };
                write!(c, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len() - from).unwrap();
                c.write_all(&body[from..body.len().min(from + 50_000)]).unwrap();
            }
        });
        let path = std::env::temp_dir().join(format!("qzi-resume-{}", std::process::id()));
        let job = Job { url, path: path.clone(), sha1: Some(sha1_hex(&data)), size: Some(data.len() as u64), ..Default::default() };
        let id = spawn("test", "", move |t| {
            t.fetch(vec![job.clone()])?;
            Ok(json!(t.bytes.load(Relaxed)))
        });
        let bytes = wait(id).unwrap();
        assert!(fs::read(&path).unwrap() == data);
        assert_eq!(bytes, data.len());
        fs::remove_file(path).ok();
    }

    #[test]
    fn notices_silent_connections() {
        let c = chunks(Silent(false));
        assert_eq!(c.recv_timeout(Duration::from_secs(2)).unwrap().unwrap(), b"abc");
        assert_eq!(c.recv_timeout(Duration::from_millis(50)).unwrap_err(), RecvTimeoutError::Timeout);
        let c = chunks(&b"xy"[..]);
        assert_eq!(c.recv().unwrap().unwrap(), b"xy");
        assert!(c.recv().is_err());
    }
}