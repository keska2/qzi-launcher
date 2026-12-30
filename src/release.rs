//! Finds the newest installer among the GitHub releases. Same rules as the download button on the website.

use serde_json::{Value, json};

pub const RELEASES: &str = "https://api.github.com/repos/keska2/qzi-launcher/releases?per_page=30";
const DOWNLOADS: &str = "https://github.com/keska2/qzi-launcher/releases/download/";

/// Version in the name of an installer, also as numbers, so that `3.10.0` is newer than `3.9.0`.
fn version(file: &str) -> Option<([u32; 3], &str)> {
    let v = file.strip_prefix("QZI-Launcher-Setup-")?.strip_suffix(".exe")?;
    let parts: Vec<u32> = v.split('.').map(|p| p.bytes().all(|b| b.is_ascii_digit()).then(|| p.parse().ok())?).collect::<Option<_>>()?;
    Some((parts.try_into().ok()?, v))
}

/// The newest release as an update manifest. An installer without a checksum from GitHub is never offered.
pub fn newest(releases: &Value) -> Option<Value> {
    let mut best: Option<([u32; 3], Value)> = None;
    for r in releases.as_array()?.iter().filter(|r| r["draft"] == false && r["prerelease"] == false) {
        for a in r["assets"].as_array().into_iter().flatten().filter(|a| a["state"] == "uploaded") {
            let Some((n, version)) = a["name"].as_str().and_then(version) else { continue };
            let sha256 = a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).unwrap_or("");
            let url = a["browser_download_url"].as_str().unwrap_or("");
            if sha256.len() == 64 && url.starts_with(DOWNLOADS) && best.as_ref().is_none_or(|b| n > b.0) {
                best = Some((n, json!({"version": version, "url": url, "sha256": sha256, "size": a["size"], "notes": r["body"].as_str().unwrap_or("").trim()})));
            }
        }
    }
    best.map(|b| b.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rel(v: &str) -> Value {
        json!({"draft": false, "prerelease": false, "body": "Notes\n", "assets": [
            {"name": "other.zip", "state": "uploaded"},
            {"name": format!("QZI-Launcher-Setup-{v}.exe"), "state": "uploaded", "size": 9, "digest": format!("sha256:{}", "aB".repeat(32)),
             "browser_download_url": format!("{DOWNLOADS}v{v}/QZI-Launcher-Setup-{v}.exe")}]})
    }

    #[test]
    fn picks_highest_number() {
        let r = newest(&json!([rel("3.9.0"), rel("3.10.0"), rel("3.2.0")])).unwrap();
        assert_eq!((&r["version"], &r["notes"], &r["size"]), (&json!("3.10.0"), &json!("Notes"), &json!(9)));
        for none in [json!([]), json!({"message": "rate limit"})] {
            assert_eq!(newest(&none), None);
        }
    }

    #[test]
    fn refuses_unsafe_or_unfinished() {
        for (path, v) in [
            ("/draft", json!(true)),
            ("/prerelease", json!(true)),
            ("/assets/1/state", json!("starter")),
            ("/assets/1/digest", json!(null)),
            ("/assets/1/digest", json!("sha256:12")),
            ("/assets/1/browser_download_url", json!("https://example.com/x.exe")),
            ("/assets/1/name", json!("QZI-Launcher-Setup-+4.0.0.exe")),
            ("/assets/1/name", json!("QZI-Launcher-Setup-4.0.exe")),
        ] {
            let mut r = rel("4.0.0");
            *r.pointer_mut(path).unwrap() = v;
            assert_eq!(newest(&json!([r])), None, "{path}");
        }
    }
}
