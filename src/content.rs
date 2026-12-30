//! Modrinth and CurseForge behind one shape, plus installing content with its dependencies.

use crate::{
    Res,
    net::{self, Body, Job, Task},
    store,
    util::*,
};
use serde_json::{Value, json};
use std::{collections::HashSet, fs, path::PathBuf};

pub const MR: &str = "https://api.modrinth.com/v2";
pub const CF: &str = "https://api.curseforge.com/v1";

fn cf_class(kind: &str) -> u64 {
    match kind {
        "modpack" => 4471,
        "resourcepack" => 12,
        "shader" => 6552,
        "datapack" => 6945,
        _ => 6,
    }
}

fn cf_kind(class: u64) -> &'static str {
    match class {
        4471 => "modpack",
        12 => "resourcepack",
        6552 => "shader",
        6945 => "datapack",
        _ => "mod",
    }
}

fn cf_loader(l: &str) -> u64 {
    match l {
        "forge" => 1,
        "fabric" => 4,
        "quilt" => 5,
        "neoforge" => 6,
        _ => 0,
    }
}

fn cf_key() -> Res<String> {
    let k = store::settings()["curseforgeKey"].as_str().unwrap_or("").trim().to_string();
    if k.is_empty() { Err("CurseForge needs an API key. Add your key in Settings › Integrations.".into()) } else { Ok(k) }
}

fn cf_get(path: &str, ttl: u64) -> Res<Value> {
    let key = cf_key()?;
    net::get_with(&format!("{CF}{path}"), &[("x-api-key", &key)], ttl)
        .map_err(|e| if e.to_string().contains("403") { "CurseForge rejected the API key. Check it in Settings › Integrations.".into() } else { e })
}

pub fn cf_post(path: &str, body: &Value) -> Res<Value> {
    let key = cf_key()?;
    match net::request("POST", &format!("{CF}{path}"), &[("x-api-key", &key)], Body::Json(body))? {
        (200, v) => Ok(v["data"].clone()),
        (403, _) => Err("CurseForge rejected the API key. Check it in Settings › Integrations.".into()),
        (s, _) => Err(format!("CurseForge answered with HTTP {s}.").into()),
    }
}

pub fn mr_post(path: &str, body: &Value) -> Res<Value> {
    match net::request("POST", &format!("{MR}{path}"), &[], Body::Json(body))? {
        (200, v) => Ok(v),
        (s, _) => Err(format!("Modrinth answered with HTTP {s}.").into()),
    }
}

/// Quilt runs Fabric mods too.
fn mr_loaders(loader: &str) -> Vec<&str> {
    if loader == "quilt" { vec!["quilt", "fabric"] } else { vec![loader] }
}

// ── Browsing ───────────────────────────────────────────────────────────────

/// Searches and marks what cannot be used together with the renderer of the chosen profile.
pub fn search(a: &Value) -> Res<Value> {
    let mut r = find(a)?;
    if let Some(id) = a["profile"].as_str().filter(|i| !i.is_empty())
        && let Some(hits) = r["hits"].as_array_mut()
    {
        crate::graphics::mark_blocked(id, hits);
    }
    Ok(r)
}

