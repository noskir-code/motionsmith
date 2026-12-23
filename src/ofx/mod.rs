//! OpenFX plugin support — the open plugin standard used by DaVinci Resolve
//! (and Nuke, Vegas, Natron, Baselight…). Most commercial effect packages ship
//! OFX versions for Resolve; Motionsmith loads them as regular clip effects.
//!
//! * Discovery: `OFX_PLUGIN_PATH`, the standard OFX folders and user folders.
//! * Scanning runs every binary in a child process (`--ofx-probe`), so a
//!   crashing plugin can't take the editor down; results are cached.
//! * Rendering keeps one instance per plugin, serialised by a mutex.

pub mod host;

use crate::effects::FxCtx;
use crate::img::Img;
use crate::keyframe::Anim;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ParamInfo {
    pub name: String,
    pub label: String,
    pub ptype: String,
    /// Value layout (see host::param_kind).
    pub kind: i32,
    pub default: Vec<f64>,
    #[serde(default)]
    pub default_text: String,
    pub min: f64,
    pub max: f64,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub hint: String,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub parent: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PluginInfo {
    pub id: String,
    pub label: String,
    pub group: String,
    #[serde(default)]
    pub description: String,
    pub binary: PathBuf,
    pub version: (u32, u32),
    pub context: String,
    pub params: Vec<ParamInfo>,
}

/// A plugin effect as stored in a project.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OfxEffectData {
    pub id: String,
    pub label: String,
    pub binary: PathBuf,
    pub params: Vec<ParamInfo>,
    pub values: Vec<OfxValue>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OfxValue {
    pub name: String,
    /// Keyframeable numeric components.
    pub nums: Vec<Anim>,
    #[serde(default)]
    pub text: String,
}

impl OfxEffectData {
    pub fn from_info(info: &PluginInfo) -> Self {
        let values = info
            .params
            .iter()
            .filter(|p| p.kind > 0)
            .map(|p| OfxValue { name: p.name.clone(), nums: p.default.iter().map(|v| Anim::new(*v as f32)).collect(), text: p.default_text.clone() })
            .collect();
        Self { id: info.id.clone(), label: info.label.clone(), binary: info.binary.clone(), params: info.params.clone(), values }
    }
}

// ------------------------------------------------------------------ messages

static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn log(s: String) {
    eprintln!("[ofx] {s}");
    let mut l = LOG.lock();
    if l.last() != Some(&s) {
        l.push(s);
    }
    let n = l.len();
    if n > 200 {
        l.drain(0..n - 200);
    }
}

pub fn messages() -> Vec<String> {
    LOG.lock().clone()
}

// ------------------------------------------------------------------ discovery

/// Standard OpenFX plugin folders plus `OFX_PLUGIN_PATH`.
pub fn default_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("OFX_PLUGIN_PATH") {
        v.extend(std::env::split_paths(&p));
    }
    if cfg!(target_os = "windows") {
        v.push(PathBuf::from(r"C:\Program Files\Common Files\OFX\Plugins"));
    } else if cfg!(target_os = "macos") {
        v.push(PathBuf::from("/Library/OFX/Plugins"));
    } else {
        v.push(PathBuf::from("/usr/OFX/Plugins"));
        v.push(PathBuf::from("/usr/local/OFX/Plugins"));
        v.push(PathBuf::from("/opt/resolve/OFX/Plugins"));
        if let Some(h) = std::env::var_os("HOME") {
            v.push(PathBuf::from(h).join(".local/share/OFX/Plugins"));
        }
    }
    v
}

/// All plugin binaries below the given folders.
pub fn find_binaries(dirs: &[PathBuf]) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if p.is_dir() {
                if name.ends_with(".ofx.bundle") {
                    if let Some(b) = host::bundle_binary(&p) {
                        out.push(b);
                    }
                } else if depth < 4 {
                    walk(&p, depth + 1, out);
                }
            } else if name.ends_with(".ofx") && !p.components().any(|c| c.as_os_str().to_string_lossy().ends_with(".ofx.bundle")) {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    for d in dirs {
        walk(d, 0, &mut out);
    }
    out.sort();
    out.dedup();
    out
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct ProbeOut {
    pub plugins: Vec<PluginInfo>,
    pub errors: Vec<String>,
}

const MARK: &str = "@@MOTIONSMITH-OFX@@";

/// Describe every plugin in a binary (in this process).
pub fn probe_in_process(binary: &Path) -> ProbeOut {
    let mut out = ProbeOut::default();
    match host::open(binary) {
        Err(e) => out.errors.push(e),
        Ok(b) => {
            for p in &b.plugins {
                match host::describe(*p, binary) {
                    Ok(d) => out.plugins.push(d.info),
                    Err(e) => out.errors.push(e),
                }
            }
            // keep the library loaded until exit: some plugins crash on unload
            std::mem::forget(b);
        }
    }
    out
}

/// `motionsmith --ofx-probe <binary>`: print the description for the parent.
pub fn probe_main(binary: &str) -> i32 {
    let out = probe_in_process(Path::new(binary));
    match ron::ser::to_string(&out) {
        Ok(s) => {
            println!("{MARK}{s}");
            0
        }
        Err(_) => 1,
    }
}

/// Probe a binary in a child process with a timeout.
pub fn probe(binary: &Path) -> Result<ProbeOut, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut child = crate::platform::command(exe)
        .arg("--ofx-probe")
        .arg(binary)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed().as_secs() > 45 => {
                let _ = child.kill();
                return Err("timed out while loading".into());
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(30)),
            Err(e) => return Err(e.to_string()),
        }
    }
    let mut s = String::new();
    use std::io::Read;
    if let Some(mut o) = child.stdout.take() {
        let _ = o.read_to_string(&mut s);
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let Some(i) = s.find(MARK) else {
        return Err(if status.success() { "no plugin description".into() } else { format!("plugin crashed while loading ({status})") });
    };
    ron::from_str(s[i + MARK.len()..].trim()).map_err(|e| e.to_string())
}

