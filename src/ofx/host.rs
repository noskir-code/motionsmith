//! OpenFX image-effect host (the plugin standard used by DaVinci Resolve,
//! Nuke, Vegas, Natron…). Implements the property, image effect, parameter,
//! memory, multithread, message, progress and timeline suites, and drives the
//! load → describe → describe-in-context → create-instance → render actions.
//!
//! Variadic suite functions live in `shim.c`.

#![allow(non_snake_case, clippy::missing_safety_doc)]

use super::{ParamInfo, PluginInfo};
use crate::img::Img;
use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_double, c_int, c_uint, c_void};
use std::path::{Path, PathBuf};
use std::ptr;

pub type OfxStatus = c_int;
pub const OK: OfxStatus = 0;
pub const FAILED: OfxStatus = 1;
pub const ERR_UNKNOWN: OfxStatus = 3;
pub const ERR_BAD_HANDLE: OfxStatus = 9;
pub const ERR_BAD_INDEX: OfxStatus = 10;
pub const ERR_VALUE: OfxStatus = 11;
pub const REPLY_DEFAULT: OfxStatus = 14;
pub const ERR_MEMORY: OfxStatus = 8;

// ------------------------------------------------------------------ properties

#[derive(Clone, Debug)]
pub enum PVal {
    Ptr(Vec<usize>),
    Str(Vec<CString>),
    Dbl(Vec<f64>),
    Int(Vec<i32>),
}

#[derive(Clone, Default, Debug)]
pub struct PropSet {
    pub props: HashMap<String, PVal>,
}

fn cs(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

impl PropSet {
    pub fn s(&mut self, k: &str, v: &[&str]) -> &mut Self {
        self.props.insert(k.into(), PVal::Str(v.iter().map(|s| cs(s)).collect()));
        self
    }
    pub fn i(&mut self, k: &str, v: &[i32]) -> &mut Self {
        self.props.insert(k.into(), PVal::Int(v.to_vec()));
        self
    }
    pub fn d(&mut self, k: &str, v: &[f64]) -> &mut Self {
        self.props.insert(k.into(), PVal::Dbl(v.to_vec()));
        self
    }
    pub fn p(&mut self, k: &str, v: usize) -> &mut Self {
        self.props.insert(k.into(), PVal::Ptr(vec![v]));
        self
    }
    pub fn get_str(&self, k: &str, i: usize) -> Option<String> {
        match self.props.get(k)? {
            PVal::Str(v) => v.get(i).map(|c| c.to_string_lossy().into_owned()),
            _ => None,
        }
    }
    pub fn get_strs(&self, k: &str) -> Vec<String> {
        match self.props.get(k) {
            Some(PVal::Str(v)) => v.iter().map(|c| c.to_string_lossy().into_owned()).collect(),
            _ => Vec::new(),
        }
    }
    pub fn get_f(&self, k: &str, i: usize) -> Option<f64> {
        match self.props.get(k)? {
            PVal::Dbl(v) => v.get(i).copied(),
            PVal::Int(v) => v.get(i).map(|x| *x as f64),
            _ => None,
        }
    }
    pub fn get_i(&self, k: &str, i: usize) -> Option<i32> {
        match self.props.get(k)? {
            PVal::Int(v) => v.get(i).copied(),
            PVal::Dbl(v) => v.get(i).map(|x| *x as i32),
            _ => None,
        }
    }
}

unsafe fn key<'a>(k: *const c_char) -> Option<&'a str> {
    if k.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(k) }.to_str().ok()
}

unsafe fn ps<'a>(h: *mut c_void) -> Option<&'a mut PropSet> {
    if h.is_null() { None } else { Some(unsafe { &mut *(h as *mut PropSet) }) }
}

macro_rules! setter {
    ($name:ident, $t:ty, $variant:ident, $conv:expr, $default:expr) => {
        unsafe extern "C" fn $name(h: *mut c_void, k: *const c_char, idx: c_int, v: $t) -> OfxStatus {
            let (Some(set), Some(k)) = (unsafe { ps(h) }, unsafe { key(k) }) else { return ERR_BAD_HANDLE };
            if idx < 0 {
                return ERR_BAD_INDEX;
            }
            let idx = idx as usize;
            let conv = $conv;
            let entry = set.props.entry(k.to_string()).or_insert(PVal::$variant(Vec::new()));
            if !matches!(entry, PVal::$variant(_)) {
                *entry = PVal::$variant(Vec::new());
            }
            if let PVal::$variant(vec) = entry {
                while vec.len() <= idx {
                    vec.push($default);
                }
                vec[idx] = conv(v);
            }
            OK
        }
    };
}

setter!(prop_set_pointer, *mut c_void, Ptr, |v: *mut c_void| v as usize, 0usize);
setter!(prop_set_double, c_double, Dbl, |v: f64| v, 0.0f64);
setter!(prop_set_int, c_int, Int, |v: i32| v, 0i32);

unsafe extern "C" fn prop_set_string(h: *mut c_void, k: *const c_char, idx: c_int, v: *const c_char) -> OfxStatus {
    let (Some(set), Some(k)) = (unsafe { ps(h) }, unsafe { key(k) }) else { return ERR_BAD_HANDLE };
    if idx < 0 {
        return ERR_BAD_INDEX;
    }
    let s = if v.is_null() { CString::default() } else { unsafe { CStr::from_ptr(v) }.to_owned() };
    let entry = set.props.entry(k.to_string()).or_insert(PVal::Str(Vec::new()));
    if !matches!(entry, PVal::Str(_)) {
        *entry = PVal::Str(Vec::new());
    }
    if let PVal::Str(vec) = entry {
        while vec.len() <= idx as usize {
            vec.push(CString::default());
        }
        vec[idx as usize] = s;
    }
    OK
}

unsafe extern "C" fn prop_set_pointer_n(h: *mut c_void, k: *const c_char, n: c_int, v: *const *mut c_void) -> OfxStatus {
    for i in 0..n.max(0) {
        let st = unsafe { prop_set_pointer(h, k, i, *v.add(i as usize)) };
        if st != OK {
            return st;
        }
    }
    OK
}
unsafe extern "C" fn prop_set_string_n(h: *mut c_void, k: *const c_char, n: c_int, v: *const *const c_char) -> OfxStatus {
    if let (Some(set), Some(kk)) = (unsafe { ps(h) }, unsafe { key(k) }) {
        set.props.insert(kk.to_string(), PVal::Str(Vec::new()));
    }
    for i in 0..n.max(0) {
        let st = unsafe { prop_set_string(h, k, i, *v.add(i as usize)) };
        if st != OK {
            return st;
        }
    }
    OK
}
unsafe extern "C" fn prop_set_double_n(h: *mut c_void, k: *const c_char, n: c_int, v: *const c_double) -> OfxStatus {
    for i in 0..n.max(0) {
        let st = unsafe { prop_set_double(h, k, i, *v.add(i as usize)) };
        if st != OK {
            return st;
        }
    }
    OK
}
unsafe extern "C" fn prop_set_int_n(h: *mut c_void, k: *const c_char, n: c_int, v: *const c_int) -> OfxStatus {
    for i in 0..n.max(0) {
        let st = unsafe { prop_set_int(h, k, i, *v.add(i as usize)) };
        if st != OK {
            return st;
        }
    }
    OK
}