fn find(a: &Value) -> Res<Value> {
    let s = |k: &str| a[k].as_str().unwrap_or("");
    let (kind, loader, mc) = (if s("kind").is_empty() { "mod" } else { s("kind") }, s("loader"), s("mc"));
    let (offset, limit) = (a["offset"].as_u64().unwrap_or(0), a["limit"].as_u64().unwrap_or(24).clamp(1, 50));
    if s("source") == "all" {
        return search_all(a);
    }
    if s("source") == "curseforge" {
        let sort = match s("sort") {
            "downloads" => 6,
            "updated" => 3,
            "newest" => 11,
            _ => 2,
        };
        let mut url = format!(
            "/mods/search?gameId=432&classId={}&searchFilter={}&sortField={sort}&sortOrder=desc&index={}&pageSize={limit}",
            cf_class(kind),
            encode(s("query")),
            offset.min(9900)
        );
        if !mc.is_empty() {
            url += &format!("&gameVersion={}", encode(mc));
        }
        if kind == "mod" && cf_loader(loader) > 0 {
            url += &format!("&modLoaderType={}", cf_loader(loader));
        }
        if !s("category").is_empty() {
            url += &format!("&categoryId={}", encode(s("category")));
        }
        let v = cf_get(&url, 300)?;
        let hits: Vec<_> = list(&v["data"]).iter().map(cf_project).collect();
        return Ok(json!({"hits": hits, "total": v["pagination"]["totalCount"].as_u64().unwrap_or(0).min(9900), "limit": limit}));
    }
    let mut facets = if kind == "any" { vec![["mod", "modpack", "resourcepack", "shader"].iter().map(|k| format!("project_type:{k}")).collect()] } else { vec![vec![format!("project_type:{kind}")]] };
    // Only projects that were published in the last days, for the list of rising ones
    if let Some(days) = a["days"].as_u64() {
        facets.push(vec![format!("created_timestamp>={}", (now() / 86_400).saturating_sub(days) * 86_400)]);
    }
    if !mc.is_empty() {
        facets.push(vec![format!("versions:{mc}")]);
    }
    if ["mod", "modpack"].contains(&kind) && !loader.is_empty() && loader != "vanilla" {
        facets.push(mr_loaders(loader).iter().map(|l| format!("categories:{l}")).collect());
    }
    if !s("category").is_empty() {
        facets.push(vec![format!("categories:{}", s("category"))]);
    }
    // `client` also finds mods that merely may run on a client; `server` works the same way.
    if ["client", "server"].contains(&s("side")) {
        facets.push(["required", "optional"].iter().map(|v| format!("{}_side:{v}", s("side"))).collect());
    }
    if a["open"] == true {
        facets.push(vec!["open_source:true".into()]);
    }
    let sort = if ["downloads", "updated", "newest", "follows"].contains(&s("sort")) { s("sort") } else { "relevance" };
    let url = format!("{MR}/search?query={}&facets={}&index={sort}&offset={offset}&limit={limit}", encode(s("query")), encode(&json!(facets).to_string()));
    let v = net::get(&url, 300)?;
    let hits: Vec<_> = list(&v["hits"])
        .iter()
        .map(|h| {
            json!({
                "source": "modrinth", "kind": h["project_type"], "id": h["project_id"], "slug": h["slug"], "title": h["title"], "description": h["description"],
                "author": h["author"], "icon": h["icon_url"], "downloads": h["downloads"], "categories": h["display_categories"], "updated": h["date_modified"],
                "shot": h["featured_gallery"].as_str().or(h["gallery"][0].as_str())
            })
        })
        .collect();
    Ok(json!({"hits": hits, "total": v["total_hits"], "limit": limit}))
}

/// Both sources at once. The same project on both sites is shown once.
fn search_all(a: &Value) -> Res<Value> {
    let one = |source: &str| {
        let mut a = a.clone();
        a["source"] = json!(source);
        // Categories have different ids on the two sites.
        if source == "curseforge" {
            a["category"] = json!("");
        }
        find(&a)
    };
    let (m, c) = std::thread::scope(|s| {
        let c = s.spawn(|| one("curseforge"));
        (one("modrinth"), c.join().unwrap_or_else(|_| Err("search failed".into())))
    });
    let (m, c) = (m?, c.unwrap_or_default());
    let key = |h: &Value| h["title"].as_str().unwrap_or("").to_lowercase().replace(|c: char| !c.is_alphanumeric(), "");
    let mut seen: Vec<String> = Vec::new();
    let mut hits = Vec::new();
    let (ml, cl) = (list(&m["hits"]), list(&c["hits"]));
    for i in 0..ml.len().max(cl.len()) {
        for h in [ml.get(i), cl.get(i)].into_iter().flatten() {
            if !seen.contains(&key(h)) {
                seen.push(key(h));
                hits.push(h.clone());
            }
        }
    }
    Ok(json!({"hits": hits, "total": m["total_hits"].as_u64().or(m["total"].as_u64()).unwrap_or(0).max(c["total"].as_u64().unwrap_or(0)), "limit": m["limit"]}))
}

