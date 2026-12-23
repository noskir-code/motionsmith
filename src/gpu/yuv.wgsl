// Video frames from their YUV planes to premultiplied RGB, on the GPU.
// Same formula and decimation as media.rs convert_frame (planar 8/10-bit
// 4:2:0 / 4:2:2 / 4:4:4, NV12 / NV21, P010).

struct Yuv {
    semi: u32,
    ssx: u32,
    ssy: u32,
    step: u32,
    vu: u32,
    depth16: u32,
    full: u32,
    _pad: u32,
    kr: f32,
    kb: f32,
    maxv: f32,
    _pad2: f32,
};

@group(0) @binding(0) var<uniform> yp: Yuv;
@group(0) @binding(1) var ty: texture_2d<u32>;
// U (planar) or interleaved UV (semi-planar)
@group(0) @binding(2) var tu: texture_2d<u32>;
@group(0) @binding(3) var tv: texture_2d<u32>;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32((i << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(i & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

// y, cb, cr are raw code values with `mx` = 2^depth - 1
fn to_rgb(y: f32, cb: f32, cr: f32, mx: f32) -> vec3<f32> {
    let k = (mx + 1.0) / 256.0;
    var yn: f32;
    var cbn: f32;
    var crn: f32;
    if yp.full != 0u {
        yn = y / mx;
        cbn = (cb - 128.0 * k) / mx;
        crn = (cr - 128.0 * k) / mx;
    } else {
        yn = (y - 16.0 * k) / (219.0 * k);
        cbn = (cb - 128.0 * k) / (224.0 * k);
        crn = (cr - 128.0 * k) / (224.0 * k);
    }
    let kg = 1.0 - yp.kr - yp.kb;
    let r = yn + 2.0 * (1.0 - yp.kr) * crn;
    let b = yn + 2.0 * (1.0 - yp.kb) * cbn;
    let g = (yn - yp.kr * r - yp.kb * b) / kg;
    return clamp(vec3<f32>(r, g, b), vec3<f32>(0.0), vec3<f32>(1.0));
}

@fragment
fn fs_yuv(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let o = vec2<u32>(floor(pos.xy));
    let x = o.x * yp.step;
    let y = o.y * yp.step;
    if yp.semi == 0u {
        let cx = x >> yp.ssx;
        let cy = y >> yp.ssy;
        let yy = f32(textureLoad(ty, vec2<u32>(x, y), 0).r);
        let u = f32(textureLoad(tu, vec2<u32>(cx, cy), 0).r);
        let v = f32(textureLoad(tv, vec2<u32>(cx, cy), 0).r);
        return vec4<f32>(to_rgb(yy, u, v, yp.maxv), 1.0);
    }
    let c = vec2<u32>(x >> 1u, y >> 1u);
    let yv = textureLoad(ty, vec2<u32>(x, y), 0).r;
    let uv = textureLoad(tu, c, 0).rg;
    if yp.depth16 != 0u {
        return vec4<f32>(to_rgb(f32(yv >> 6u), f32(uv.r >> 6u), f32(uv.g >> 6u), 1023.0), 1.0);
    }
    if yp.vu != 0u {
        return vec4<f32>(to_rgb(f32(yv), f32(uv.g), f32(uv.r), 255.0), 1.0);
    }
    return vec4<f32>(to_rgb(f32(yv), f32(uv.r), f32(uv.g), 255.0), 1.0);
}