unsafe extern "C" fn prop_get_pointer(h: *mut c_void, k: *const c_char, idx: c_int, out: *mut *mut c_void) -> OfxStatus {
    let (Some(set), Some(k)) = (unsafe { ps(h) }, unsafe { key(k) }) else { return ERR_BAD_HANDLE };
    match set.props.get(k) {
        Some(PVal::Ptr(v)) => match v.get(idx as usize) {
            Some(p) if idx >= 0 => {
                unsafe { *out = *p as *mut c_void };
                OK
            }
            _ => ERR_BAD_INDEX,
        },
        Some(_) => ERR_VALUE,
        None => ERR_UNKNOWN,
    }
}
unsafe extern "C" fn prop_get_string(h: *mut c_void, k: *const c_char, idx: c_int, out: *mut *mut c_char) -> OfxStatus {
    let (Some(set), Some(k)) = (unsafe { ps(h) }, unsafe { key(k) }) else { return ERR_BAD_HANDLE };
    match set.props.get(k) {
        Some(PVal::Str(v)) => match v.get(idx as usize) {
            Some(s) if idx >= 0 => {
                unsafe { *out = s.as_ptr() as *mut c_char };
                OK
            }
            _ => ERR_BAD_INDEX,
        },
        Some(_) => ERR_VALUE,
        None => ERR_UNKNOWN,
    }
}
unsafe extern "C" fn prop_get_double(h: *mut c_void, k: *const c_char, idx: c_int, out: *mut c_double) -> OfxStatus {
    let (Some(set), Some(kk)) = (unsafe { ps(h) }, unsafe { key(k) }) else { return ERR_BAD_HANDLE };
    if !set.props.contains_key(kk) {
        return ERR_UNKNOWN;
    }
    match set.get_f(kk, idx.max(0) as usize) {
        Some(v) if idx >= 0 => {
            unsafe { *out = v };
            OK
        }
        _ => ERR_BAD_INDEX,
    }
}
unsafe extern "C" fn prop_get_int(h: *mut c_void, k: *const c_char, idx: c_int, out: *mut c_int) -> OfxStatus {
    let (Some(set), Some(kk)) = (unsafe { ps(h) }, unsafe { key(k) }) else { return ERR_BAD_HANDLE };
    if !set.props.contains_key(kk) {
        return ERR_UNKNOWN;
    }
    match set.get_i(kk, idx.max(0) as usize) {
        Some(v) if idx >= 0 => {
            unsafe { *out = v };
            OK
        }
        _ => ERR_BAD_INDEX,
    }
}
unsafe extern "C" fn prop_get_pointer_n(h: *mut c_void, k: *const c_char, n: c_int, out: *mut *mut c_void) -> OfxStatus {
    for i in 0..n.max(0) {
        let st = unsafe { prop_get_pointer(h, k, i, out.add(i as usize)) };
        if st != OK {
            return st;
        }
    }
    OK
}
unsafe extern "C" fn prop_get_string_n(h: *mut c_void, k: *const c_char, n: c_int, out: *mut *mut c_char) -> OfxStatus {
    for i in 0..n.max(0) {
        let st = unsafe { prop_get_string(h, k, i, out.add(i as usize)) };
        if st != OK {
            return st;
        }
    }
    OK
}
unsafe extern "C" fn prop_get_double_n(h: *mut c_void, k: *const c_char, n: c_int, out: *mut c_double) -> OfxStatus {
    for i in 0..n.max(0) {
        let st = unsafe { prop_get_double(h, k, i, out.add(i as usize)) };
        if st != OK {
            return st;
        }
    }
    OK
}
unsafe extern "C" fn prop_get_int_n(h: *mut c_void, k: *const c_char, n: c_int, out: *mut c_int) -> OfxStatus {
    for i in 0..n.max(0) {
        let st = unsafe { prop_get_int(h, k, i, out.add(i as usize)) };
        if st != OK {
            return st;
        }
    }
    OK
}
unsafe extern "C" fn prop_reset(h: *mut c_void, k: *const c_char) -> OfxStatus {
    let (Some(set), Some(k)) = (unsafe { ps(h) }, unsafe { key(k) }) else { return ERR_BAD_HANDLE };
    if set.props.contains_key(k) { OK } else { ERR_UNKNOWN }
}
unsafe extern "C" fn prop_get_dimension(h: *mut c_void, k: *const c_char, out: *mut c_int) -> OfxStatus {
    let (Some(set), Some(k)) = (unsafe { ps(h) }, unsafe { key(k) }) else { return ERR_BAD_HANDLE };
    let n = match set.props.get(k) {
        Some(PVal::Ptr(v)) => v.len(),
        Some(PVal::Str(v)) => v.len(),
        Some(PVal::Dbl(v)) => v.len(),
        Some(PVal::Int(v)) => v.len(),
        None => return ERR_UNKNOWN,
    };
    unsafe { *out = n as c_int };
    OK
}

#[repr(C)]
struct PropertySuiteV1 {
    set_pointer: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> OfxStatus,
    set_string: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *const c_char) -> OfxStatus,
    set_double: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, c_double) -> OfxStatus,
    set_int: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, c_int) -> OfxStatus,
    set_pointer_n: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *const *mut c_void) -> OfxStatus,
    set_string_n: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *const *const c_char) -> OfxStatus,
    set_double_n: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *const c_double) -> OfxStatus,
    set_int_n: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *const c_int) -> OfxStatus,
    get_pointer: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void) -> OfxStatus,
    get_string: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *mut c_char) -> OfxStatus,
    get_double: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_double) -> OfxStatus,
    get_int: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_int) -> OfxStatus,
    get_pointer_n: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void) -> OfxStatus,
    get_string_n: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *mut c_char) -> OfxStatus,
    get_double_n: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_double) -> OfxStatus,
    get_int_n: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_int) -> OfxStatus,
    reset: unsafe extern "C" fn(*mut c_void, *const c_char) -> OfxStatus,
    get_dimension: unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_int) -> OfxStatus,
}

static PROPERTY_SUITE: PropertySuiteV1 = PropertySuiteV1 {
    set_pointer: prop_set_pointer,
    set_string: prop_set_string,
    set_double: prop_set_double,
    set_int: prop_set_int,
    set_pointer_n: prop_set_pointer_n,
    set_string_n: prop_set_string_n,
    set_double_n: prop_set_double_n,
    set_int_n: prop_set_int_n,
    get_pointer: prop_get_pointer,
    get_string: prop_get_string,
    get_double: prop_get_double,
    get_int: prop_get_int,
    get_pointer_n: prop_get_pointer_n,
    get_string_n: prop_get_string_n,
    get_double_n: prop_get_double_n,
    get_int_n: prop_get_int_n,
    reset: prop_reset,
    get_dimension: prop_get_dimension,
};

// ------------------------------------------------------------------ effect, clips, params, images

/// Value layout of a parameter type (matches shim.c).
pub fn param_kind(ptype: &str) -> i32 {
    match ptype {
        "OfxParamTypeInteger" | "OfxParamTypeBoolean" | "OfxParamTypeChoice" => 1,
        "OfxParamTypeInteger2D" => 2,
        "OfxParamTypeInteger3D" => 3,
        "OfxParamTypeDouble" => 4,
        "OfxParamTypeDouble2D" => 5,
        "OfxParamTypeDouble3D" | "OfxParamTypeRGB" => 6,
        "OfxParamTypeRGBA" => 7,
        "OfxParamTypeString" | "OfxParamTypeCustom" | "OfxParamTypeStrChoice" => 8,
        _ => 0,
    }
}

/// Number of numeric components of a kind.
pub fn kind_dims(kind: i32) -> usize {
    match kind {
        1..=3 => kind as usize,
        4..=7 => (kind - 3) as usize,
        _ => 0,
    }
}

#[repr(C)]
pub struct Param {
    /// Must be first: the param's property set handle is a pointer to it.
    pub props: PropSet,
    pub name: String,
    pub ptype: String,
    pub kind: i32,
    pub nums: [f64; 4],
    pub text: CString,
}

#[repr(C)]
pub struct ParamSet {
    pub props: PropSet,
    pub params: Vec<Box<Param>>,
}

#[repr(C)]
pub struct Clip {
    pub props: PropSet,
    pub name: String,
    /// Pixel buffer of the current render (RGBA, bottom-up rows).
    pub data_f: Vec<f32>,
    pub data_b: Vec<u8>,
    pub w: usize,
    pub h: usize,
    /// The effect instance that owns this clip.
    pub owner: usize,
}

#[repr(C)]
pub struct ImageHandle {
    pub props: PropSet,
    pub owner: usize,
}

#[repr(C)]
pub struct Effect {
    pub props: PropSet,
    pub params: ParamSet,
    pub clips: Vec<Box<Clip>>,
    pub images: Vec<Box<ImageHandle>>,
    pub time: f64,
    pub render_scale: f64,
    pub float: bool,
}

impl Effect {
    fn new() -> Box<Self> {
        Box::new(Self { props: PropSet::default(), params: ParamSet { props: PropSet::default(), params: Vec::new() }, clips: Vec::new(), images: Vec::new(), time: 0.0, render_scale: 1.0, float: true })
    }
    fn clip(&mut self, name: &str) -> Option<&mut Clip> {
        self.clips.iter_mut().find(|c| c.name == name).map(|b| &mut **b)
    }
}

fn eff<'a>(h: *mut c_void) -> Option<&'a mut Effect> {
    if h.is_null() { None } else { Some(unsafe { &mut *(h as *mut Effect) }) }
}

unsafe extern "C" fn ie_get_property_set(h: *mut c_void, out: *mut *mut c_void) -> OfxStatus {
    let Some(e) = eff(h) else { return ERR_BAD_HANDLE };
    unsafe { *out = &mut e.props as *mut PropSet as *mut c_void };
    OK
}
unsafe extern "C" fn ie_get_param_set(h: *mut c_void, out: *mut *mut c_void) -> OfxStatus {
    let Some(e) = eff(h) else { return ERR_BAD_HANDLE };
    unsafe { *out = &mut e.params as *mut ParamSet as *mut c_void };
    OK
}

fn clip_descriptor_props(name: &str) -> PropSet {
    let mut p = PropSet::default();
    p.s("OfxPropType", &["OfxTypeClip"])
        .s("OfxPropName", &[name])
        .s("OfxPropLabel", &[name])
        .s("OfxPropShortLabel", &[name])
        .s("OfxPropLongLabel", &[name])
        .s("OfxImageEffectPropSupportedComponents", &[])
        .i("OfxImageEffectPropTemporalClipAccess", &[0])
        .i("OfxImageClipPropOptional", &[0])
        .s("OfxImageClipPropFieldExtraction", &["OfxImageFieldDoubled"])
        .i("OfxImageClipPropIsMask", &[0])
        .i("OfxImageEffectPropSupportsTiles", &[1]);
    p
}

