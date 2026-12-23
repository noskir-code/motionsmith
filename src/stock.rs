//! Online stock media: search Pexels, Pixabay and Openverse (public-domain /
//! openly licensed works) and download results into the project.
//!
//! Everything here is blocking and meant to run on worker threads. Pexels and
//! Pixabay need the user's own free API key; Openverse works without one.
//! Only the search words and the key go to these services.

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Provider {
    Pexels,
    Pixabay,
    Openverse,
}

impl Provider {
    pub const ALL: [Provider; 3] = [Provider::Pexels, Provider::Pixabay, Provider::Openverse];

    pub fn label(self) -> &'static str {
        match self {
            Provider::Pexels => "Pexels",
            Provider::Pixabay => "Pixabay",
            Provider::Openverse => "Public domain",
        }
    }

    pub fn site(self) -> &'static str {
        match self {
            Provider::Pexels => "https://www.pexels.com",
            Provider::Pixabay => "https://pixabay.com",
            Provider::Openverse => "https://openverse.org",
        }
    }

    /// Where to get a free API key (None = no key needed).
    pub fn key_url(self) -> Option<&'static str> {
        match self {
            Provider::Pexels => Some("https://www.pexels.com/api/"),
            Provider::Pixabay => Some("https://pixabay.com/api/docs/"),
            Provider::Openverse => None,
        }
    }

    pub fn kinds(self) -> &'static [Kind] {
        match self {
            Provider::Pexels | Provider::Pixabay => &[Kind::Video, Kind::Photo],
            Provider::Openverse => &[Kind::Photo, Kind::Audio],
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Provider::Pexels => "Free stock photos and videos (Pexels licence: free to use, no attribution required).",
            Provider::Pixabay => "Free stock photos and videos (Pixabay Content Licence).",
            Provider::Openverse => "Public-domain and openly licensed photos, music and sound effects from museums, archives, Flickr, Wikimedia and Freesound, via Openverse.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    Video,
    Photo,
    Audio,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Video => "Videos",
            Kind::Photo => "Photos",
            Kind::Audio => "Music & sounds",
        }
    }
}

/// One search result.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub provider: Provider,
    pub kind: Kind,
    pub id: String,
    pub title: String,
    pub author: String,
    pub license: String,
    /// Web page of the item (for credits / "open in browser").
    pub page: String,
    pub thumb: String,
    /// Small file for previews (low-res video, medium photo, the audio itself).
    pub preview: String,
    /// Full-quality file to import.
    pub download: String,
    pub ext: String,
    pub width: u32,
    pub height: u32,
    pub duration: f64,
}

impl Item {
    /// Credit line for CREDITS.txt.
    pub fn credit(&self) -> String {
        let by = if self.author.is_empty() { String::new() } else { format!(" by {}", self.author) };
        let source = if self.provider == Provider::Openverse { "via Openverse" } else { self.provider.label() };
        format!("\"{}\"{by} — {source} ({}) — {}", self.title, self.license, self.page)
    }

    /// File name to save the download as.
    pub fn file_name(&self) -> String {
        let mut base: String = self
            .title
            .chars()
            .map(|c| if c.is_alphanumeric() || c == '-' { c } else { ' ' })
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("-");
        base.truncate(base.char_indices().nth(48).map(|(i, _)| i).unwrap_or(base.len()));
        if base.is_empty() {
            base = "stock".into();
        }
        let id: String = self.id.chars().filter(|c| c.is_ascii_alphanumeric()).take(12).collect();
        format!("{}-{base}-{id}.{}", self.provider.label().to_lowercase().replace(' ', "-"), self.ext)
    }
}

#[derive(Debug)]
pub struct Page {
    pub items: Vec<Item>,
    pub total: u64,
}

/// Optional search filters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Orientation {
    #[default]
    Any,
    Landscape,
    Portrait,
}

impl Orientation {
    pub const ALL: [Orientation; 3] = [Orientation::Any, Orientation::Landscape, Orientation::Portrait];
    pub fn label(self) -> &'static str {
        match self {
            Orientation::Any => "Any shape",
            Orientation::Landscape => "Landscape",
            Orientation::Portrait => "Portrait",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Query {
    pub provider: Option<Provider>,
    pub kind: Option<Kind>,
    pub text: String,
    pub page: u32,
    pub key: String,
    pub orientation: Orientation,
    /// Openverse: also allow licences that need credit (CC BY / BY-SA).
    pub allow_attribution: bool,
}

fn agent() -> &'static ureq::Agent {
    static A: OnceLock<ureq::Agent> = OnceLock::new();
    A.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_body(Some(Duration::from_secs(120)))
            .user_agent(concat!("Motionsmith/", env!("CARGO_PKG_VERSION")))
            .build()
            .into()
    })
}