fn cf_project(p: &Value) -> Value {
    let kind = cf_kind(p["classId"].as_u64().unwrap_or(6));
    json!({
        "source": "curseforge", "kind": kind, "id": p["id"].to_string(), "slug": p["slug"], "title": p["name"], "description": p["summary"],
        "author": list(&p["authors"]).iter().filter_map(|a| a["name"].as_str()).collect::<Vec<_>>().join(", "),
        "icon": p["logo"]["thumbnailUrl"], "downloads": p["downloadCount"], "updated": p["dateModified"],
        "categories": list(&p["categories"]).iter().map(|c| c["name"].clone()).collect::<Vec<_>>()
    })
}

pub fn categories(source: &str, kind: &str) -> Res<Value> {
    if source == "curseforge" {
        let v = cf_get(&format!("/categories?gameId=432&classId={}", cf_class(kind)), 86400)?;
        return Ok(list(&v["data"]).iter().map(|c| json!({"id": c["id"].to_string(), "name": c["name"]})).collect());
    }
    let v = net::get(&format!("{MR}/tag/category"), 86400)?;
    let kind = if kind == "datapack" { "mod" } else { kind };
    Ok(list(&v).iter().filter(|c| c["project_type"] == kind).map(|c| json!({"id": c["name"], "name": c["name"], "group": c["header"]})).collect())
}

pub fn project(source: &str, id: &str) -> Res<Value> {
    if source == "curseforge" {
        let id: u64 = id.parse().map_err(|_| "invalid project id")?;
        let p = cf_get(&format!("/mods/{id}"), 600)?["data"].clone();
        let mut out = cf_project(&p);
        out["body"] = cf_get(&format!("/mods/{id}/description"), 3600)?["data"].clone();
        out["format"] = json!("html");
        out["gallery"] = list(&p["screenshots"]).iter().map(|s| json!({"url": s["url"], "title": s["title"]})).collect();
        out["url"] = p["links"]["websiteUrl"].clone();
        out["distributable"] = json!(p["allowModDistribution"].as_bool().unwrap_or(true));
        let ix = list(&p["latestFilesIndexes"]);
        let mut mc: Vec<&str> = ix.iter().filter_map(|f| f["gameVersion"].as_str()).collect();
        mc.sort_by(|a, b| natural(b, a));
        mc.dedup();
        out["mc"] = json!(mc);
        return Ok(out);
    }
    let p = net::get(&format!("{MR}/project/{}", encode(id)), 600)?;
    let team = net::get(&format!("{MR}/project/{}/members", encode(id)), 86400).unwrap_or_default();
    let kind = p["project_type"].as_str().unwrap_or("mod");
    let mut mc: Vec<&str> = list(&p["game_versions"]).iter().filter_map(Value::as_str).collect();
    mc.sort_by(|a, b| natural(b, a));
    Ok(json!({
        "source": "modrinth", "kind": kind, "id": p["id"], "slug": p["slug"], "title": p["title"], "description": p["description"],
        "author": list(&team).iter().filter_map(|m| m["user"]["username"].as_str()).collect::<Vec<_>>().join(", "),
        "icon": p["icon_url"], "downloads": p["downloads"], "categories": p["categories"], "updated": p["updated"], "body": p["body"], "format": "md",
        "gallery": list(&p["gallery"]).iter().map(|g| json!({"url": g["url"], "title": g["title"]})).collect::<Vec<_>>(),
        "mc": mc, "loaders": p["loaders"], "license": p["license"]["name"], "distributable": true,
        "url": format!("https://modrinth.com/{kind}/{}", p["slug"].as_str().unwrap_or(""))
    }))
}

// ── Versions ───────────────────────────────────────────────────────────────

fn mr_version(v: &Value) -> Value {
    let files = list(&v["files"]);
    let f = files.iter().find(|f| f["primary"] == true).or(files.first()).cloned().unwrap_or_default();
    json!({
        "source": "modrinth", "id": v["id"], "projectId": v["project_id"], "name": v["name"], "number": v["version_number"], "type": v["version_type"],
        "date": v["date_published"], "downloads": v["downloads"], "mc": v["game_versions"], "loaders": v["loaders"], "changelog": v["changelog"],
        "deps": list(&v["dependencies"]).iter().map(|d| json!({"projectId": d["project_id"], "versionId": d["version_id"], "type": d["dependency_type"]})).collect::<Vec<_>>(),
        "file": {"url": f["url"], "name": f["filename"], "size": f["size"], "sha1": f["hashes"]["sha1"], "sha512": f["hashes"]["sha512"]}, "manual": false
    })
}