unsafe extern "C" fn ie_clip_define(h: *mut c_void, name: *const c_char, out: *mut *mut c_void) -> OfxStatus {
    let (Some(e), Some(n)) = (eff(h), unsafe { key(name) }) else { return ERR_BAD_HANDLE };
    if e.clip(n).is_none() {
        let owner = e as *mut Effect as usize;
        e.clips.push(Box::new(Clip { props: clip_descriptor_props(n), name: n.into(), data_f: Vec::new(), data_b: Vec::new(), w: 0, h: 0, owner }));
    }
    let c = e.clip(n).unwrap();
    if !out.is_null() {
        unsafe { *out = &mut c.props as *mut PropSet as *mut c_void };
    }
    OK
}
unsafe extern "C" fn ie_clip_get_handle(h: *mut c_void, name: *const c_char, clip: *mut *mut c_void, props: *mut *mut c_void) -> OfxStatus {
    let (Some(e), Some(n)) = (eff(h), unsafe { key(name) }) else { return ERR_BAD_HANDLE };
    let Some(c) = e.clip(n) else { return ERR_UNKNOWN };
    if !clip.is_null() {
        unsafe { *clip = c as *mut Clip as *mut c_void };
    }
    if !props.is_null() {
        unsafe { *props = &mut c.props as *mut PropSet as *mut c_void };
    }
    OK
}
unsafe extern "C" fn ie_clip_get_property_set(clip: *mut c_void, out: *mut *mut c_void) -> OfxStatus {
    if clip.is_null() {
        return ERR_BAD_HANDLE;
    }
    unsafe { *out = clip };
    OK
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RectD {
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
}

unsafe extern "C" fn ie_clip_get_image(clip: *mut c_void, _time: f64, _region: *const RectD, out: *mut *mut c_void) -> OfxStatus {
    if clip.is_null() {
        return ERR_BAD_HANDLE;
    }
    let c = unsafe { &mut *(clip as *mut Clip) };
    if c.props.get_i("OfxImageClipPropConnected", 0) == Some(0) || c.w == 0 {
        return FAILED;
    }
    let Some(e) = eff(c.owner as *mut c_void) else { return FAILED };
    let (data, bpc, depth) = if e.float { (c.data_f.as_mut_ptr() as usize, 4, "OfxBitDepthFloat") } else { (c.data_b.as_mut_ptr() as usize, 1, "OfxBitDepthByte") };
    let (w, h) = (c.w as i32, c.h as i32);
    let s = e.render_scale;
    let mut im = Box::new(ImageHandle { props: PropSet::default(), owner: c.owner });
    im.props
        .s("OfxPropType", &["OfxTypeImage"])
        .s("OfxImageEffectPropPixelDepth", &[depth])
        .s("OfxImageEffectPropComponents", &["OfxImageComponentRGBA"])
        .s("OfxImageEffectPropPreMultiplication", &["OfxImagePreMultiplied"])
        .d("OfxImageEffectPropRenderScale", &[s, s])
        .d("OfxImagePropPixelAspectRatio", &[1.0])
        .p("OfxImagePropData", data)
        .i("OfxImagePropBounds", &[0, 0, w, h])
        .i("OfxImagePropRegionOfDefinition", &[0, 0, w, h])
        .i("OfxImagePropRowBytes", &[w * 4 * bpc])
        .s("OfxImagePropField", &["OfxImageFieldNone"])
        .s("OfxImagePropUniqueIdentifier", &[&format!("ms-{}-{}", c.name, e.time)]);
    let ptr = &mut im.props as *mut PropSet as *mut c_void;
    e.images.push(im);
    unsafe { *out = ptr };
    OK
}
unsafe extern "C" fn ie_clip_release_image(img: *mut c_void) -> OfxStatus {
    if img.is_null() {
        return ERR_BAD_HANDLE;
    }
    let owner = unsafe { (*(img as *mut ImageHandle)).owner };
    let Some(e) = eff(owner as *mut c_void) else { return OK };
    e.images.retain(|b| &b.props as *const PropSet as *mut c_void != img);
    OK
}
unsafe extern "C" fn ie_clip_get_rod(clip: *mut c_void, _time: f64, out: *mut RectD) -> OfxStatus {
    if clip.is_null() || out.is_null() {
        return ERR_BAD_HANDLE;
    }
    let c = unsafe { &*(clip as *mut Clip) };
    let s = eff(c.owner as *mut c_void).map(|e| e.render_scale).unwrap_or(1.0).max(1e-6);
    unsafe { *out = RectD { x1: 0.0, y1: 0.0, x2: c.w as f64 / s, y2: c.h as f64 / s } };
    OK
}
unsafe extern "C" fn ie_abort(_h: *mut c_void) -> c_int {
    0
}

// image memory: a boxed byte vector
unsafe extern "C" fn ie_mem_alloc(_h: *mut c_void, n: usize, out: *mut *mut c_void) -> OfxStatus {
    let b: Box<Vec<u8>> = Box::new(vec![0u8; n]);
    unsafe { *out = Box::into_raw(b) as *mut c_void };
    OK
}
unsafe extern "C" fn ie_mem_free(m: *mut c_void) -> OfxStatus {
    if !m.is_null() {
        drop(unsafe { Box::from_raw(m as *mut Vec<u8>) });
    }
    OK
}
unsafe extern "C" fn ie_mem_lock(m: *mut c_void, out: *mut *mut c_void) -> OfxStatus {
    if m.is_null() {
        return ERR_BAD_HANDLE;
    }
    unsafe { *out = (*(m as *mut Vec<u8>)).as_mut_ptr() as *mut c_void };
    OK
}
unsafe extern "C" fn ie_mem_unlock(_m: *mut c_void) -> OfxStatus {
    OK
}

#[repr(C)]
struct ImageEffectSuiteV1 {
    get_property_set: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> OfxStatus,
    get_param_set: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> OfxStatus,
    clip_define: unsafe extern "C" fn(*mut c_void, *const c_char, *mut *mut c_void) -> OfxStatus,
    clip_get_handle: unsafe extern "C" fn(*mut c_void, *const c_char, *mut *mut c_void, *mut *mut c_void) -> OfxStatus,
    clip_get_property_set: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> OfxStatus,
    clip_get_image: unsafe extern "C" fn(*mut c_void, f64, *const RectD, *mut *mut c_void) -> OfxStatus,
    clip_release_image: unsafe extern "C" fn(*mut c_void) -> OfxStatus,
    clip_get_rod: unsafe extern "C" fn(*mut c_void, f64, *mut RectD) -> OfxStatus,
    abort: unsafe extern "C" fn(*mut c_void) -> c_int,
    mem_alloc: unsafe extern "C" fn(*mut c_void, usize, *mut *mut c_void) -> OfxStatus,
    mem_free: unsafe extern "C" fn(*mut c_void) -> OfxStatus,
    mem_lock: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> OfxStatus,
    mem_unlock: unsafe extern "C" fn(*mut c_void) -> OfxStatus,
}

static IMAGE_EFFECT_SUITE: ImageEffectSuiteV1 = ImageEffectSuiteV1 {
    get_property_set: ie_get_property_set,
    get_param_set: ie_get_param_set,
    clip_define: ie_clip_define,
    clip_get_handle: ie_clip_get_handle,
    clip_get_property_set: ie_clip_get_property_set,
    clip_get_image: ie_clip_get_image,
    clip_release_image: ie_clip_release_image,
    clip_get_rod: ie_clip_get_rod,
    abort: ie_abort,
    mem_alloc: ie_mem_alloc,
    mem_free: ie_mem_free,
    mem_lock: ie_mem_lock,
    mem_unlock: ie_mem_unlock,
};

// ------------------------------------------------------------------ parameters

fn param_defaults(name: &str, ptype: &str) -> PropSet {
    let kind = param_kind(ptype);
    let dims = kind_dims(kind).max(1);
    let mut p = PropSet::default();
    p.s("OfxPropType", &["OfxTypeParameter"])
        .s("OfxPropName", &[name])
        .s("OfxParamPropType", &[ptype])
        .s("OfxPropLabel", &[name])
        .s("OfxPropShortLabel", &[name])
        .s("OfxPropLongLabel", &[name])
        .s("OfxParamPropScriptName", &[name])
        .s("OfxParamPropHint", &[""])
        .s("OfxParamPropParent", &[""])
        .i("OfxParamPropSecret", &[0])
        .i("OfxParamPropEnabled", &[1])
        .i("OfxParamPropCanUndo", &[1])
        .i("OfxParamPropAnimates", &[1])
        .i("OfxParamPropIsAnimating", &[0])
        .i("OfxParamPropIsAutoKeying", &[0])
        .i("OfxParamPropPersistant", &[1])
        .i("OfxParamPropEvaluateOnChange", &[1])
        .i("OfxParamPropPluginMayWrite", &[0])
        .s("OfxParamPropCacheInvalidation", &["OfxParamInvalidateValueChange"])
        .p("OfxParamPropDataPtr", 0)
        .p("OfxParamPropInteractV1", 0)
        .s("OfxParamPropChoiceOption", &[]);
    match kind {
        1..=3 => {
            p.i("OfxParamPropDefault", &vec![0; dims]).i("OfxParamPropMin", &vec![i32::MIN; dims]).i("OfxParamPropMax", &vec![i32::MAX; dims]).i("OfxParamPropDisplayMin", &vec![i32::MIN; dims]).i("OfxParamPropDisplayMax", &vec![i32::MAX; dims]);
        }
        4..=7 => {
            p.d("OfxParamPropDefault", &vec![0.0; dims])
                .d("OfxParamPropMin", &vec![-f64::MAX; dims])
                .d("OfxParamPropMax", &vec![f64::MAX; dims])
                .d("OfxParamPropDisplayMin", &vec![-f64::MAX; dims])
                .d("OfxParamPropDisplayMax", &vec![f64::MAX; dims])
                .d("OfxParamPropIncrement", &[1.0])
                .i("OfxParamPropDigits", &[2])
                .s("OfxParamPropDoubleType", &["OfxParamDoubleTypePlain"])
                .s("OfxParamPropDefaultCoordinateSystem", &["OfxParamCoordinatesCanonical"]);
        }
        8 => {
            p.s("OfxParamPropDefault", &[""]).s("OfxParamPropStringMode", &["OfxParamStringIsSingleLine"]).i("OfxParamPropStringFilePathExists", &[1]);
        }
        _ => {}
    }
    p
}

fn pset<'a>(h: *mut c_void) -> Option<&'a mut ParamSet> {
    if h.is_null() { None } else { Some(unsafe { &mut *(h as *mut ParamSet) }) }
}

unsafe extern "C" fn param_define(h: *mut c_void, ptype: *const c_char, name: *const c_char, out: *mut *mut c_void) -> OfxStatus {
    let (Some(s), Some(t), Some(n)) = (pset(h), unsafe { key(ptype) }, unsafe { key(name) }) else { return ERR_BAD_HANDLE };
    if s.params.iter().any(|p| p.name == n) {
        return 6; // kOfxStatErrExists
    }
    s.params.push(Box::new(Param { props: param_defaults(n, t), name: n.into(), ptype: t.into(), kind: param_kind(t), nums: [0.0; 4], text: CString::default() }));
    let p = s.params.last_mut().unwrap();
    if !out.is_null() {
        unsafe { *out = &mut p.props as *mut PropSet as *mut c_void };
    }
    OK
}
unsafe extern "C" fn param_get_handle(h: *mut c_void, name: *const c_char, param: *mut *mut c_void, props: *mut *mut c_void) -> OfxStatus {
    let (Some(s), Some(n)) = (pset(h), unsafe { key(name) }) else { return ERR_BAD_HANDLE };
    let Some(p) = s.params.iter_mut().find(|p| p.name == n) else { return ERR_UNKNOWN };
    let ptr = &mut **p as *mut Param as *mut c_void;
    if !param.is_null() {
        unsafe { *param = ptr };
    }
    if !props.is_null() {
        unsafe { *props = ptr };
    }
    OK
}
unsafe extern "C" fn param_set_get_property_set(h: *mut c_void, out: *mut *mut c_void) -> OfxStatus {
    let Some(s) = pset(h) else { return ERR_BAD_HANDLE };
    unsafe { *out = &mut s.props as *mut PropSet as *mut c_void };
    OK
}
unsafe extern "C" fn param_get_property_set(p: *mut c_void, out: *mut *mut c_void) -> OfxStatus {
    if p.is_null() {
        return ERR_BAD_HANDLE;
    }
    unsafe { *out = p };
    OK
}

/// Called from shim.c.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ms_ofx_param_kind(p: *mut c_void) -> c_int {
    if p.is_null() {
        return 0;
    }
    unsafe { (*(p as *mut Param)).kind }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ms_ofx_param_get(p: *mut c_void, _time: f64, _use_time: c_int, d: *mut f64, iv: *mut c_int, s: *mut *mut c_char) -> OfxStatus {
    if p.is_null() {
        return ERR_BAD_HANDLE;
    }
    let p = unsafe { &mut *(p as *mut Param) };
    for k in 0..4 {
        unsafe { *d.add(k) = p.nums[k] };
    }
    for k in 0..3 {
        unsafe { *iv.add(k) = p.nums[k].round() as c_int };
    }
    unsafe { *s = p.text.as_ptr() as *mut c_char };
    OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ms_ofx_param_set(p: *mut c_void, _time: f64, _use_time: c_int, d: *const f64, iv: *const c_int, s: *const c_char) -> OfxStatus {
    if p.is_null() {
        return ERR_BAD_HANDLE;
    }
    let p = unsafe { &mut *(p as *mut Param) };
    match p.kind {
        1..=3 => {
            for k in 0..p.kind as usize {
                p.nums[k] = unsafe { *iv.add(k) } as f64;
            }
        }
        4..=7 => {
            for k in 0..(p.kind - 3) as usize {
                p.nums[k] = unsafe { *d.add(k) };
            }
        }
        8 => {
            if !s.is_null() {
                p.text = unsafe { CStr::from_ptr(s) }.to_owned();
            }
        }
        _ => {}
    }
    OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ms_ofx_message(_h: *mut c_void, ty: *const c_char, text: *const c_char, persistent: c_int) -> OfxStatus {
    let ty = unsafe { key(ty) }.unwrap_or("");
    let text = unsafe { key(text) }.unwrap_or("");
    if persistent != 2 && !text.is_empty() {
        super::log(format!("{}: {text}", ty.trim_start_matches("OfxMessage")));
    }
    // questions are answered "yes" (no interactive dialogs during rendering)
    if ty == "OfxMessageQuestion" { 12 } else { OK }
}

unsafe extern "C" fn param_get_num_keys(_p: *mut c_void, n: *mut c_uint) -> OfxStatus {
    unsafe { *n = 0 };
    OK
}
unsafe extern "C" fn param_get_key_time(_p: *mut c_void, _n: c_uint, _t: *mut f64) -> OfxStatus {
    ERR_BAD_INDEX
}
unsafe extern "C" fn param_get_key_index(_p: *mut c_void, _t: f64, _dir: c_int, _i: *mut c_int) -> OfxStatus {
    FAILED
}
unsafe extern "C" fn param_delete_key(_p: *mut c_void, _t: f64) -> OfxStatus {
    OK
}
unsafe extern "C" fn param_delete_all_keys(_p: *mut c_void) -> OfxStatus {
    OK
}
unsafe extern "C" fn param_copy(to: *mut c_void, from: *mut c_void, _off: f64, _range: *const c_void) -> OfxStatus {
    if to.is_null() || from.is_null() {
        return ERR_BAD_HANDLE;
    }
    let (t, f) = unsafe { (&mut *(to as *mut Param), &*(from as *mut Param)) };
    t.nums = f.nums;
    t.text = f.text.clone();
    OK
}
unsafe extern "C" fn param_edit_begin(_s: *mut c_void, _n: *const c_char) -> OfxStatus {
    OK
}
unsafe extern "C" fn param_edit_end(_s: *mut c_void) -> OfxStatus {
    OK
}

unsafe extern "C" {
    fn ms_ofx_paramGetValue(p: *mut c_void, ...) -> OfxStatus;
    fn ms_ofx_paramGetValueAtTime(p: *mut c_void, t: f64, ...) -> OfxStatus;
    fn ms_ofx_paramGetDerivative(p: *mut c_void, t: f64, ...) -> OfxStatus;
    fn ms_ofx_paramGetIntegral(p: *mut c_void, t1: f64, t2: f64, ...) -> OfxStatus;
    fn ms_ofx_paramSetValue(p: *mut c_void, ...) -> OfxStatus;
    fn ms_ofx_paramSetValueAtTime(p: *mut c_void, t: f64, ...) -> OfxStatus;
    fn ms_ofx_message_fn(h: *mut c_void, ty: *const c_char, id: *const c_char, fmt: *const c_char, ...) -> OfxStatus;
    fn ms_ofx_set_persistent_message(h: *mut c_void, ty: *const c_char, id: *const c_char, fmt: *const c_char, ...) -> OfxStatus;
    fn ms_ofx_clear_persistent_message(h: *mut c_void) -> OfxStatus;
}

#[repr(C)]
struct ParameterSuiteV1 {
    define: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *mut *mut c_void) -> OfxStatus,
    get_handle: unsafe extern "C" fn(*mut c_void, *const c_char, *mut *mut c_void, *mut *mut c_void) -> OfxStatus,
    set_get_property_set: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> OfxStatus,
    get_property_set: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> OfxStatus,
    get_value: unsafe extern "C" fn(*mut c_void, ...) -> OfxStatus,
    get_value_at_time: unsafe extern "C" fn(*mut c_void, f64, ...) -> OfxStatus,
    get_derivative: unsafe extern "C" fn(*mut c_void, f64, ...) -> OfxStatus,
    get_integral: unsafe extern "C" fn(*mut c_void, f64, f64, ...) -> OfxStatus,
    set_value: unsafe extern "C" fn(*mut c_void, ...) -> OfxStatus,
    set_value_at_time: unsafe extern "C" fn(*mut c_void, f64, ...) -> OfxStatus,
    get_num_keys: unsafe extern "C" fn(*mut c_void, *mut c_uint) -> OfxStatus,
    get_key_time: unsafe extern "C" fn(*mut c_void, c_uint, *mut f64) -> OfxStatus,
    get_key_index: unsafe extern "C" fn(*mut c_void, f64, c_int, *mut c_int) -> OfxStatus,
    delete_key: unsafe extern "C" fn(*mut c_void, f64) -> OfxStatus,
    delete_all_keys: unsafe extern "C" fn(*mut c_void) -> OfxStatus,
    copy: unsafe extern "C" fn(*mut c_void, *mut c_void, f64, *const c_void) -> OfxStatus,
    edit_begin: unsafe extern "C" fn(*mut c_void, *const c_char) -> OfxStatus,
    edit_end: unsafe extern "C" fn(*mut c_void) -> OfxStatus,
}

static PARAMETER_SUITE: ParameterSuiteV1 = ParameterSuiteV1 {
    define: param_define,
    get_handle: param_get_handle,
    set_get_property_set: param_set_get_property_set,
    get_property_set: param_get_property_set,
    get_value: ms_ofx_paramGetValue,
    get_value_at_time: ms_ofx_paramGetValueAtTime,
    get_derivative: ms_ofx_paramGetDerivative,
    get_integral: ms_ofx_paramGetIntegral,
    set_value: ms_ofx_paramSetValue,
    set_value_at_time: ms_ofx_paramSetValueAtTime,
    get_num_keys: param_get_num_keys,
    get_key_time: param_get_key_time,
    get_key_index: param_get_key_index,
    delete_key: param_delete_key,
    delete_all_keys: param_delete_all_keys,
    copy: param_copy,
    edit_begin: param_edit_begin,
    edit_end: param_edit_end,
};

// ------------------------------------------------------------------ memory, threads, messages, progress, timeline

unsafe extern "C" fn mem_alloc(_h: *mut c_void, n: usize, out: *mut *mut c_void) -> OfxStatus {
    // 16-byte header stores the size so free() can rebuild the layout
    let Ok(layout) = std::alloc::Layout::from_size_align(n + 16, 16) else { return ERR_MEMORY };
    let p = unsafe { std::alloc::alloc(layout) };
    if p.is_null() {
        return ERR_MEMORY;
    }
    unsafe {
        *(p as *mut usize) = n;
        *out = p.add(16) as *mut c_void;
    }
    OK
}
unsafe extern "C" fn mem_free(p: *mut c_void) -> OfxStatus {
    if p.is_null() {
        return OK;
    }
    unsafe {
        let base = (p as *mut u8).sub(16);
        let n = *(base as *mut usize);
        std::alloc::dealloc(base, std::alloc::Layout::from_size_align_unchecked(n + 16, 16));
    }
    OK
}

#[repr(C)]
struct MemorySuiteV1 {
    alloc: unsafe extern "C" fn(*mut c_void, usize, *mut *mut c_void) -> OfxStatus,
    free: unsafe extern "C" fn(*mut c_void) -> OfxStatus,
}
static MEMORY_SUITE: MemorySuiteV1 = MemorySuiteV1 { alloc: mem_alloc, free: mem_free };

thread_local! {
    static THREAD_INDEX: Cell<Option<u32>> = const { Cell::new(None) };
    /// Effect being driven on this thread (for image fetches).
    static CURRENT: Cell<Option<usize>> = const { Cell::new(None) };
}

type ThreadFn = unsafe extern "C" fn(c_uint, c_uint, *mut c_void);

unsafe extern "C" fn mt_multi_thread(f: ThreadFn, n: c_uint, arg: *mut c_void) -> OfxStatus {
    let n = if n == 0 { std::thread::available_parallelism().map(|x| x.get() as u32).unwrap_or(4) } else { n };
    let arg = arg as usize;
    let cur = CURRENT.with(|c| c.get());
    if n == 1 {
        unsafe { f(0, 1, arg as *mut c_void) };
        return OK;
    }
    std::thread::scope(|s| {
        for i in 0..n {
            s.spawn(move || {
                THREAD_INDEX.with(|t| t.set(Some(i)));
                CURRENT.with(|c| c.set(cur));
                unsafe { f(i, n, arg as *mut c_void) };
            });
        }
    });
    OK
}
unsafe extern "C" fn mt_num_cpus(out: *mut c_uint) -> OfxStatus {
    unsafe { *out = std::thread::available_parallelism().map(|x| x.get() as u32).unwrap_or(4) };
    OK
}
unsafe extern "C" fn mt_index(out: *mut c_uint) -> OfxStatus {
    unsafe { *out = THREAD_INDEX.with(|t| t.get()).unwrap_or(0) };
    OK
}
unsafe extern "C" fn mt_is_spawned() -> c_int {
    THREAD_INDEX.with(|t| t.get()).is_some() as c_int
}

type RawRMutex = parking_lot::lock_api::RawReentrantMutex<parking_lot::RawMutex, parking_lot::RawThreadId>;

unsafe extern "C" fn mt_mutex_create(out: *mut *mut c_void, count: c_int) -> OfxStatus {
    use parking_lot::lock_api::RawMutex as _;
    let _ = parking_lot::RawMutex::INIT;
    let m: Box<RawRMutex> = Box::new(RawRMutex::INIT);
    for _ in 0..count.max(0) {
        m.lock();
    }
    unsafe { *out = Box::into_raw(m) as *mut c_void };
    OK
}
unsafe extern "C" fn mt_mutex_destroy(m: *mut c_void) -> OfxStatus {
    if !m.is_null() {
        drop(unsafe { Box::from_raw(m as *mut RawRMutex) });
    }
    OK
}
unsafe extern "C" fn mt_mutex_lock(m: *mut c_void) -> OfxStatus {
    if m.is_null() {
        return ERR_BAD_HANDLE;
    }
    unsafe { (*(m as *mut RawRMutex)).lock() };
    OK
}
unsafe extern "C" fn mt_mutex_unlock(m: *mut c_void) -> OfxStatus {
    if m.is_null() {
        return ERR_BAD_HANDLE;
    }
    unsafe { (*(m as *mut RawRMutex)).unlock() };
    OK
}
unsafe extern "C" fn mt_mutex_try_lock(m: *mut c_void) -> OfxStatus {
    if m.is_null() {
        return ERR_BAD_HANDLE;
    }
    if unsafe { (*(m as *mut RawRMutex)).try_lock() } { OK } else { FAILED }
}

#[repr(C)]
struct MultiThreadSuiteV1 {
    multi_thread: unsafe extern "C" fn(ThreadFn, c_uint, *mut c_void) -> OfxStatus,
    num_cpus: unsafe extern "C" fn(*mut c_uint) -> OfxStatus,
    index: unsafe extern "C" fn(*mut c_uint) -> OfxStatus,
    is_spawned: unsafe extern "C" fn() -> c_int,
    mutex_create: unsafe extern "C" fn(*mut *mut c_void, c_int) -> OfxStatus,
    mutex_destroy: unsafe extern "C" fn(*mut c_void) -> OfxStatus,
    mutex_lock: unsafe extern "C" fn(*mut c_void) -> OfxStatus,
    mutex_unlock: unsafe extern "C" fn(*mut c_void) -> OfxStatus,
    mutex_try_lock: unsafe extern "C" fn(*mut c_void) -> OfxStatus,
}
static MULTITHREAD_SUITE: MultiThreadSuiteV1 = MultiThreadSuiteV1 {
    multi_thread: mt_multi_thread,
    num_cpus: mt_num_cpus,
    index: mt_index,
    is_spawned: mt_is_spawned,
    mutex_create: mt_mutex_create,
    mutex_destroy: mt_mutex_destroy,
    mutex_lock: mt_mutex_lock,
    mutex_unlock: mt_mutex_unlock,
    mutex_try_lock: mt_mutex_try_lock,
};

#[repr(C)]
struct MessageSuiteV2 {
    message: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *const c_char, ...) -> OfxStatus,
    set_persistent: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *const c_char, ...) -> OfxStatus,
    clear_persistent: unsafe extern "C" fn(*mut c_void) -> OfxStatus,
}
static MESSAGE_SUITE: MessageSuiteV2 = MessageSuiteV2 { message: ms_ofx_message_fn, set_persistent: ms_ofx_set_persistent_message, clear_persistent: ms_ofx_clear_persistent_message };