pub fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn get_json(url: &str, auth: Option<&str>) -> Result<Value> {
    let mut req = agent().get(url);
    if let Some(k) = auth {
        req = req.header("Authorization", k);
    }
    let mut resp = match req.call() {
        Ok(r) => r,
        Err(ureq::Error::StatusCode(401 | 403)) => bail!("the API key was refused — check it under More… › API keys"),
        Err(ureq::Error::StatusCode(400)) if url.contains("pixabay") => bail!("the API key was refused (or the search was invalid) — check it under More… › API keys"),
        Err(ureq::Error::StatusCode(429)) => bail!("too many searches — wait a minute and try again"),
        Err(e) => return Err(anyhow!(e)).context("search failed"),
    };
    Ok(resp.body_mut().with_config().limit(16 << 20).read_json::<Value>()?)
}

fn s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn u(v: &Value) -> u32 {
    v.as_u64().unwrap_or(0) as u32
}

fn ext_of(url: &str, fallback: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let last = path.rsplit('/').next().unwrap_or("");
    match last.rsplit_once('.') {
        Some((_, e)) if (2..=4).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()) => e.to_lowercase(),
        _ => fallback.to_string(),
    }
}

/// Run one search (blocking).
pub fn search(q: &Query) -> Result<Page> {
    let provider = q.provider.ok_or_else(|| anyhow!("no provider"))?;
    let kind = q.kind.ok_or_else(|| anyhow!("no media type"))?;
    if !provider.kinds().contains(&kind) {
        bail!("{} has no {}", provider.label(), kind.label().to_lowercase());
    }
    if provider.key_url().is_some() && q.key.trim().is_empty() {
        bail!("{} needs a free API key", provider.label());
    }
    let page = q.page.max(1);
    let text = q.text.trim();
    match provider {
        Provider::Pexels => pexels(q, kind, text, page),
        Provider::Pixabay => pixabay(q, kind, text, page),
        Provider::Openverse => openverse(q, kind, text, page),
    }
}