pub fn cf_version(f: &Value) -> Value {
    let tags: Vec<&str> = list(&f["gameVersions"]).iter().filter_map(Value::as_str).collect();
    let (mc, other): (Vec<&str>, Vec<&str>) = tags.iter().partition(|t| t.starts_with(|c: char| c.is_ascii_digit()));
    let loaders: Vec<String> = other.iter().map(|l| l.to_lowercase()).filter(|l| cf_loader(l) > 0).collect();
    let sha1 = list(&f["hashes"]).iter().find(|h| h["algo"] == 1).map(|h| h["value"].clone());
    json!({
        "source": "curseforge", "id": f["id"].to_string(), "projectId": f["modId"].to_string(), "name": f["displayName"], "number": f["displayName"],
        "type": match f["releaseType"].as_u64() { Some(1) => "release", Some(2) => "beta", _ => "alpha" },
        "date": f["fileDate"], "downloads": f["downloadCount"], "mc": mc, "loaders": loaders, "changelog": null,
        "deps": list(&f["dependencies"]).iter().map(|d| json!({"projectId": d["modId"].to_string(), "versionId": null,
            "type": match d["relationType"].as_u64() { Some(3) => "required", Some(2) => "optional", Some(5) => "incompatible", _ => "embedded" }})).collect::<Vec<_>>(),
        "file": {"url": f["downloadUrl"], "name": f["fileName"], "size": f["fileLength"], "sha1": sha1, "sha512": null},
        // The author switched off third-party downloads.
        "manual": f["downloadUrl"].as_str().is_none_or(str::is_empty)
    })
}

/// Newest first. Empty `mc`/`loader` disables that filter.
pub fn versions(source: &str, id: &str, kind: &str, mc: &str, loader: &str) -> Res<Vec<Value>> {
    if source == "curseforge" {
        let id: u64 = id.parse().map_err(|_| "invalid project id")?;
        let mut url = format!("/mods/{id}/files?pageSize=50");
        if !mc.is_empty() {
            url += &format!("&gameVersion={}", encode(mc));
        }
        if kind == "mod" && cf_loader(loader) > 0 {
            url += &format!("&modLoaderType={}", cf_loader(loader));
        }
        let v = cf_get(&url, 300)?;
        let mut out: Vec<Value> = list(&v["data"]).iter().map(cf_version).collect();
        if loader == "quilt" && kind == "mod" && out.is_empty() {
            return versions(source, &id.to_string(), kind, mc, "fabric");
        }
        out.sort_by(|a, b| b["date"].as_str().cmp(&a["date"].as_str()));
        return Ok(out);
    }
    let mut q = Vec::new();
    if !mc.is_empty() {
        q.push(format!("game_versions={}", encode(&json!([mc]).to_string())));
    }
    let loaders = match kind {
        "mod" | "modpack" if !loader.is_empty() && loader != "vanilla" => mr_loaders(loader),
        "datapack" => vec!["datapack"],
        _ => vec![],
    };
    if !loaders.is_empty() {
        q.push(format!("loaders={}", encode(&json!(loaders).to_string())));
    }
    let v = net::get(&format!("{MR}/project/{}/version?{}", encode(id), q.join("&")), 300)?;
    Ok(list(&v).iter().map(mr_version).collect())
}

pub fn changelog(source: &str, project: &str, version: &str) -> Res<Value> {
    if source == "curseforge" {
        let (p, v): (u64, u64) = (project.parse()?, version.parse()?);
        return Ok(json!({"format": "html", "text": cf_get(&format!("/mods/{p}/files/{v}/changelog"), 86400)?["data"]}));
    }
    Ok(json!({"format": "md", "text": net::get(&format!("{MR}/version/{}", encode(version)), 86400)?["changelog"]}))
}