unsafe extern "C" fn pr_start1(_h: *mut c_void, _l: *const c_char) -> OfxStatus {
    OK
}
unsafe extern "C" fn pr_start2(_h: *mut c_void, _l: *const c_char, _id: *const c_char) -> OfxStatus {
    OK
}
unsafe extern "C" fn pr_update(_h: *mut c_void, _p: f64) -> OfxStatus {
    OK
}
unsafe extern "C" fn pr_end(_h: *mut c_void) -> OfxStatus {
    OK
}
#[repr(C)]
struct ProgressSuiteV1 {
    start: unsafe extern "C" fn(*mut c_void, *const c_char) -> OfxStatus,
    update: unsafe extern "C" fn(*mut c_void, f64) -> OfxStatus,
    end: unsafe extern "C" fn(*mut c_void) -> OfxStatus,
}
#[repr(C)]
struct ProgressSuiteV2 {
    start: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> OfxStatus,
    update: unsafe extern "C" fn(*mut c_void, f64) -> OfxStatus,
    end: unsafe extern "C" fn(*mut c_void) -> OfxStatus,
}
static PROGRESS1: ProgressSuiteV1 = ProgressSuiteV1 { start: pr_start1, update: pr_update, end: pr_end };
static PROGRESS2: ProgressSuiteV2 = ProgressSuiteV2 { start: pr_start2, update: pr_update, end: pr_end };

