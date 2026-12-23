// GPU compositor for playback: one pass per layer.
//
// Each pass reads the frame so far (`prev`) and one layer source (`src`),
// draws the source with its affine transform and opacity, runs the
// layer's fused colour operations, then blends the result over the frame.
// The maths mirrors the CPU renderer exactly (render.rs draw_transformed,
// pixelops.rs, img.rs composite) so both give the same picture.

struct Layer {
    // output pixel -> source pixel: sx = m0.x*x + m0.y*y + m0.z, sy = m1...
    m0: vec4<f32>,
    m1: vec4<f32>,
    // drawn output pixels: x0, y0, x1, y1 (end exclusive)
    bbox: vec4<f32>,
    opacity: f32,
    track_opacity: f32,
    // blend mode; 99 = draw the layer alone (no blending)
    blend: u32,
    step0: u32,
    nsteps: u32,
    // effect pass kind (fs_fx) and its parameters
    kind: u32,
    // clip masks of a drawn source: first record in `shapes`, count
    mask0: u32,
    nmasks: u32,
    // effect passes: parameters; layer passes: p0 = crop rectangle
    p0: vec4<f32>,
    p1: vec4<f32>,
    p2: vec4<f32>,
    p3: vec4<f32>,
};

struct Op {
    kind: u32,
    mix: f32,
    lut_off: u32,
    lut_size: u32,
    p0: vec4<f32>,
    p1: vec4<f32>,
    p2: vec4<f32>,
    p3: vec4<f32>,
};