fn version_by_id(source: &str, project: &str, id: &str) -> Res<Value> {
    if source == "curseforge" {
        let (p, v): (u64, u64) = (project.parse()?, id.parse()?);
        return Ok(cf_version(&cf_get(&format!("/mods/{p}/files/{v}"), 3600)?["data"]));
    }
    Ok(mr_version(&net::get(&format!("{MR}/version/{}", encode(id)), 3600)?))
}

pub fn compatible(v: &Value, kind: &str, mc: &str, loader: &str) -> bool {
    let has = |k: &str, want: &[&str]| list(&v[k]).iter().filter_map(Value::as_str).any(|x| want.contains(&x));
    if !has("mc", &[mc]) {
        return false;
    }
    if kind != "mod" {
        return true;
    }
    // Old CurseForge files carry no loader tag; back then only Forge existed.
    let untagged = v["source"] == "curseforge" && list(&v["loaders"]).is_empty() && loader == "forge";
    untagged || has("loaders", &mr_loaders(loader))
}

pub fn best(versions: Vec<Value>) -> Option<Value> {
    let i = versions.iter().position(|v| v["type"] == "release").or((!versions.is_empty()).then_some(0))?;
    versions.into_iter().nth(i)
}

pub fn folder(kind: &str) -> &'static str {
    match kind {
        "resourcepack" => "resourcepacks",
        "shader" => "shaderpacks",
        _ => "mods",
    }
}

pub fn job(v: &Value, path: PathBuf) -> Res<Job> {
    Ok(Job {
        url: text(&v["file"], "url")?.into(),
        path,
        sha1: v["file"]["sha1"].as_str().map(Into::into),
        sha512: v["file"]["sha512"].as_str().map(Into::into),
        size: v["file"]["size"].as_u64(),
        cache: true,
        ..Default::default()
    })
}

// ── Installing ─────────────────────────────────────────────────────────────

pub struct Want {
    pub source: String,
    pub project: String,
    pub version: Option<String>,
    pub kind: String,
}