unsafe extern "C" fn tl_get_time(h: *mut c_void, t: *mut f64) -> OfxStatus {
    unsafe { *t = eff(h).map(|e| e.time).unwrap_or(0.0) };
    OK
}
unsafe extern "C" fn tl_goto(_h: *mut c_void, _t: f64) -> OfxStatus {
    OK
}
unsafe extern "C" fn tl_bounds(_h: *mut c_void, a: *mut f64, b: *mut f64) -> OfxStatus {
    unsafe {
        *a = 0.0;
        *b = 1.0e6;
    }
    OK
}
#[repr(C)]
struct TimeLineSuiteV1 {
    get_time: unsafe extern "C" fn(*mut c_void, *mut f64) -> OfxStatus,
    goto_time: unsafe extern "C" fn(*mut c_void, f64) -> OfxStatus,
    get_bounds: unsafe extern "C" fn(*mut c_void, *mut f64, *mut f64) -> OfxStatus,
}
static TIMELINE_SUITE: TimeLineSuiteV1 = TimeLineSuiteV1 { get_time: tl_get_time, goto_time: tl_goto, get_bounds: tl_bounds };

// ------------------------------------------------------------------ host

#[repr(C)]
pub struct OfxHost {
    host: *mut c_void,
    fetch_suite: unsafe extern "C" fn(*mut c_void, *const c_char, c_int) -> *const c_void,
}