fn pexels(q: &Query, kind: Kind, text: &str, page: u32) -> Result<Page> {
    let orient = match q.orientation {
        Orientation::Any => String::new(),
        Orientation::Landscape => "&orientation=landscape".into(),
        Orientation::Portrait => "&orientation=portrait".into(),
    };
    let key = q.key.trim();
    let mut items = Vec::new();
    let v;
    if kind == Kind::Photo {
        let url = if text.is_empty() {
            format!("https://api.pexels.com/v1/curated?per_page=30&page={page}")
        } else {
            format!("https://api.pexels.com/v1/search?query={}&per_page=30&page={page}{orient}", encode(text))
        };
        v = get_json(&url, Some(key))?;
        for p in v["photos"].as_array().into_iter().flatten() {
            let src = &p["src"];
            let original = s(&src["original"]);
            let title = s(&p["alt"]);
            items.push(Item {
                provider: Provider::Pexels,
                kind,
                id: s(&p["id"]),
                title: if title.is_empty() { "Pexels photo".into() } else { title },
                author: s(&p["photographer"]),
                license: "Pexels licence".into(),
                page: s(&p["url"]),
                thumb: s(&src["medium"]),
                preview: s(&src["large"]),
                ext: ext_of(&original, "jpg"),
                download: original,
                width: u(&p["width"]),
                height: u(&p["height"]),
                duration: 0.0,
            });
        }
    } else {
        let url = if text.is_empty() {
            format!("https://api.pexels.com/videos/popular?per_page=30&page={page}")
        } else {
            format!("https://api.pexels.com/videos/search?query={}&per_page=30&page={page}{orient}", encode(text))
        };
        v = get_json(&url, Some(key))?;
        for p in v["videos"].as_array().into_iter().flatten() {
            let files: Vec<&Value> = p["video_files"].as_array().into_iter().flatten().filter(|f| s(&f["file_type"]) == "video/mp4" && !s(&f["link"]).is_empty()).collect();
            let w = |f: &&Value| u(&f["width"]).max(u(&f["height"]));
            // full quality: the largest up to 4K; preview: the smallest that is at least 360p
            let best = files.iter().filter(|f| w(f) <= 3840).max_by_key(|f| w(f)).or(files.first());
            let small = files.iter().filter(|f| w(f) >= 480).min_by_key(|f| w(f)).or(best);
            let (Some(best), Some(small)) = (best, small) else { continue };
            let slug = s(&p["url"]).trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string();
            let title = slug.trim_end_matches(char::is_numeric).trim_end_matches('-').replace('-', " ");
            items.push(Item {
                provider: Provider::Pexels,
                kind,
                id: s(&p["id"]),
                title: if title.is_empty() { "Pexels video".into() } else { capitalise(&title) },
                author: s(&p["user"]["name"]),
                license: "Pexels licence".into(),
                page: s(&p["url"]),
                thumb: s(&p["image"]),
                preview: s(&small["link"]),
                download: s(&best["link"]),
                ext: "mp4".into(),
                width: u(&best["width"]),
                height: u(&best["height"]),
                duration: p["duration"].as_f64().unwrap_or(0.0),
            });
        }
    }
    Ok(Page { total: v["total_results"].as_u64().unwrap_or(items.len() as u64), items })
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn pixabay(q: &Query, kind: Kind, text: &str, page: u32) -> Result<Page> {
    let key = encode(q.key.trim());
    let orient = match q.orientation {
        Orientation::Any => "",
        Orientation::Landscape => "&orientation=horizontal",
        Orientation::Portrait => "&orientation=vertical",
    };
    // Pixabay limits queries to 100 characters
    let text: String = text.chars().take(100).collect();
    let mut items = Vec::new();
    let v;
    if kind == Kind::Photo {
        let order = if text.is_empty() { "&order=popular" } else { "" };
        let url = format!("https://pixabay.com/api/?key={key}&q={}&image_type=photo&per_page=30&page={page}&safesearch=true{orient}{order}", encode(&text));
        v = get_json(&url, None)?;
        for p in v["hits"].as_array().into_iter().flatten() {
            let large = s(&p["largeImageURL"]);
            let tags = s(&p["tags"]);
            items.push(Item {
                provider: Provider::Pixabay,
                kind,
                id: s(&p["id"]),
                title: if tags.is_empty() { "Pixabay photo".into() } else { capitalise(&tags) },
                author: s(&p["user"]),
                license: "Pixabay Content Licence".into(),
                page: s(&p["pageURL"]),
                thumb: s(&p["webformatURL"]).replace("_640.", "_340."),
                preview: s(&p["webformatURL"]),
                ext: ext_of(&large, "jpg"),
                download: large,
                width: u(&p["imageWidth"]),
                height: u(&p["imageHeight"]),
                duration: 0.0,
            });
        }
    } else {
        let order = if text.is_empty() { "&order=popular" } else { "" };
        let url = format!("https://pixabay.com/api/videos/?key={key}&q={}&per_page=30&page={page}&safesearch=true{order}", encode(&text));
        v = get_json(&url, None)?;
        for p in v["hits"].as_array().into_iter().flatten() {
            let vids = &p["videos"];
            let pick = |names: &[&str]| names.iter().map(|n| &vids[*n]).find(|x| !s(&x["url"]).is_empty()).cloned();
            let (Some(best), Some(small)) = (pick(&["large", "medium", "small", "tiny"]), pick(&["tiny", "small", "medium"])) else { continue };
            let thumb = [&vids["small"]["thumbnail"], &vids["tiny"]["thumbnail"], &vids["medium"]["thumbnail"]]
                .into_iter()
                .map(s)
                .find(|t| !t.is_empty())
                .unwrap_or_else(|| {
                    let pid = s(&p["picture_id"]);
                    if pid.is_empty() { String::new() } else { format!("https://i.vimeocdn.com/video/{pid}_295x166.jpg") }
                });
            let tags = s(&p["tags"]);
            items.push(Item {
                provider: Provider::Pixabay,
                kind,
                id: s(&p["id"]),
                title: if tags.is_empty() { "Pixabay video".into() } else { capitalise(&tags) },
                author: s(&p["user"]),
                license: "Pixabay Content Licence".into(),
                page: s(&p["pageURL"]),
                thumb,
                preview: s(&small["url"]),
                download: s(&best["url"]),
                ext: "mp4".into(),
                width: u(&best["width"]),
                height: u(&best["height"]),
                duration: p["duration"].as_f64().unwrap_or(0.0),
            });
        }
    }
    Ok(Page { total: v["totalHits"].as_u64().unwrap_or(items.len() as u64), items })
}

fn openverse(q: &Query, kind: Kind, text: &str, page: u32) -> Result<Page> {
    let what = if kind == Kind::Audio { "audio" } else { "images" };
    let licence = if q.allow_attribution { "license_type=commercial" } else { "license=pdm,cc0" };
    let text = if text.is_empty() { if kind == Kind::Audio { "ambient" } else { "landscape" } } else { text };
    let aspect = match (kind, q.orientation) {
        (Kind::Photo, Orientation::Landscape) => "&aspect_ratio=wide",
        (Kind::Photo, Orientation::Portrait) => "&aspect_ratio=tall",
        _ => "",
    };
    // anonymous requests are limited to 20 per page
    let url = format!("https://api.openverse.org/v1/{what}/?q={}&{licence}&page_size=20&page={page}&mature=false{aspect}", encode(text));
    let v = get_json(&url, None)?;
    let mut items = Vec::new();
    for p in v["results"].as_array().into_iter().flatten() {
        let url = s(&p["url"]);
        if url.is_empty() {
            continue;
        }
        let ft = s(&p["filetype"]);
        let ext = if ft.is_empty() { ext_of(&url, if kind == Kind::Audio { "mp3" } else { "jpg" }) } else { ft };
        let lic = format!("{} {}", s(&p["license"]).to_uppercase(), s(&p["license_version"])).trim().to_string();
        let thumb = s(&p["thumbnail"]);
        let title = s(&p["title"]);
        items.push(Item {
            provider: Provider::Openverse,
            kind,
            id: s(&p["id"]),
            title: if title.is_empty() { "Untitled".into() } else { title },
            author: s(&p["creator"]),
            license: if lic == "PDM 1.0" { "Public domain".into() } else { lic },
            page: s(&p["foreign_landing_url"]),
            thumb,
            preview: if kind == Kind::Audio { url.clone() } else { s(&p["thumbnail"]) },
            download: url,
            ext,
            width: u(&p["width"]),
            height: u(&p["height"]),
            duration: p["duration"].as_f64().map(|ms| ms / 1000.0).unwrap_or(0.0),
        });
    }
    Ok(Page { total: v["result_count"].as_u64().unwrap_or(items.len() as u64), items })
}

/// Download a URL to `dest`, reporting progress (0..1, or <0 when the size is
/// unknown). Writes to a temporary file first so half downloads never show up.
pub fn download(url: &str, dest: &Path, limit: u64, progress: &dyn Fn(f32)) -> Result<()> {
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d).with_context(|| format!("can't create {}", d.display()))?;
    }
    let resp = agent().get(url).call().with_context(|| format!("download failed ({url})"))?;
    let total = resp.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
    if total.is_some_and(|t| t > limit) {
        bail!("file is too big ({} MB)", total.unwrap_or(0) >> 20);
    }
    let tmp = dest.with_extension("part");
    let mut out = std::fs::File::create(&tmp).with_context(|| format!("can't write {}", tmp.display()))?;
    let mut body = resp.into_body();
    let mut reader = body.as_reader();
    let mut buf = vec![0u8; 256 * 1024];
    let mut done = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        done += n as u64;
        if done > limit {
            drop(out);
            let _ = std::fs::remove_file(&tmp);
            bail!("file is too big");
        }
        out.write_all(&buf[..n])?;
        progress(total.map(|t| done as f32 / t.max(1) as f32).unwrap_or(-1.0));
    }
    out.flush()?;
    drop(out);
    std::fs::rename(&tmp, dest)?;
    Ok(())
}