/// Installs the wanted projects and everything they require. Returns what was installed, skipped or needs a manual download.
pub fn install(t: &Task, profile: &str, wants: Vec<Want>, world: Option<&str>) -> Res<Value> {
    store::ensure_stopped(profile)?;
    let p = store::profile(profile)?;
    let (mc, loader) = (text(&p, "mc")?.to_string(), text(&p, "loader")?.to_string());
    let game = store::game_dir(profile)?;
    let direct = wants.len();
    let mut queue: std::collections::VecDeque<Want> = wants.into();
    let mut seen = HashSet::new();
    let (mut picked, mut manual, mut skipped) = (Vec::new(), Vec::new(), Vec::new());
    let mut index = 0;
    while let Some(w) = queue.pop_front() {
        t.check()?;
        let is_dependency = index >= direct;
        index += 1;
        if !seen.insert((w.source.clone(), w.project.clone())) {
            continue;
        }
        let have = list(&p["content"]).iter().any(|c| c["source"] == w.source.as_str() && c["projectId"] == w.project.as_str());
        if is_dependency && have {
            continue;
        }
        let info = project_card(&w.source, &w.project)?;
        let title = info["title"].as_str().unwrap_or(&w.project).to_string();
        t.step(format!("Checking {title}"));
        if w.kind == "mod" && loader == "vanilla" {
            return Err("This profile has no mod loader. Choose Fabric, Forge, NeoForge or Quilt first.".into());
        }
        let version = match &w.version {
            Some(id) => Some(version_by_id(&w.source, &w.project, id)?).filter(|v| compatible(v, &w.kind, &mc, &loader)),
            None => best(versions(&w.source, &w.project, &w.kind, &mc, &loader)?),
        };
        let Some(v) = version else {
            if is_dependency {
                skipped.push(json!({"title": title, "reason": format!("no version for Minecraft {mc} ({loader})")}));
                continue;
            }
            return Err(format!("{title} has no version for Minecraft {mc} with {loader}.").into());
        };
        for d in list(&v["deps"]).iter().filter(|d| d["type"] == "required") {
            let project = match (d["projectId"].as_str(), d["versionId"].as_str()) {
                (Some(p), _) => p.to_string(),
                (None, Some(id)) => version_by_id(&w.source, "0", id)?["projectId"].as_str().unwrap_or("").to_string(),
                _ => continue,
            };
            // Quilt ships its own replacement for Fabric API; the original works as well, so nothing special is needed.
            queue.push_back(Want { source: w.source.clone(), project, version: None, kind: "mod".into() });
        }
        if v["manual"] == true {
            let url = format!("{}/files/{}", info["url"].as_str().unwrap_or("https://www.curseforge.com/minecraft"), v["id"].as_str().unwrap_or(""));
            manual.push(json!({"title": title, "file": v["file"]["name"], "url": url, "folder": folder(&w.kind)}));
            continue;
        }
        picked.push((w, v, info, is_dependency));
    }

    let mut jobs = Vec::new();
    let mut entries = Vec::new();
    for (w, v, info, auto) in &picked {
        let name = safe_name(text(&v["file"], "name")?)?.to_string();
        let dir = match (w.kind.as_str(), world) {
            ("datapack", Some(world)) => game.join("saves").join(safe_name(world)?).join("datapacks"),
            ("datapack", None) => return Err("Choose the world that receives the data pack.".into()),
            (k, _) => game.join(folder(k)),
        };
        // Downloaded next to the profile first: the old version stays in place until every download succeeded.
        jobs.push(job(v, game.join(".qzi-new").join(&name))?);
        entries.push((dir, name, json!({
            "kind": w.kind, "source": w.source, "projectId": v["projectId"], "versionId": v["id"], "version": v["number"], "title": info["title"],
            "icon": info["icon"], "sha1": v["file"]["sha1"], "auto": auto, "world": world, "at": now()
        })));
    }
    t.step("Downloading");
    fs::remove_dir_all(game.join(".qzi-new")).ok();
    t.fetch(jobs)?;
    for (_, name, _) in entries.iter().filter(|e| e.2["kind"] == "mod") {
        crate::graphics::check_add(profile, &game.join(".qzi-new").join(name))?;
    }
    for (dir, name, mut entry) in entries {
        entry["file"] = json!(name);
        place(profile, &game.join(".qzi-new").join(&name), &dir, entry)?;
    }
    fs::remove_dir_all(game.join(".qzi-new")).ok();
    let titles: Vec<_> = picked.iter().map(|p| p.2["title"].clone()).collect();
    Ok(json!({"installed": titles, "manual": manual, "skipped": skipped}))
}

fn project_card(source: &str, id: &str) -> Res<Value> {
    if source == "curseforge" {
        let id: u64 = id.parse().map_err(|_| "invalid project id")?;
        let p = cf_get(&format!("/mods/{id}"), 600)?["data"].clone();
        let mut c = cf_project(&p);
        c["url"] = p["links"]["websiteUrl"].clone();
        return Ok(c);
    }
    let p = net::get(&format!("{MR}/project/{}", encode(id)), 600)?;
    Ok(json!({"title": p["title"], "icon": p["icon_url"], "id": p["id"], "url": format!("https://modrinth.com/project/{id}")}))
}

/// Moves a finished download into the profile and keeps the replaced version for a rollback.
pub fn place(profile: &str, from: &std::path::Path, dir: &std::path::Path, mut entry: Value) -> Res<()> {
    let p = store::profile(profile)?;
    let same = |c: &Value| c["source"] == entry["source"] && c["projectId"] == entry["projectId"] && c["kind"] == entry["kind"] && c["world"] == entry["world"];
    let old = list(&p["content"]).iter().find(|c| same(c)).cloned();
    fs::create_dir_all(dir)?;
    let name = text(&entry, "file")?.to_string();
    let mut disabled = false;
    if let Some(mut old) = old {
        let file = safe_name(text(&old, "file")?)?.to_string();
        let paths = [dir.join(&file), dir.join(format!("{file}.disabled"))];
        disabled = !paths[0].exists() && paths[1].exists();
        if let Some(path) = paths.iter().find(|p| p.exists()) {
            let keep = store::profile_dir(profile)?.join("rollback");
            fs::create_dir_all(&keep)?;
            fs::rename(path, keep.join(&file))?;
            entry["auto"] = json!(entry["auto"] == true && old["auto"] == true);
            old.as_object_mut().unwrap().remove("previous");
            entry["previous"] = old;
        }
    }
    let target = dir.join(if disabled { format!("{name}.disabled") } else { name });
    fs::rename(from, target)?;
    store::update_profile(profile, |p| {
        let c = p["content"].as_array_mut().expect("content is a list");
        c.retain(|c| !(c["source"] == entry["source"] && c["projectId"] == entry["projectId"] && c["kind"] == entry["kind"] && c["world"] == entry["world"]));
        c.push(entry);
    })?;
    Ok(())
}

