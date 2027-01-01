use crate::Res;
use serde_json::Value;
use sha1::Digest;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub fn now() -> u64 {
    now_ms() / 1000
}

pub fn text<'a>(v: &'a Value, key: &str) -> Res<&'a str> {
    v[key].as_str().ok_or_else(|| format!("missing “{key}”").into())
}

pub fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

/// Text for the Windows API
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha1_hex(data: &[u8]) -> String {
    hex(&sha1::Sha1::digest(data))
}

pub fn sha1_file(path: &Path) -> Res<String> {
    let mut h = sha1::Sha1::new();
    let mut f = File::open(path)?;
    let mut buf = vec![0; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok(hex(&h.finalize()));
        }
        h.update(&buf[..n]);
    }
}

/// Joins an untrusted relative path. Rejects absolute paths, `..`, drive letters and reserved names.
pub fn safe_join(base: &Path, rel: &str) -> Res<PathBuf> {
    let bad = || format!("unsafe path in archive: {rel}");
    let mut out = base.to_path_buf();
    let mut parts = 0;
    let rel = rel.replace('\\', "/");
    if rel.starts_with('/') {
        return Err(bad().into());
    }
    for part in rel.split('/').filter(|p| !p.is_empty() && *p != ".") {
        let stem = part.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
        let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit());
        if part == ".." || device || part.ends_with(['.', ' ']) || part.contains([':', '*', '?', '"', '<', '>', '|', '\0']) {
            return Err(bad().into());
        }
        out.push(part);
        parts += 1;
    }
    if parts == 0 { Err(bad().into()) } else { Ok(out) }
}

/// A single file or folder name supplied by the UI or an API.
pub fn safe_name(name: &str) -> Res<&str> {
    safe_join(Path::new(""), name)?;
    if name.contains(['/', '\\']) { Err("invalid file name".into()) } else { Ok(name) }
}

/// Whether the file was written less than `secs` seconds ago.
pub fn younger(path: &Path, secs: u64) -> bool {
    fs::metadata(path).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e.as_secs() < secs))
}

pub fn copy_dir(from: &Path, to: &Path, skip: &dyn Fn(&Path) -> bool) -> Res<()> {
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from)? {
        let e = e?;
        let (src, dst) = (e.path(), to.join(e.file_name()));
        let kind = e.file_type()?;
        if skip(&src) || kind.is_symlink() {
            continue;
        }
        if kind.is_dir() { copy_dir(&src, &dst, skip)? } else { fs::copy(&src, &dst).map(|_| ())? }
    }
    Ok(())
}

pub fn dir_size(dir: &Path) -> u64 {
    fs::read_dir(dir).into_iter().flatten().flatten().fold(0, |sum, e| {
        sum + match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            Ok(t) if t.is_file() => e.metadata().map_or(0, |m| m.len()),
            _ => 0,
        }
    })
}

pub fn open_zip(path: &Path) -> Res<zip::ZipArchive<io::BufReader<File>>> {
    Ok(zip::ZipArchive::new(io::BufReader::new(File::open(path)?)).map_err(|_| "This file is not a valid ZIP archive.")?)
}

pub fn zip_text<R: Read + io::Seek>(z: &mut zip::ZipArchive<R>, name: &str) -> Res<String> {
    let mut out = Vec::new();
    z.by_name(name)?.take(64 << 20).read_to_end(&mut out)?;
    Ok(String::from_utf8_lossy(&out).trim_start_matches('\u{feff}').to_string())
}

/// Extracts entries under `prefix`. Limits total size, so a zip bomb cannot fill the disk.
pub fn extract(archive: &Path, prefix: &str, to: &Path, keep: &dyn Fn(&str) -> bool) -> Res<usize> {
    const MAX: u64 = 40 << 30;
    let mut z = open_zip(archive)?;
    let (mut total, mut count) = (0u64, 0);
    for i in 0..z.len() {
        let mut f = z.by_index(i)?;
        let name = f.name()?.to_string();
        let Some(rel) = name.strip_prefix(prefix).filter(|r| !r.is_empty()) else { continue };
        if f.is_dir() || f.is_symlink() || !keep(rel) {
            continue;
        }
        let path = safe_join(to, rel)?;
        fs::create_dir_all(path.parent().unwrap())?;
        total += io::copy(&mut (&mut f).take(MAX - total + 1), &mut File::create(path)?)?;
        if total > MAX {
            return Err("The archive is too large.".into());
        }
        count += 1;
    }
    Ok(count)
}

