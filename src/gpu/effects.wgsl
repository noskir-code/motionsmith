// More spatial effects, passes listed by gpu/fx.rs (kinds 20 and up).
// Same inputs as fs_fx: A = `prev`, B = `src`; extra data in `shapes`
// from index p3.w. The maths follows the CPU versions in effects*.rs.

fn dims_b() -> vec2<i32> {
    return vec2<i32>(textureDimensions(src));
}

fn load_b(x: i32, y: i32) -> vec4<f32> {
    let d = dims_b();
    return textureLoad(src, vec2<i32>(clamp(x, 0, d.x - 1), clamp(y, 0, d.y - 1)), 0);
}

fn sample_b_clamped(x: f32, y: f32) -> vec4<f32> {
    let d = vec2<f32>(dims_b());
    return sample_b(clamp(x, 0.5, d.x - 0.5), clamp(y, 0.5, d.y - 0.5));
}

fn straight(p: vec4<f32>) -> vec3<f32> {
    return p.xyz / max(p.w, 1e-6);
}

// effects_extra.rs gray
fn gray(p: vec4<f32>) -> f32 {
    if p.w <= 1e-6 {
        return 0.0;
    }
    return luma(p.xyz / p.w);
}

fn rem_e(x: f32, m: f32) -> f32 {
    return x - floor(x / m) * m;
}

fn fdata(i: u32) -> vec4<f32> {
    return shapes[u32(layer.p3.w) + i];
}

fn sepia3(p: vec3<f32>, amt: f32) -> vec3<f32> {
    let r = 0.393 * p.x + 0.769 * p.y + 0.189 * p.z;
    let g = 0.349 * p.x + 0.686 * p.y + 0.168 * p.z;
    let b = 0.272 * p.x + 0.534 * p.y + 0.131 * p.z;
    return p + (vec3<f32>(r, g, b) - p) * amt;
}

// luma of A's premultiplied colour, clamped coordinates (Img::get_c)
fn la(x: i32, y: i32) -> f32 {
    return luma(load_a(x, y).xyz);
}

// Sobel gradient of `la`
fn sobel_a(x: i32, y: i32) -> vec2<f32> {
    let gx = -la(x - 1, y - 1) - 2.0 * la(x - 1, y) - la(x - 1, y + 1) + la(x + 1, y - 1) + 2.0 * la(x + 1, y) + la(x + 1, y + 1);
    let gy = -la(x - 1, y - 1) - 2.0 * la(x, y - 1) - la(x + 1, y - 1) + la(x - 1, y + 1) + 2.0 * la(x, y + 1) + la(x + 1, y + 1);
    return vec2<f32>(gx, gy);
}

// effects.rs drift: smooth value noise over frames
fn drift(t: f32, seed: u32) -> f32 {
    let i = floor(t);
    var f = t - i;
    f = f * f * (3.0 - 2.0 * f);
    let ii = u32(max(i, 0.0));
    let a = rand01(ii, seed, 1u) - 0.5;
    let b = rand01(ii + 1u, seed, 1u) - 0.5;
    return a + (b - a) * f;
}

// skin-tone likelihood (effects_pro.rs / effects_lens.rs skin_weight)
fn soft_band(v: f32, lo: f32, hi: f32, f: f32) -> f32 {
    return clamp((v - lo) / f, 0.0, 1.0) * clamp((hi - v) / f, 0.0, 1.0);
}

fn skin_weight(c: vec3<f32>) -> f32 {
    let r = c.x * 255.0;
    let g = c.y * 255.0;
    let b = c.z * 255.0;
    let cb = 128.0 - 0.168736 * r - 0.331264 * g + 0.5 * b;
    let cr = 128.0 + 0.5 * r - 0.418688 * g - 0.081312 * b;
    return soft_band(cb, 77.0, 127.0, 8.0) * soft_band(cr, 133.0, 173.0, 8.0);
}

fn soft_clip(x: f32) -> f32 {
    if x < 0.0 {
        return 0.0;
    } else if x <= 0.85 {
        return x;
    }
    return 0.85 + 0.15 * (1.0 - exp(-(x - 0.85) / 0.15));
}

const TAU: f32 = 6.2831855;
const PI: f32 = 3.1415927;