// ------------------------------------------------------------------ registry

#[derive(Default)]
pub struct Registry {
    pub plugins: Vec<PluginInfo>,
    pub errors: Vec<(PathBuf, String)>,
    pub binaries: usize,
    pub scanning: bool,
    pub scanned: bool,
}

static REG: Mutex<Option<Registry>> = Mutex::new(None);

pub fn with_registry<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    let mut g = REG.lock();
    f(g.get_or_insert_with(Registry::default))
}

pub fn plugins() -> Vec<PluginInfo> {
    with_registry(|r| r.plugins.clone())
}

#[derive(Serialize, Deserialize, Default)]
struct Cache {
    entries: HashMap<PathBuf, (u64, ProbeOut)>,
}

fn cache_path() -> PathBuf {
    crate::config::config_dir().join("ofx_cache.ron")
}

fn mtime(p: &Path) -> u64 {
    std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0)
}

/// Scan the folders in the background (cached per binary + modification time).
pub fn scan(dirs: Vec<PathBuf>, force: bool, on_done: impl Fn() + Send + 'static) {
    if with_registry(|r| std::mem::replace(&mut r.scanning, true)) {
        return;
    }
    std::thread::spawn(move || {
        let mut cache: Cache = if force { Cache::default() } else { std::fs::read_to_string(cache_path()).ok().and_then(|s| ron::from_str(&s).ok()).unwrap_or_default() };
        let bins = find_binaries(&dirs);
        let mut plugins = Vec::new();
        let mut errors = Vec::new();
        for b in &bins {
            let m = mtime(b);
            let out = match cache.entries.get(b) {
                Some((cm, o)) if *cm == m => o.clone(),
                _ => {
                    let o = probe(b).unwrap_or_else(|e| ProbeOut { plugins: vec![], errors: vec![e] });
                    cache.entries.insert(b.clone(), (m, o.clone()));
                    o
                }
            };
            plugins.extend(out.plugins);
            errors.extend(out.errors.into_iter().map(|e| (b.clone(), e)));
        }
        cache.entries.retain(|k, _| bins.contains(k));
        if let Ok(s) = ron::ser::to_string(&cache) {
            let _ = std::fs::create_dir_all(crate::config::config_dir());
            let _ = std::fs::write(cache_path(), s);
        }
        plugins.sort_by(|a, b| (a.group.to_lowercase(), a.label.to_lowercase()).cmp(&(b.group.to_lowercase(), b.label.to_lowercase())));
        with_registry(|r| {
            r.binaries = bins.len();
            r.plugins = plugins;
            r.errors = errors;
            r.scanning = false;
            r.scanned = true;
        });
        on_done();
    });
}

// ------------------------------------------------------------------ rendering

#[derive(Default)]
struct Runtime {
    binaries: HashMap<PathBuf, Arc<host::Binary>>,
    described: HashMap<String, Arc<Mutex<host::Described>>>,
    instances: HashMap<String, Arc<Mutex<host::Instance>>>,
    failed: HashMap<String, String>,
}

static RT: Mutex<Option<Runtime>> = Mutex::new(None);

fn instance(data: &OfxEffectData) -> Result<Arc<Mutex<host::Instance>>, String> {
    let mut g = RT.lock();
    let rt = g.get_or_insert_with(Runtime::default);
    if let Some(i) = rt.instances.get(&data.id) {
        return Ok(i.clone());
    }
    if let Some(e) = rt.failed.get(&data.id) {
        return Err(e.clone());
    }
    let res = (|| {
        let bin = match rt.binaries.get(&data.binary) {
            Some(b) => b.clone(),
            None => {
                if !data.binary.is_file() {
                    return Err(format!("plugin file missing: {}", data.binary.display()));
                }
                let b = Arc::new(host::open(&data.binary)?);
                rt.binaries.insert(data.binary.clone(), b.clone());
                b
            }
        };
        let p = *bin.plugins.iter().find(|p| host::plugin_id(**p) == data.id).ok_or_else(|| format!("{} not found in {}", data.id, data.binary.display()))?;
        let d = host::describe(p, &data.binary)?;
        let inst = host::Instance::create(&d)?;
        rt.described.insert(data.id.clone(), Arc::new(Mutex::new(d)));
        Ok(Arc::new(Mutex::new(inst)))
    })();
    match res {
        Ok(i) => {
            rt.instances.insert(data.id.clone(), i.clone());
            Ok(i)
        }
        Err(e) => {
            log(e.clone());
            rt.failed.insert(data.id.clone(), e.clone());
            Err(e)
        }
    }
}