@group(0) @binding(0) var<uniform> layer: Layer;
@group(0) @binding(1) var prev: texture_2d<f32>;
@group(0) @binding(2) var src: texture_2d<f32>;
@group(0) @binding(3) var<storage, read> ops: array<Op>;
@group(0) @binding(4) var<storage, read> luts: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read> shapes: array<vec4<f32>>;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    // one triangle covering the whole target
    let x = f32((i << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(i & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

// ------------------------------------------------------------- clip masks
//
// mask.rs Mask::coverage / apply, per source pixel. Records from
// mask::gpu_records: [kind, mode, invert, opacity], [cx, cy, hw, hh],
// [sin, cos, round, feather], [expand, points offset, points, start].

fn mask_point(base: u32, i: u32) -> vec2<f32> {
    let v = shapes[base + i / 2u];
    if (i & 1u) == 0u {
        return v.xy;
    }
    return v.zw;
}

fn poly_sdf(base: u32, n: u32, p: vec2<f32>) -> f32 {
    if n < 3u {
        return 1e6;
    }
    var d2 = 3.4e38;
    var inside = false;
    var j = n - 1u;
    for (var i = 0u; i < n; i++) {
        let a = mask_point(base, i);
        let b = mask_point(base, j);
        let e = b - a;
        let w = p - a;
        let t = clamp(dot(w, e) / max(dot(e, e), 1e-9), 0.0, 1.0);
        let q = w - e * t;
        d2 = min(d2, dot(q, q));
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    let d = sqrt(d2);
    if inside {
        return -d;
    }
    return d;
}

fn coverage(p: vec2<f32>) -> f32 {
    var acc = shapes[layer.mask0 + 3u].w;
    for (var i = 0u; i < layer.nmasks; i++) {
        let r = layer.mask0 + i * 4u;
        let v0 = shapes[r];
        let v1 = shapes[r + 1u];
        let v2 = shapes[r + 2u];
        let v3 = shapes[r + 3u];
        var d: f32;
        if v0.x < 1.5 {
            let dx = p.x - v1.x;
            let dy = p.y - v1.y;
            let lx = dx * v2.y - dy * v2.x;
            let ly = dx * v2.x + dy * v2.y;
            if v0.x < 0.5 {
                let qx = abs(lx) - (v1.z - v2.z);
                let qy = abs(ly) - (v1.w - v2.z);
                d = sqrt(max(qx, 0.0) * max(qx, 0.0) + max(qy, 0.0) * max(qy, 0.0)) + min(max(qx, qy), 0.0) - v2.z;
            } else {
                let k = sqrt((lx / v1.z) * (lx / v1.z) + (ly / v1.w) * (ly / v1.w));
                d = (k - 1.0) * min(v1.z, v1.w);
            }
        } else {
            d = poly_sdf(layer.mask0 + u32(v3.y), u32(v3.z), p);
        }
        d = d - v3.x;
        let m = clamp(0.5 - d / v2.w, 0.0, 1.0);
        var c = m * m * (3.0 - 2.0 * m);
        if v0.z > 0.5 {
            c = 1.0 - c;
        }
        c = c * v0.w;
        let mode = u32(v0.y + 0.5);
        if mode == 0u {
            acc = acc + c - acc * c;
        } else if mode == 1u {
            acc = acc * (1.0 - c);
        } else if mode == 2u {
            acc = acc * c;
        } else {
            acc = abs(acc - c);
        }
    }
    return acc;
}

fn fetch(x: i32, y: i32) -> vec4<f32> {
    let d = vec2<i32>(textureDimensions(src));
    if x < 0 || y < 0 || x >= d.x || y >= d.y {
        return vec4<f32>(0.0);
    }
    var t = textureLoad(src, vec2<i32>(x, y), 0);
    // crop (render.rs apply_crop): pixels outside the rectangle are cleared
    let k = layer.p0;
    if k.z > k.x {
        let fx = f32(x);
        let fy = f32(y);
        if fx < k.x || fx >= k.z || fy < k.y || fy >= k.w {
            return vec4<f32>(0.0);
        }
    }
    if layer.nmasks > 0u {
        t = t * coverage(vec2<f32>(f32(x) + 0.5, f32(y) + 0.5));
    }
    return t;
}

// Img::sample: bilinear, pixel centres at +0.5, transparent outside.
fn sample_src(x: f32, y: f32) -> vec4<f32> {
    let fx = x - 0.5;
    let fy = y - 0.5;
    let x0 = floor(fx);
    let y0 = floor(fy);
    let tx = fx - x0;
    let ty = fy - y0;
    let ix = i32(x0);
    let iy = i32(y0);
    let a = fetch(ix, iy);
    let b = fetch(ix + 1, iy);
    let c = fetch(ix, iy + 1);
    let d = fetch(ix + 1, iy + 1);
    let top = a + (b - a) * tx;
    let bot = c + (d - c) * tx;
    return top + (bot - top) * ty;
}

fn luma(c: vec3<f32>) -> f32 {
    return 0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z;
}

fn spow(x: f32, y: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    return pow(x, y);
}

fn rnd(v: f32) -> f32 {
    // Rust's f32::round: halves away from zero
    return sign(v) * floor(abs(v) + 0.5);
}

fn rgb_to_hsl(c: vec3<f32>) -> vec3<f32> {
    let mx = max(max(c.x, c.y), c.z);
    let mn = min(min(c.x, c.y), c.z);
    let l = (mx + mn) / 2.0;
    if abs(mx - mn) < 1e-6 {
        return vec3<f32>(0.0, 0.0, l);
    }
    let d = mx - mn;
    var s: f32;
    if l > 0.5 {
        s = d / (2.0 - mx - mn);
    } else {
        s = d / (mx + mn);
    }
    var h: f32;
    if mx == c.x {
        h = (c.y - c.z) / d;
        if c.y < c.z {
            h += 6.0;
        }
    } else if mx == c.y {
        h = (c.z - c.x) / d + 2.0;
    } else {
        h = (c.x - c.y) / d + 4.0;
    }
    return vec3<f32>(h / 6.0, s, l);
}

fn hue_ch(p: f32, q: f32, t0: f32) -> f32 {
    var t = t0;
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        return p + (q - p) * 6.0 * t;
    } else if t < 0.5 {
        return q;
    } else if t < 2.0 / 3.0 {
        return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
    }
    return p;
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> vec3<f32> {
    if s <= 1e-6 {
        return vec3<f32>(l);
    }
    var q: f32;
    if l < 0.5 {
        q = l * (1.0 + s);
    } else {
        q = l + s - l * s;
    }
    let p = 2.0 * l - q;
    return vec3<f32>(hue_ch(p, q, h + 1.0 / 3.0), hue_ch(p, q, h), hue_ch(p, q, h - 1.0 / 3.0));
}

fn lut_at(off: u32, n: u32, r: u32, g: u32, b: u32) -> vec3<f32> {
    return luts[off + (b * n + g) * n + r].xyz;
}

fn lut_lookup(off: u32, size: u32, c: vec3<f32>, mn: vec3<f32>, mx: vec3<f32>) -> vec3<f32> {
    let n = f32(size - 1u);
    let f = clamp((c - mn) / max(mx - mn, vec3<f32>(1e-6)), vec3<f32>(0.0), vec3<f32>(1.0)) * n;
    let i0 = vec3<u32>(floor(f));
    let i1 = min(i0 + vec3<u32>(1u), vec3<u32>(size - 1u));
    let t = f - floor(f);
    let c00 = mix(lut_at(off, size, i0.x, i0.y, i0.z), lut_at(off, size, i1.x, i0.y, i0.z), t.x);
    let c10 = mix(lut_at(off, size, i0.x, i1.y, i0.z), lut_at(off, size, i1.x, i1.y, i0.z), t.x);
    let c01 = mix(lut_at(off, size, i0.x, i0.y, i1.z), lut_at(off, size, i1.x, i0.y, i1.z), t.x);
    let c11 = mix(lut_at(off, size, i0.x, i1.y, i1.z), lut_at(off, size, i1.x, i1.y, i1.z), t.x);
    let c0 = c00 * (1.0 - t.y) + c10 * t.y;
    let c1 = c01 * (1.0 - t.y) + c11 * t.y;
    return c0 * (1.0 - t.z) + c1 * t.z;
}

// PixelOp::apply
fn thermal_stop(i: u32) -> vec3<f32> {
    switch i {
        case 0u: { return vec3<f32>(0.0, 0.0, 0.1); }
        case 1u: { return vec3<f32>(0.1, 0.0, 0.6); }
        case 2u: { return vec3<f32>(0.7, 0.0, 0.7); }
        case 3u: { return vec3<f32>(1.0, 0.2, 0.0); }
        case 4u: { return vec3<f32>(1.0, 0.85, 0.0); }
        default: { return vec3<f32>(1.0); }
    }
}

// Rust's rem_euclid(1.0)
fn fract_e(x: f32) -> f32 {
    return x - floor(x);
}

fn hue_dist(a: f32, b: f32) -> f32 {
    let d = (a - b) - floor((a - b) / 360.0) * 360.0;
    return min(d, 360.0 - d);
}

// pixelops.rs rotate_hue
fn rotate_hue(c: vec3<f32>, turns: f32) -> vec3<f32> {
    let hsl = rgb_to_hsl(c);
    let o = hsl_to_rgb(fract_e(hsl.x + turns), hsl.y, hsl.z);
    let k = min(luma(c) / max(luma(o), 1e-4), 4.0);
    return o * k;
}

// tanh to full f32 precision (some drivers' built-in is rough)
fn tanh_p(x: f32) -> f32 {
    if abs(x) < 0.55 {
        let x2 = x * x;
        return x * (1.0 + x2 * (-1.0 / 3.0 + x2 * (2.0 / 15.0 + x2 * (-17.0 / 315.0 + x2 * 62.0 / 2835.0))));
    }
    let e = exp(-2.0 * abs(x));
    return sign(x) * (1.0 - e) / (1.0 + e);
}

// OverContrast's curve: a = amount, pivot, crush, blow
fn over_curve(x: f32, a: vec4<f32>, slope: f32) -> f32 {
    var y = tanh_p((x - a.y) * slope) / max(tanh_p(slope), 1e-3) * 0.5 + 0.5;
    y = x + (y - x) * sqrt(min(a.x, 1.0));
    return clamp((y - a.z) / max(1.0 - a.z - a.w, 0.05), 0.0, 1.0);
}

fn apply_op(o: Op, c0: vec3<f32>) -> vec3<f32> {
    var p = c0;
    let a = o.p0;
    let b = o.p1;
    let c = o.p2;
    let d = o.p3;
    switch o.kind {
        case 0u: { // brightness / contrast: b, k
            p = (p - 0.5) * a.y + 0.5 + a.x;
        }
        case 1u: { // exposure: gain, offset, 1/gamma
            p = vec3<f32>(spow(max(p.x * a.x + a.y, 0.0), a.z), spow(max(p.y * a.x + a.y, 0.0), a.z), spow(max(p.z * a.x + a.y, 0.0), a.z));
        }
        case 2u: { // hue / saturation / lightness
            let hsl = rgb_to_hsl(p);
            let h = fract(hsl.x + a.x / 360.0);
            let s = clamp(hsl.y * a.y, 0.0, 1.0);
            var l = hsl.z;
            if a.z >= 0.0 {
                l = l + (1.0 - l) * a.z;
            } else {
                l = l * (1.0 + a.z);
            }
            p = hsl_to_rgb(h, s, l);
        }
        case 3u: { // vibrance
            let mx = max(max(p.x, p.y), p.z);
            let mn = min(min(p.x, p.y), p.z);
            let k = 1.0 + a.x * (1.0 - (mx - mn)) * 1.5;
            let l = luma(p);
            p = l + (p - l) * k;
        }
        case 4u: { // temperature: t, tint
            p.x += a.x;
            p.z -= a.x;
            p.y -= a.y;
            p.x += a.y * 0.5;
            p.z += a.y * 0.5;
        }
        case 5u: { // levels: in black, in white, 1/gamma, out black, out white
            let x = clamp((p - a.x) / (a.y - a.x), vec3<f32>(0.0), vec3<f32>(1.0));
            let g = vec3<f32>(spow(x.x, a.z), spow(x.y, a.z), spow(x.z, a.z));
            p = a.w + g * (b.x - a.w);
        }
        case 6u: { // lift, 1/gamma, gain
            let x = max(p * a.z + a.x * (1.0 - p), vec3<f32>(0.0));
            p = vec3<f32>(spow(x.x, a.y), spow(x.y, a.y), spow(x.z, a.y));
        }
        case 7u: { // tint: amount, colour
            let l = luma(p);
            let t = b.xyz * l;
            p = p + (t - p) * a.x;
        }
        case 8u: { // black & white
            p = p + (luma(p) - p) * a.x;
        }
        case 9u: { // sepia
            let r = 0.393 * p.x + 0.769 * p.y + 0.189 * p.z;
            let g = 0.349 * p.x + 0.686 * p.y + 0.168 * p.z;
            let bl = 0.272 * p.x + 0.534 * p.y + 0.131 * p.z;
            p = p + (vec3<f32>(r, g, bl) - p) * a.x;
        }
        case 10u: { // invert
            p = p + (1.0 - 2.0 * p) * a.x;
        }
        case 11u: { // posterize: levels - 1
            p = vec3<f32>(rnd(p.x * a.x), rnd(p.y * a.x), rnd(p.z * a.x)) / a.x;
        }
        case 12u: { // threshold
            if luma(p) >= a.x {
                p = vec3<f32>(1.0);
            } else {
                p = vec3<f32>(0.0);
            }
        }
        case 13u: { // colour wheels: lift a.xyz, exps b.xyz, gain c.xyz, offset d.xyz, contrast a.w, pivot b.w, sat c.w
            var x = p + d.xyz;
            x = x * (1.0 - a.xyz) + a.xyz;
            x = x * c.xyz;
            x = vec3<f32>(spow(max(x.x, 0.0), b.x), spow(max(x.y, 0.0), b.y), spow(max(x.z, 0.0), b.z));
            x = (x - b.w) * a.w + b.w;
            p = x;
            if abs(c.w - 1.0) > 1e-4 {
                let l = luma(p);
                p = l + (p - l) * c.w;
            }
        }
        case 14u: { // 3D LUT: amount a.x, domain min b.xyz, max c.xyz
            let o2 = lut_lookup(o.lut_off, o.lut_size, p, b.xyz, c.xyz);
            p = p + (o2 - p) * a.x;
        }
        case 15u: { // thermal camera
            let l = clamp(luma(p), 0.0, 1.0) * 5.0;
            let i = min(u32(floor(l)), 4u);
            let f = l - f32(i);
            p = p + (thermal_stop(i) + (thermal_stop(i + 1u) - thermal_stop(i)) * f - p) * a.x;
        }
        case 16u: { // fade matte: fade, warm, desaturate
            let l = luma(p);
            p = l + (p - l) * (1.0 - a.z);
            p = p * (1.0 - a.x * 0.35) + a.x * 0.13;
            p = p + vec3<f32>(a.y * 0.05, 0.0, -a.y * 0.05);
        }
        case 17u: { // duotone: amount, contrast; highlight b.xyz, shadow c.xyz
            let l = clamp((luma(p) - 0.5) * a.y + 0.5, 0.0, 1.0);
            p = p + (c.xyz + (b.xyz - c.xyz) * l - p) * a.x;
        }
        case 18u: { // colour splash: key hue, tolerance, softness
            let hsl = rgb_to_hsl(p);
            var dd = abs(hsl.x - a.x);
            dd = min(dd, 1.0 - dd);
            let keep = (1.0 - clamp((dd - a.y) / a.z, 0.0, 1.0)) * min(hsl.y * 3.0, 1.0);
            let l = luma(p);
            p = l + (p - l) * keep;
        }
        case 19u: { // HSL secondary: centre, range, soft, shift; sat, light, show
            let hsl = rgb_to_hsl(p);
            let dd = hue_dist(hsl.x * 360.0, a.x);
            let m = (1.0 - clamp((dd - a.y) / a.z, 0.0, 1.0)) * min(hsl.y * 4.0, 1.0);
            if b.z > 0.5 {
                p = vec3<f32>(m);
            } else if m > 0.0 {
                let nh = fract_e(hsl.x + a.w * m);
                let ns = clamp(hsl.y * (1.0 + b.x * m), 0.0, 1.0);
                var room = hsl.z;
                if b.y > 0.0 {
                    room = 1.0 - hsl.z;
                }
                let nl = clamp(hsl.z + b.y * m * room, 0.0, 1.0);
                p = hsl_to_rgb(nh, ns, nl);
            }
        }
        case 20u: { // colour replace: tol, soft, amount, source h; source s, target h s l
            let hsl = rgb_to_hsl(p);
            let dd = hue_dist(hsl.x * 360.0, a.w * 360.0) + abs(hsl.y - b.x) * 60.0;
            let m = (1.0 - clamp((dd - a.x) / a.y, 0.0, 1.0)) * a.z;
            if m > 0.0 {
                let nl = clamp(hsl.z + (b.w - 0.5) * 0.6, 0.0, 1.0);
                let n = hsl_to_rgb(b.y, clamp(b.z * (hsl.y / max(b.x, 0.05)), 0.0, 1.0), nl);
                p = p + (n - p) * m;
            }
        }
        case 21u: { // over contrast: amount, pivot, crush, blow; keep colour, slope
            if b.x > 0.5 {
                let l = max(max(max(p.x, p.y), p.z), 1e-4);
                let nl = over_curve(l, a, b.y);
                p = min(p * (nl / l), vec3<f32>(1.0));
                let over = max(max(max(p.x, p.y), p.z), 0.0);
                if nl > 0.98 && over >= 0.9999 {
                    p = p + (1.0 - p) * min((nl - 0.98) * 50.0, 1.0);
                }
            } else {
                p = vec3<f32>(over_curve(p.x, a, b.y), over_curve(p.y, a, b.y), over_curve(p.z, a, b.y));
            }
        }
        case 22u: { // hue / tint: turns, amount, keep brightness, tint luma; colour b.xyz
            if abs(a.x) > 1e-5 {
                p = rotate_hue(p, a.x);
            }
            if a.y > 0.0 {
                let l = luma(p);
                var t = b.xyz * l * 2.0;
                if a.z > 0.5 {
                    t = b.xyz * l / a.w;
                }
                p = p + (min(t, vec3<f32>(1.0)) - p) * a.y;
            }
        }
        case 23u: { // colour adjust: turns, tint, light, sat; contrast k, tint luma; colour c.xyz
            if abs(a.x) > 1e-5 {
                p = rotate_hue(p, a.x);
            }
            if a.y > 0.0 {
                let l = luma(p);
                p = p + (min(c.xyz * l / b.y, vec3<f32>(1.0)) - p) * a.y;
            }
            let l = luma(p);
            p = l + (p - l) * a.w;
            if a.z >= 0.0 {
                p = p + (1.0 - p) * a.z;
            } else {
                p = p * (1.0 + a.z);
            }
            p = (p - 0.5) * b.x + 0.5;
        }
        default: {}
    }
    return p;
}

// BlendMode::f on straight colours: b = backdrop, s = source
fn hard_light(b: f32, s: f32) -> f32 {
    if s <= 0.5 {
        return b * 2.0 * s;
    }
    let s2 = 2.0 * s - 1.0;
    return b + s2 - b * s2;
}

fn blend_f(mode: u32, b: f32, s: f32) -> f32 {
    switch mode {
        case 1u: { return min(b + s, 1.0); }
        case 2u: { return b * s; }
        case 3u: { return b + s - b * s; }
        case 4u: { return hard_light(s, b); }
        case 5u: {
            if s <= 0.5 {
                return b - (1.0 - 2.0 * s) * b * (1.0 - b);
            }
            var d: f32;
            if b <= 0.25 {
                d = ((16.0 * b - 12.0) * b + 4.0) * b;
            } else {
                d = sqrt(b);
            }
            return b + (2.0 * s - 1.0) * (d - b);
        }
        case 6u: { return hard_light(b, s); }
        case 7u: { return min(b, s); }
        case 8u: { return max(b, s); }
        case 9u: { return abs(b - s); }
        case 10u: {
            if b <= 0.0 { return 0.0; }
            if s >= 1.0 { return 1.0; }
            return min(b / (1.0 - s), 1.0);
        }
        case 11u: {
            if b >= 1.0 { return 1.0; }
            if s <= 0.0 { return 0.0; }
            return 1.0 - min((1.0 - b) / s, 1.0);
        }
        default: { return s; }
    }
}

// The layer's pixel: draw_transformed, then the fused colour operations.
fn layer_px(pos: vec4<f32>) -> vec4<f32> {
    let px = floor(pos.xy);
    if px.x < layer.bbox.x || px.y < layer.bbox.y || px.x >= layer.bbox.z || px.y >= layer.bbox.w {
        return vec4<f32>(0.0);
    }
    let x = px.x + 0.5;
    let y = px.y + 0.5;
    let sx = layer.m0.x * x + layer.m0.y * y + layer.m0.z;
    let sy = layer.m1.x * x + layer.m1.y * y + layer.m1.z;
    let dim = vec2<f32>(textureDimensions(src));
    if sx < -1.0 || sy < -1.0 || sx > dim.x + 1.0 || sy > dim.y + 1.0 {
        return vec4<f32>(0.0);
    }
    var s = sample_src(sx, sy);
    if s.w <= 0.0 {
        return vec4<f32>(0.0);
    }
    s = s * layer.opacity;
    // the fused colour operations, on straight colour
    if layer.nsteps > 0u && s.w > 1e-6 {
        var c = s.xyz / s.w;
        for (var i = 0u; i < layer.nsteps; i++) {
            let o = ops[layer.step0 + i];
            let before = c;
            c = clamp(apply_op(o, c), vec3<f32>(0.0), vec3<f32>(1.0));
            if o.mix < 1.0 {
                c = before + (c - before) * o.mix;
            }
        }
        s = vec4<f32>(c * s.w, s.w);
    }
    return s;
}

@fragment
fn fs_layer(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let s = layer_px(pos);
    if layer.blend == 99u {
        return s;
    }
    let d = textureLoad(prev, vec2<i32>(floor(pos.xy)), 0);
    // composite
    let op = layer.track_opacity;
    let sa = s.w * op;
    if sa <= 1e-6 {
        return d;
    }
    if layer.blend == 0u {
        let k = 1.0 - sa;
        return vec4<f32>(s.xyz * op + d.xyz * k, sa + d.w * k);
    }
    let da = d.w;
    let sc = s.xyz / s.w;
    var dc = vec3<f32>(0.0);
    if da > 1e-6 {
        dc = d.xyz / da;
    }
    let ra = sa + da * (1.0 - sa);
    let bl = vec3<f32>(blend_f(layer.blend, dc.x, sc.x), blend_f(layer.blend, dc.y, sc.y), blend_f(layer.blend, dc.z, sc.z));
    let cc = (1.0 - da) * sc + da * bl;
    return vec4<f32>(sa * cc + (1.0 - sa) * d.xyz, ra);
}

// The finished frame into the 8-bit picture the monitor shows.
@fragment
fn fs_out(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return clamp(textureLoad(prev, vec2<i32>(floor(pos.xy)), 0), vec4<f32>(0.0), vec4<f32>(1.0));
}

// ------------------------------------------------------------------ effects
//
// Spatial effects, one or more passes each (gpu/mod.rs effect_passes).
// `prev` is the effect's input A, `src` a second input B. The maths
// follows the CPU versions in effects.rs / effects_extra.rs.

fn dims_a() -> vec2<i32> {
    return vec2<i32>(textureDimensions(prev));
}

fn load_a(x: i32, y: i32) -> vec4<f32> {
    let d = dims_a();
    return textureLoad(prev, vec2<i32>(clamp(x, 0, d.x - 1), clamp(y, 0, d.y - 1)), 0);
}

fn fetch_a(x: i32, y: i32) -> vec4<f32> {
    let d = dims_a();
    if x < 0 || y < 0 || x >= d.x || y >= d.y {
        return vec4<f32>(0.0);
    }
    return textureLoad(prev, vec2<i32>(x, y), 0);
}

// Img::sample on A
fn sample_a(x: f32, y: f32) -> vec4<f32> {
    let fx = x - 0.5;
    let fy = y - 0.5;
    let x0 = floor(fx);
    let y0 = floor(fy);
    let tx = fx - x0;
    let ty = fy - y0;
    let ix = i32(x0);
    let iy = i32(y0);
    let top = fetch_a(ix, iy) + (fetch_a(ix + 1, iy) - fetch_a(ix, iy)) * tx;
    let bot = fetch_a(ix, iy + 1) + (fetch_a(ix + 1, iy + 1) - fetch_a(ix, iy + 1)) * tx;
    return top + (bot - top) * ty;
}

// Img::sample_clamped on A
fn sample_a_clamped(x: f32, y: f32) -> vec4<f32> {
    let d = vec2<f32>(dims_a());
    return sample_a(clamp(x, 0.5, d.x - 0.5), clamp(y, 0.5, d.y - 0.5));
}

fn hash(x0: u32) -> u32 {
    var x = (x0 * 0x9E3779B9u) ^ 0x85EBCA6Bu;
    x = x ^ (x >> 16u);
    x = x * 0x7FEB352Du;
    x = x ^ (x >> 15u);
    x = x * 0x846CA68Bu;
    return x ^ (x >> 16u);
}

fn rand01(a: u32, b: u32, c: u32) -> f32 {
    return f32(hash(a ^ hash(b ^ hash(c))) & 0xFFFFFFu) / 16777215.0;
}

// ------------------------------------------------------------- transitions
//
// transitions.rs: A = outgoing (`prev`), B = incoming (`src`).

fn fetch_b(x: i32, y: i32) -> vec4<f32> {
    let d = vec2<i32>(textureDimensions(src));
    if x < 0 || y < 0 || x >= d.x || y >= d.y {
        return vec4<f32>(0.0);
    }
    return textureLoad(src, vec2<i32>(x, y), 0);
}

fn sample_b(x: f32, y: f32) -> vec4<f32> {
    let fx = x - 0.5;
    let fy = y - 0.5;
    let x0 = floor(fx);
    let y0 = floor(fy);
    let tx = fx - x0;
    let ty = fy - y0;
    let ix = i32(x0);
    let iy = i32(y0);
    let top = fetch_b(ix, iy) + (fetch_b(ix + 1, iy) - fetch_b(ix, iy)) * tx;
    let bot = fetch_b(ix, iy + 1) + (fetch_b(ix + 1, iy + 1) - fetch_b(ix, iy + 1)) * tx;
    return top + (bot - top) * ty;
}

// one image from A or B
fn sample_ab(from_b: bool, x: f32, y: f32) -> vec4<f32> {
    if from_b {
        return sample_b(x, y);
    }
    return sample_a(x, y);
}

fn fetch_ab(from_b: bool, x: i32, y: i32) -> vec4<f32> {
    if from_b {
        return fetch_b(x, y);
    }
    return fetch_a(x, y);
}

fn smooth01(x0: f32) -> f32 {
    let x = clamp(x0, 0.0, 1.0);
    return x * x * (3.0 - 2.0 * x);
}

fn t_edge(d: f32, e: f32, soft: f32) -> f32 {
    if soft <= 1e-4 {
        return select(0.0, 1.0, d < e);
    }
    return smooth01((e - d) / soft + 0.5);
}

// img::composite Normal at full opacity
fn over(d: vec4<f32>, s: vec4<f32>) -> vec4<f32> {
    if s.w <= 1e-6 {
        return d;
    }
    let k = 1.0 - s.w;
    return vec4<f32>(s.xyz + d.xyz * k, s.w + d.w * k);
}

// transitions.rs `shifted`: offset by whole pixels (Rust round), transparent where uncovered
fn shifted(from_b: bool, x: i32, y: i32, dx: f32, dy: f32) -> vec4<f32> {
    return fetch_ab(from_b, x - i32(rnd(dx)), y - i32(rnd(dy)));
}

// transitions.rs `transformed`: scale / rotate about the centre
fn transformed(from_b: bool, x: f32, y: f32, w: f32, h: f32, scale: f32, rot: f32, alpha: f32) -> vec4<f32> {
    let cx = w / 2.0;
    let cy = h / 2.0;
    let s = sin(-rot);
    let c = cos(-rot);
    let inv = 1.0 / max(scale, 1e-4);
    let dx = x - cx;
    let dy = y - cy;
    return sample_ab(from_b, (dx * c - dy * s) * inv + cx, (dx * s + dy * c) * inv + cy) * alpha;
}

fn transition(ip: vec2<i32>, id: u32, p: f32, soft: f32) -> vec4<f32> {
    let PI = 3.14159265358979;
    let TAU = 6.28318530717959;
    let d = vec2<f32>(textureDimensions(prev));
    let w = d.x;
    let h = d.y;
    let x = f32(ip.x) + 0.5;
    let y = f32(ip.y) + 0.5;
    let u = x / w;
    let v = y / h;
    let ar = w / h;
    let e = smooth01(p);
    let peak = 1.0 - abs(p * 2.0 - 1.0);
    let a = textureLoad(prev, ip, 0);
    let b = textureLoad(src, ip, 0);
    var m = -1.0; // mask_mix weight (1 = B); < 0: the result is set directly
    var o = vec4<f32>(0.0);
    switch id {
        case 0u: { m = p; }
        case 1u, 2u: {
            var col = vec4<f32>(0.0, 0.0, 0.0, 1.0);
            if id == 2u {
                col = vec4<f32>(1.0);
            }
            o = select(b, a, p < 0.5);
            let k = 1.0 - abs(p * 2.0 - 1.0);
            o = o + (col - o) * k;
        }
        case 3u: { m = e; }
        case 4u: { o = select(b, a, p < 0.5); }
        case 5u: { m = t_edge(1.0 - u, p * (1.0 + soft), soft); }
        case 6u: { m = t_edge(u, p * (1.0 + soft), soft); }
        case 7u: { m = t_edge(1.0 - v, p * (1.0 + soft), soft); }
        case 8u: { m = t_edge(v, p * (1.0 + soft), soft); }
        case 9u: { m = t_edge(abs(u - 0.5) * 2.0, p * (1.0 + soft), soft); }
        case 10u: { m = t_edge(fract(v * 10.0), p * (1.0 + soft), soft * 0.5); }
        case 11u: {
            let cx = i32(u * 8.0);
            let cy = i32(v * 4.5);
            var pp = clamp(p * 2.0, 0.0, 1.0);
            if (cx + cy) % 2 == 1 {
                pp = clamp(p * 2.0 - 0.5, 0.0, 1.0);
            }
            m = t_edge(fract(u * 8.0), pp * 1.01, 0.0);
        }
        case 12u: {
            let dx = (u - 0.5) * ar;
            let dy = v - 0.5;
            let dd = sqrt(dx * dx + dy * dy) / (0.5 * sqrt(ar * ar + 1.0));
            m = t_edge(dd, p * (1.0 + soft), soft);
        }
        case 13u: { m = t_edge(abs(u - 0.5) + abs(v - 0.5), p * (1.0 + soft), soft); }
        case 14u: {
            let ang = atan2((u - 0.5) * ar, -(v - 0.5));
            let f = ang / TAU - floor(ang / TAU);
            m = t_edge(f, p * 1.0001, 0.0);
        }
        case 15u, 16u, 17u, 18u: {
            var dx = 0.0;
            var dy = 0.0;
            if id == 15u { dx = w * (1.0 - e); }
            if id == 16u { dx = -w * (1.0 - e); }
            if id == 17u { dy = h * (1.0 - e); }
            if id == 18u { dy = -h * (1.0 - e); }
            o = over(a, shifted(true, ip.x, ip.y, dx, dy));
        }
        case 19u, 20u, 21u, 22u: {
            var dx = 0.0;
            var dy = 0.0;
            var ax = 0.0;
            var ay = 0.0;
            if id == 19u { dx = w * (1.0 - e); ax = -w * e; }
            if id == 20u { dx = -w * (1.0 - e); ax = w * e; }
            if id == 21u { dy = h * (1.0 - e); ay = -h * e; }
            if id == 22u { dy = -h * (1.0 - e); ay = h * e; }
            o = over(shifted(false, ip.x, ip.y, ax, ay), shifted(true, ip.x, ip.y, dx, dy));
        }
        case 23u: {
            if p < 0.5 {
                o = transformed(false, x, y, w, h, 1.0 + e * 2.0, 0.0, 1.0);
            } else {
                o = transformed(true, x, y, w, h, 3.0 - e * 2.0, 0.0, 1.0);
            }
        }
        case 24u: { o = over(a, transformed(true, x, y, w, h, 0.01 + e * 0.99, 0.0, min(e, 1.0))); }
        case 25u: {
            if p < 0.5 {
                o = over(vec4<f32>(0.0), transformed(false, x, y, w, h, max(1.0 - e * 2.0, 0.01), e * PI * 2.0, 1.0));
            } else {
                o = over(vec4<f32>(0.0), transformed(true, x, y, w, h, max(e * 2.0 - 1.0, 0.01), (1.0 - e) * -PI * 2.0, 1.0));
            }
        }
        case 26u: {
            o = select(b, a, p < 0.5);
            let k = pow(peak, 0.6);
            o = o + (vec4<f32>(1.0) - o) * k;
        }
        case 27u: {
            o = a + (b - a) * e;
            let r = max(w, h) * (0.2 + peak * 1.2);
            let fx = f32(ip.x) - 0.25 * w;
            let fy = f32(ip.y) - 0.35 * h;
            let dd = sqrt(fx * fx + fy * fy * 1.6) / r;
            let k = min(clamp(1.0 - dd, 0.0, 1.0) * peak * 1.6, 1.0);
            let burn = vec3<f32>(1.0, 0.45 + 0.5 * k, 0.12 + 0.6 * k * k);
            o = vec4<f32>(o.xyz + (burn - o.xyz) * k, max(o.w, k));
        }
        case 28u: {
            var l = 0.0;
            if a.w > 0.0 {
                l = luma(a.xyz / a.w);
            }
            m = t_edge(l, p * 1.2, 0.2);
        }
        case 29u: {
            let r = rand01(u32(ip.x) / 2u, u32(ip.y) / 2u, 77u);
            m = t_edge(r, p * (1.0 + soft), max(soft, 0.02));
        }
        case 30u, 31u: {
            var dir = 1.0;
            if id == 30u {
                dir = -1.0;
            }
            o = over(shifted(false, ip.x, ip.y, dir * w * e, 0.0), shifted(true, ip.x, ip.y, -dir * w * (1.0 - e), 0.0));
        }
        case 32u: {
            let ka = max(1.0 - e, 1e-3);
            let kb = max(e, 1e-3);
            let wa = w * ka;
            if x < wa {
                o = sample_a(x / ka, y);
            }
            if x >= wa {
                o = over(o, sample_b((x - wa) / kb, y));
            }
        }
        case 33u: {
            let c = cos(p * PI);
            let from_b = c < 0.0;
            let k = max(abs(c), 1e-3);
            let shade = 0.6 + 0.4 * k;
            let sx = (x - w / 2.0) / k + w / 2.0;
            if sx >= 0.0 && sx < w {
                o = sample_ab(from_b, sx, y);
            }
            o = vec4<f32>(o.xyz * shade, o.w);
        }
        case 34u: {
            let ang = (1.0 - e) * PI / 2.0;
            let sc = 0.4 + 0.6 * e;
            let s = sin(-ang);
            let c = cos(-ang);
            let dx = (x - w / 2.0) / sc;
            let dy = (y - h / 2.0) / sc;
            o = over(a, sample_b(dx * c - dy * s + w / 2.0, dx * s + dy * c + h / 2.0) * min(e, 1.0));
        }
        case 35u: {
            let off = e * h / 2.0;
            o = b;
            if y < h / 2.0 - off {
                o = over(o, sample_a(x, y + off));
            }
            if y >= h / 2.0 + off {
                o = over(o, sample_a(x, y - off));
            }
        }
        case 36u: {
            let off = e * w / 2.0;
            o = b;
            if x < w / 2.0 - off {
                o = over(o, sample_a(x + off, y));
            }
            if x >= w / 2.0 + off {
                o = over(o, sample_a(x - off, y));
            }
        }
        case 37u: { m = t_edge((u + v) / 2.0, p * (1.0 + soft), soft); }
        case 38u: {
            let s = max(p * 3.4, 1e-3);
            let hx = (u - 0.5) * ar / s * 2.4;
            let hy = -(v - 0.52) / s * 2.4;
            let t = hx * hx + hy * hy - 1.0;
            let q = t * t * t - hx * hx * hy * hy * hy;
            m = max(select(0.0, 1.0, q <= 0.0), clamp((p - 0.85) / 0.15, 0.0, 1.0));
        }
        case 39u: {
            let dx = (u - 0.5) * ar;
            let dy = v - 0.5;
            let dd = sqrt(dx * dx + dy * dy);
            let th = atan2(dy, dx) + PI / 2.0;
            let g = th * 5.0 / TAU;
            let f = abs((g - floor(g)) * 2.0 - 1.0);
            let r = (0.42 + 0.58 * f) * p * 2.4;
            m = max(t_edge(dd, r, 0.01), clamp((p - 0.85) / 0.15, 0.0, 1.0));
        }
        case 40u: {
            let r = rand01(u32(u * 12.0), u32(v * 7.0), 99u) * 0.8;
            m = clamp((p - r) / 0.2, 0.0, 1.0);
        }
        case 41u: {
            o = a;
            let bh = ceil(h / 8.0);
            let band = floor(f32(ip.y) / bh);
            let k = smooth01(clamp((p - band * 0.06) / (1.0 - 0.06 * 8.0 + 0.06), 0.0, 1.0));
            var dir = 1.0;
            if u32(band) % 2u == 1u {
                dir = -1.0;
            }
            let sx = x - dir * (1.0 - k) * w;
            if sx >= 0.0 && sx < w {
                let s = sample_b(sx, y);
                o = s + o * (1.0 - s.w);
            }
        }
        default: { m = p; }
    }
    if m >= 0.0 {
        let k = clamp(m, 0.0, 1.0);
        return a + (b - a) * k;
    }
    return o;
}

@fragment
fn fs_fx(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let ip = vec2<i32>(floor(pos.xy));
    let x = ip.x;
    let y = ip.y;
    let p0 = layer.p0;
    let p1 = layer.p1;
    switch layer.kind {
        case 1u, 2u: { // box blur across / down (clamped edges)
            let r = i32(p0.x);
            var acc = vec4<f32>(0.0);
            for (var i = -r; i <= r; i++) {
                if layer.kind == 1u {
                    acc += load_a(x + i, y);
                } else {
                    acc += load_a(x, y + i);
                }
            }
            return acc / f32(2 * r + 1);
        }
        case 3u: { // glow: the bright parts, tinted
            let p = textureLoad(prev, ip, 0);
            if p.w <= 1e-6 {
                return vec4<f32>(0.0);
            }
            let c = p.xyz / p.w;
            let k = clamp((luma(c) - p0.x) / max(1.0 - p0.x, 1e-3), 0.0, 1.0) * p.w;
            return vec4<f32>(c * p1.xyz * k, k);
        }
        case 4u: { // glow: add the blurred bright parts
            let a = textureLoad(prev, ip, 0);
            let b = textureLoad(src, ip, 0);
            let al = min(a.w + b.w * p0.x, 1.0);
            let c = min(min(a.xyz + b.xyz * p0.x, vec3<f32>(1.0)), vec3<f32>(al));
            return vec4<f32>(c, al);
        }
        case 5u: { // drop shadow: the offset silhouette
            let a = sample_a(f32(x) + 0.5 - p0.x, f32(y) + 0.5 - p0.y).w * p0.z * p1.w;
            return vec4<f32>(p1.xyz * a, a);
        }
        case 6u: { // drop shadow: the layer over its shadow
            let a = textureLoad(prev, ip, 0);
            let s = textureLoad(src, ip, 0);
            return a + s * (1.0 - a.w);
        }
        case 7u: { // sharpen: unsharp mask
            let a = textureLoad(prev, ip, 0);
            let b = textureLoad(src, ip, 0);
            return vec4<f32>(clamp(a.xyz + (a.xyz - b.xyz) * p0.x, vec3<f32>(0.0), vec3<f32>(a.w)), a.w);
        }
        case 8u: { // mosaic: average of a block (one pixel per block)
            let block = i32(p0.x);
            let d = dims_a();
            var acc = vec4<f32>(0.0);
            var n = 0.0;
            for (var yy = y * block; yy < min((y + 1) * block, d.y); yy++) {
                for (var xx = x * block; xx < min((x + 1) * block, d.x); xx++) {
                    acc += textureLoad(prev, vec2<i32>(xx, yy), 0);
                    n += 1.0;
                }
            }
            return acc / n;
        }
        case 9u: { // mosaic: blocks back to full size
            let block = i32(p0.x);
            return textureLoad(src, vec2<i32>(x / block, y / block), 0);
        }
        case 10u: { // vignette: amount, size, feather; colour
            var p = textureLoad(prev, ip, 0);
            let d2 = vec2<f32>(dims_a());
            let dx = (f32(x) + 0.5) / d2.x * 2.0 - 1.0;
            let dy = (f32(y) + 0.5) / d2.y * 2.0 - 1.0;
            let d = sqrt(dx * dx + dy * dy) / 1.4142135 * 1.414;
            let inner = 0.25 + p0.y * 0.6;
            let soft = max(p0.z, 0.01) * 0.8;
            var k = clamp((d - inner) / soft, 0.0, 1.0);
            k = k * k * (3.0 - 2.0 * k) * abs(p0.x);
            var tgt = vec3<f32>(1.0);
            if p0.x >= 0.0 {
                tgt = p1.xyz;
            }
            return vec4<f32>(p.xyz + (tgt * p.w - p.xyz) * k, p.w);
        }
        case 11u: { // letterbox bars (premultiplied colour)
            let bar = i32(p0.x);
            let h = dims_a().y;
            if y < bar || y >= max(h - bar, 0) {
                return p1;
            }
            return textureLoad(prev, ip, 0);
        }
        case 12u: { // directional blur: length, direction, taps
            let n = i32(p0.w);
            var acc = vec4<f32>(0.0);
            for (var i = 0; i < n; i++) {
                let t = (f32(i) / f32(n - 1) - 0.5) * p0.x;
                acc += sample_a_clamped(f32(x) + 0.5 + p0.y * t, f32(y) + 0.5 + p0.z * t);
            }
            return acc / f32(n);
        }
        case 13u: { // flip
            let d = dims_a();
            var sx = x;
            var sy = y;
            if p0.x > 0.5 {
                sx = d.x - 1 - x;
            }
            if p0.y > 0.5 {
                sy = d.y - 1 - y;
            }
            return textureLoad(prev, vec2<i32>(sx, sy), 0);
        }
        case 14u: { // noise / grain: amount, colour, seed
            var p = textureLoad(prev, ip, 0);
            if p.w <= 1e-6 {
                return p;
            }
            let seed = bitcast<u32>(p0.z);
            let ux = u32(x);
            let uy = u32(y);
            let n = rand01(ux, uy, seed) - 0.5;
            var nn = vec3<f32>(n);
            if p0.y > 0.5 {
                nn = vec3<f32>(n, rand01(ux, uy, seed ^ 0xABCDu) - 0.5, rand01(ux, uy, seed ^ 0x1234u) - 0.5);
            }
            return vec4<f32>(clamp(p.xyz + nn * p0.x * p.w, vec3<f32>(0.0), vec3<f32>(p.w)), p.w);
        }
        case 15u: { // VHS: amount, bleed, noise, tracking; band, frame, scale
            let amt = p0.x;
            let frame = bitcast<u32>(p1.y);
            let sc = p1.z;
            let fh = f32(dims_a().y);
            let yf = f32(y);
            let uy = u32(y);
            var jitter = (rand01(uy, frame, 3u) - 0.5) * 2.0 * amt * sc;
            if abs(yf - p1.x) < fh * 0.035 * max(p0.w, 0.01) {
                jitter += (rand01(uy / 3u, frame, 5u) - 0.3) * 40.0 * p0.w * sc;
            }
            var scan = 1.0 - 0.18 * amt;
            if y % 2 == 0 {
                scan = 1.0;
            }
            let xf = f32(x) + 0.5 + jitter;
            let yc = yf + 0.5;
            let r = sample_a_clamped(xf + p0.y, yc);
            let g = sample_a_clamped(xf, yc);
            let b = sample_a_clamped(xf - p0.y, yc);
            let a = g.w;
            if a <= 1e-6 {
                return textureLoad(prev, ip, 0);
            }
            let n = (rand01(u32(x), uy, frame) - 0.5) * p0.z * 0.35;
            var c = vec3<f32>(r.x / max(r.w, 1e-6), g.y / a, b.z / max(b.w, 1e-6));
            let l = luma(c);
            c = (l + (c - l) * (1.0 - 0.25 * amt) + 0.04 * amt + n) * scan;
            return vec4<f32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)) * a, a);
        }
        case 16u: { // effect mix: before (A) → after (B), optionally through an effect mask
            let a = textureLoad(prev, ip, 0);
            let b = textureLoad(src, ip, 0);
            var k = p0.x;
            if p0.y > 0.5 {
                // effects.rs EffectMask::weights
                let p1 = layer.p1;
                let dx = f32(ip.x) + 0.5 - p1.x;
                let dy = f32(ip.y) + 0.5 - p1.y;
                var d: f32;
                if p0.z > 0.5 {
                    let e = sqrt((dx / p1.z) * (dx / p1.z) + (dy / p1.w) * (dy / p1.w));
                    d = (e - 1.0) * min(p1.z, p1.w);
                } else {
                    let qx = abs(dx) - p1.z;
                    let qy = abs(dy) - p1.w;
                    d = sqrt(max(qx, 0.0) * max(qx, 0.0) + max(qy, 0.0) * max(qy, 0.0)) + min(max(qx, qy), 0.0);
                }
                let m = clamp(0.5 - d / layer.p2.x, 0.0, 1.0);
                var wgt = m * m * (3.0 - 2.0 * m);
                if p0.w > 0.5 {
                    wgt = 1.0 - wgt;
                }
                k = k * wgt;
            }
            return a + (b - a) * k;
        }
        case 17u: {
            return transition(ip, u32(p0.x + 0.5), p0.y, p0.z);
        }
        case 19u: { // soft dots (effects_extra.rs splat), the tile's in order
            var o = textureLoad(prev, ip, 0);
            let tile = u32(p0.w);
            let t = shapes[u32(p0.y) + (u32(ip.y) / tile) * u32(p1.x) + u32(ip.x) / tile];
            let start = u32(t.x);
            let n = u32(t.y);
            let list = u32(p0.z);
            let base = u32(p0.x);
            let col = layer.p2;
            let px = f32(ip.x) + 0.5;
            let py = f32(ip.y) + 0.5;
            for (var j = 0u; j < n; j++) {
                let q = start + j;
                let e = shapes[list + q / 4u];
                var idx = e.x;
                let r4 = q % 4u;
                if r4 == 1u {
                    idx = e.y;
                } else if r4 == 2u {
                    idx = e.z;
                } else if r4 == 3u {
                    idx = e.w;
                }
                let dt = shapes[base + u32(idx)];
                let dx = px - dt.x;
                let dy = py - dt.y;
                let d = sqrt(dx * dx + dy * dy) / dt.z;
                if d >= 1.0 {
                    continue;
                }
                let k = (1.0 - d * d) * dt.w * col.w;
                o = vec4<f32>(o.xyz * (1.0 - k) + col.xyz * k, k + o.w * (1.0 - k));
            }
            return o;
        }
        case 18u: { // track matte (render.rs apply_matte): A cut by B
            let a = textureLoad(prev, ip, 0);
            let q = textureLoad(src, ip, 0);
            var l = 0.0;
            if q.w > 1e-6 {
                l = luma(q.xyz / q.w) * q.w;
            }
            let mode = u32(p0.x + 0.5);
            var k = 1.0;
            if mode == 1u {
                k = q.w;
            } else if mode == 2u {
                k = 1.0 - q.w;
            } else if mode == 3u {
                k = l;
            } else if mode == 4u {
                k = 1.0 - l;
            }
            return a * k;
        }
        default: {
            return fx_more(ip, layer.kind);
        }
    }
}