fn fx_more(ip: vec2<i32>, kind: u32) -> vec4<f32> {
    let x = ip.x;
    let y = ip.y;
    let p0 = layer.p0;
    let p1 = layer.p1;
    let p2 = layer.p2;
    let p3 = layer.p3;
    let d = dims_a();
    let fw = f32(d.x);
    let fh = f32(d.y);
    let xf = f32(x) + 0.5;
    let yf = f32(y) + 0.5;
    switch kind {
        case 20u: { // find edges: amount, invert
            var p = textureLoad(prev, ip, 0);
            let g = sobel_a(x, y);
            var e = min(sqrt(g.x * g.x + g.y * g.y), 1.0);
            if p0.y > 0.5 {
                e = 1.0 - e;
            }
            return vec4<f32>(p.xyz + (e * p.w - p.xyz) * p0.x, p.w);
        }
        case 21u: { // emboss: strength, blend
            let p = textureLoad(prev, ip, 0);
            let e = clamp(0.5 + (la(x + 1, y + 1) - la(x - 1, y - 1)) * p0.x, 0.0, 1.0) * p.w;
            return vec4<f32>(e + (p.xyz - e) * p0.y, p.w);
        }
        case 22u: { // chromatic aberration: offset
            let dx = (xf - fw / 2.0) / (fw / 2.0);
            let dy = (yf - fh / 2.0) / (fh / 2.0);
            let r = sample_a(xf + dx * p0.x, yf + dy * p0.x);
            let g = sample_a(xf, yf);
            let b = sample_a(xf - dx * p0.x, yf - dy * p0.x);
            return vec4<f32>(r.x, g.y, b.z, max(max(r.w, g.w), b.w));
        }
        case 23u: { return old_film(x, y); }
        case 24u: { // old film dust: dots (x, y, r, tone), in order
            var p = textureLoad(prev, ip, 0);
            let n = u32(p0.x);
            for (var i = 0u; i < n; i++) {
                let dt = fdata(i);
                let dd = length(vec2<f32>(xf - dt.x, yf - dt.y));
                let m = clamp(dt.z + 0.5 - dd, 0.0, 1.0) * 0.85;
                if m > 0.0 {
                    p = vec4<f32>(p.xyz + (dt.w * p.w - p.xyz) * m, p.w);
                }
            }
            return p;
        }
        case 25u: { // chroma key: key cb, cr, tolerance, softness; spill, dominant channel
            let p = textureLoad(prev, ip, 0);
            let a = p.w;
            if a <= 1e-6 {
                return p;
            }
            var c = p.xyz / a;
            let cb = -0.1146 * c.x - 0.3854 * c.y + 0.5 * c.z;
            let cr = 0.5 * c.x - 0.4542 * c.y - 0.0458 * c.z;
            let dd = sqrt((cb - p0.x) * (cb - p0.x) + (cr - p0.y) * (cr - p0.y));
            let k = clamp((dd - p0.z) / p0.w, 0.0, 1.0);
            if p1.x > 0.0 {
                let dom = u32(p1.y);
                if dom == 0u {
                    let o = (c.y + c.z) / 2.0;
                    if c.x > o { c.x -= (c.x - o) * p1.x; }
                } else if dom == 1u {
                    let o = (c.x + c.z) / 2.0;
                    if c.y > o { c.y -= (c.y - o) * p1.x; }
                } else {
                    let o = (c.x + c.y) / 2.0;
                    if c.z > o { c.z -= (c.z - o) * p1.x; }
                }
            }
            let na = a * k;
            return vec4<f32>(c * na, na);
        }
        case 26u: { // luma key: threshold, softness, key out bright
            let p = textureLoad(prev, ip, 0);
            if p.w <= 1e-6 {
                return p;
            }
            var l = luma(p.xyz / p.w);
            if p0.z > 0.5 {
                l = 1.0 - l;
            }
            return p * clamp((l - p0.x) / p0.y, 0.0, 1.0);
        }
        case 27u: { // wave warp: amplitude, wavelength, phase, vertical
            if p0.w > 0.5 {
                return sample_a(xf, yf + sin(xf / p0.y * TAU + p0.z) * p0.x);
            }
            return sample_a(xf + sin(yf / p0.y * TAU + p0.z) * p0.x, yf);
        }
        case 28u: { // swirl: angle, radius
            let dx = xf - fw / 2.0;
            let dy = yf - fh / 2.0;
            let dd = sqrt(dx * dx + dy * dy);
            if dd < p0.y {
                let f = 1.0 - dd / p0.y;
                let a = p0.x * f * f;
                let s = sin(a);
                let c = cos(a);
                return sample_a(fw / 2.0 + dx * c - dy * s, fh / 2.0 + dx * s + dy * c);
            }
            return textureLoad(prev, ip, 0);
        }
        case 29u: { // glitch: amount, block height, split, seed
            let amt = p0.x;
            let seed = bitcast<u32>(p0.w);
            let block = u32(y) / u32(p0.y);
            let on = rand01(block, seed, 1u) < amt * 0.45;
            var dx = 0.0;
            var s = p0.z * 0.4;
            var invert = false;
            if on {
                dx = (rand01(block, seed, 2u) - 0.5) * fw * 0.15 * amt;
                invert = rand01(block, seed, 3u) < 0.15;
                s = p0.z * 1.8;
            }
            let xx = xf + dx;
            let r = sample_a_clamped(xx + s, yf);
            let g = sample_a_clamped(xx, yf);
            let b = sample_a_clamped(xx - s, yf);
            let a = max(max(g.w, r.w), b.w);
            var c = vec3<f32>(r.x, g.y, b.z);
            if invert {
                c = a - c;
            }
            return vec4<f32>(c, a);
        }
        case 30u: { // scanlines: intensity, spacing, RGB mask
            var p = textureLoad(prev, ip, 0);
            let ph = (f32(y) % p0.y) / p0.y;
            let line = 1.0 - p0.x * (0.5 - 0.5 * cos(ph * TAU));
            let mk = 1.0 - p0.z * 0.5;
            var m = vec3<f32>(mk, mk, 1.0);
            let col = x % 3;
            if col == 0 {
                m = vec3<f32>(1.0, mk, mk);
            } else if col == 1 {
                m = vec3<f32>(mk, 1.0, mk);
            }
            return vec4<f32>(min(p.xyz * line * m * (1.0 + p0.x * 0.25), vec3<f32>(p.w)), p.w);
        }
        case 31u: { // light leak: colour; three blobs (x, y, r, strength)
            var p = textureLoad(prev, ip, 0);
            var add = 0.0;
            for (var i = 0; i < 3; i++) {
                var bl = p1;
                if i == 1 { bl = p2; }
                if i == 2 { bl = p3; }
                let dd = sqrt((f32(x) - bl.x) * (f32(x) - bl.x) + (f32(y) - bl.y) * (f32(y) - bl.y)) / bl.z;
                if dd < 1.0 {
                    add += (1.0 - dd * dd) * (1.0 - dd * dd) * bl.w;
                }
            }
            if add > 0.0 && p.w > 0.0 {
                let s = min(p0.xyz * add, vec3<f32>(1.0)) * p.w;
                p = vec4<f32>(p.xyz + s - p.xyz * s / max(p.w, 1e-6), p.w);
            }
            return p;
        }
        case 32u: { // night vision: amount, noise, gain, frame
            let p = textureLoad(prev, ip, 0);
            let a = p.w;
            if a <= 1e-6 {
                return p;
            }
            let c = p.xyz / a;
            let n = (rand01(u32(x) / 2u, u32(y) / 2u, bitcast<u32>(p0.w)) - 0.5) * p0.y * 0.5;
            let dx = xf / fw * 2.0 - 1.0;
            let dy = yf / fh * 2.0 - 1.0;
            let vig = clamp(1.0 - (dx * dx + dy * dy) * 0.5, 0.0, 1.0);
            let l = clamp((luma(c) * p0.z + n) * vig, 0.0, 1.0);
            let nv = vec3<f32>(l * 0.25, l, l * 0.3);
            return vec4<f32>((c + (nv - c) * p0.x) * a, a);
        }
        case 33u: { // cartoon on the smoothed image: levels - 1, edge strength
            let s = textureLoad(prev, ip, 0);
            let a = s.w;
            if a <= 1e-6 {
                return s;
            }
            let gx = gl(x + 1, y) - gl(x - 1, y) + 0.5 * (gl(x + 1, y + 1) - gl(x - 1, y + 1) + gl(x + 1, y - 1) - gl(x - 1, y - 1));
            let gy = gl(x, y + 1) - gl(x, y - 1) + 0.5 * (gl(x + 1, y + 1) - gl(x + 1, y - 1) + gl(x - 1, y + 1) - gl(x - 1, y - 1));
            let e = clamp(sqrt(gx * gx + gy * gy) * 4.0 - 0.25, 0.0, 1.0) * p0.y;
            let c = s.xyz / a;
            let q = vec3<f32>(rnd(c.x * p0.x), rnd(c.y * p0.x), rnd(c.z * p0.x)) / p0.x * (1.0 - e);
            return vec4<f32>(q * a, a);
        }
        case 34u: { // pencil sketch: grey (blurred, it is 1 - the CPU's blurred inverse, more precise near white)
            let g = gray(textureLoad(prev, ip, 0));
            return vec4<f32>(g, g, g, 1.0);
        }
        case 35u: { // pencil sketch: colour dodge of the blurred inverse; amount, keep colour
            let o = textureLoad(prev, ip, 0);
            let a = o.w;
            if a <= 1e-6 {
                return o;
            }
            let b = textureLoad(src, ip, 0);
            let g = gray(o);
            let dodge = min(g / max(b.x, 1e-3), 1.0);
            let sketch = spow(dodge, 1.6);
            let orig = o.xyz / a;
            let tgt = sketch * (1.0 - p0.y) + orig * sketch * p0.y;
            return vec4<f32>((orig + (tgt - orig) * p0.x) * a, a);
        }
        case 36u: { return halftone(x, y); }
        case 37u: { // pixel art: block size, levels - 1
            let size = u32(p0.x);
            let bx = u32(x) / size;
            let by = u32(y) / size;
            let s = load_a(i32(bx * size + size / 2u), i32(by * size + size / 2u));
            let a = s.w;
            if a <= 1e-6 {
                return vec4<f32>(0.0);
            }
            let c = s.xyz / a * p0.y;
            return vec4<f32>(vec3<f32>(rnd(c.x), rnd(c.y), rnd(c.z)) / p0.y * a, a);
        }
        case 38u: { // radial (zoom) blur: amount, centre
            var acc = vec4<f32>(0.0);
            for (var i = 0; i < 24; i++) {
                let k = 1.0 - p0.x * f32(i) / 24.0;
                acc += sample_a_clamped(p0.y + (xf - p0.y) * k, p0.z + (yf - p0.z) * k);
            }
            return acc / 24.0;
        }
        case 39u: { // spin blur: angle, centre
            let dx = xf - p0.y;
            let dy = yf - p0.z;
            var acc = vec4<f32>(0.0);
            for (var i = 0; i < 20; i++) {
                let a = (f32(i) / 19.0 - 0.5) * p0.x;
                let s = sin(a);
                let c = cos(a);
                acc += sample_a_clamped(p0.y + dx * c - dy * s, p0.z + dx * s + dy * c);
            }
            return acc / 20.0;
        }
        case 40u: { // tilt-shift: A sharp, B blurred; focus position, band, saturation
            var o = textureLoad(prev, ip, 0);
            let b = textureLoad(src, ip, 0);
            let k = clamp(max(abs(f32(y) - p0.x) - p0.y, 0.0) / (fh * 0.15), 0.0, 1.0);
            o = o + (b - o) * k;
            if o.w > 1e-6 && p0.z > 0.0 {
                let cc = o.xyz / o.w;
                let l = luma(cc);
                o = vec4<f32>(clamp(l + (cc - l) * (1.0 + p0.z), vec3<f32>(0.0), vec3<f32>(1.0)) * o.w, o.w);
            }
            return o;
        }
        case 41u: { // fisheye: amount, radius
            let dx = xf - fw / 2.0;
            let dy = yf - fh / 2.0;
            let dd = sqrt(dx * dx + dy * dy);
            if dd >= p0.y || dd < 1e-3 {
                return sample_a(xf, yf);
            }
            let nd = dd / p0.y;
            var k: f32;
            if p0.x >= 0.0 {
                k = pow(nd, 1.0 + p0.x * 1.5) / nd;
            } else {
                k = pow(nd, 1.0 / (1.0 - p0.x * 1.5)) / nd;
            }
            return sample_a(fw / 2.0 + dx * k, fh / 2.0 + dy * k);
        }
        case 42u: { // kaleidoscope: segments, rotation
            let seg = TAU / p0.x;
            let dx = xf - fw / 2.0;
            let dy = yf - fh / 2.0;
            let r = sqrt(dx * dx + dy * dy);
            var a = rem_e(atan2(dy, dx) - p0.y, seg);
            if a > seg / 2.0 {
                a = seg - a;
            }
            a += p0.y;
            return sample_a(fw / 2.0 + r * cos(a), fh / 2.0 + r * sin(a));
        }
        case 43u: { // ripple: amplitude, wavelength, phase
            let dx = xf - fw / 2.0;
            let dy = yf - fh / 2.0;
            let dd = max(sqrt(dx * dx + dy * dy), 1e-3);
            let off = sin(dd / p0.y * TAU - p0.z) * p0.x;
            return sample_a(xf + dx / dd * off, yf + dy / dd * off);
        }
        case 44u: { // mirror: mode
            var sx = xf;
            var sy = yf;
            let m = i32(p0.x);
            if m == 0 || m == 2 {
                if xf > fw / 2.0 { sx = fw - xf; }
            }
            if m == 1 || m == 2 {
                if yf > fh / 2.0 { sy = fh - yf; }
            }
            if m == 3 {
                if xf < fw / 2.0 { sx = fw - xf; }
            }
            return sample_a(sx, sy);
        }
        case 45u: { // camera shake: offset, sin/cos of -rotation; zoom
            let dx = xf - fw / 2.0 - p0.x;
            let dy = yf - fh / 2.0 - p0.y;
            return sample_a_clamped((dx * p0.w - dy * p0.z) / p1.x + fw / 2.0, (dx * p0.z + dy * p0.w) / p1.x + fh / 2.0);
        }
        case 46u: { return lens_flare(x, y); }
        case 47u: { // luminance (straight colour) for shadows/highlights and clarity
            let v = luma(straight(textureLoad(prev, ip, 0)));
            return vec4<f32>(v, v, v, 1.0);
        }
        case 48u: { // shadows / highlights: amounts, midtone contrast; B = blurred luminance
            let p = textureLoad(prev, ip, 0);
            let a = p.w;
            if a <= 1e-6 {
                return p;
            }
            var c = p.xyz / a;
            let bl = textureLoad(src, ip, 0).x;
            let sw = (1.0 - bl) * (1.0 - bl);
            let hw = bl * bl;
            let l = luma(c);
            var lift = l * 0.8;
            if p0.x > 0.0 {
                lift = (1.0 - l) * 0.8;
            }
            var nl = l + p0.x * sw * lift;
            var pull = (1.0 - nl) * 0.7;
            if p0.y < 0.0 {
                pull = nl * 0.7;
            }
            nl = nl + p0.y * hw * pull;
            if p0.z != 0.0 {
                nl = 0.5 + (nl - 0.5) * (1.0 + p0.z * 0.8 * (1.0 - abs(2.0 * nl - 1.0)));
            }
            if l > 1e-4 {
                c = c * (nl / l);
            } else {
                c = vec3<f32>(nl);
            }
            return vec4<f32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)) * a, a);
        }
        case 49u: { // clarity: amount; B = blurred luminance
            let p = textureLoad(prev, ip, 0);
            let a = p.w;
            if a <= 1e-6 {
                return p;
            }
            let c = p.xyz / a;
            let l = luma(c);
            let midw = 1.0 - (2.0 * l - 1.0) * (2.0 * l - 1.0);
            let dd = (l - textureLoad(src, ip, 0).x) * p0.x * 1.5 * midw;
            return vec4<f32>(clamp(c + dd, vec3<f32>(0.0), vec3<f32>(1.0)) * a, a);
        }
        case 50u: { // dehaze: the dark channel
            let s = straight(textureLoad(prev, ip, 0));
            let m = min(min(s.x, s.y), s.z);
            return vec4<f32>(m, m, m, 1.0);
        }
        case 51u: { // dehaze: amount; B = blurred dark channel
            let p = textureLoad(prev, ip, 0);
            let a = p.w;
            if a <= 1e-6 {
                return p;
            }
            let tr = max(1.0 - p0.x * 0.9 * textureLoad(src, ip, 0).x / 0.95, 0.15);
            let c = (p.xyz / a - 0.95) / tr + 0.95;
            return vec4<f32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)) * a, a);
        }
        case 52u: { // add haze: amount
            let p = textureLoad(prev, ip, 0);
            let a = p.w;
            if a <= 1e-6 {
                return p;
            }
            let k = p0.x * (0.55 + 0.25 * (1.0 - f32(y) / fh));
            let c = p.xyz / a;
            return vec4<f32>(clamp(c + (0.85 - c) * k, vec3<f32>(0.0), vec3<f32>(1.0)) * a, a);
        }
        case 53u: { // lens distortion: curvature, 1/zoom, fringing
            let cxp = fw / 2.0;
            let cyp = fh / 2.0;
            let norm = sqrt(cxp * cxp + cyp * cyp);
            let dx = (xf - cxp) / norm;
            let dy = (yf - cyp) / norm;
            let r2 = dx * dx + dy * dy;
            let f = (1.0 + p0.x * r2) * p0.y;
            let sx = cxp + dx * f * norm;
            let sy = cyp + dy * f * norm;
            if p0.z > 0.0 {
                let r = max(sqrt(r2), 1e-4);
                let ux = dx / r * p0.z * r;
                let uy = dy / r * p0.z * r;
                let a = sample_a(sx + ux, sy + uy);
                let g = sample_a(sx, sy);
                let b = sample_a(sx - ux, sy - uy);
                return vec4<f32>(a.x, g.y, b.z, max(max(g.w, a.w), b.w));
            }
            return sample_a(sx, sy);
        }
        case 54u: { // neon edges: the coloured edges; strength, hue cycle, time; colour
            let g = sobel_a(x, y);
            let e = clamp(sqrt(g.x * g.x + g.y * g.y) * p0.x, 0.0, 1.0);
            var c = p1.xyz;
            if p0.y > 0.0 {
                let hsl = rgb_to_hsl(p1.xyz);
                c = hsl_to_rgb(fract_e(hsl.x + f32(x) / fw * p0.y + p0.z * 0.2 * p0.y), max(hsl.y, 0.6), clamp(hsl.z, 0.4, 0.7));
            }
            return vec4<f32>(c * e, e);
        }
        case 55u: { // neon edges: image kept + edges; B = edges
            let o = textureLoad(prev, ip, 0);
            let e = textureLoad(src, ip, 0);
            return vec4<f32>(o.xyz * p0.x + e.xyz, max(o.w, e.w));
        }
        case 56u: { // neon edges: + glow; B = blurred edges
            let o = textureLoad(prev, ip, 0);
            let g = textureLoad(src, ip, 0);
            let c = min(o.xyz + g.xyz * 1.6, vec3<f32>(1.0));
            let na = max(o.w, min(g.w * 1.6, 1.0));
            return vec4<f32>(min(c, vec3<f32>(na)), na);
        }
        case 57u: { // tile: tiles x, y, mirror, phase x; phase y
            let u = xf / fw + p0.w / p0.x;
            let v = yf / fh + p1.x / p0.y;
            return sample_a_clamped(tile_wrap(u, p0.x, p0.z > 0.5) * fw, tile_wrap(v, p0.y, p0.z > 0.5) * fh);
        }
        case 58u: { // polar coordinates: amount, to polar, rotation
            let cxp = fw / 2.0;
            let cyp = fh / 2.0;
            let rmax = min(cxp, cyp);
            var s: vec2<f32>;
            if p0.y > 0.5 {
                let dx = xf - cxp;
                let dy = yf - cyp;
                let a = rem_e(atan2(dx, -dy) + p0.z, TAU) / TAU;
                let r = sqrt(dx * dx + dy * dy) / rmax;
                s = vec2<f32>(a * fw, (1.0 - r) * fh);
            } else {
                let a = xf / fw * TAU - p0.z;
                let r = (1.0 - yf / fh) * rmax;
                s = vec2<f32>(cxp + sin(a) * r, cyp - cos(a) * r);
            }
            let px = xf + (s.x - xf) * p0.x;
            let py = yf + (s.y - yf) * p0.x;
            if p0.y > 0.5 {
                return sample_a_clamped(rem_e(px, fw), py);
            }
            return sample_a(px, py);
        }
        case 59u: { // strobe (on): mode, strength; colour
            let p = textureLoad(prev, ip, 0);
            let m = i32(p0.x);
            if m == 1 {
                return p * (1.0 - p0.y);
            } else if m == 2 {
                return vec4<f32>(p.xyz + (p.w - p.xyz - p.xyz) * p0.y, p.w);
            }
            return vec4<f32>(p.xyz + (p1.xyz * p.w - p.xyz) * p0.y, p.w);
        }
        case 60u: { // dither: levels - 1, pixel size, noise, monochrome
            let ps = u32(p0.y);
            let bx = u32(x) / ps;
            let by = u32(y) / ps;
            let p = textureLoad(prev, vec2<i32>(i32(min(bx * ps + ps / 2u, u32(d.x - 1))), i32(min(by * ps + ps / 2u, u32(d.y - 1)))), 0);
            let a = p.w;
            if a <= 1e-6 {
                return vec4<f32>(0.0);
            }
            var c = straight(p);
            if p0.w > 0.5 {
                c = vec3<f32>(luma(c));
            }
            var th: f32;
            if p0.z > 0.5 {
                th = rand01(bx, by, 99u);
            } else {
                th = (bayer(by % 4u, bx % 4u) + 0.5) / 16.0;
            }
            th -= 0.5;
            let q = c * p0.x + th;
            return vec4<f32>(clamp(vec3<f32>(rnd(q.x), rnd(q.y), rnd(q.z)) / p0.x, vec3<f32>(0.0), vec3<f32>(1.0)) * a, a);
        }
        case 61u: { // shrink (Img::resized): scale x, y, area average
            if p0.z > 0.5 {
                let x0 = u32(f32(x) * p0.x);
                let x1 = clamp(u32(f32(x + 1) * p0.x), x0 + 1u, u32(d.x));
                let y0 = u32(f32(y) * p0.y);
                let y1 = clamp(u32(f32(y + 1) * p0.y), y0 + 1u, u32(d.y));
                var acc = vec4<f32>(0.0);
                for (var yy = y0; yy < y1; yy++) {
                    for (var xx = x0; xx < x1; xx++) {
                        acc += textureLoad(prev, vec2<i32>(i32(xx), i32(yy)), 0);
                    }
                }
                return acc / f32((x1 - x0) * (y1 - y0));
            }
            return sample_a_clamped(xf * p0.x, yf * p0.y);
        }
        case 62u: { // highlights above a threshold: threshold, keep colour; tint
            let p = textureLoad(prev, ip, 0);
            let a = p.w;
            if a <= 1e-5 {
                return vec4<f32>(0.0);
            }
            let s = p.xyz / a;
            let l = luma(s);
            var k = clamp((l - p0.x) / max(1.0 - p0.x, 0.02), 0.0, 1.0);
            k = k * k * a;
            var base = vec3<f32>(l);
            if p0.y > 0.5 {
                base = s;
            }
            return vec4<f32>(base * p1.xyz * k, k);
        }
        case 63u: { // add a (smaller) glow: amount, same size, scale x, y
            var p = textureLoad(prev, ip, 0);
            var g: vec4<f32>;
            if p0.y > 0.5 {
                g = textureLoad(src, ip, 0);
            } else {
                g = sample_b_clamped(xf * p0.z, yf * p0.w);
            }
            let add = g.xyz * p0.x;
            return vec4<f32>(p.xyz + add * (1.0 - min(p.xyz, vec3<f32>(1.0)) * 0.5), min(p.w + g.w * p0.x * 0.5, 1.0));
        }
        case 64u: { return film(x, y); }
        case 65u: { // diffusion: strength, highlights only, black lift, same size; scale; B = blurred
            let p = textureLoad(prev, ip, 0);
            let a = p.w;
            if a <= 1e-5 {
                return p;
            }
            var g: vec4<f32>;
            if p0.w > 0.5 {
                g = textureLoad(src, ip, 0);
            } else {
                g = sample_b_clamped(xf * p1.x, yf * p1.y);
            }
            let gs = g.xyz / max(g.w, 1e-5);
            let gl = luma(gs);
            let wgt = p0.x * ((1.0 - p0.y) + p0.y * spow(clamp((gl - 0.35) / 0.65, 0.0, 1.0), 1.5));
            let s = p.xyz / a;
            let scr = 1.0 - (1.0 - s) * (1.0 - gs * 0.85);
            let o = s + (scr - s) * wgt;
            return vec4<f32>(clamp(p0.z + o * (1.0 - p0.z), vec3<f32>(0.0), vec3<f32>(1.0)) * a, a);
        }
        case 66u: { // light rays (on the small highlights): centre, length
            var acc = vec4<f32>(0.0);
            var wsum = 0.0;
            for (var s = 0; s < 40; s++) {
                let k = f32(s) / 40.0;
                let sc = 1.0 - p0.z * k;
                let q = sample_a_clamped(p0.x + (xf - p0.x) * sc, p0.y + (yf - p0.y) * sc);
                let wgt = 1.0 - k * 0.85;
                acc += q * wgt;
                wsum += wgt;
            }
            return acc / wsum;
        }
        case 67u: { // star glints (on the small highlights): length, rays, rotation
            var acc = vec4<f32>(0.0);
            let rays = i32(p0.y);
            for (var i = 0; i < rays; i++) {
                let a = p0.z + PI * f32(i) / f32(rays);
                let dir = vec2<f32>(cos(a), sin(a));
                for (var s = 1; s <= 20; s++) {
                    let k = f32(s) / 20.0;
                    let wgt = (1.0 - k) * (1.0 - k) * 0.18;
                    acc += sample_a(xf - dir.x * p0.x * k, yf - dir.y * p0.x * k) * wgt;
                    acc += sample_a(xf + dir.x * p0.x * k, yf + dir.y * p0.x * k) * wgt;
                }
            }
            return acc;
        }
        case 68u: { // prism: spread, direction, colours; keep centre; weights in data
            let n = i32(p0.w);
            let r = min(sqrt((xf / fw - 0.5) * (xf / fw - 0.5) + (yf / fh - 0.5) * (yf / fh - 0.5)) * 2.0, 1.0);
            let s = p0.x * (p1.x + (1.0 - p1.x) * r);
            var acc = vec4<f32>(0.0);
            for (var i = 0; i < n; i++) {
                let off = (f32(i) / f32(n - 1) - 0.5) * s;
                let q = sample_a_clamped(xf + p0.y * off, yf + p0.z * off);
                acc = vec4<f32>(acc.xyz + q.xyz * fdata(u32(i)).xyz, acc.w + q.w / f32(n));
            }
            return acc;
        }
        case 69u: { // skin smoothing: amount, tolerance, skin only, glow; B = blurred
            let p = textureLoad(prev, ip, 0);
            let a = p.w;
            if a <= 1e-5 {
                return p;
            }
            let q = textureLoad(src, ip, 0);
            let s = p.xyz / a;
            let bs = q.xyz / max(q.w, 1e-5);
            let dd = luma(s) - luma(bs);
            let edge = exp(-(dd * dd) / (p0.y * p0.y));
            var skin = 1.0;
            if p0.z > 0.5 {
                skin = skin_weight(s);
            }
            let k = p0.x * edge * skin;
            var o = s + (bs - s) * k;
            o = o + (1.0 - o) * p0.w * 0.15 * skin;
            return vec4<f32>(clamp(o, vec3<f32>(0.0), vec3<f32>(1.0)) * a, a);
        }
        case 70u: { // oversaturate: the chroma (colour minus luma), premultiplied
            let p = textureLoad(prev, ip, 0);
            let a = p.w;
            if a <= 1e-6 {
                return vec4<f32>(0.0);
            }
            let s = p.xyz / a;
            return vec4<f32>((s - luma(s)) * a, a);
        }
        case 71u: { // oversaturate: amount, keep skin, hard clip; B = (blurred) chroma
            let p = textureLoad(prev, ip, 0);
            let a = p.w;
            if a <= 1e-6 {
                return p;
            }
            let c = textureLoad(src, ip, 0);
            let s = p.xyz / a;
            let yy = luma(s);
            let k = 1.0 + (p0.x - 1.0) * (1.0 - p0.y * skin_weight(s));
            var o = yy + c.xyz / max(c.w, 1e-6) * k;
            if p0.z > 0.5 {
                o = clamp(o, vec3<f32>(0.0), vec3<f32>(1.0));
            } else {
                o = vec3<f32>(soft_clip(o.x), soft_clip(o.y), soft_clip(o.z));
            }
            return vec4<f32>(o * a, a);
        }
        case 72u: { // lens defocus: into linear light, highlights boosted; bokeh
            let p = textureLoad(prev, ip, 0);
            let a = p.w;
            if a <= 1e-6 {
                return vec4<f32>(0.0);
            }
            let s = p.xyz / a;
            let t = clamp((luma(s) - 0.7) / 0.3, 0.0, 1.0);
            let boost = 1.0 + p0.x * 7.0 * t * t;
            return vec4<f32>(vec3<f32>(spow(s.x, 2.2), spow(s.y, 2.2), spow(s.z, 2.2)) * boost * a, a);
        }
        case 73u: { // lens defocus: iris-shaped gather; taps, fringe, scale, total
            let n = u32(p0.x);
            let mx = vec2<f32>(fw - 1.0, fh - 1.0);
            var acc = vec4<f32>(0.0);
            for (var i = 0u; i < n; i++) {
                let t = fdata(i);
                let g = textureLoad(prev, vec2<i32>(clamp(vec2<f32>(rnd(f32(x) + t.x), rnd(f32(y) + t.y)), vec2<f32>(0.0), mx)), 0);
                acc = vec4<f32>(acc.x, acc.y + g.y * t.z, acc.z, acc.w + g.w * t.z);
                if p0.y > 0.0 {
                    let r = textureLoad(prev, vec2<i32>(clamp(vec2<f32>(rnd(f32(x) + t.x * p0.z), rnd(f32(y) + t.y * p0.z)), vec2<f32>(0.0), mx)), 0);
                    let b = textureLoad(prev, vec2<i32>(clamp(vec2<f32>(rnd(f32(x) + t.x / p0.z), rnd(f32(y) + t.y / p0.z)), vec2<f32>(0.0), mx)), 0);
                    acc.x += r.x * t.z;
                    acc.z += b.z * t.z;
                } else {
                    acc.x += g.x * t.z;
                    acc.z += g.z * t.z;
                }
            }
            let a = acc.w / p0.w;
            if a <= 1e-6 {
                return vec4<f32>(0.0);
            }
            let c = acc.xyz / p0.w / a;
            let o = vec3<f32>(min(spow(max(c.x, 0.0), 1.0 / 2.2), 1.0), min(spow(max(c.y, 0.0), 1.0 / 2.2), 1.0), min(spow(max(c.z, 0.0), 1.0 / 2.2), 1.0));
            return vec4<f32>(o * a, a);
        }
        case 74u: { // lens defocus: back to full size, sharp centre; sharp, same size; scale
            var p = textureLoad(prev, ip, 0);
            var b: vec4<f32>;
            if p0.y > 0.5 {
                b = textureLoad(src, ip, 0);
            } else {
                b = sample_b_clamped(xf * p0.z, yf * p0.w);
            }
            var k = 1.0;
            if p0.x > 0.0 {
                let dx = xf / fw * 2.0 - 1.0;
                let dy = yf / fh * 2.0 - 1.0;
                let t = clamp((sqrt(dx * dx + dy * dy) - p0.x) / 0.35, 0.0, 1.0);
                k = t * t * (3.0 - 2.0 * t);
            }
            return p + (b - p) * k;
        }
        case 75u: { // guided filter: the squares
            let p = textureLoad(prev, ip, 0);
            return vec4<f32>(p.xyz * p.xyz, p.w);
        }
        case 76u: { // guided filter: a = var / (var + eps); A = mean, B = mean of squares
            let m = textureLoad(prev, ip, 0).xyz;
            let v = max(textureLoad(src, ip, 0).xyz - m * m, vec3<f32>(0.0));
            return vec4<f32>(v / (v + p0.x), 1.0);
        }
        case 77u: { // guided filter: b = (1 - a) mean; A = a, B = mean
            return vec4<f32>((1.0 - textureLoad(prev, ip, 0).xyz) * textureLoad(src, ip, 0).xyz, 1.0);
        }
        case 78u: { // guided filter: a * I; A = image, B = mean a
            let p = textureLoad(prev, ip, 0);
            return vec4<f32>(textureLoad(src, ip, 0).xyz * p.xyz, p.w);
        }
        case 79u: { // guided filter: + mean b, clamped to alpha
            let p = textureLoad(prev, ip, 0);
            return vec4<f32>(clamp(p.xyz + textureLoad(src, ip, 0).xyz, vec3<f32>(0.0), vec3<f32>(max(p.w, 1e-6))), p.w);
        }
        case 80u: { // luma of the premultiplied colour
            let l = luma(textureLoad(prev, ip, 0).xyz);
            return vec4<f32>(l, l, l, 1.0);
        }
        case 81u: { // ink: both blurs and their difference
            let a = textureLoad(prev, ip, 0).x;
            let b = textureLoad(src, ip, 0).x;
            return vec4<f32>(a, b, abs(a - b), 1.0);
        }
        case 82u: { // ink amount: sensitivity, amount; A = blurs, B = blurred local contrast
            let ab = textureLoad(prev, ip, 0);
            let c = textureLoad(src, ip, 0).z;
            let e = (ab.y - ab.x) / (c * 1.5 + 0.035);
            let k = clamp((e * 0.06 - p0.x) / (p0.x + 0.006), 0.0, 1.0) * clamp(p0.y, 0.2, 1.0);
            return vec4<f32>(k, k, k, 1.0);
        }
        case 83u: { return comic(x, y); }
        case 84u: { return manga(x, y); }
        case 85u: { return cel(x, y); }
        case 86u: { return speed_lines(x, y); }
        case 87u: { return panel(x, y); }
        case 88u: { return glass(x, y); }
        case 89u: { return mist(x, y); }
        case 90u: { return fog(x, y); }
        case 91u: { return p0; } // node graph: solid colour
        case 92u: { // node graph: gradient from p0 to p1; sin, cos, radial, aspect
            let u = xf / fw - 0.5;
            let v = yf / fh - 0.5;
            var k: f32;
            if p2.z > 0.5 {
                k = clamp(sqrt(u * u * p2.w * p2.w + v * v) * 1.4, 0.0, 1.0);
            } else {
                k = clamp((u * p2.y + v * p2.x) + 0.5, 0.0, 1.0);
            }
            return p0 + (p1 - p0) * k;
        }
        case 93u: { // node graph: matte (alpha, inverted alpha, luma, inverted luma)
            let q = textureLoad(src, ip, 0);
            var v = q.w;
            let k = u32(p0.x);
            if k == 1u {
                v = 1.0 - q.w;
            } else if k == 2u {
                v = luma(q.xyz);
            } else if k == 3u {
                v = 1.0 - luma(q.xyz);
            }
            return textureLoad(prev, ip, 0) * clamp(v, 0.0, 1.0);
        }
        case 95u: { // custom transition: a shot moved; scale, sin, cos, opacity; offset
            let dx = (xf - fw / 2.0 - p1.x) / p0.x;
            let dy = (yf - fh / 2.0 - p1.y) / p0.x;
            return sample_a(dx * p0.z - dy * p0.y + fw / 2.0, dx * p0.y + dy * p0.z + fh / 2.0) * p0.w;
        }
        case 96u: { return custom_reveal(x, y); }
        case 97u: { // custom transition: flash; amount; colour
            let q = textureLoad(prev, ip, 0);
            return vec4<f32>(q.xyz + (p1.xyz - q.xyz) * p0.x, q.w + (1.0 - q.w) * p0.x);
        }
        case 94u: { // node graph: transform; move, scale; sin, cos, opacity
            let px = xf - fw / 2.0 - p0.x;
            let py = yf - fh / 2.0 - p0.y;
            let sx = (px * p1.y + py * p1.x) / p0.z + fw / 2.0;
            let sy = (-px * p1.x + py * p1.y) / p0.z + fh / 2.0;
            return sample_a(sx, sy) * p1.z;
        }
        default: {
            return textureLoad(prev, ip, 0);
        }
    }
}