/// Last error for a plugin, if it failed to load.
pub fn error_for(id: &str) -> Option<String> {
    RT.lock().as_ref().and_then(|r| r.failed.get(id).cloned())
}

/// Forget failures so a plugin is retried (after a rescan / file change).
pub fn reset_failures() {
    if let Some(r) = RT.lock().as_mut() {
        r.failed.clear();
    }
}

/// Render a plugin effect over `img`. On failure the image is left as is.
pub fn apply(data: &OfxEffectData, img: &mut Img, cx: &FxCtx) {
    let Ok(inst) = instance(data) else { return };
    let mut g = inst.lock();
    for v in &data.values {
        let nums: Vec<f64> = v.nums.iter().map(|a| a.eval(cx.local_t) as f64).collect();
        g.set_param(&v.name, &nums, Some(&v.text));
    }
    if let Err(e) = g.render(img, cx.local_t * 30.0, cx.scale) {
        log(e);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Build the C test plugin into an OFX bundle (skips if no C compiler).
    pub(crate) fn build_test_plugin() -> Option<PathBuf> {
        let dir = std::env::temp_dir().join(format!("ms-ofx-test-{}", std::process::id()));
        let arch = if cfg!(target_arch = "aarch64") { "Linux-aarch64" } else { "Linux-x86-64" };
        let bin_dir = dir.join("Plugins/MsTest.ofx.bundle/Contents").join(arch);
        std::fs::create_dir_all(&bin_dir).ok()?;
        let bin = bin_dir.join("MsTest.ofx");
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ofx/test_plugin.c");
        let st = std::process::Command::new("cc").args(["-shared", "-fPIC", "-O1", "-o"]).arg(&bin).arg(&src).status().ok()?;
        st.success().then_some(dir.join("Plugins"))
    }

    #[test]
    fn hosts_a_real_ofx_plugin() {
        if !cfg!(target_os = "linux") {
            return;
        }
        let Some(dir) = build_test_plugin() else {
            eprintln!("no C compiler: skipping OFX host test");
            return;
        };
        let bins = find_binaries(std::slice::from_ref(&dir));
        assert_eq!(bins.len(), 1, "{bins:?}");
        let out = probe_in_process(&bins[0]);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let info = &out.plugins[0];
        assert_eq!(info.id, "net.motionsmith.test.gaininvert");
        assert_eq!(info.label, "Test Gain Invert");
        let names: Vec<&str> = info.params.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["gain", "invert", "channel"]);
        assert_eq!(info.params[0].default, vec![1.0]);
        assert_eq!(info.params[2].options, vec!["All".to_string(), "Red only".to_string()]);

        // render through the public path, with a keyframed gain
        let mut data = OfxEffectData::from_info(info);
        data.values[0].nums[0] = Anim::new(0.5); // gain
        data.values[1].nums[0] = Anim::new(0.0); // no invert
        let mut im = Img::new(16, 9);
        for (i, p) in im.px.iter_mut().enumerate() {
            let v = (i % 16) as f32 / 16.0;
            *p = [v, 0.5, 1.0 - v, 1.0];
        }
        let orig = im.clone();
        apply(&data, &mut im, &FxCtx { local_t: 0.0, time: 0.0, scale: 1.0 });
        for (a, b) in im.px.iter().zip(&orig.px) {
            assert!((a[0] - b[0] * 0.5).abs() < 1e-5 && (a[1] - 0.25).abs() < 1e-5 && (a[3] - 1.0).abs() < 1e-6, "{a:?} from {b:?}");
        }
        // invert + red only; rows must keep their order (bottom-up conversion)
        data.values[0].nums[0] = Anim::new(1.0);
        data.values[1].nums[0] = Anim::new(1.0);
        data.values[2].nums[0] = Anim::new(1.0);
        let mut im2 = orig.clone();
        im2.px[0] = [0.2, 0.3, 0.4, 1.0]; // top-left marker
        apply(&data, &mut im2, &FxCtx { local_t: 0.0, time: 0.0, scale: 0.5 });
        assert!((im2.px[0][0] - 0.8).abs() < 1e-5 && (im2.px[0][1] - 0.3).abs() < 1e-5, "{:?}", im2.px[0]);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}