pub fn start_install(a: &Value) -> Res<Value> {
    let s = |k: &str| a[k].as_str().unwrap_or("").to_string();
    let (profile, source, id, kind, world) = (s("profile"), s("source"), s("project"), s("kind"), a["world"].as_str().map(String::from));
    if !["modrinth", "curseforge"].contains(&source.as_str()) {
        return Err("unknown source".into());
    }
    let version = a["version"].as_str().map(String::from);
    let title = a["title"].as_str().unwrap_or("content").to_string();
    if kind == "modpack" {
        return Ok(json!(net::spawn(format!("Install {title}"), "", move |t| {
            t.step("Checking the modpack");
            let v = match &version {
                Some(v) => version_by_id(&source, &id, v)?,
                None => best(versions(&source, &id, "modpack", "", "")?).ok_or("This modpack has no files.")?,
            };
            if v["manual"] == true {
                return Err("The author does not allow downloads outside CurseForge. Download the ZIP on the website and drop it onto the launcher.".into());
            }
            let path = store::DATA.join("cache/packs").join(safe_name(text(&v["file"], "name")?)?);
            t.fetch(vec![job(&v, path.clone())?])?;
            let icon = project_card(&source, &id)?["icon"].as_str().map(String::from);
            crate::packs::import_archive(t, &path, Some(&title), icon.as_deref())
        })));
    }
    store::profile(&profile)?;
    Ok(json!(net::spawn(format!("Install {title}"), &profile.clone(), move |t| {
        let want = Want { source: source.clone(), project: id.clone(), version: version.clone(), kind: kind.clone() };
        install(t, &profile, vec![want], world.as_deref())
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_installs_incompatible_versions() {
        let v = json!({"source": "modrinth", "mc": ["1.21.1"], "loaders": ["fabric"]});
        assert!(compatible(&v, "mod", "1.21.1", "fabric"));
        assert!(compatible(&v, "mod", "1.21.1", "quilt"));
        assert!(!compatible(&v, "mod", "1.21.1", "neoforge"));
        assert!(!compatible(&v, "mod", "1.21", "fabric"));
        assert!(compatible(&v, "resourcepack", "1.21.1", "forge"));
    }

    #[test]
    fn prefers_stable_releases() {
        let v = |t: &str| json!({"type": t, "id": t});
        assert_eq!(best(vec![v("alpha"), v("release"), v("beta")]).unwrap()["id"], "release");
        assert_eq!(best(vec![v("alpha"), v("beta")]).unwrap()["id"], "alpha");
        assert!(best(vec![]).is_none());
    }

    #[test]
    fn reads_curseforge_files() {
        // Shape taken from the public CurseForge API documentation.
        let f = json!({"id": 5, "modId": 7, "displayName": "X 1", "fileName": "x.jar", "releaseType": 1, "fileLength": 3, "downloadUrl": null,
            "hashes": [{"value": "aa", "algo": 1}, {"value": "bb", "algo": 2}], "gameVersions": ["1.20.1", "Forge", "Client"],
            "dependencies": [{"modId": 9, "relationType": 3}]});
        let v = cf_version(&f);
        assert_eq!(v["manual"], true);
        assert_eq!(v["loaders"], json!(["forge"]));
        assert_eq!(v["file"]["sha1"], "aa");
        assert_eq!(v["deps"][0]["type"], "required");
        assert!(compatible(&v, "mod", "1.20.1", "forge"));
    }
}