fn gl(x: i32, y: i32) -> f32 {
    return gray(load_a(x, y));
}

fn tile_wrap(u: f32, n: f32, mirror: bool) -> f32 {
    let s = u * n;
    let cell = floor(s);
    let f = s - cell;
    if mirror && rem_e(cell, 2.0) == 1.0 {
        return 1.0 - f;
    }
    return f;
}

fn bayer(r: u32, c: u32) -> f32 {
    var rows = array<vec4<f32>, 4>(vec4<f32>(0.0, 8.0, 2.0, 10.0), vec4<f32>(12.0, 4.0, 14.0, 6.0), vec4<f32>(3.0, 11.0, 1.0, 9.0), vec4<f32>(15.0, 7.0, 13.0, 5.0));
    return rows[r][c];
}

// effects.rs old_film, after the gate-weave blur: A = the softened frame.
// p0: amount, look, grain, vignette; p1: weave x, y, gain, gradient x;
// p2: gradient y, grain seed, black lift, scale; p3: lines; data: lines.
fn old_film(x: i32, y: i32) -> vec4<f32> {
    let p0 = layer.p0;
    let p1 = layer.p1;
    let p2 = layer.p2;
    let amt = p0.x;
    let d = dims_a();
    let fw = f32(d.x);
    let fh = f32(d.y);
    let s = sample_a_clamped(f32(x) + 0.5 - p1.x, f32(y) + 0.5 - p1.y);
    let a = s.w;
    if a <= 1e-6 {
        return vec4<f32>(0.0);
    }
    var c = s.xyz / a;
    let look = u32(p0.y);
    if look == 1u {
        let l = luma(c);
        c = vec3<f32>(l, l, l * 0.98);
    } else if look == 2u {
        let l = luma(c);
        c = l + (c - l) * (1.0 - 0.45 * amt);
        c.x += 0.05 * amt * (1.0 - c.x);
        c.y -= 0.015 * amt;
        c.z -= 0.06 * amt * c.z;
    } else {
        c = sepia3(c, amt * 0.9);
    }
    let nx = (f32(x) + 0.5) / fw * 2.0 - 1.0;
    let ny = (f32(y) + 0.5) / fh * 2.0 - 1.0;
    let lift = p2.z;
    c = lift + (1.0 - lift - 0.04 * amt) * clamp((c - 0.5) * (1.0 + 0.25 * amt) + 0.5, vec3<f32>(0.0), vec3<f32>(1.0));
    let l = luma(c);
    let gseed = bitcast<u32>(p2.y);
    let sc = p2.w;
    let fine = rand01(u32(x) ^ gseed, u32(y), gseed) - 0.5;
    let clump = rand01(u32(f32(x) / (2.5 * sc)), u32(f32(y) / (2.5 * sc)), gseed ^ 0x55u) - 0.5;
    let g = (fine * 0.5 + clump * 0.8) * 0.22 * p0.z * (0.35 + 1.3 * l * (1.0 - l));
    let edge = sqrt(nx * nx * 0.9 + ny * ny) + drift(nx * 3.0 + ny * 2.0 + 10.0, 17u) * 0.08;
    let vig = 1.0 - spow(max(edge - 0.55, 0.0) / 0.9, 1.6) * 0.9 * p0.w;
    var k = p1.z * (1.0 + p1.w * nx + p2.x * ny) * max(vig, 0.0);
    var add = g;
    let n = u32(layer.p3.x);
    for (var i = 0u; i < n; i++) {
        let ln = fdata(i * 2u);
        let dd = abs(f32(x) + 0.5 - ln.x);
        if dd < ln.y * 2.0 {
            let seg = rand01(bitcast<u32>(fdata(i * 2u + 1u).x), u32(f32(y) / (40.0 * sc)), 3u);
            if seg > 0.18 {
                let m = (1.0 - dd / (ln.y * 2.0)) * (1.0 - dd / (ln.y * 2.0)) * ln.z;
                if ln.w > 0.5 {
                    add += m * 0.8;
                } else {
                    k *= 1.0 - m * 0.8;
                }
            }
        }
    }
    c = clamp(c * k + add, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(c * a, a);
}

// effects_extra.rs Halftone: cell, colour, base angle, paper tone
fn ht_amount(s: vec4<f32>, ink: u32, color: bool) -> f32 {
    let a = s.w;
    if a <= 1e-6 {
        return 0.0;
    }
    let c = s.xyz / a;
    if !color {
        return 1.0 - luma(c);
    }
    let k = 1.0 - max(max(c.x, c.y), c.z);
    let kk = k * 0.8;
    let den = max(1.0 - kk, 1e-3);
    switch ink {
        case 0u: { return clamp((1.0 - c.x - kk) / den, 0.0, 1.0); }
        case 1u: { return clamp((1.0 - c.y - kk) / den, 0.0, 1.0); }
        case 2u: { return clamp((1.0 - c.z - kk) / den, 0.0, 1.0); }
        default: { return kk; }
    }
}

fn halftone(x: i32, y: i32) -> vec4<f32> {
    let p0 = layer.p0;
    let a = textureLoad(prev, vec2<i32>(x, y), 0).w;
    if a <= 1e-6 {
        return textureLoad(prev, vec2<i32>(x, y), 0);
    }
    let cell = p0.x;
    let color = p0.y > 0.5;
    let pt = p0.w;
    var out = vec3<f32>(1.0 - 0.03 * pt, 1.0 - 0.05 * pt, 1.0 - 0.11 * pt);
    let fx = f32(x) + 0.5;
    let fy = f32(y) + 0.5;
    var n = 1u;
    if color {
        n = 4u;
    }
    for (var si = 0u; si < n; si++) {
        var ang = 45.0;
        var ink = 3u;
        if color {
            let angs = vec4<f32>(15.0, 75.0, 0.0, 45.0);
            ang = angs[si];
            ink = si;
        }
        let th = radians(ang) + p0.z;
        let sn = sin(th);
        let cs = cos(th);
        let u = fx * cs + fy * sn;
        let vv = -fx * sn + fy * cs;
        let cu = (floor(u / cell) + 0.5) * cell;
        let cv = (floor(vv / cell) + 0.5) * cell;
        var cover = 0.0;
        for (var k = 0; k < 5; k++) {
            var o = vec2<f32>(0.0);
            if k == 1 { o = vec2<f32>(cell, 0.0); }
            if k == 2 { o = vec2<f32>(-cell, 0.0); }
            if k == 3 { o = vec2<f32>(0.0, cell); }
            if k == 4 { o = vec2<f32>(0.0, -cell); }
            let pu = cu + o.x;
            let pv = cv + o.y;
            let s = sample_a_clamped(pu * cs - pv * sn, pu * sn + pv * cs);
            let val = ht_amount(s, ink, color);
            let r = cell * 0.5642 * sqrt(val) * (1.0 + 0.26 * val * val * val * val);
            let dd = sqrt((u - pu) * (u - pu) + (vv - pv) * (vv - pv));
            cover = max(cover, clamp(r - dd + 0.5, 0.0, 1.0));
        }
        var ic = vec3<f32>(0.1, 0.1, 0.12);
        if ink == 0u { ic = vec3<f32>(0.0, 0.62, 0.93); }
        if ink == 1u { ic = vec3<f32>(0.93, 0.0, 0.55); }
        if ink == 2u { ic = vec3<f32>(1.0, 0.93, 0.0); }
        out *= 1.0 - cover * (1.0 - ic);
    }
    return vec4<f32>(out * a, a);
}

// effects_extra.rs LensFlare: light x, y, intensity, streak; colour
fn lens_flare(x: i32, y: i32) -> vec4<f32> {
    let p0 = layer.p0;
    let col = layer.p1.xyz;
    let o = textureLoad(prev, vec2<i32>(x, y), 0);
    if o.w <= 0.0 {
        return o;
    }
    let d2 = vec2<f32>(dims_a());
    let fw = d2.x;
    let fh = d2.y;
    let xf = f32(x) + 0.5;
    let yf = f32(y) + 0.5;
    let lx = p0.x;
    let ly = p0.y;
    let diag = sqrt(fw * fw + fh * fh);
    let dd = sqrt((xf - lx) * (xf - lx) + (yf - ly) * (yf - ly)) / diag;
    let core = pow(0.02 / (dd + 0.02), 2.0) * 1.2 + pow(0.15 / (dd + 0.15), 3.0) * 0.3;
    var add = core * col;
    let sd = 1.0 / (abs(yf - ly) / diag * 60.0 + 1.0) * (1.0 - min(abs(xf - lx) / (fw * 0.6), 1.0));
    add += sd * p0.w * 0.6 * col;
    for (var i = 0; i < 5; i++) {
        var pos = 0.4;
        var size = 0.05;
        var gc = vec3<f32>(0.6, 0.8, 1.0);
        if i == 1 { pos = 0.7; size = 0.025; gc = vec3<f32>(1.0, 0.6, 0.3); }
        if i == 2 { pos = 1.1; size = 0.07; gc = vec3<f32>(0.5, 1.0, 0.6); }
        if i == 3 { pos = 1.4; size = 0.035; gc = vec3<f32>(0.9, 0.5, 1.0); }
        if i == 4 { pos = 1.8; size = 0.1; gc = vec3<f32>(0.6, 0.7, 1.0); }
        let gx = lx + (fw / 2.0 - lx) * pos;
        let gy = ly + (fh / 2.0 - ly) * pos;
        let gd = sqrt((xf - gx) * (xf - gx) + (yf - gy) * (yf - gy)) / diag;
        if gd < size {
            add += (1.0 - gd / size) * (1.0 - gd / size) * 0.22 * gc;
        }
    }
    return vec4<f32>(min(o.xyz + add * p0.z * o.w, vec3<f32>(o.w)), o.w);
}

// effects_pro.rs FilmEmulation after the halation glow.
// p0: strength, exposure, grain, grain size; p1: grain seed, grid w, grid h;
// data: gamma + contrast, gain + saturation, lift + fade, shadow tint + mono,
// highlight tint + colour grain.
fn s_curve(x0: f32, contrast: f32) -> f32 {
    var x = clamp(x0, 0.0, 1.2);
    if x > 0.8 {
        x = 0.8 + (x - 0.8) / (1.0 + (x - 0.8) * 2.5);
    }
    let c = max(contrast, 0.05);
    var y: f32;
    if x < 0.5 {
        y = 0.5 * spow(2.0 * x, c);
    } else {
        y = 1.0 - 0.5 * spow(max(2.0 * (1.0 - x), 0.0), c);
    }
    return clamp(y, 0.0, 1.0);
}

fn grain_at(xx: u32, yy: u32, seed: u32, gw: u32, gh: u32) -> vec3<f32> {
    let gx = min(xx, gw - 1u);
    let gy = min(yy, gh - 1u);
    return vec3<f32>(rand01(gx, gy, seed) - 0.5, rand01(gx, gy, seed ^ 0x9e37u) - 0.5, rand01(gx, gy, seed ^ 0x7f4au) - 0.5);
}

fn film(x: i32, y: i32) -> vec4<f32> {
    let p0 = layer.p0;
    let p1 = layer.p1;
    let o = textureLoad(prev, vec2<i32>(x, y), 0);
    let a = o.w;
    if a <= 1e-6 {
        return o;
    }
    let gamma = fdata(0u);
    let gain = fdata(1u);
    let lift = fdata(2u);
    let sh = fdata(3u);
    let hi = fdata(4u);
    var v = o.xyz / a * exp2(p0.y);
    if sh.w > 0.5 {
        let l = v.x * 0.33 + v.y * 0.55 + v.z * 0.12;
        v = vec3<f32>(l);
    }
    v = vec3<f32>(
        max(spow(max(s_curve(v.x, gamma.w), 0.0), gamma.x) * gain.x + lift.x, 0.0),
        max(spow(max(s_curve(v.y, gamma.w), 0.0), gamma.y) * gain.y + lift.y, 0.0),
        max(spow(max(s_curve(v.z, gamma.w), 0.0), gamma.z) * gain.z + lift.z, 0.0),
    );
    let l = luma(v);
    v = l + (v - l) * gain.w;
    let shw = (1.0 - l) * (1.0 - l);
    let hiw = l * l;
    v = v + sh.xyz * shw + hi.xyz * hiw;
    v = lift.w + v * (1.0 - lift.w);
    // film colour (clamped, as map_straight does), then mixed by strength
    var p = clamp(v, vec3<f32>(0.0), vec3<f32>(1.0)) * a;
    p = o.xyz + (p - o.xyz) * p0.x;
    if p0.z > 0.0 {
        var c = p / a;
        let s = max(p0.w, 0.5);
        let fx = f32(x) / s;
        let fy = f32(y) / s;
        let x0 = u32(floor(fx));
        let y0 = u32(floor(fy));
        let tx = fx - f32(x0);
        let ty = fy - f32(y0);
        let seed = bitcast<u32>(p1.x);
        let gw = u32(p1.y);
        let gh = u32(p1.z);
        let ga = grain_at(x0, y0, seed, gw, gh);
        let gb = grain_at(x0 + 1u, y0, seed, gw, gh);
        let gc = grain_at(x0, y0 + 1u, seed, gw, gh);
        let gd = grain_at(x0 + 1u, y0 + 1u, seed, gw, gh);
        let top = ga + (gb - ga) * tx;
        let bot = gc + (gd - gc) * tx;
        let n = top + (bot - top) * ty;
        let lc = luma(c);
        let amt = p0.z * 0.22 * (0.25 + 3.0 * lc * (1.0 - lc));
        let g = n.x + (n - n.x) * hi.w;
        c = clamp(c + g * amt, vec3<f32>(0.0), vec3<f32>(1.0));
        p = c * a;
    }
    return vec4<f32>(p, a);
}

// effects_comic.rs dot screen
fn comic_dot(x: f32, y: f32, cell: f32, angle: f32, cov: f32) -> f32 {
    if cov <= 0.0 {
        return 0.0;
    }
    let s = sin(angle);
    let c = cos(angle);
    let u = (x * c + y * s) / cell;
    let v = (-x * s + y * c) / cell;
    let fu = u - rnd(u);
    let fv = v - rnd(v);
    let dd = sqrt(fu * fu + fv * fv) * cell;
    let r = cell * 0.5642 * sqrt(min(cov, 1.3));
    return clamp(r - dd + 0.5, 0.0, 1.0);
}

fn comic_line(u: f32, cell: f32, cov: f32) -> f32 {
    let f = rem_e(u / cell, 1.0);
    let dd = abs(f - 0.5) * cell;
    return clamp(clamp(cov, 0.0, 1.0) * cell * 0.5 - dd + 0.5, 0.0, 1.0);
}

fn ink_at(x: i32, y: i32) -> f32 {
    if layer.p1.z > 0.5 {
        return textureLoad(src, vec2<i32>(x, y), 0).x;
    }
    return 0.0;
}

// A = flattened picture, B = ink. p0: style, levels, dots, cell; p1: saturation, shift, has ink
fn comic(x: i32, y: i32) -> vec4<f32> {
    let p0 = layer.p0;
    let p1 = layer.p1;
    let p = textureLoad(prev, vec2<i32>(x, y), 0);
    let a = p.w;
    if a <= 0.0 {
        return p;
    }
    let style = u32(p0.x);
    let levels = p0.y;
    let dots = p0.z;
    var paper = vec3<f32>(1.0, 0.99, 0.96);
    if style == 1u {
        paper = vec3<f32>(0.93, 0.88, 0.74);
    }
    let sat = p1.x;
    let cell = p0.w;
    let w = dims_a().x;
    let c = p.xyz / a;
    let hsl = rgb_to_hsl(c);
    let lq = clamp((floor(hsl.z * levels) + 0.5) / levels, 0.0, 1.0);
    var col = hsl_to_rgb(hsl.x, min(hsl.y * sat, 1.0), max(lq, 0.12));
    if style == 1u {
        let xx = i32(clamp(rnd(f32(x) + p1.y), 0.0, f32(w) - 1.0));
        let cr = textureLoad(prev, vec2<i32>(xx, y), 0).xyz / a;
        let h2 = rgb_to_hsl(cr);
        let r2 = hsl_to_rgb(h2.x, min(h2.y * sat, 1.0), max((floor(h2.z * levels) + 0.5) / levels, 0.12));
        col = vec3<f32>(r2.x * 0.85 + paper.x * 0.15, col.y * 0.85 + paper.y * 0.15, col.z * 0.82 + paper.z * 0.18);
    }
    var out = col;
    if dots > 0.0 {
        let tone = clamp(1.0 - hsl.z, 0.0, 1.0);
        let cov = max(tone * 1.15 - 0.15, 0.0) * dots;
        let k = comic_dot(f32(x), f32(y), cell, 0.785, cov);
        let light = col * 0.55 + paper * 0.45;
        let dark = col * 0.62;
        let dotted = light + (dark - light) * k;
        out = out + (dotted - out) * min(dots, 1.0);
    }
    let ik = ink_at(x, y);
    var inkc = 0.03;
    if style == 1u {
        inkc = 0.12;
    }
    return vec4<f32>(clamp(out * (1.0 - ik) + inkc * ik, vec3<f32>(0.0), vec3<f32>(1.0)) * a, a);
}

// p0: tone, black, white, cell; p1.z: has ink
fn manga(x: i32, y: i32) -> vec4<f32> {
    let p0 = layer.p0;
    let p = textureLoad(prev, vec2<i32>(x, y), 0);
    let a = p.w;
    if a <= 0.0 {
        return p;
    }
    let l = luma(p.xyz / a);
    let xf = f32(x);
    let yf = f32(y);
    let black = p0.y;
    let white = p0.z;
    let cell = p0.w;
    var v: f32;
    if l < black {
        v = 0.04;
    } else if l > white {
        v = 1.0;
    } else {
        let t = 1.0 - (l - black) / (white - black);
        let cov = 0.08 + t * 0.75;
        var k: f32;
        let tone = u32(p0.x);
        if tone == 1u {
            k = comic_line(yf * 0.7071 + xf * 0.7071, cell, cov);
        } else if tone == 2u {
            var xh = 0.0;
            if t > 0.45 {
                xh = comic_line(yf * 0.7071 - xf * 0.7071, cell, (t - 0.45) * 1.2);
            }
            k = max(comic_line(yf * 0.7071 + xf * 0.7071, cell, cov * 0.6), xh);
        } else {
            k = comic_dot(xf, yf, cell, 0.785, cov);
        }
        v = 1.0 - k * 0.96;
    }
    let ik = ink_at(x, y);
    v = v * (1.0 - ik) + 0.03 * ik;
    return vec4<f32>(v * a, v * a, v * a, a);
}

// p0: shades, softness, saturation; p1.z: has ink
fn cel(x: i32, y: i32) -> vec4<f32> {
    let p0 = layer.p0;
    let p = textureLoad(prev, vec2<i32>(x, y), 0);
    let a = p.w;
    if a <= 0.0 {
        return p;
    }
    let n = p0.x;
    let soft = p0.y;
    let hsl = rgb_to_hsl(p.xyz / a);
    let f = hsl.z * n;
    let band = floor(f);
    let frac = f - band;
    let stp = clamp((frac - (1.0 - soft)) / soft, 0.0, 1.0);
    let lq = clamp((band + stp) / max(n - 1.0, 1.0), 0.0, 1.0) * 0.86 + 0.08;
    let c = hsl_to_rgb(hsl.x, min(hsl.y * p0.z, 1.0), lq);
    let ik = ink_at(x, y);
    return vec4<f32>(clamp(c * (1.0 - ik) + 0.04 * ik, vec3<f32>(0.0), vec3<f32>(1.0)) * a, a);
}

// p0: centre x, y, clear radius, count; p1: half diagonal, opacity; p2: colour; data: lines
fn speed_lines(x: i32, y: i32) -> vec4<f32> {
    let p0 = layer.p0;
    let p1 = layer.p1;
    let p = textureLoad(prev, vec2<i32>(x, y), 0);
    let dx = f32(x) + 0.5 - p0.x;
    let dy = f32(y) + 0.5 - p0.y;
    let r = sqrt(dx * dx + dy * dy);
    let rn = r / p1.x;
    if rn < p0.z * 0.8 {
        return p;
    }
    let count = i32(p0.w);
    let ang = rem_e(atan2(dy, dx), TAU);
    let fi = ang / TAU * f32(count);
    var cov = 0.0;
    for (var j = -1; j <= 1; j++) {
        let k = i32(floor(fi)) + j;
        let ln = fdata(u32(((k % count) + count) % count));
        if rn < ln.y {
            continue;
        }
        var da = abs(ang - ln.x);
        if da > PI {
            da = TAU - da;
        }
        let grow = clamp((rn - ln.y) / max(1.0 - ln.y, 0.05), 0.0, 1.0);
        let half = ln.z * 0.5 * (0.15 + grow * 1.6);
        let dd = da * r;
        cov = max(cov, clamp(half - dd + 0.5, 0.0, 1.0) * clamp((rn - ln.y) / 0.04, 0.0, 1.0));
    }
    let k = cov * p1.y;
    if k > 0.0 {
        return p * (1.0 - k) + layer.p2 * k;
    }
    return p;
}

// p0: picture centre (source), panel centre; p1: scale, border, empty; p2: border colour; data: quad
fn panel(x: i32, y: i32) -> vec4<f32> {
    let p0 = layer.p0;
    let p1 = layer.p1;
    if p1.z > 0.5 {
        return vec4<f32>(0.0);
    }
    let xf = f32(x) + 0.5;
    let yf = f32(y) + 0.5;
    var q = array<vec2<f32>, 4>(fdata(0u).xy, fdata(0u).zw, fdata(1u).xy, fdata(1u).zw);
    var dd = 3.4e38;
    var inside = true;
    for (var i = 0; i < 4; i++) {
        let a = q[i];
        let b = q[(i + 1) % 4];
        let e = b - a;
        let v = vec2<f32>(xf, yf) - a;
        let t = clamp(dot(v, e) / dot(e, e), 0.0, 1.0);
        let w = v - e * t;
        dd = min(dd, sqrt(w.x * w.x + w.y * w.y));
        if e.x * v.y - e.y * v.x < 0.0 {
            inside = false;
        }
    }
    if inside {
        dd = -dd;
    }
    let border = p1.y;
    if dd > border + 1.0 {
        return vec4<f32>(0.0);
    }
    let inner = clamp(-dd - border * 0.5 + 0.5, 0.0, 1.0);
    var pic = vec4<f32>(0.0);
    if inner > 0.0 {
        pic = sample_a(p0.x + (xf - p0.z) * p1.x - 0.5, p0.y + (yf - p0.w) * p1.x - 0.5);
    }
    var bk = 0.0;
    if border > 0.0 {
        bk = clamp(border * 0.5 - abs(dd) + 0.5, 0.0, 1.0);
    }
    return pic * inner * (1.0 - bk) + layer.p2 * bk;
}

// ------------------------------------------------------------------ weather

// effects_weather.rs hash: 0..1
fn whash(a: i32, b: i32, c: i32) -> f32 {
    var h = (bitcast<u32>(a) * 0x8da6b343u) ^ (bitcast<u32>(b) * 0xd8163841u) ^ (bitcast<u32>(c) * 0xcb1ab31fu);
    h = h ^ (h >> 15u);
    h = h * 0x2c1b3c6du;
    h = h ^ (h >> 12u);
    h = h * 0x297a2d39u;
    h = h ^ (h >> 15u);
    return f32(h >> 8u) / 16777216.0;
}

fn wsmooth(t: f32) -> f32 {
    return t * t * (3.0 - 2.0 * t);
}

fn wsmoothstep(a: f32, b: f32, x: f32) -> f32 {
    return wsmooth(clamp((x - a) / (b - a), 0.0, 1.0));
}

fn vnoise(x: f32, y: f32, seed: i32) -> f32 {
    let x0 = floor(x);
    let y0 = floor(y);
    let tx = wsmooth(x - x0);
    let ty = wsmooth(y - y0);
    let xi = i32(x0);
    let yi = i32(y0);
    let a = whash(xi, yi, seed);
    let b = whash(xi + 1, yi, seed);
    let c = whash(xi, yi + 1, seed);
    let d = whash(xi + 1, yi + 1, seed);
    let top = a + (b - a) * tx;
    let bot = c + (d - c) * tx;
    return top + (bot - top) * ty;
}

fn fbm(x: f32, y: f32, seed: i32) -> f32 {
    var sum = 0.0;
    var amp = 0.5;
    var f = 1.0;
    var norm = 0.0;
    for (var o = 0; o < 4; o++) {
        sum += vnoise(x * f, y * f, seed + o * 31) * amp;
        norm += amp;
        amp *= 0.5;
        f *= 2.03;
    }
    return sum / norm;
}

// mix a premultiplied pixel towards a straight colour, keeping its alpha
fn wtint(p: vec4<f32>, col: vec4<f32>, a0: f32) -> vec4<f32> {
    let a = a0 * col.w;
    return vec4<f32>(p.xyz * (1.0 - a) + col.xyz * p.w * a, p.w);
}

// the coarse grid of Field (every 4 pixels, read back bilinearly)
fn field_xy(x: f32, y: f32, gw: f32, gh: f32) -> vec4<f32> {
    let fx = x / 4.0;
    let fy = y / 4.0;
    let x0 = min(floor(fx), gw - 2.0);
    let y0 = min(floor(fy), gh - 2.0);
    return vec4<f32>(x0, y0, clamp(fx - x0, 0.0, 1.0), clamp(fy - y0, 0.0, 1.0));
}

// p0: density, height, size, drift offset; p1: lo, hi, grid w, grid h; p2: colour
fn mist_at(x: f32, y: f32) -> f32 {
    let p0 = layer.p0;
    let p1 = layer.p1;
    let hf = f32(dims_a().y);
    let size = p0.z;
    let dx = p0.w;
    let height = p0.y;
    let n1 = fbm((x + dx) / size, y / (size * 0.4), 7);
    let n2 = fbm((x - dx * 1.7) / (size * 0.55) + 17.0, y / (size * 0.25) + 5.0, 19);
    let wisps = wsmoothstep(p1.x, p1.y, n1 * 0.6 + n2 * 0.4);
    let m = wsmooth(clamp(((y / hf) - (1.0 - height)) / (height * 0.7), 0.0, 1.0));
    return min(p0.x * m * (0.4 + 0.6 * wisps), 0.92);
}

fn mist(x: i32, y: i32) -> vec4<f32> {
    let g = field_xy(f32(x), f32(y), layer.p1.z, layer.p1.w);
    let a00 = mist_at(g.x * 4.0, g.y * 4.0);
    let a10 = mist_at((g.x + 1.0) * 4.0, g.y * 4.0);
    let a01 = mist_at(g.x * 4.0, (g.y + 1.0) * 4.0);
    let a11 = mist_at((g.x + 1.0) * 4.0, (g.y + 1.0) * 4.0);
    let top = a00 + (a10 - a00) * g.z;
    let bot = a01 + (a11 - a01) * g.z;
    let a = top + (bot - top) * g.w;
    var p = textureLoad(prev, vec2<i32>(x, y), 0);
    if a > 0.0 {
        p = vec4<f32>(p.xyz + (p.w - p.xyz) * a * 0.12, p.w);
        p = wtint(p, layer.p2, a);
    }
    return p;
}

// p0: density, depth, patches, size; p1: drift offset, glow, time, drift; p2: colour; p3: grid w, h, bloom
fn fog_at(x: f32, y: f32) -> f32 {
    let p0 = layer.p0;
    let p1 = layer.p1;
    let hf = f32(dims_a().y);
    let far = spow(clamp(1.0 - y / hf, 0.0, 1.0), 0.8);
    let base = (1.0 - p0.y) + p0.y * (0.25 + 0.75 * far);
    let n = fbm((x + p1.x) / p0.w, y / (p0.w * 0.6) + p1.z * p1.w * 0.02, 41);
    let pt = 1.0 - p0.z + p0.z * (0.35 + 1.3 * n);
    return clamp(p0.x * base * pt, 0.0, 0.97);
}

fn fog(x: i32, y: i32) -> vec4<f32> {
    let p3 = layer.p3;
    let g = field_xy(f32(x), f32(y), p3.x, p3.y);
    let a00 = fog_at(g.x * 4.0, g.y * 4.0);
    let a10 = fog_at((g.x + 1.0) * 4.0, g.y * 4.0);
    let a01 = fog_at(g.x * 4.0, (g.y + 1.0) * 4.0);
    let a11 = fog_at((g.x + 1.0) * 4.0, (g.y + 1.0) * 4.0);
    let top = a00 + (a10 - a00) * g.z;
    let bot = a01 + (a11 - a01) * g.z;
    let a = top + (bot - top) * g.w;
    var p = textureLoad(prev, vec2<i32>(x, y), 0);
    if p3.z > 0.5 {
        let q = textureLoad(src, vec2<i32>(x, y), 0);
        let k = a * layer.p1.y * (0.35 + 0.65 * clamp(luma(q.xyz), 0.0, 1.0));
        p = p * (1.0 - k) + q * k;
    }
    return wtint(p, layer.p2, a);
}

struct Hit {
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    dx: f32,
    dy: f32,
    depth: f32,
    alpha: f32,
    lens: f32,
    rim: f32,
};

var<private> g_best: Hit;
var<private> g_has: bool;

fn consider(h: Hit) {
    if !g_has || h.depth > g_best.depth {
        g_best = h;
        g_has = true;
    }
}

fn consider_ellipse(xf: f32, yf: f32, cx: f32, cy: f32, rx: f32, ry: f32, alpha: f32) {
    let dx = (xf - cx) / rx;
    let dy = (yf - cy) / ry;
    let d2 = dx * dx + dy * dy;
    if d2 >= 1.0 {
        return;
    }
    consider(Hit(cx, cy, rx, ry, dx, dy, 1.0 - sqrt(d2), alpha, 2.6, 0.6));
}

// x of a trickle's path at height y: x0, size, wobble, sway
fn trickle_x(y: f32, x0: f32, size: f32, wob: f32, sway: f32) -> f32 {
    return x0 + (sin(y / (size * 3.0) + wob) * size * 0.5 + sin(y / (size * 9.0) + wob * 2.0) * size * 0.8) * sway;
}

// A = sharp, B = blurred. p0: drops, size, trickles, speed; p1: fog, sheet, shower, time; p2: fog colour
fn glass(x: i32, y: i32) -> vec4<f32> {
    let p0 = layer.p0;
    let p1 = layer.p1;
    let hf = f32(dims_a().y);
    let shower = p1.z > 0.5;
    let t = p1.w;
    let size = max(p0.y, 1.5);
    var cell = size * 2.8;
    var col_w = size * 3.6;
    var density = p0.x * 0.9;
    if shower {
        cell = size * 2.2;
        col_w = size * 2.0;
        density = p0.x * 0.95;
    }
    let speed = p0.w;
    let xf = f32(x) + 0.5;
    let yf = f32(y) + 0.5;
    var ox = 0.0;
    var oy = 0.0;
    if p1.y > 0.0 {
        let ph = yf / (size * 2.2) - t * speed * 5.0 + sin(xf / (size * 9.0)) * 2.5;
        ox = sin(ph) * p1.y * size * 0.35;
        oy = cos(ph * 0.7 + 1.3) * p1.y * size * 0.12;
    }
    // what lies under the pixel
    g_has = false;
    var clear = 0.0;
    let gx = i32(floor(xf / cell));
    let gy = i32(floor(yf / cell));
    for (var cy = gy - 1; cy <= gy + 1; cy++) {
        for (var cxi = gx - 1; cxi <= gx + 1; cxi++) {
            if whash(cxi, cy, 1) > density {
                continue;
            }
            var life = 6.0;
            if shower {
                life = 3.0;
            }
            life += 6.0 * whash(cxi, cy, 2);
            let tt = t * (0.25 + 0.75 * min(speed, 2.0)) / life + whash(cxi, cy, 3);
            let generation = i32(floor(tt));
            let age = fract(tt);
            let k = whash(cxi, cy, generation * 7 + 4);
            var r = size * (0.22 + 0.78 * k * k);
            let bx = (f32(cxi) + 0.15 + 0.7 * whash(cxi, cy, generation * 7 + 5)) * cell;
            let by = (f32(cy) + 0.15 + 0.7 * whash(cxi, cy, generation * 7 + 6)) * cell;
            let a = min(age * 10.0, 1.0) * min((1.0 - age) * 6.0, 1.0);
            if a <= 0.0 {
                continue;
            }
            r = r * (0.55 + 0.45 * a);
            consider_ellipse(xf, yf, bx, by + r * 0.06, r, r * 1.08, a);
        }
    }
    if p0.z > 0.0 && speed > 0.0 {
        let tc = i32(floor(xf / col_w));
        for (var c = tc - 1; c <= tc + 1; c++) {
            var lim = p0.z * 0.5;
            if shower {
                lim = p0.z * 0.9;
            }
            if whash(c, 0, 11) > lim {
                continue;
            }
            var v = (0.12 + 0.4 * whash(c, 0, 12)) * speed;
            if shower {
                v *= 1.8;
            }
            let run = whash(c, 0, 13) + t * v * 0.35;
            let cycle = i32(floor(run));
            var f = fract(run);
            f = f + 0.03 * sin(f * 40.0 + f32(c));
            let head = (f * 1.5 - 0.25) * hf;
            let x0 = (f32(c) + 0.25 + 0.5 * whash(c, cycle, 14)) * col_w;
            let wob = whash(c, cycle, 16) * 6.28;
            var sway = 1.0;
            if shower {
                sway = 0.35;
            }
            var rr = size * (0.5 + 0.45 * whash(c, cycle, 15));
            if shower {
                rr *= 0.75;
            }
            consider_ellipse(xf, yf, trickle_x(head, x0, size, wob, sway), head, rr, rr * 1.35, 1.0);
            var trail = hf * (0.25 + 0.45 * whash(c, cycle, 17));
            if shower {
                trail *= 1.6;
            }
            if yf < head && yf > head - trail {
                let k = (head - yf) / trail;
                let px = trickle_x(yf, x0, size, wob, sway);
                let dx = xf - px;
                var cw = rr * 1.5;
                if shower {
                    cw = rr * 2.6;
                }
                if abs(dx) < cw {
                    clear = max(clear, (1.0 - k) * wsmooth(1.0 - abs(dx) / cw));
                }
                let tw = rr * 0.38 * sqrt(1.0 - k);
                if tw > 0.6 && abs(dx) < tw {
                    let dd = dx / tw;
                    consider(Hit(px, yf, tw, tw, dd, 0.0, sqrt(1.0 - dd * dd) * 0.6, 0.9 * (1.0 - k * k), -0.8, 0.12));
                }
            }
        }
    }
    var bg = sample_b_clamped(xf + ox, yf + oy);
    if clear > 0.0 {
        let s = sample_a_clamped(xf + ox, yf + oy);
        let k = clear * 0.75;
        bg = bg * (1.0 - k) + s * k;
    }
    var fogk = p1.x * (1.0 - clear * 0.9) * 0.6;
    if shower {
        fogk = p1.x * (1.0 - clear * 0.9) * 0.85;
    }
    if fogk > 0.0 {
        bg = wtint(bg, layer.p2, fogk);
    }
    if !g_has {
        return bg;
    }
    let dh = g_best;
    var c = sample_a_clamped(dh.cx - dh.dx * dh.rx * dh.lens + ox, dh.cy - dh.dy * dh.ry * dh.lens + oy);
    let d2 = dh.dx * dh.dx + dh.dy * dh.dy;
    let rim = 1.0 - dh.rim * d2 * d2;
    let spot = exp(-((dh.dx + 0.35) * (dh.dx + 0.35) + (dh.dy + 0.42) * (dh.dy + 0.42)) * 28.0) * 0.75;
    let under = exp(-((dh.dx - 0.1) * (dh.dx - 0.1) + (dh.dy - 0.55) * (dh.dy - 0.55)) * 14.0) * 0.18;
    c = vec4<f32>(c.xyz * rim + (spot + under) * max(c.w, bg.w), max(c.w, bg.w));
    let edge = clamp(dh.depth * min(dh.rx, dh.ry) * 1.2, 0.0, 1.0) * dh.alpha;
    return bg * (1.0 - edge) + c * edge;
}

// transitions.rs pattern_field: the progress at which (u, v) is revealed.
// p0: pattern id in z, reverse in w; p1: sin, cos, count, aspect
fn pattern_field(u: f32, v: f32) -> f32 {
    let p1 = layer.p1;
    let s = p1.x;
    let co = p1.y;
    let n = p1.z;
    let ar = p1.w;
    var f = 0.0;
    switch u32(layer.p0.z) {
        case 0u: {
            let d = (u - 0.5) * co + (v - 0.5) * s;
            let ext = 0.5 * (abs(co) + abs(s));
            f = (d / max(ext, 1e-3)) * 0.5 + 0.5;
        }
        case 1u: {
            let dx = (u - 0.5) * ar;
            let dy = v - 0.5;
            f = sqrt(dx * dx + dy * dy) / (0.5 * sqrt(ar * ar + 1.0));
        }
        case 2u: { f = abs(u - 0.5) + abs(v - 0.5); }
        case 3u: { f = max(abs(u - 0.5) * 2.0, abs(v - 0.5) * 2.0); }
        case 4u: {
            let a = atan2((u - 0.5) * ar, -(v - 0.5));
            f = fract_e(a / TAU + atan2(s, co) / TAU);
        }
        case 5u: {
            let d = ((u - 0.5) * co + (v - 0.5) * s + 1.0) * n;
            f = d - trunc(d); // Rust's fract
        }
        case 6u: {
            let tx = i32(u * n);
            let ty = i32(v * n / max(ar, 0.1));
            var base = 0.5;
            if (tx + ty) % 2 == 0 {
                base = 0.0;
            }
            f = base + fract(u * n) * 0.5;
        }
        case 7u: { f = rand01(u32(u * 160.0), u32(v * 90.0), 4242u); }
        case 8u: {
            let dx = (u - 0.5) * ar;
            let dy = v - 0.5;
            let r = sqrt(dx * dx + dy * dy) / (0.5 * sqrt(ar * ar + 1.0));
            let a = fract_e(atan2(dy, dx) / TAU + 0.5);
            f = clamp((r * 0.8 + a * 0.2) * 0.999, 0.0, 1.0);
        }
        default: {
            let d = (u * co + v * s) * n;
            let stripe = floor(d);
            let parity = rem_e(stripe, 2.0);
            f = clamp((d - trunc(d)) * 0.5 + parity * 0.5, 0.0, 1.0);
        }
    }
    if layer.p0.w > 0.5 {
        return 1.0 - f;
    }
    return f;
}

// p0: constant (0) or pattern (1), constant value; p2: threshold, softness, edge width, edge peak; p3: edge colour
fn custom_reveal(x: i32, y: i32) -> vec4<f32> {
    let p0 = layer.p0;
    let p2 = layer.p2;
    let d = vec2<f32>(dims_a());
    let u = (f32(x) + 0.5) / d.x;
    let v = (f32(y) + 0.5) / d.y;
    var m = p0.y;
    var glow = 0.0;
    if p0.x > 0.5 {
        let f = pattern_field(u, v);
        let th = p2.x;
        let soft = p2.y;
        var mm = clamp((th - f) / (2.0 * soft) + 0.5, 0.0, 1.0);
        m = mm * mm * (3.0 - 2.0 * mm);
        if p2.z > 0.0 {
            let g = 1.0 - min(abs(th - f - soft) / p2.z, 1.0);
            glow = g * g * p2.w;
        }
    }
    let pa = textureLoad(prev, vec2<i32>(x, y), 0);
    let pb = textureLoad(src, vec2<i32>(x, y), 0);
    var px = pa + (pb - pa) * m;
    if glow > 0.0 {
        let g = glow * layer.p3.w;
        px = vec4<f32>(px.xyz + (layer.p3.xyz - px.xyz) * g, max(px.w, g));
    }
    return px;
}