#[repr(C)]
pub struct OfxPlugin {
    pub plugin_api: *const c_char,
    pub api_version: c_int,
    pub plugin_identifier: *const c_char,
    pub version_major: c_uint,
    pub version_minor: c_uint,
    pub set_host: Option<unsafe extern "C" fn(*mut OfxHost)>,
    pub main_entry: Option<unsafe extern "C" fn(*const c_char, *const c_void, *mut c_void, *mut c_void) -> OfxStatus>,
}

unsafe extern "C" fn fetch_suite(_host: *mut c_void, name: *const c_char, version: c_int) -> *const c_void {
    let Some(n) = (unsafe { key(name) }) else { return ptr::null() };
    match (n, version) {
        ("OfxPropertySuite", 1) => &PROPERTY_SUITE as *const _ as *const c_void,
        ("OfxImageEffectSuite", 1) => &IMAGE_EFFECT_SUITE as *const _ as *const c_void,
        ("OfxParameterSuite", 1) => &PARAMETER_SUITE as *const _ as *const c_void,
        ("OfxMemorySuite", 1) => &MEMORY_SUITE as *const _ as *const c_void,
        ("OfxMultiThreadSuite", 1) => &MULTITHREAD_SUITE as *const _ as *const c_void,
        // V1 is a prefix of V2
        ("OfxMessageSuite", 1 | 2) => &MESSAGE_SUITE as *const _ as *const c_void,
        ("OfxProgressSuite", 1) => &PROGRESS1 as *const _ as *const c_void,
        ("OfxProgressSuite", 2) => &PROGRESS2 as *const _ as *const c_void,
        ("OfxTimeLineSuite", 1) => &TIMELINE_SUITE as *const _ as *const c_void,
        _ => ptr::null(),
    }
}

struct HostBox(*mut OfxHost);
unsafe impl Send for HostBox {}
unsafe impl Sync for HostBox {}

fn host() -> *mut OfxHost {
    static HOST: std::sync::OnceLock<HostBox> = std::sync::OnceLock::new();
    HOST.get_or_init(|| {
        let mut p = Box::new(PropSet::default());
        let v = env!("CARGO_PKG_VERSION").split('.').map(|x| x.parse().unwrap_or(0)).collect::<Vec<i32>>();
        p.s("OfxPropType", &["OfxTypeImageEffectHost"])
            .s("OfxPropName", &["net.motionsmith.host"])
            .s("OfxPropLabel", &["Motionsmith"])
            .i("OfxPropAPIVersion", &[1, 4])
            .i("OfxPropVersion", &v)
            .s("OfxPropVersionLabel", &[env!("CARGO_PKG_VERSION")])
            .i("OfxImageEffectHostPropIsBackground", &[0])
            .i("OfxImageEffectPropSupportsOverlays", &[0])
            .i("OfxImageEffectPropSupportsMultiResolution", &[1])
            .i("OfxImageEffectPropSupportsTiles", &[0])
            .i("OfxImageEffectPropTemporalClipAccess", &[0])
            .s("OfxImageEffectPropSupportedComponents", &["OfxImageComponentRGBA"])
            .s("OfxImageEffectPropSupportedContexts", &["OfxImageEffectContextFilter", "OfxImageEffectContextGeneral"])
            .s("OfxImageEffectPropSupportedPixelDepths", &["OfxBitDepthFloat", "OfxBitDepthByte"])
            .i("OfxImageEffectPropMultipleClipDepths", &[0])
            .i("OfxImageEffectPropSupportsMultipleClipPARs", &[0])
            .i("OfxImageEffectPropSetableFrameRate", &[0])
            .i("OfxImageEffectPropSetableFielding", &[0])
            .i("OfxParamHostPropSupportsCustomInteract", &[0])
            .i("OfxParamHostPropSupportsStringAnimation", &[0])
            .i("OfxParamHostPropSupportsChoiceAnimation", &[0])
            .i("OfxParamHostPropSupportsBooleanAnimation", &[0])
            .i("OfxParamHostPropSupportsCustomAnimation", &[0])
            .i("OfxParamHostPropSupportsParametricAnimation", &[0])
            .i("OfxParamHostPropSupportsStrChoice", &[0])
            .i("OfxParamHostPropSupportsStrChoiceAnimation", &[0])
            .i("OfxParamHostPropMaxParameters", &[-1])
            .i("OfxParamHostPropMaxPages", &[0])
            .i("OfxParamHostPropPageRowColumnCount", &[0, 0])
            .i("OfxImageEffectInstancePropSequentialRender", &[0])
            .s("OfxImageEffectPropOpenGLRenderSupported", &["false"])
            .s("OfxImageEffectPropCudaRenderSupported", &["false"])
            .s("OfxImageEffectPropCudaStreamSupported", &["false"])
            .s("OfxImageEffectPropMetalRenderSupported", &["false"])
            .s("OfxImageEffectPropOpenCLRenderSupported", &["false"])
            .i("OfxImageEffectPropRenderQualityDraft", &[0])
            .s("OfxImageEffectHostPropNativeOrigin", &["OfxImageEffectHostPropNativeOriginBottomLeft"])
            .p("OfxPropHostOSHandle", 0);
        let props = Box::into_raw(p) as *mut c_void;
        HostBox(Box::into_raw(Box::new(OfxHost { host: props, fetch_suite })))
    })
    .0
}

// ------------------------------------------------------------------ plugin binaries

pub struct Binary {
    _lib: libloading::Library,
    pub plugins: Vec<*const OfxPlugin>,
}
unsafe impl Send for Binary {}
unsafe impl Sync for Binary {}

/// Load a plugin binary and list its image-effect plugins.
pub fn open(path: &Path) -> Result<Binary, String> {
    let lib = unsafe { libloading::Library::new(path) }.map_err(|e| format!("cannot load {}: {e}", path.display()))?;
    let plugins = unsafe {
        let count: libloading::Symbol<unsafe extern "C" fn() -> c_int> = lib.get(b"OfxGetNumberOfPlugins\0").map_err(|e| format!("not an OFX plugin: {e}"))?;
        let get: libloading::Symbol<unsafe extern "C" fn(c_int) -> *const OfxPlugin> = lib.get(b"OfxGetPlugin\0").map_err(|e| format!("not an OFX plugin: {e}"))?;
        if let Ok(set_host) = lib.get::<unsafe extern "C" fn(*const OfxHost) -> OfxStatus>(b"OfxSetHost\0") {
            set_host(host());
        }
        let n = count();
        (0..n).map(|i| get(i)).filter(|p| !p.is_null()).collect()
    };
    Ok(Binary { _lib: lib, plugins })
}

pub fn plugin_id(p: *const OfxPlugin) -> String {
    unsafe { key((*p).plugin_identifier) }.unwrap_or("").to_string()
}

fn is_image_effect(p: *const OfxPlugin) -> bool {
    unsafe { key((*p).plugin_api) == Some("OfxImageEffectPluginAPI") && (*p).api_version == 1 }
}