pub struct ZipOut(zip::ZipWriter<io::BufWriter<File>>);

impl ZipOut {
    pub fn create(path: &Path) -> Res<Self> {
        fs::create_dir_all(path.parent().ok_or("invalid path")?)?;
        Ok(Self(zip::ZipWriter::new(io::BufWriter::new(File::create(path)?))))
    }

    pub fn add(&mut self, name: &str, mut data: impl Read) -> Res<()> {
        // Jars and images are already compressed; storing them is far faster.
        let stored = [".jar", ".zip", ".png", ".mca", ".gz"].iter().any(|e| name.ends_with(e));
        let method = if stored { zip::CompressionMethod::Stored } else { zip::CompressionMethod::Deflated };
        self.0.start_file(name, zip::write::SimpleFileOptions::default().compression_method(method).large_file(true))?;
        io::copy(&mut data, &mut self.0)?;
        Ok(())
    }

    pub fn add_dir(&mut self, dir: &Path, prefix: &str, skip: &dyn Fn(&str) -> bool) -> Res<()> {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = format!("{prefix}{}", e.file_name().to_string_lossy());
            if skip(&name) {
                continue;
            }
            match e.file_type()? {
                t if t.is_dir() => self.add_dir(&e.path(), &format!("{name}/"), skip)?,
                t if t.is_file() => self.add(&name, File::open(e.path())?)?,
                _ => {}
            }
        }
        Ok(())
    }

    pub fn finish(self) -> Res<()> {
        Ok(self.0.finish()?.flush()?)
    }
}

/// Numeric-aware comparison, so 1.21.10 sorts after 1.21.9.
pub fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let key = |s: &str| -> Vec<(u64, String)> {
        s.split(['.', '-', '+', '_'])
            .map(|p| p.parse::<u64>().map_or_else(|_| (0, p.to_string()), |n| (n + 1, String::new())))
            .collect()
    };
    key(a).cmp(&key(b))
}

pub fn encode(s: &str) -> String {
    s.bytes().fold(String::new(), |mut o, b| {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { o.push(b as char) } else { o += &format!("%{b:02X}") }
        o
    })
}

pub fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let hex = b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(v) if b[i] == b'%' => {
                out.push(v);
                i += 3;
            }
            _ => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Windows reports errors in its own language; the launcher always speaks English.
pub fn say(e: &(dyn std::error::Error + 'static)) -> String {
    let mut cur = Some(e);
    while let Some(x) = cur {
        if let Some(code) = x.downcast_ref::<std::io::Error>().and_then(|x| x.raw_os_error()) {
            return match code {
                2 | 3 => "A file or folder was not found.".into(),
                5 => "Windows denied access to a file. Another program or a read-only folder may be the reason.".into(),
                32 | 33 => "A file is in use by another program. Close it and try again.".into(),
                39 | 112 => "There is not enough free disk space.".into(),
                206 => "A file path is too long for Windows. Use a data folder with a shorter path.".into(),
                183 | 80 => "A file with this name already exists.".into(),
                740 => "This file needs administrator rights.".into(),
                10050..=10065 | 11001 | 11004 => "There is no connection to the server. Check your internet connection.".into(),
                // SEC_E_DECRYPT_FAILURE
                -2146893008 => "The connection keeps delivering damaged data. Check your Wi-Fi or cable and try again.".into(),
                _ => format!("Windows reported error {code}."),
            };
        }
        cur = x.source();
    }
    e.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_paths() {
        let base = Path::new("C:/base");
        assert_eq!(safe_join(base, "config/a.toml").unwrap(), base.join("config").join("a.toml"));
        for bad in ["../evil", "a/../../evil", "/abs", "C:/abs", "\\\\srv\\x", "a\\..\\..\\b", "mods/nul", "COM1.txt", "a:stream", "x. ", ""] {
            assert!(safe_join(base, bad).is_err(), "{bad}");
        }
        assert!(safe_name("a/b").is_err());
    }

    #[test]
    fn versions_sort_naturally() {
        assert!(natural("1.21.10", "1.21.9").is_gt());
        assert!(natural("47.4.0", "47.10.0").is_lt());
        assert!(natural("26.1", "1.21.11").is_gt());
    }

    #[test]
    fn url_encoding() {
        assert_eq!(decode(&encode("a b/ż%")), "a b/ż%");
    }

    #[test]
    fn system_errors_are_english() {
        let e: Box<dyn std::error::Error + Send + Sync> = fs::read("no/such/file").unwrap_err().into();
        assert_eq!(say(&*e), "A file or folder was not found.");
    }
}