/// Small file fetch into memory (thumbnails).
pub fn fetch(url: &str) -> Result<Vec<u8>> {
    let mut resp = agent().get(url).call()?;
    Ok(resp.body_mut().with_config().limit(8 << 20).read_to_vec()?)
}

/// Cache folder for thumbnails and previews (cleared by the OS).
pub fn cache_dir() -> PathBuf {
    std::env::temp_dir().join("motionsmith-stock")
}

/// Decode an image file (any format FFmpeg reads) to straight RGBA8, with the
/// long side at most `max` pixels.
pub fn decode_thumb(path: &Path, max: usize) -> Option<(usize, usize, Vec<u8>)> {
    let mut dec = match crate::media::VideoDecoder::open(path, true) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("thumb {}: {e:#}", path.display());
            return None;
        }
    };
    let img = dec.frame_at(0.0, 1)?;
    let k = (max as f32 / img.w.max(img.h) as f32).min(1.0);
    let (w, h) = (((img.w as f32 * k) as usize).max(1), ((img.h as f32 * k) as usize).max(1));
    let small = if k < 1.0 { img.resized(w, h) } else { (*img).clone() };
    Some((w, h, small.to_rgba8()))
}

/// Append a credit line to CREDITS.txt in the download folder.
pub fn add_credit(dir: &Path, item: &Item, file: &Path) {
    let line = format!("{}  ->  {}\n", item.credit(), file.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default());
    let path = dir.join("CREDITS.txt");
    if std::fs::read_to_string(&path).map(|s| s.contains(&line)).unwrap_or(false) {
        return;
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Media files in the user's Downloads folder, newest first (for sites without
/// an API, like Mixkit or Public Work: download in the browser, import here).
pub fn recent_downloads(max: usize) -> Vec<(PathBuf, std::time::SystemTime)> {
    let mut dirs = Vec::new();
    if let Some(h) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        dirs.push(PathBuf::from(h).join("Downloads"));
    }
    if let Some(x) = std::env::var_os("XDG_DOWNLOAD_DIR") {
        dirs.insert(0, PathBuf::from(x));
    }
    let mut out = Vec::new();
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_file() && crate::media::is_media_file(&p) {
                if let Ok(t) = e.metadata().and_then(|m| m.modified()) {
                    out.push((p, t));
                }
            }
        }
    }
    out.sort_by(|a, b| b.1.cmp(&a.1));
    out.dedup_by(|a, b| a.0 == b.0);
    out.truncate(max);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_queries_and_names() {
        assert_eq!(encode("red car & sun/ü"), "red+car+%26+sun%2F%C3%BC");
        assert_eq!(ext_of("https://x.com/a/b.JPG?w=3", "png"), "jpg");
        assert_eq!(ext_of("https://x.com/a/thumb/", "png"), "png");
        let it = Item {
            provider: Provider::Openverse,
            kind: Kind::Photo,
            id: "9c3a-e81".into(),
            title: "Forest / at night!".into(),
            author: "Kim".into(),
            license: "Public domain".into(),
            page: "https://example.org".into(),
            thumb: String::new(),
            preview: String::new(),
            download: String::new(),
            ext: "jpg".into(),
            width: 1,
            height: 1,
            duration: 0.0,
        };
        assert_eq!(it.file_name(), "public-domain-Forest-at-night-9c3ae81.jpg");
        assert!(it.credit().contains("by Kim"));
    }

    #[test]
    fn keyless_providers_need_no_key_but_others_do() {
        let q = Query { provider: Some(Provider::Pexels), kind: Some(Kind::Video), text: "sea".into(), ..Default::default() };
        assert!(search(&q).unwrap_err().to_string().contains("API key"));
        let q = Query { provider: Some(Provider::Pexels), kind: Some(Kind::Audio), key: "x".into(), ..Default::default() };
        assert!(search(&q).is_err());
    }

    /// Live network test: `cargo test openverse_live -- --ignored`
    #[test]
    #[ignore]
    fn openverse_live() {
        for kind in [Kind::Photo, Kind::Audio] {
            let q = Query { provider: Some(Provider::Openverse), kind: Some(kind), text: "forest".into(), page: 1, ..Default::default() };
            let page = search(&q).unwrap();
            assert!(!page.items.is_empty() && page.total > 0, "{kind:?}");
            let it = &page.items[0];
            eprintln!("{kind:?}: {} items, first {:?} {} thumb={} dl={}", page.items.len(), it.title, it.license, it.thumb, it.download);
            if kind == Kind::Photo {
                let dir = std::env::temp_dir().join("ms-stock-test");
                let f = dir.join(it.file_name());
                download(&it.preview, &f, 50 << 20, &|_| {}).unwrap();
                let (w, h, px) = decode_thumb(&f, 200).unwrap();
                assert!(w <= 200 && h <= 200 && px.len() == w * h * 4);
            }
        }
    }
}