unsafe fn action(p: *const OfxPlugin, name: &str, handle: *const c_void, inargs: Option<&mut PropSet>, outargs: Option<&mut PropSet>) -> OfxStatus {
    let Some(entry) = (unsafe { (*p).main_entry }) else { return FAILED };
    let n = cs(name);
    let ia = inargs.map(|x| x as *mut PropSet as *mut c_void).unwrap_or(ptr::null_mut());
    let oa = outargs.map(|x| x as *mut PropSet as *mut c_void).unwrap_or(ptr::null_mut());
    let prev = CURRENT.with(|c| c.replace(if handle.is_null() { None } else { Some(handle as usize) }));
    let st = unsafe { entry(n.as_ptr(), handle, ia, oa) };
    CURRENT.with(|c| c.set(prev));
    st
}

fn ok(st: OfxStatus) -> bool {
    st == OK || st == REPLY_DEFAULT
}

/// A described plugin, ready to create instances.
pub struct Described {
    pub plugin: *const OfxPlugin,
    pub descriptor: Box<Effect>,
    pub context: String,
    pub float: bool,
    pub info: PluginInfo,
}
unsafe impl Send for Described {}

/// Load + describe + describe-in-context.
pub fn describe(p: *const OfxPlugin, binary: &Path) -> Result<Described, String> {
    if !is_image_effect(p) {
        return Err("not an image effect plugin".into());
    }
    let id = plugin_id(p);
    unsafe {
        if let Some(sh) = (*p).set_host {
            sh(host());
        }
        let st = action(p, "OfxActionLoad", ptr::null(), None, None);
        if !ok(st) {
            return Err(format!("{id}: load failed ({st})"));
        }
    }
    let mut d = Effect::new();
    d.props
        .s("OfxPropType", &["OfxTypeImageEffect"])
        .s("OfxPropLabel", &[&id])
        .s("OfxPropShortLabel", &[&id])
        .s("OfxPropLongLabel", &[&id])
        .s("OfxPropPluginDescription", &[""])
        .s("OfxImageEffectPluginPropGrouping", &[""])
        .s("OfxImageEffectPropSupportedContexts", &[])
        .s("OfxImageEffectPropSupportedPixelDepths", &[])
        .i("OfxImageEffectPluginPropSingleInstance", &[0])
        .s("OfxImageEffectPluginRenderThreadSafety", &["OfxImageEffectRenderInstanceSafe"])
        .i("OfxImageEffectPluginPropHostFrameThreading", &[0])
        .i("OfxImageEffectPropSupportsMultiResolution", &[1])
        .i("OfxImageEffectPropSupportsTiles", &[1])
        .i("OfxImageEffectPropTemporalClipAccess", &[0])
        .i("OfxImageEffectPluginPropFieldRenderTwiceAlways", &[1])
        .i("OfxImageEffectPropMultipleClipDepths", &[0])
        .i("OfxImageEffectPropSupportsMultipleClipPARs", &[0])
        .p("OfxImageEffectPluginPropOverlayInteractV1", 0)
        .s("OfxPluginPropFilePath", &[&binary.to_string_lossy()])
        .s("OfxImageEffectPropClipPreferencesSlaveParam", &[])
        .s("OfxImageEffectPropOpenGLRenderSupported", &["false"]);
    let dh = &mut *d as *mut Effect as *const c_void;
    let st = unsafe { action(p, "OfxActionDescribe", dh, None, None) };
    if !ok(st) {
        return Err(format!("{id}: describe failed ({st})"));
    }
    let contexts = d.props.get_strs("OfxImageEffectPropSupportedContexts");
    let context = ["OfxImageEffectContextFilter", "OfxImageEffectContextGeneral"].into_iter().find(|c| contexts.iter().any(|x| x == c)).ok_or_else(|| format!("{id}: no supported context (needs Filter or General; has {contexts:?})"))?;
    let depths = d.props.get_strs("OfxImageEffectPropSupportedPixelDepths");
    let float = depths.is_empty() || depths.iter().any(|x| x == "OfxBitDepthFloat");
    if !float && !depths.iter().any(|x| x == "OfxBitDepthByte") {
        return Err(format!("{id}: unsupported pixel depths {depths:?}"));
    }
    let mut ia = PropSet::default();
    ia.s("OfxImageEffectPropContext", &[context]);
    let st = unsafe { action(p, "OfxImageEffectActionDescribeInContext", dh, Some(&mut ia), None) };
    if !ok(st) {
        return Err(format!("{id}: describe-in-context failed ({st})"));
    }
    d.float = float;
    let info = PluginInfo {
        id: id.clone(),
        label: d.props.get_str("OfxPropLabel", 0).filter(|s| !s.is_empty()).unwrap_or(id.clone()),
        group: d.props.get_str("OfxImageEffectPluginPropGrouping", 0).unwrap_or_default(),
        description: d.props.get_str("OfxPropPluginDescription", 0).unwrap_or_default(),
        binary: binary.to_path_buf(),
        version: unsafe { ((*p).version_major, (*p).version_minor) },
        context: context.to_string(),
        params: d.params.params.iter().map(|p| param_info(p)).collect(),
    };
    Ok(Described { plugin: p, descriptor: d, context: context.into(), float, info })
}

fn param_info(p: &Param) -> ParamInfo {
    let dims = kind_dims(p.kind);
    let pr = &p.props;
    let num = |k: &str| (0..dims).map(|i| pr.get_f(k, i).unwrap_or(0.0)).collect::<Vec<f64>>();
    let mut default = num("OfxParamPropDefault");
    let dt = pr.get_str("OfxParamPropDoubleType", 0).unwrap_or_default();
    let normalised = pr.get_str("OfxParamPropDefaultCoordinateSystem", 0).as_deref() == Some("OfxParamCoordinatesNormalised") || dt.contains("Normalised");
    let spatial = dt.contains("TypeX") || dt.contains("TypeY") || dt.contains("XY") || dt.contains("Normalised");
    if normalised && spatial && dims >= 1 {
        // defaults given in 0..1 of the project size (assume 1920×1080 canonical)
        default[0] *= 1920.0;
        if dims >= 2 {
            default[1] *= 1080.0;
        }
    }
    let clampf = |v: f64, d: f64| if v.abs() > 1.0e30 || v == i32::MIN as f64 || v == i32::MAX as f64 { d } else { v };
    let (lo, hi) = if p.kind == 1 && p.ptype == "OfxParamTypeBoolean" { (0.0, 1.0) } else { (clampf(pr.get_f("OfxParamPropDisplayMin", 0).unwrap_or(-1.0e9), clampf(pr.get_f("OfxParamPropMin", 0).unwrap_or(-1000.0), -1000.0)), clampf(pr.get_f("OfxParamPropDisplayMax", 0).unwrap_or(1.0e9), clampf(pr.get_f("OfxParamPropMax", 0).unwrap_or(1000.0), 1000.0))) };
    ParamInfo {
        name: p.name.clone(),
        label: pr.get_str("OfxPropLabel", 0).filter(|s| !s.is_empty()).unwrap_or(p.name.clone()),
        ptype: p.ptype.clone(),
        kind: p.kind,
        default,
        default_text: pr.get_str("OfxParamPropDefault", 0).unwrap_or_default(),
        min: lo,
        max: hi,
        options: pr.get_strs("OfxParamPropChoiceOption"),
        hint: pr.get_str("OfxParamPropHint", 0).unwrap_or_default(),
        secret: pr.get_i("OfxParamPropSecret", 0).unwrap_or(0) != 0,
        parent: pr.get_str("OfxParamPropParent", 0).unwrap_or_default(),
    }
}

/// A live plugin instance.
pub struct Instance {
    plugin: *const OfxPlugin,
    effect: Box<Effect>,
    pub info: PluginInfo,
}
unsafe impl Send for Instance {}

impl Instance {
    pub fn create(d: &Described) -> Result<Self, String> {
        let mut e = Effect::new();
        e.float = d.float;
        e.props = d.descriptor.props.clone();
        e.props
            .s("OfxPropType", &["OfxTypeImageEffectInstance"])
            .s("OfxImageEffectPropContext", &[&d.context])
            .p("OfxPropInstanceData", 0)
            .d("OfxImageEffectPropProjectSize", &[1920.0, 1080.0])
            .d("OfxImageEffectPropProjectExtent", &[1920.0, 1080.0])
            .d("OfxImageEffectPropProjectOffset", &[0.0, 0.0])
            .d("OfxImageEffectPropProjectPixelAspectRatio", &[1.0])
            .d("OfxImageEffectInstancePropEffectDuration", &[1.0e6])
            .i("OfxImageEffectInstancePropSequentialRender", &[0])
            .d("OfxImageEffectPropFrameRate", &[30.0])
            .i("OfxPropIsInteractive", &[0]);
        e.params.props = d.descriptor.params.props.clone();
        for p in &d.descriptor.params.params {
            let info = param_info(p);
            let mut nums = [0.0; 4];
            for (i, v) in info.default.iter().enumerate().take(4) {
                nums[i] = *v;
            }
            e.params.params.push(Box::new(Param { props: p.props.clone(), name: p.name.clone(), ptype: p.ptype.clone(), kind: p.kind, nums, text: cs(&info.default_text) }));
        }
        let depth = if d.float { "OfxBitDepthFloat" } else { "OfxBitDepthByte" };
        let mut first_input = true;
        for c in &d.descriptor.clips {
            let mut props = c.props.clone();
            let connected = c.name == "Output" || c.name == "Source" || (first_input && c.name != "Output");
            if c.name != "Output" && connected {
                first_input = false;
            }
            props
                .s("OfxImageEffectPropPixelDepth", &[depth])
                .s("OfxImageEffectPropComponents", &["OfxImageComponentRGBA"])
                .s("OfxImageClipPropUnmappedPixelDepth", &[depth])
                .s("OfxImageClipPropUnmappedComponents", &["OfxImageComponentRGBA"])
                .s("OfxImageEffectPropPreMultiplication", &["OfxImagePreMultiplied"])
                .d("OfxImagePropPixelAspectRatio", &[1.0])
                .d("OfxImageEffectPropFrameRate", &[30.0])
                .d("OfxImageEffectPropFrameRange", &[0.0, 1.0e6])
                .d("OfxImageEffectPropUnmappedFrameRange", &[0.0, 1.0e6])
                .d("OfxImageEffectPropUnmappedFrameRate", &[30.0])
                .s("OfxImageClipPropFieldOrder", &["OfxImageFieldNone"])
                .i("OfxImageClipPropConnected", &[connected as i32])
                .i("OfxImageClipPropContinuousSamples", &[0]);
            e.clips.push(Box::new(Clip { props, name: c.name.clone(), data_f: Vec::new(), data_b: Vec::new(), w: 0, h: 0, owner: 0 }));
        }
        let owner = &mut *e as *mut Effect as usize;
        for c in e.clips.iter_mut() {
            c.owner = owner;
        }
        let h = &mut *e as *mut Effect as *const c_void;
        let st = unsafe { action(d.plugin, "OfxActionCreateInstance", h, None, None) };
        if !ok(st) {
            return Err(format!("{}: create instance failed ({st})", d.info.id));
        }
        // clip preferences (we keep RGBA at the plugin's depth either way)
        let mut out = PropSet::default();
        for c in &e.clips {
            out.s(&format!("OfxImageClipPropComponents_{}", c.name), &["OfxImageComponentRGBA"]).s(&format!("OfxImageClipPropDepth_{}", c.name), &[depth]).d(&format!("OfxImageClipPropPAR_{}", c.name), &[1.0]);
        }
        out.d("OfxImageEffectPropFrameRate", &[30.0]).s("OfxImageEffectPropPreMultiplication", &["OfxImagePreMultiplied"]).i("OfxImageClipPropContinuousSamples", &[0]).i("OfxImageEffectFrameVarying", &[0]).s("OfxImageClipPropFieldOrder", &["OfxImageFieldNone"]);
        let _ = unsafe { action(d.plugin, "OfxImageEffectActionGetClipPreferences", h, None, Some(&mut out)) };
        Ok(Self { plugin: d.plugin, effect: e, info: d.info.clone() })
    }

    /// Set a parameter value by name (numbers, or text for string params).
    pub fn set_param(&mut self, name: &str, nums: &[f64], text: Option<&str>) {
        if let Some(p) = self.effect.params.params.iter_mut().find(|p| p.name == name) {
            for (i, v) in nums.iter().enumerate().take(4) {
                p.nums[i] = *v;
            }
            if let Some(t) = text {
                p.text = cs(t);
            }
        }
    }

    /// Run the plugin over `img` in place. `scale` = output pixels per project pixel.
    pub fn render(&mut self, img: &mut Img, frame: f64, scale: f32) -> Result<(), String> {
        let (w, h) = (img.w, img.h);
        if w == 0 || h == 0 {
            return Ok(());
        }
        let s = (scale as f64).max(1e-4);
        let e = &mut *self.effect;
        e.time = frame;
        e.render_scale = s;
        let (pw, ph) = (w as f64 / s, h as f64 / s);
        e.props.d("OfxImageEffectPropProjectSize", &[pw, ph]).d("OfxImageEffectPropProjectExtent", &[pw, ph]);
        let float = e.float;
        for c in e.clips.iter_mut() {
            c.w = w;
            c.h = h;
            let is_out = c.name == "Output";
            if float {
                c.data_f.resize(w * h * 4, 0.0);
                if is_out {
                    c.data_f.fill(0.0);
                } else {
                    // OFX images are bottom-up
                    for y in 0..h {
                        let src = &img.px[(h - 1 - y) * w..(h - y) * w];
                        let dst = &mut c.data_f[y * w * 4..(y + 1) * w * 4];
                        for (d, p) in dst.chunks_exact_mut(4).zip(src) {
                            d.copy_from_slice(p);
                        }
                    }
                }
            } else {
                c.data_b.resize(w * h * 4, 0);
                if is_out {
                    c.data_b.fill(0);
                } else {
                    for y in 0..h {
                        let src = &img.px[(h - 1 - y) * w..(h - y) * w];
                        let dst = &mut c.data_b[y * w * 4..(y + 1) * w * 4];
                        for (d, p) in dst.chunks_exact_mut(4).zip(src) {
                            for k in 0..4 {
                                d[k] = (p[k].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                            }
                        }
                    }
                }
            }
        }
        let handle = e as *mut Effect as *const c_void;
        let mut base = PropSet::default();
        base.d("OfxPropTime", &[frame])
            .s("OfxImageEffectPropFieldToRender", &["OfxImageFieldNone"])
            .i("OfxImageEffectPropRenderWindow", &[0, 0, w as i32, h as i32])
            .d("OfxImageEffectPropRenderScale", &[s, s])
            .i("OfxImageEffectPropSequentialRenderStatus", &[0])
            .i("OfxImageEffectPropInteractiveRenderStatus", &[0])
            .i("OfxImageEffectPropRenderQualityDraft", &[0]);
        // identity? (e.g. strength 0) — keep the input
        let mut ia = base.clone();
        let mut oa = PropSet::default();
        oa.s("OfxPropName", &[""]).d("OfxPropTime", &[frame]);
        let st = unsafe { action(self.plugin, "OfxImageEffectActionIsIdentity", handle, Some(&mut ia), Some(&mut oa)) };
        if st == OK && oa.get_str("OfxPropName", 0).map(|n| !n.is_empty()).unwrap_or(false) {
            return Ok(());
        }
        let mut seq = PropSet::default();
        seq.d("OfxImageEffectPropFrameRange", &[frame, frame]).d("OfxImageEffectPropFrameStep", &[1.0]).i("OfxPropIsInteractive", &[0]).d("OfxImageEffectPropRenderScale", &[s, s]).i("OfxImageEffectPropSequentialRenderStatus", &[0]).i("OfxImageEffectPropInteractiveRenderStatus", &[0]);
        let mut seq2 = seq.clone();
        let _ = unsafe { action(self.plugin, "OfxImageEffectActionBeginSequenceRender", handle, Some(&mut seq), None) };
        let st = unsafe { action(self.plugin, "OfxImageEffectActionRender", handle, Some(&mut base), None) };
        let _ = unsafe { action(self.plugin, "OfxImageEffectActionEndSequenceRender", handle, Some(&mut seq2), None) };
        e.images.clear();
        if !ok(st) {
            return Err(format!("{}: render failed ({st})", self.info.id));
        }
        let Some(out) = e.clip("Output") else { return Err("plugin has no Output clip".into()) };
        for y in 0..h {
            let dst = &mut img.px[(h - 1 - y) * w..(h - y) * w];
            if float {
                let src = &out.data_f[y * w * 4..(y + 1) * w * 4];
                for (d, p) in dst.iter_mut().zip(src.chunks_exact(4)) {
                    *d = [p[0], p[1], p[2], p[3]];
                }
            } else {
                let src = &out.data_b[y * w * 4..(y + 1) * w * 4];
                for (d, p) in dst.iter_mut().zip(src.chunks_exact(4)) {
                    *d = [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0, p[3] as f32 / 255.0];
                }
            }
        }
        Ok(())
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        let h = &mut *self.effect as *mut Effect as *const c_void;
        let _ = unsafe { action(self.plugin, "OfxActionDestroyInstance", h, None, None) };
    }
}

/// Bundle layout: Name.ofx.bundle/Contents/<arch>/Name.ofx
pub fn bundle_binary(bundle: &Path) -> Option<PathBuf> {
    let name = bundle.file_name()?.to_string_lossy().trim_end_matches(".bundle").to_string();
    let arch = if cfg!(target_os = "windows") {
        vec!["Win64"]
    } else if cfg!(target_os = "macos") {
        vec!["MacOS"]
    } else if cfg!(target_arch = "aarch64") {
        vec!["Linux-aarch64", "Linux-arm64"]
    } else {
        vec!["Linux-x86-64", "Linux-x86_64"]
    };
    arch.into_iter().map(|a| bundle.join("Contents").join(a).join(&name)).find(|p| p.is_file())
}
