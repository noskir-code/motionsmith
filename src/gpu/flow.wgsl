// Optical flow, frame interpolation and temporal noise reduction for
// `flow.rs`, the same steps as `crate::flow` on the CPU.
//
// Images are RGBA f32 (4 floats a pixel), grey levels 1 float, flow fields
// 2 floats (x, y), all in storage buffers.

struct Params { u: array<vec4<u32>, 8> }

@group(0) @binding(0) var<uniform> P: Params;
@group(0) @binding(1) var<storage, read> A: array<f32>;
@group(0) @binding(2) var<storage, read> B: array<f32>;
@group(0) @binding(3) var<storage, read> W: array<f32>;
@group(0) @binding(4) var<storage, read> X: array<f32>;
@group(0) @binding(5) var<storage, read_write> O: array<f32>;

fn pu(i: u32) -> u32 { return P.u[i / 4u][i % 4u]; }
fn pf(i: u32) -> f32 { return bitcast<f32>(pu(i)); }
fn tid(g: vec3<u32>, n: vec3<u32>) -> u32 { return g.x + g.y * n.x * 256u; }

fn luma(c: vec3<f32>) -> f32 { return 0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z; }

// ---------------------------------------------------------------- images

fn px_a(i: u32) -> vec4<f32> { return vec4<f32>(A[4u * i], A[4u * i + 1u], A[4u * i + 2u], A[4u * i + 3u]); }
fn px_b(i: u32) -> vec4<f32> { return vec4<f32>(B[4u * i], B[4u * i + 1u], B[4u * i + 2u], B[4u * i + 3u]); }

// `Img::sample_clamped` (pixel centres at +0.5, zero outside) of A or B.
fn sample_img(which: u32, w: u32, h: u32, x0: f32, y0: f32) -> vec4<f32> {
    let x = clamp(x0, 0.5, f32(w) - 0.5) - 0.5;
    let y = clamp(y0, 0.5, f32(h) - 0.5) - 0.5;
    let fx = floor(x);
    let fy = floor(y);
    let tx = x - fx;
    let ty = y - fy;
    let ix = i32(fx);
    let iy = i32(fy);
    var c: array<vec4<f32>, 4>;
    for (var k = 0; k < 4; k++) {
        let xx = ix + (k & 1);
        let yy = iy + (k >> 1u);
        if xx < 0 || yy < 0 || xx >= i32(w) || yy >= i32(h) {
            c[k] = vec4<f32>(0.0);
        } else if which == 0u {
            c[k] = px_a(u32(yy) * w + u32(xx));
        } else {
            c[k] = px_b(u32(yy) * w + u32(xx));
        }
    }
    let top = c[0] + (c[1] - c[0]) * tx;
    let bot = c[2] + (c[3] - c[2]) * tx;
    return top + (bot - top) * ty;
}

// Luma of A resampled to fw × fh as `Img::resized`.
// 0 w 1 h 2 fw 3 fh 19 total
@compute @workgroup_size(256)
fn gray(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let w = pu(0);
    let h = pu(1);
    let fw = pu(2);
    let fh = pu(3);
    let x = i % fw;
    let y = i / fw;
    if fw == w && fh == h {
        O[i] = luma(px_a(i).xyz);
        return;
    }
    let sx = f32(w) / f32(fw);
    let sy = f32(h) / f32(fh);
    if sx > 1.5 || sy > 1.5 {
        let x0 = u32(f32(x) * sx);
        let x1 = clamp(u32(f32(x + 1u) * sx), x0 + 1u, w);
        let y0 = u32(f32(y) * sy);
        let y1 = clamp(u32(f32(y + 1u) * sy), y0 + 1u, h);
        var acc = vec4<f32>(0.0);
        for (var yy = y0; yy < y1; yy++) {
            for (var xx = x0; xx < x1; xx++) {
                acc += px_a(yy * w + xx);
            }
        }
        O[i] = luma(acc.xyz / f32((x1 - x0) * (y1 - y0)));
    } else {
        O[i] = luma(sample_img(0u, w, h, (f32(x) + 0.5) * sx, (f32(y) + 0.5) * sy).xyz);
    }
}

// Luma of the RGBA image A at full size.
@compute @workgroup_size(256)
fn luma_img(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    O[i] = luma(px_a(i).xyz);
}

// ---------------------------------------------------------------- grey levels

fn at_a(w: u32, h: u32, x: i32, y: i32) -> f32 {
    return A[u32(clamp(y, 0, i32(h) - 1)) * w + u32(clamp(x, 0, i32(w) - 1))];
}
fn at_b(w: u32, h: u32, x: i32, y: i32) -> f32 {
    return B[u32(clamp(y, 0, i32(h) - 1)) * w + u32(clamp(x, 0, i32(w) - 1))];
}

// Half size (2×2 average). 0 w 1 h 2 w/2 3 h/2
@compute @workgroup_size(256)
fn half(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let x = i32(i % pu(2)) * 2;
    let y = i32(i / pu(2)) * 2;
    let w = pu(0);
    let h = pu(1);
    O[i] = (at_a(w, h, x, y) + at_a(w, h, x + 1, y) + at_a(w, h, x, y + 1) + at_a(w, h, x + 1, y + 1)) * 0.25;
}

// The coarser flow A (cw × ch) doubled onto w × h, or zero.
// 0 w 1 h 2 cw 3 ch 4 zero
@compute @workgroup_size(256)
fn upflow(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    if pu(4) != 0u {
        O[2u * i] = 0.0;
        O[2u * i + 1u] = 0.0;
        return;
    }
    let x = min((i % pu(0)) / 2u, pu(2) - 1u);
    let y = min((i / pu(0)) / 2u, pu(3) - 1u);
    let c = y * pu(2) + x;
    O[2u * i] = A[2u * c] * 2.0;
    O[2u * i + 1u] = A[2u * c + 1u] * 2.0;
}

// Central-difference gradients of A and their products:
// O = [gx, gy] (2 floats), with `prod` [gx², gx·gy, gy²] (3 floats).
// 0 w 1 h 2 prod
@compute @workgroup_size(256)
fn grad(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let w = pu(0);
    let h = pu(1);
    let x = i32(i % w);
    let y = i32(i / w);
    let gx = (at_a(w, h, x + 1, y) - at_a(w, h, x - 1, y)) * 0.5;
    let gy = (at_a(w, h, x, y + 1) - at_a(w, h, x, y - 1)) * 0.5;
    if pu(2) != 0u {
        O[3u * i] = gx * gx;
        O[3u * i + 1u] = gx * gy;
        O[3u * i + 2u] = gy * gy;
    } else {
        O[2u * i] = gx;
        O[2u * i + 1u] = gy;
    }
}

// `Gray::sample` of B: bilinear, pixel centres on integers, clamped.
fn sample_b(w: u32, h: u32, x: f32, y: f32) -> f32 {
    let fx = floor(x);
    let fy = floor(y);
    let tx = x - fx;
    let ty = y - fy;
    let ix = i32(fx);
    let iy = i32(fy);
    let a = at_b(w, h, ix, iy);
    let b = at_b(w, h, ix + 1, iy);
    let c = at_b(w, h, ix, iy + 1);
    let d = at_b(w, h, ix + 1, iy + 1);
    let top = a + (b - a) * tx;
    let bot = c + (d - c) * tx;
    return top + (bot - top) * ty;
}

// Gradient × temporal difference: A grey a, B grey b, W flow, X gradients.
// O = [gx·it, gy·it]. 0 w 1 h
@compute @workgroup_size(256)
fn gt(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let w = pu(0);
    let h = pu(1);
    let x = f32(i % w);
    let y = f32(i / w);
    let it = sample_b(w, h, x + W[2u * i], y + W[2u * i + 1u]) - A[i];
    O[2u * i] = X[2u * i] * it;
    O[2u * i + 1u] = X[2u * i + 1u] * it;
}

// One Lucas–Kanade step on the flow O: A boxed [Ixx, Ixy, Iyy], B boxed [bx, by].
@compute @workgroup_size(256)
fn solve(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let a11 = A[3u * i] + 1e-4;
    let a12 = A[3u * i + 1u];
    let a22 = A[3u * i + 2u] + 1e-4;
    let det = a11 * a22 - a12 * a12;
    if abs(det) < 1e-9 { return; }
    let bx = B[2u * i];
    let by = B[2u * i + 1u];
    let dx = -(a22 * bx - a12 * by) / det;
    let dy = -(-a12 * bx + a11 * by) / det;
    O[2u * i] += clamp(dx, -2.0, 2.0);
    O[2u * i + 1u] += clamp(dy, -2.0, 2.0);
}

// ---------------------------------------------------------------- box filters
// 0 w 1 h 2 channels 3 radius 4 edges (0 average of what's inside, as
// `flow::box_filter`; 1 repeat the edge pixel, as `img::box_blur_h`)
fn box_at(i: i32, len: u32, stride: u32, base: u32, c: u32, ch: u32) -> f32 {
    return A[(base + u32(clamp(i, 0, i32(len) - 1)) * stride) * ch + c];
}

fn box_run(i: u32, along_x: bool) {
    let w = pu(0);
    let h = pu(1);
    let ch = pu(2);
    let r = i32(pu(3));
    let p = i / ch;
    let c = i % ch;
    let x = p % w;
    let y = p / w;
    var pos = i32(x);
    var len = w;
    var stride = 1u;
    var base = y * w;
    if !along_x {
        pos = i32(y);
        len = h;
        stride = w;
        base = x;
    }
    var s = 0.0;
    var cnt = 0.0;
    var lo = pos - r;
    var hi = pos + r;
    if pu(4) == 0u {
        lo = max(lo, 0);
        hi = min(hi, i32(len) - 1);
    }
    for (var k = lo; k <= hi; k++) {
        s += box_at(k, len, stride, base, c, ch);
        cnt += 1.0;
    }
    O[i] = s / cnt;
}

@compute @workgroup_size(256)
fn box_h(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    box_run(i, true);
}

@compute @workgroup_size(256)
fn box_v(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    box_run(i, false);
}

// ---------------------------------------------------------------- full-size passes

// `Flow::at_full` of the flow in W (first = 0) or X (first = 1).
fn flow_full(second: bool, fw: u32, fh: u32, w: u32, x: f32, y: f32) -> vec2<f32> {
    let k = f32(fw) / f32(w);
    let fx = clamp(x * k - 0.5, 0.0, f32(fw - 1u));
    let fy = clamp(y * k - 0.5, 0.0, f32(fh - 1u));
    let x0 = u32(floor(fx));
    let y0 = u32(floor(fy));
    let x1 = min(x0 + 1u, fw - 1u);
    let y1 = min(y0 + 1u, fh - 1u);
    let tx = fx - f32(x0);
    let ty = fy - f32(y0);
    var v: array<vec2<f32>, 4>;
    let idx = array<u32, 4>(y0 * fw + x0, y0 * fw + x1, y1 * fw + x0, y1 * fw + x1);
    for (var j = 0; j < 4; j++) {
        if second {
            v[j] = vec2<f32>(X[2u * idx[j]], X[2u * idx[j] + 1u]);
        } else {
            v[j] = vec2<f32>(W[2u * idx[j]], W[2u * idx[j] + 1u]);
        }
    }
    let top = v[0] + (v[1] - v[0]) * tx;
    let bot = v[2] + (v[3] - v[2]) * tx;
    return (top + (bot - top) * ty) / k;
}

fn put(i: u32, c: vec4<f32>) {
    O[4u * i] = c.x;
    O[4u * i + 1u] = c.y;
    O[4u * i + 2u] = c.z;
    O[4u * i + 3u] = c.w;
}

// In-between frame: A frame a, B frame b, W flow a→b, X flow b→a.
// 0 w 1 h 2 fw 3 fh 4 t
@compute @workgroup_size(256)
fn interp(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let w = pu(0);
    let h = pu(1);
    let t = pf(4);
    let px = f32(i % w) + 0.5;
    let py = f32(i / w) + 0.5;
    let f1 = flow_full(false, pu(2), pu(3), w, px, py);
    let f2 = flow_full(true, pu(2), pu(3), w, px, py);
    let m = (f1 - f2) * 0.5;
    let sa = sample_img(0u, w, h, px - t * m.x, py - t * m.y);
    let sb = sample_img(1u, w, h, px + (1.0 - t) * m.x, py + (1.0 - t) * m.y);
    let d = abs(luma(sa.xyz) - luma(sb.xyz));
    let conf = clamp(1.0 - d * 6.0, 0.0, 1.0);
    let near = select(0.0, 1.0, t >= 0.5);
    let wb = t * conf + near * (1.0 - conf);
    put(i, sa * (1.0 - wb) + sb * wb);
}

// A frame moved along the flow W (centre → frame). 0 w 1 h 2 fw 3 fh
@compute @workgroup_size(256)
fn warp(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let w = pu(0);
    let h = pu(1);
    let px = f32(i % w) + 0.5;
    let py = f32(i / w) + 0.5;
    let m = flow_full(false, pu(2), pu(3), w, px, py);
    put(i, sample_img(0u, w, h, px + m.x, py + m.y));
}

// Temporal average: O (5 floats: colour sum, weight) starts from the centre
// frame A (`init`), then adds each aligned neighbour A by how close its
// smoothed luma B is to the centre's W. 0 init 1 strength 2 sigma
@compute @workgroup_size(256)
fn accumulate(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let q = px_a(i);
    if pu(0) != 0u {
        O[5u * i] = q.x;
        O[5u * i + 1u] = q.y;
        O[5u * i + 2u] = q.z;
        O[5u * i + 3u] = q.w;
        O[5u * i + 4u] = 1.0;
        return;
    }
    let diff = (B[i] - W[i]) / pf(2);
    let wgt = exp(-diff * diff) * pf(1);
    O[5u * i] += q.x * wgt;
    O[5u * i + 1u] += q.y * wgt;
    O[5u * i + 2u] += q.z * wgt;
    O[5u * i + 3u] += q.w * wgt;
    O[5u * i + 4u] += wgt;
}

// The average out of `accumulate`'s sums A.
@compute @workgroup_size(256)
fn average(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let s = A[5u * i + 4u];
    put(i, vec4<f32>(A[5u * i], A[5u * i + 1u], A[5u * i + 2u], A[5u * i + 3u]) / s);
}

// Edge-preserving smoothing: O moves towards its blur B where their lumas
// are close. 0 strength 1 tolerance
@compute @workgroup_size(256)
fn edge_mix(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let p = vec4<f32>(O[4u * i], O[4u * i + 1u], O[4u * i + 2u], O[4u * i + 3u]);
    let q = px_b(i);
    let dl = luma(p.xyz) - luma(q.xyz);
    let tol = pf(1);
    let k = pf(0) * exp(-(dl * dl) / (tol * tol));
    put(i, p + (q - p) * k);
}

// ================================================================ retouch.rs
// Background removal (`cutout::alpha_for` + `cutout::apply`) and face blur
// (`faces::apply`).

// The analysed matte A (mw × mh, 0..255 as floats) at full size, bilinear as
// `Matte::sample`. 0 w 1 h 2 mw 3 mh
@compute @workgroup_size(256)
fn matte_up(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let w = pu(0);
    let h = pu(1);
    let mw = pu(2);
    let mh = pu(3);
    let u = (f32(i % w) + 0.5) / f32(w);
    let v = (f32(i / w) + 0.5) / f32(h);
    let x = clamp(u * f32(mw) - 0.5, 0.0, f32(mw) - 1.0);
    let y = clamp(v * f32(mh) - 0.5, 0.0, f32(mh) - 1.0);
    let x0 = u32(x);
    let y0 = u32(y);
    let x1 = min(x0 + 1u, mw - 1u);
    let y1 = min(y0 + 1u, mh - 1u);
    let fx = x - f32(x0);
    let fy = y - f32(y0);
    let top = A[y0 * mw + x0] + (A[y0 * mw + x1] - A[y0 * mw + x0]) * fx;
    let bot = A[y1 * mw + x0] + (A[y1 * mw + x1] - A[y1 * mw + x0]) * fx;
    O[i] = (top + (bot - top) * fy) / 255.0;
}

// Guided filter inputs from the guide A and the alpha B: (I, p, I², I·p).
@compute @workgroup_size(256)
fn guide_prep(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let gi = A[i];
    let p = B[i];
    O[4u * i] = gi;
    O[4u * i + 1u] = p;
    O[4u * i + 2u] = gi * gi;
    O[4u * i + 3u] = gi * p;
}

// The guided filter's a and b from the blurred means A. 0 eps (f32)
@compute @workgroup_size(256)
fn guide_ab(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let mi = A[4u * i];
    let mp = A[4u * i + 1u];
    let ii = A[4u * i + 2u];
    let ip = A[4u * i + 3u];
    let a = (ip - mi * mp) / (ii - mi * mi + pf(0));
    O[2u * i] = a;
    O[2u * i + 1u] = mp - a * mi;
}

// The filtered alpha: blurred (a, b) A with the guide B.
@compute @workgroup_size(256)
fn guide_out(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    O[i] = clamp(A[2u * i] * B[i] + A[2u * i + 1u], 0.0, 1.0);
}

// Shrink or grow the blurred alpha A by moving its threshold. 0 shift (f32)
@compute @workgroup_size(256)
fn choke(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    O[i] = clamp((A[i] - 0.5 - pf(0)) * 2.5 + 0.5, 0.0, 1.0);
}

// The picture A with alpha B over its new background.
// 0 mode (0 transparent, 1 colour, 2 grey, 3 blurred W, 4 the matte) 1-4 colour (premultiplied)
@compute @workgroup_size(256)
fn cut_apply(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let p = px_a(i);
    let k = B[i];
    var o = p;
    switch pu(0) {
        case 0u: { o = p * k; }
        case 1u: {
            let c = vec4<f32>(pf(1), pf(2), pf(3), pf(4));
            o = p * k + c * (1.0 - k);
        }
        case 2u: {
            let l = luma(p.xyz);
            o = vec4<f32>(p.xyz * k + vec3<f32>(l * (1.0 - k)), p.w);
        }
        case 3u: {
            let b = vec4<f32>(W[4u * i], W[4u * i + 1u], W[4u * i + 2u], W[4u * i + 3u]);
            o = p * k + b * (1.0 - k);
        }
        default: { o = vec4<f32>(k, k, k, 1.0); }
    }
    put(i, o);
}

// A region of the picture A (w wide) as its own image.
// 0 w 1 x0 2 y0 3 cw 4 ch
@compute @workgroup_size(256)
fn take_patch(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let cw = pu(3);
    let s = (pu(2) + i / cw) * pu(0) + pu(1) + i % cw;
    put(i, px_a(s));
}

// The average of each cell × cell square of the patch A (cw × ch).
// 0 cw 1 ch 2 cell 3 cells across
@compute @workgroup_size(256)
fn cells(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let cw = pu(0);
    let ch = pu(1);
    let cell = pu(2);
    let gx = (i % pu(3)) * cell;
    let gy = (i / pu(3)) * cell;
    var s = vec4<f32>(0.0);
    var cnt = 0.0;
    for (var y = gy; y < min(gy + cell, ch); y++) {
        for (var x = gx; x < min(gx + cell, cw); x++) {
            s += px_a(y * cw + x);
            cnt += 1.0;
        }
    }
    put(i, s / max(cnt, 1.0));
}

// One face (ellipse) of the picture O (in place) replaced by B, as
// `faces::apply`; one thread per pixel of the face's region.
// 0 w 1 h 2 x0 3 y0 4 cw 5 ch 6 style (0 blurred patch B, 1 cells B, 2 colour)
// 7 cell 8 cells across 9 cx 10 cy 11 rx 12 ry 13 soft 14-17 colour
@compute @workgroup_size(256)
fn face_put(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let lx = i % pu(4);
    let ly = i / pu(4);
    let x = pu(2) + lx;
    let y = pu(3) + ly;
    let dx = (f32(x) + 0.5 - pf(9)) / pf(11);
    let dy = (f32(y) + 0.5 - pf(10)) / pf(12);
    let d = sqrt(dx * dx + dy * dy);
    var m = clamp(1.0 - (d - 1.0) / pf(13), 0.0, 1.0);
    if m <= 0.0 { return; }
    m = m * m * (3.0 - 2.0 * m);
    var e: vec4<f32>;
    switch pu(6) {
        case 0u: { e = px_b(ly * pu(4) + lx); }
        case 1u: { e = px_b((ly / pu(7)) * pu(8) + lx / pu(7)); }
        default: { e = vec4<f32>(pf(14), pf(15), pf(16), pf(17)); }
    }
    let o = y * pu(0) + x;
    let c = vec4<f32>(O[4u * o], O[4u * o + 1u], O[4u * o + 2u], O[4u * o + 3u]);
    put(o, c + (e - c) * m);
}

// ================================================================ draw.rs
// Pictures the GPU draws itself: colours, gradients, shapes (as
// `render::gradient` / `render::shape`) and particles (`particles::render`).

fn premul4(c: vec4<f32>) -> vec4<f32> { return vec4<f32>(c.xyz * c.w, c.w); }

// 0 w 1-4 colour (straight)
@compute @workgroup_size(256)
fn gen_fill(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    put(i, premul4(vec4<f32>(pf(1), pf(2), pf(3), pf(4))));
}

// 0 w 1 h 2-5 a 6-9 b 10 sin 11 cos 12 radial
@compute @workgroup_size(256)
fn gen_gradient(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let fw = f32(pu(0));
    let fh = f32(pu(1));
    let s = pf(10);
    let c = pf(11);
    let half = (fw * abs(c) + fh * abs(s)) / 2.0;
    let diag = sqrt(fw * fw + fh * fh) / 2.0;
    let dx = f32(i % pu(0)) + 0.5 - fw / 2.0;
    let dy = f32(i / pu(0)) + 0.5 - fh / 2.0;
    var t: f32;
    if pu(12) != 0u {
        t = clamp(sqrt(dx * dx + dy * dy) / diag, 0.0, 1.0);
    } else {
        t = clamp(0.5 + (dx * c + dy * s) / (2.0 * max(half, 1.0)), 0.0, 1.0);
    }
    let a = vec4<f32>(pf(2), pf(3), pf(4), pf(5));
    let b = vec4<f32>(pf(6), pf(7), pf(8), pf(9));
    put(i, premul4(a + (b - a) * t));
}

// 0 w 1 h 2 ellipse 3-6 fill 7-10 stroke 11 stroke width 12 corner
@compute @workgroup_size(256)
fn gen_shape(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let hw = f32(pu(0)) / 2.0;
    let hh = f32(pu(1)) / 2.0;
    let r = max(min(min(pf(12), hw), hh), 0.0);
    let px = f32(i % pu(0)) + 0.5 - hw;
    let py = f32(i / pu(0)) + 0.5 - hh;
    var d: f32;
    if pu(2) == 0u {
        let qx = abs(px) - (hw - r);
        let qy = abs(py) - (hh - r);
        d = sqrt(max(qx, 0.0) * max(qx, 0.0) + max(qy, 0.0) * max(qy, 0.0)) + min(max(qx, qy), 0.0) - r;
    } else {
        let k = sqrt((px / hw) * (px / hw) + (py / hh) * (py / hh));
        d = (k - 1.0) * min(hw, hh);
    }
    let sw = pf(11);
    let fill = vec4<f32>(pf(3), pf(4), pf(5), pf(6));
    let stroke = vec4<f32>(pf(7), pf(8), pf(9), pf(10));
    let fill_cov = clamp(0.5 - d, 0.0, 1.0);
    var stroke_cov = 0.0;
    if sw > 0.0 {
        stroke_cov = clamp(0.5 - abs(d + sw / 2.0) + sw / 2.0, 0.0, 1.0) * max(fill_cov, clamp(0.5 - d, 0.0, 1.0));
    }
    let fa = fill.w * fill_cov;
    let sa = stroke.w * stroke_cov;
    let a = sa + fa * (1.0 - sa);
    var o = vec4<f32>(0.0);
    if a > 0.0 {
        o = vec4<f32>(stroke.xyz * sa + fill.xyz * fa * (1.0 - sa), a);
    }
    put(i, o);
}

// ---------------------------------------------------------------- particles
// As `ParticleSystem::simulate` + `ParticleSystem::render`, all on the GPU:
// `part_sim` works out every candidate particle (one thread each),
// `part_scan` keeps the first `max_particles` alive ones in order, and
// `particles` draws them: one workgroup per 16 × 16 tile gathers, in order,
// the particles touching it, then each pixel blends them as the CPU does.
//
// Particle records (20 floats): 0 cx 1 cy 2 ux / cos 3 uy / sin 4 r
// 5 stretch 6 shape 7 drawn 8-11 colour 12 x0 13 x1 14 y0 15 y1 (pixel box)
// 16 sprite level offset 17 level w 18 level h 19 k (output px per level px)

fn hash2(a: u32, b: u32) -> u32 {
    var x = (a * 0x9E3779B9u) ^ rot13(b * 0x85EBCA6Bu);
    x ^= x >> 16u;
    x *= 0x7FEB352Du;
    x ^= x >> 15u;
    x *= 0x846CA68Bu;
    return x ^ (x >> 16u);
}
fn rot13(v: u32) -> u32 { return (v << 13u) | (v >> 19u); }
fn rnd(seed: u32, i: u32, k: u32) -> f32 { return f32(hash2(seed ^ (k * 0x632BE5ABu), i) & 0xFFFFFFu) / 16777215.0; }

fn smooth_noise(t: f32, seed: u32) -> f32 {
    var v = 0.0;
    for (var o = 0u; o < 3u; o++) {
        let ph = rnd(seed, o, 91u) * TAU;
        let f = 1.0 + f32(o) * 1.9 + rnd(seed, o, 17u);
        v += sin(t * f + ph) / f32(o + 1u);
    }
    return v / 1.83;
}

fn rgb_to_hsl(c: vec3<f32>) -> vec3<f32> {
    let mx = max(max(c.x, c.y), c.z);
    let mn = min(min(c.x, c.y), c.z);
    let l = (mx + mn) / 2.0;
    if abs(mx - mn) < 1e-6 { return vec3<f32>(0.0, 0.0, l); }
    let d = mx - mn;
    var s: f32;
    if l > 0.5 { s = d / (2.0 - mx - mn); } else { s = d / (mx + mn); }
    var h: f32;
    if mx == c.x {
        h = (c.y - c.z) / d;
        if c.y < c.z { h += 6.0; }
    } else if mx == c.y {
        h = (c.z - c.x) / d + 2.0;
    } else {
        h = (c.x - c.y) / d + 4.0;
    }
    return vec3<f32>(h / 6.0, s, l);
}

fn hsl_part(p: f32, q: f32, t0: f32) -> f32 {
    var t = t0;
    if t < 0.0 { t += 1.0; }
    if t > 1.0 { t -= 1.0; }
    if t < 1.0 / 6.0 { return p + (q - p) * 6.0 * t; }
    if t < 0.5 { return q; }
    if t < 2.0 / 3.0 { return p + (q - p) * (2.0 / 3.0 - t) * 6.0; }
    return p;
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> vec3<f32> {
    if s <= 1e-6 { return vec3<f32>(l); }
    var q: f32;
    if l < 0.5 { q = l * (1.0 + s); } else { q = l + s - l * s; }
    let p = 2.0 * l - q;
    return vec3<f32>(hsl_part(p, q, h + 1.0 / 3.0), hsl_part(p, q, h), hsl_part(p, q, h - 1.0 / 3.0));
}

fn hue_shift(c: vec4<f32>, dh: f32) -> vec4<f32> {
    if abs(dh) < 1e-4 { return c; }
    let hsl = rgb_to_hsl(c.xyz);
    let h = hsl.x + dh;
    let rgb = hsl_to_rgb(h - floor(h), max(hsl.y, 0.6), max(clamp(hsl.z, 0.35, 0.65), hsl.z * 0.9));
    return vec4<f32>(rgb, c.w);
}

fn bc(i: u32) -> f32 { return B[i]; }
fn bc4(i: u32) -> vec4<f32> { return vec4<f32>(B[i], B[i + 1u], B[i + 2u], B[i + 3u]); }

fn put_rec(p: u32, k: u32, v: f32) { O[p * 20u + k] = v; }

// One candidate particle (A: index, birth time, emitter x, y, then flow vx, vy)
// → its record. Flowing along a path (9), x, y is where it is on the path.
// 0 candidates 1 seed 2 emitter 3 shape 4 w 5 h 6 sprite levels 7 middle colour 8 t (f32) 9 flow
// B: the system's numbers (see draw.rs `sim_consts`).
@compute @workgroup_size(256)
fn part_sim(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    for (var k = 0u; k < 20u; k++) { put_rec(i, k, 0.0); }
    let seed = pu(1);
    let idx = u32(A[6u * i]);
    let birth = A[6u * i + 1u];
    let ex = A[6u * i + 2u];
    let ey = A[6u * i + 3u];
    let flow = pu(9) != 0u;
    let t = pf(8);
    let pw = bc(0u);
    let ph = bc(1u);
    let life = max(bc(4u) * (1.0 + (rnd(seed, idx, 1u) * 2.0 - 1.0) * bc(5u)), 0.05 * bc(4u));
    let age = t - birth;
    if age < 0.0 || age > life { return; }
    let k = age / life;
    let r1 = rnd(seed, idx, 2u);
    let r2 = rnd(seed, idx, 3u);
    var o = vec2<f32>(0.0);
    var em = pu(2);
    if flow { em = 0u; }
    switch em {
        case 1u: { o = vec2<f32>((r1 - 0.5) * bc(2u) * pw, 0.0); }
        case 2u: { o = vec2<f32>((r1 - 0.5) * bc(2u) * pw, (r2 - 0.5) * bc(3u) * ph); }
        case 3u: {
            let a = r1 * TAU;
            o = vec2<f32>(cos(a) * bc(2u) * pw * 0.5, sin(a) * bc(2u) * pw * 0.5);
        }
        case 4u: { o = vec2<f32>(r1 * pw * 1.1 - pw * 0.05 - ex, -ey - 20.0); }
        case 5u: { o = vec2<f32>(r1 * pw * 1.1 - pw * 0.05 - ex, ph - ey + 20.0); }
        default: {}
    }
    let x0 = ex + o.x;
    let y0 = ey + o.y;
    var x = x0;
    var y = y0;
    var vx = A[6u * i + 4u];
    var vy = A[6u * i + 5u];
    if !flow {
        let dir = radians(bc(8u) + (rnd(seed, idx, 4u) - 0.5) * bc(9u));
        let spd = bc(6u) * max(1.0 + (rnd(seed, idx, 5u) * 2.0 - 1.0) * bc(7u), 0.0);
        let vx0 = cos(dir) * spd;
        let vy0 = sin(dir) * spd;
        let d = max(bc(12u), 0.0);
        var fac = age;
        var vfac = 1.0;
        if d >= 1e-4 {
            fac = (1.0 - exp(-d * age)) / d;
            vfac = exp(-d * age);
        }
        x = x0 + vx0 * fac + 0.5 * bc(11u) * age * age;
        y = y0 + vy0 * fac + 0.5 * bc(10u) * age * age;
        vx = vx0 * vfac + bc(11u) * age;
        vy = vy0 * vfac + bc(10u) * age;
    }
    if bc(13u) > 0.0 {
        let f = max(bc(14u), 0.01);
        let amp = bc(13u) * sqrt(min(k, 1.0));
        x += smooth_noise(age * f, (idx * 3u) ^ seed) * amp;
        y += smooth_noise(age * f, (idx * 7u) ^ seed ^ 0x55u) * amp;
    }
    let sv = 1.0 + (rnd(seed, idx, 6u) * 2.0 - 1.0) * bc(17u);
    let size = (bc(15u) + (bc(16u) - bc(15u)) * k) * max(sv, 0.05);
    let rot = radians(rnd(seed, idx, 7u) * 360.0 + age * bc(34u) * (1.0 + (rnd(seed, idx, 8u) * 2.0 - 1.0) * bc(35u)));
    var ca = bc4(18u);
    var cb = bc4(26u);
    var kk = k;
    if pu(7) != 0u {
        if k < 0.5 {
            cb = bc4(22u);
            kk = k * 2.0;
        } else {
            ca = bc4(22u);
            kk = (k - 0.5) * 2.0;
        }
    }
    var c = hue_shift(ca + (cb - ca) * kk, (rnd(seed, idx, 9u) - 0.5) * bc(30u));
    var fin = 1.0;
    if bc(32u) > 0.0 { fin = min(k / bc(32u), 1.0); }
    var fout = 1.0;
    if bc(33u) > 0.0 { fout = min((1.0 - k) / bc(33u), 1.0); }
    c.w *= fin * fout * clamp(bc(31u) / 100.0, 0.0, 1.0);
    if !(c.w > 0.002 && size > 0.05) { return; }
    // drawing: as `draw` / `draw_sprite`
    let scale = bc(36u);
    let cx = x * scale;
    let cy = y * scale;
    var ext: f32;
    if pu(6) > 0u {
        let long = max(size * scale, 0.5);
        var li = 0u;
        for (var l = pu(6); l > 0u; l--) {
            if max(bc(40u + 3u * (l - 1u)), bc(41u + 3u * (l - 1u))) >= long {
                li = l - 1u;
                break;
            }
        }
        let lw = bc(40u + 3u * li);
        let lh = bc(41u + 3u * li);
        let kk2 = long / max(lw, lh);
        let hw = lw * kk2 * 0.5;
        let hh = lh * kk2 * 0.5;
        put_rec(i, 2u, cos(rot));
        put_rec(i, 3u, sin(rot));
        put_rec(i, 16u, bc(42u + 3u * li));
        put_rec(i, 17u, lw);
        put_rec(i, 18u, lh);
        put_rec(i, 19u, kk2);
        ext = sqrt(hw * hw + hh * hh) + 1.0;
    } else {
        let shape = pu(3);
        let r = max(size * scale * 0.5, 0.4);
        var u = vec2<f32>(cos(rot), sin(rot));
        var stretch = 1.0;
        if shape == 4u || shape == 10u {
            let v = max(sqrt(vx * vx + vy * vy), 1e-3);
            u = vec2<f32>(vx / v, vy / v);
            if shape == 4u { stretch = min(1.0 + v * 0.02, 8.0); } else { stretch = min(1.3 + v * 0.003, 2.4); }
        }
        put_rec(i, 2u, u.x);
        put_rec(i, 3u, u.y);
        put_rec(i, 4u, r);
        put_rec(i, 5u, stretch);
        put_rec(i, 6u, f32(shape));
        ext = r * max(stretch, 1.0) + 1.5;
    }
    let bx0 = max(floor(cx - ext), 0.0);
    let bx1 = min(ceil(cx + ext), f32(pu(4)));
    let by0 = max(floor(cy - ext), 0.0);
    let by1 = min(ceil(cy + ext), f32(pu(5)));
    put_rec(i, 0u, cx);
    put_rec(i, 1u, cy);
    put_rec(i, 8u, c.x);
    put_rec(i, 9u, c.y);
    put_rec(i, 10u, c.z);
    put_rec(i, 11u, c.w);
    put_rec(i, 12u, bx0);
    put_rec(i, 13u, bx1);
    put_rec(i, 14u, by0);
    put_rec(i, 15u, by1);
    // alive (the cap comes next); counted even when off screen, as on the CPU
    put_rec(i, 7u, 1.0);
}

var<workgroup> scan: array<u32, 256>;

// Keep the first `max` alive particles (in candidate order): one workgroup.
// 0 candidates 1 max
@compute @workgroup_size(256)
fn part_scan(@builtin(local_invocation_index) li: u32) {
    let count = pu(0);
    let per = (count + 255u) / 256u;
    let a = li * per;
    let b = min(a + per, count);
    var mine = 0u;
    for (var p = a; p < b; p++) {
        if O[p * 20u + 7u] > 0.5 { mine += 1u; }
    }
    scan[li] = mine;
    workgroupBarrier();
    // exclusive prefix of the chunks (Hillis–Steele)
    for (var off = 1u; off < 256u; off *= 2u) {
        var v = 0u;
        if li >= off { v = scan[li - off]; }
        workgroupBarrier();
        scan[li] += v;
        workgroupBarrier();
    }
    var rank = scan[li] - mine;
    for (var p = a; p < b; p++) {
        if O[p * 20u + 7u] > 0.5 {
            if rank >= pu(1) { O[p * 20u + 7u] = 0.0; }
            rank += 1u;
        }
    }
}

fn rec(p: u32, k: u32) -> f32 { return A[p * 20u + k]; }

fn sprite_texel(off: u32, lw: u32, lh: u32, x: i32, y: i32) -> vec4<f32> {
    if x < 0 || y < 0 || x >= i32(lw) || y >= i32(lh) { return vec4<f32>(0.0); }
    let j = 4u * (off + u32(y) * lw + u32(x));
    return vec4<f32>(W[j], W[j + 1u], W[j + 2u], W[j + 3u]);
}

// `Img::sample`: bilinear, transparent outside.
fn sprite_sample(off: u32, lw: u32, lh: u32, sx: f32, sy: f32) -> vec4<f32> {
    let fx = sx - 0.5;
    let fy = sy - 0.5;
    let x0 = floor(fx);
    let y0 = floor(fy);
    let tx = fx - x0;
    let ty = fy - y0;
    let ix = i32(x0);
    let iy = i32(y0);
    let a = sprite_texel(off, lw, lh, ix, iy);
    let b = sprite_texel(off, lw, lh, ix + 1, iy);
    let c = sprite_texel(off, lw, lh, ix, iy + 1);
    let d = sprite_texel(off, lw, lh, ix + 1, iy + 1);
    let top = a + (b - a) * tx;
    let bot = c + (d - c) * tx;
    return top + (bot - top) * ty;
}

const PI: f32 = 3.14159265;
const TAU: f32 = 6.28318531;

// `particles::sdf`. Shapes: 0 glow 1 circle 2 square 3 star 4 spark 5 ring
// 6 heart 7 confetti 8 smoke 9 image 10 flame 11 leaf
fn part_sdf(shape: u32, x: f32, y: f32) -> f32 {
    switch shape {
        case 2u: { return max(abs(x), abs(y)) - 0.85; }
        case 7u: { return max(abs(x) - 1.0, abs(y) - 0.45); }
        case 5u: { return abs(sqrt(x * x + y * y) - 0.85) - 0.15; }
        case 3u: {
            let r = sqrt(x * x + y * y);
            let a = atan2(y, x) + PI / 2.0;
            let q = a * 5.0 / TAU;
            let f = abs((q - floor(q)) * 2.0 - 1.0);
            return r - (0.42 + 0.58 * f);
        }
        case 6u: {
            let hx = x * 1.15;
            let hy = -y * 1.15 + 0.25;
            let b = hx * hx + hy * hy - 1.0;
            let q = b * b * b - hx * hx * hy * hy * hy;
            if q <= 0.0 { return -0.05; }
            return min(q, 1.0) * 0.6;
        }
        case 11u: {
            let d1 = sqrt(x * x + (y - 0.75) * (y - 0.75)) - 1.25;
            let d2 = sqrt(x * x + (y + 0.75) * (y + 0.75)) - 1.25;
            return max(d1, d2) / 0.8;
        }
        default: { return sqrt(x * x + y * y) - 1.0; }
    }
}

var<workgroup> found: array<u32, 256>;
var<workgroup> hits: array<u32, 256>;

// Draw the records A (W the sprite levels): one workgroup per 16 × 16 tile.
// 0 w 1 h 2 tiles across 3 records 4 additive 5 tint 6 sprite
@compute @workgroup_size(256)
fn particles(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let tile = wg.x + wg.y * n.x;
    let w = pu(0);
    let h = pu(1);
    let tx0 = (tile % pu(2)) * 16u;
    let ty0 = (tile / pu(2)) * 16u;
    let x = tx0 + li % 16u;
    let y = ty0 + li / 16u;
    let inside = x < w && y < h && ty0 < h;
    let fx = f32(x) + 0.5;
    let fy = f32(y) + 0.5;
    let additive = pu(4) != 0u;
    let tint = pf(5);
    let sprite = pu(6) != 0u;
    let count = pu(3);
    var px = vec4<f32>(0.0);
    for (var base = 0u; base < count; base += 256u) {
        // which of these 256 particles touch the tile (kept in order)
        let p = base + li;
        var hit = 0u;
        if p < count && rec(p, 7u) > 0.5
            && rec(p, 12u) < f32(tx0 + 16u) && rec(p, 13u) > f32(tx0)
            && rec(p, 14u) < f32(ty0 + 16u) && rec(p, 15u) > f32(ty0) {
            hit = 1u;
        }
        hits[li] = hit;
        workgroupBarrier();
        for (var off = 1u; off < 256u; off *= 2u) {
            var v = 0u;
            if li >= off { v = hits[li - off]; }
            workgroupBarrier();
            hits[li] += v;
            workgroupBarrier();
        }
        if hit == 1u { found[hits[li] - 1u] = p; }
        let total = hits[255];
        workgroupBarrier();
        if inside {
            for (var k = 0u; k < total; k++) {
                let q = found[k];
                if f32(x) < rec(q, 12u) || f32(x) >= rec(q, 13u) || f32(y) < rec(q, 14u) || f32(y) >= rec(q, 15u) { continue; }
                let dx = fx - rec(q, 0u);
                let dy = fy - rec(q, 1u);
                let col = vec4<f32>(rec(q, 8u), rec(q, 9u), rec(q, 10u), rec(q, 11u));
                var rgb: vec3<f32>;
                var a: f32;
                if sprite {
                    let c = rec(q, 2u);
                    let s = rec(q, 3u);
                    let lw = u32(rec(q, 17u));
                    let lh = u32(rec(q, 18u));
                    let kk = rec(q, 19u);
                    let hw = f32(lw) * kk * 0.5;
                    let hh = f32(lh) * kk * 0.5;
                    let lx = dx * c + dy * s;
                    let ly = -dx * s + dy * c;
                    if abs(lx) > hw + 0.5 || abs(ly) > hh + 0.5 { continue; }
                    let t = sprite_sample(u32(rec(q, 16u)), lw, lh, (lx + hw) / kk, (ly + hh) / kk);
                    a = t.w * col.w;
                    if a <= 0.001 { continue; }
                    rgb = (t.xyz * (1.0 - tint) + t.w * col.xyz * tint) * col.w;
                } else {
                    let ux = rec(q, 2u);
                    let uy = rec(q, 3u);
                    let r = rec(q, 4u);
                    let stretch = rec(q, 5u);
                    let shape = u32(rec(q, 6u));
                    let lx = (dx * ux + dy * uy) / (r * stretch);
                    let ly = (-dx * uy + dy * ux) / r;
                    if shape == 10u {
                        let taper = 1.0 - 0.55 * clamp(lx, 0.0, 1.0);
                        let ly2 = ly / max(taper, 0.2);
                        let qq = clamp(1.0 - sqrt(lx * lx + ly2 * ly2), 0.0, 1.0);
                        a = pow(qq, 1.5);
                    } else if shape == 0u || shape == 8u || shape == 4u {
                        let qq = clamp(1.0 - sqrt(lx * lx + ly * ly), 0.0, 1.0);
                        a = qq * qq;
                        if shape == 8u { a = a * 0.6; }
                    } else {
                        a = clamp(0.5 - part_sdf(shape, lx, ly) * r, 0.0, 1.0);
                    }
                    a = a * col.w;
                    if a <= 0.001 { continue; }
                    rgb = col.xyz * a;
                }
                if additive {
                    px = vec4<f32>(min(px.xyz + rgb, vec3<f32>(1.0)), min(px.w + a, 1.0));
                } else {
                    px = vec4<f32>(rgb + px.xyz * (1.0 - a), a + px.w * (1.0 - a));
                }
            }
        }
        workgroupBarrier();
    }
    if inside { put(y * w + x, px); }
}

// ================================================================ draw_title.rs
// Titles as `text::render_title`, from the letters' coverage mask.

fn in_box(x: u32, y: u32, b0: u32) -> bool { return x >= pu(b0) && y >= pu(b0 + 1u) && x < pu(b0 + 2u) && y < pu(b0 + 3u); }

// The mask region A (bw × bh at bx0, by0) in a w × h frame of zeros.
// 0 w 1 bx0 2 by0 3 bw 4 bh
@compute @workgroup_size(256)
fn t_place(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let x = i % pu(0);
    let y = i / pu(0);
    var v = 0.0;
    if x >= pu(1) && y >= pu(2) && x < pu(1) + pu(3) && y < pu(2) + pu(4) {
        v = A[(y - pu(2)) * pu(3) + x - pu(1)];
    }
    O[i] = v;
}

// The RGBA region A (rw × rh at x0, y0) in a frame of zeros. 0 w 1 x0 2 y0 3 rw 4 rh
@compute @workgroup_size(256)
fn t_place4(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let x = i % pu(0);
    let y = i / pu(0);
    var v = vec4<f32>(0.0);
    if x >= pu(1) && y >= pu(2) && x < pu(1) + pu(3) && y < pu(2) + pu(4) {
        v = px_a((y - pu(2)) * pu(3) + x - pu(1));
    }
    put(i, v);
}

// `text::dilate` of the mask A inside the box. 0 w 1 h 2-5 box 6 r
@compute @workgroup_size(256)
fn t_dilate(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let w = pu(0);
    let h = pu(1);
    let x = i % w;
    let y = i / w;
    var m = A[i];
    if in_box(x, y, 2u) {
        let r = pf(6);
        let ri = i32(ceil(r));
        for (var dy = -ri; dy <= ri; dy++) {
            for (var dx = -ri; dx <= ri; dx++) {
                let d = sqrt(f32(dx * dx + dy * dy));
                if d > r + 1.0 { continue; }
                let sx = i32(x) + dx;
                let sy = i32(y) + dy;
                if sx < 0 || sy < 0 || sx >= i32(w) || sy >= i32(h) { continue; }
                m = max(m, A[u32(sy) * w + u32(sx)] * clamp(r + 1.0 - d, 0.0, 1.0));
            }
        }
    }
    O[i] = m;
}

fn sd_round_rect(x: f32, y: f32, hw: f32, hh: f32, r0: f32) -> f32 {
    let r = max(min(min(r0, hw), hh), 0.0);
    let qx = abs(x) - (hw - r);
    let qy = abs(y) - (hh - r);
    return sqrt(max(qx, 0.0) * max(qx, 0.0) + max(qy, 0.0) * max(qy, 0.0)) + min(max(qx, qy), 0.0) - r;
}

fn sd_circle(x: f32, y: f32, cx: f32, cy: f32, r: f32) -> f32 {
    return sqrt((x - cx) * (x - cx) + (y - cy) * (y - cy)) - r;
}

// `text::sd_polygon` of the first `n` points of `v`.
fn sd_poly(v: ptr<function, array<vec2<f32>, 36>>, n: u32, x: f32, y: f32) -> f32 {
    var d = (x - (*v)[0].x) * (x - (*v)[0].x) + (y - (*v)[0].y) * (y - (*v)[0].y);
    var s = 1.0;
    var j = n - 1u;
    for (var i = 0u; i < n; i++) {
        let vi = (*v)[i];
        let vj = (*v)[j];
        let e = vj - vi;
        let wv = vec2<f32>(x, y) - vi;
        let k = clamp((wv.x * e.x + wv.y * e.y) / max(e.x * e.x + e.y * e.y, 1e-6), 0.0, 1.0);
        let b = wv - e * k;
        d = min(d, b.x * b.x + b.y * b.y);
        let c1 = y >= vi.y;
        let c2 = y < vj.y;
        let c3 = e.x * wv.y > e.y * wv.x;
        if (c1 && c2 && c3) || (!c1 && !c2 && !c3) { s = -s; }
        j = i;
    }
    return s * sqrt(d);
}

// Points 0.. of the burst / shout outlines from A (made on the CPU).
fn poly_from_a(v: ptr<function, array<vec2<f32>, 36>>, first: u32, n: u32) {
    for (var i = 0u; i < n; i++) { (*v)[i] = vec2<f32>(A[2u * (first + i)], A[2u * (first + i) + 1u]); }
}

// `text::box_sdf`. Shapes in `BoxShape` order.
fn box_sdf(shape: u32, x: f32, y: f32, hw: f32, hh: f32, r: f32, line: f32) -> f32 {
    var v: array<vec2<f32>, 36>;
    switch shape {
        case 1u: { return sd_round_rect(x, y, hw + hh * 0.35, hh, hh); }
        case 2u: {
            let k = 0.32;
            return sd_round_rect(x + y * k, y, hw + hh * k * 0.5, hh, r) * 0.95;
        }
        case 3u: {
            let c = min(max(hh * 0.4, r), hh);
            v[0] = vec2<f32>(-hw + c, -hh); v[1] = vec2<f32>(hw, -hh); v[2] = vec2<f32>(hw, hh - c);
            v[3] = vec2<f32>(hw - c, hh); v[4] = vec2<f32>(-hw, hh); v[5] = vec2<f32>(-hw, -hh + c);
            return sd_poly(&v, 6u, x, y);
        }
        case 4u: {
            let e = hh * 0.6;
            v[0] = vec2<f32>(-hw - e, 0.0); v[1] = vec2<f32>(-hw, -hh); v[2] = vec2<f32>(hw, -hh);
            v[3] = vec2<f32>(hw + e, 0.0); v[4] = vec2<f32>(hw, hh); v[5] = vec2<f32>(-hw, hh);
            return sd_poly(&v, 6u, x, y);
        }
        case 5u: {
            v[0] = vec2<f32>(-hw, -hh); v[1] = vec2<f32>(hw, -hh); v[2] = vec2<f32>(hw + hh * 0.9, 0.0);
            v[3] = vec2<f32>(hw, hh); v[4] = vec2<f32>(-hw, hh);
            return sd_poly(&v, 5u, x, y);
        }
        case 6u: {
            let tip = hh * 0.85;
            v[0] = vec2<f32>(-hw - tip, 0.0); v[1] = vec2<f32>(-hw, -hh); v[2] = vec2<f32>(hw, -hh);
            v[3] = vec2<f32>(hw, hh); v[4] = vec2<f32>(-hw, hh);
            return max(sd_poly(&v, 5u, x, y), -sd_circle(x, y, -hw - tip * 0.35, 0.0, hh * 0.16));
        }
        case 7u: {
            let e = hh * 0.9;
            let nn = hh * 0.45;
            v[0] = vec2<f32>(-hw - e, -hh); v[1] = vec2<f32>(hw + e, -hh); v[2] = vec2<f32>(hw + e - nn, 0.0);
            v[3] = vec2<f32>(hw + e, hh); v[4] = vec2<f32>(-hw - e, hh); v[5] = vec2<f32>(-hw - e + nn, 0.0);
            return sd_poly(&v, 6u, x, y);
        }
        case 8u: {
            let body = sd_round_rect(x, y, hw, hh, max(r, hh * 0.45));
            v[0] = vec2<f32>(-hw * 0.55, hh * 0.5); v[1] = vec2<f32>(-hw * 0.2, hh * 0.5); v[2] = vec2<f32>(-hw * 0.65, hh + hh * 0.85);
            return min(body, sd_poly(&v, 3u, x, y));
        }
        case 9u: {
            let body = sd_round_rect(x, y, hw, hh, hh);
            let b1 = sd_circle(x, y, -hw * 0.6, hh * 1.45, hh * 0.32);
            let b2 = sd_circle(x, y, -hw * 0.75, hh * 2.1, hh * 0.18);
            return min(min(body, b1), b2);
        }
        case 10u: {
            let a = hw * 1.2;
            let b = hh * 1.45;
            let k0 = sqrt((x / a) * (x / a) + (y / b) * (y / b));
            let k1 = max(sqrt((x / (a * a)) * (x / (a * a)) + (y / (b * b)) * (y / (b * b))), 1e-6);
            return k0 * (k0 - 1.0) / k1;
        }
        case 11u: {
            let th = max(line, 3.0);
            return sd_round_rect(x, y - (hh - th / 2.0), hw, th / 2.0, min(r, th / 2.0));
        }
        case 12u: {
            let th = max(line, 3.0);
            let band = abs(sd_round_rect(x, y, hw, hh, r) + th / 2.0) - th / 2.0;
            let l = min(hw, hh) * 0.55;
            return max(band, max(hw - l - abs(x), hh - l - abs(y)));
        }
        case 13u: {
            poly_from_a(&v, 0u, 26u);
            return sd_poly(&v, 26u, x, y);
        }
        case 14u: {
            poly_from_a(&v, 0u, 36u);
            let body = sd_poly(&v, 36u, x, y);
            poly_from_a(&v, 36u, 3u);
            return min(body, sd_poly(&v, 3u, x, y));
        }
        default: { return sd_round_rect(x, y, hw, hh, r); }
    }
}

// `text::draw_box` (drawn shapes) into a frame of zeros.
// 0 w 1 shape 2 ccx 3 ccy 4 hw 5 hh 6 r 7 border 8 line 9-12 fill 13-16 border colour
// 17 x0 18 x1 20 y0 21 y1
@compute @workgroup_size(256)
fn t_box(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let x = i % pu(0);
    let y = i / pu(0);
    var o = vec4<f32>(0.0);
    if x >= pu(17) && x < pu(18) && y >= pu(20) && y < pu(21) {
        let shape = pu(1);
        let lx = f32(x) + 0.5 - pf(2);
        let ly = f32(y) + 0.5 - pf(3);
        let d = box_sdf(shape, lx, ly, pf(4), pf(5), pf(6), pf(8));
        let fill = vec4<f32>(pf(9), pf(10), pf(11), pf(12));
        let bcol0 = vec4<f32>(pf(13), pf(14), pf(15), pf(16));
        let bw = pf(7);
        var fa = 0.0;
        var ba = 0.0;
        var bcol = bcol0;
        if shape == 12u {
            ba = clamp(0.5 - d, 0.0, 1.0) * fill.w;
            bcol = fill;
        } else {
            fa = clamp(0.5 - d, 0.0, 1.0) * fill.w;
            if bw > 0.0 { ba = clamp(0.5 - (abs(d + bw / 2.0) - bw / 2.0), 0.0, 1.0) * bcol0.w; }
        }
        if fa > 0.0 || ba > 0.0 {
            o = vec4<f32>(bcol.xyz * ba + fill.xyz * fa * (1.0 - ba), ba + fa * (1.0 - ba));
        }
    }
    put(i, o);
}

// A colour where the mask A (moved by `off`) is, inside the box.
// 0 w 1 h 2-5 box 6 off (i32) 7-10 colour
@compute @workgroup_size(256)
fn t_tint(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let w = pu(0);
    let h = pu(1);
    let x = i % w;
    let y = i / w;
    var o = vec4<f32>(0.0);
    let off = bitcast<i32>(pu(6));
    let sx = i32(x) - off;
    let sy = i32(y) - off;
    if in_box(x, y, 2u) && sx >= 0 && sy >= 0 && sx < i32(w) && sy < i32(h) {
        let a = A[u32(sy) * w + u32(sx)] * pf(10);
        o = vec4<f32>(vec3<f32>(pf(7), pf(8), pf(9)) * a, a);
    }
    put(i, o);
}

// O = min(O × k, top) on every channel. 0 k 1 top
@compute @workgroup_size(256)
fn t_mul(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    O[i] = min(O[i] * pf(0), pf(1));
}

// A over O (in place), `img::composite` Normal / Screen at full opacity. 0 screen
@compute @workgroup_size(256)
fn t_over(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let s = px_a(i);
    if s.w <= 1e-6 { return; }
    let d = vec4<f32>(O[4u * i], O[4u * i + 1u], O[4u * i + 2u], O[4u * i + 3u]);
    if pu(0) == 0u {
        put(i, vec4<f32>(s.xyz + d.xyz * (1.0 - s.w), s.w + d.w * (1.0 - s.w)));
        return;
    }
    let da = d.w;
    let sc = s.xyz / s.w;
    var dc = vec3<f32>(0.0);
    if da > 1e-6 { dc = d.xyz / da; }
    let blended = dc + sc - dc * sc;
    let c = (1.0 - da) * sc + da * blended;
    put(i, vec4<f32>(s.w * c + (1.0 - s.w) * d.xyz, s.w + da * (1.0 - s.w)));
}

// The letters (mask A, outline mask B) filled and outlined, over O (in place).
// 0 w 1-4 box 5-8 fill 9-12 gradient end 13 flags (1 gradient, 2 outline)
// 14 sin 15 cos 16 half extent 17 centre x 18 centre y 20-23 outline colour
@compute @workgroup_size(256)
fn t_fill(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let x = i % pu(0);
    let y = i / pu(0);
    if !in_box(x, y, 1u) { return; }
    var fill = vec4<f32>(pf(5), pf(6), pf(7), pf(8));
    if (pu(13) & 1u) != 0u {
        let tt = clamp(0.5 + ((f32(x) - pf(17)) * pf(15) + (f32(y) - pf(18)) * pf(14)) / (2.0 * pf(16)), 0.0, 1.0);
        fill = fill + (vec4<f32>(pf(9), pf(10), pf(11), pf(12)) - fill) * tt;
    }
    let oc = vec4<f32>(pf(20), pf(21), pf(22), pf(23));
    let f = A[i] * fill.w;
    var o = 0.0;
    if (pu(13) & 2u) != 0u { o = B[i] * oc.w; }
    let a = f + o * (1.0 - f);
    if a <= 0.0 { return; }
    let s = vec4<f32>(fill.xyz * f + oc.xyz * o * (1.0 - f), a);
    if s.w <= 1e-6 { return; }
    let d = vec4<f32>(O[4u * i], O[4u * i + 1u], O[4u * i + 2u], O[4u * i + 3u]);
    put(i, vec4<f32>(s.xyz + d.xyz * (1.0 - s.w), s.w + d.w * (1.0 - s.w)));
}

// ================================================================ track.rs
// `tracking::match_step`: the normalised cross-correlation of the template A
// ((2r+1)², mean taken off) with the grey frame B at each offset of the
// search window. 0 w 1 h 2 cx 3 cy (i32) 4 r 5 search 6 template norm
@compute @workgroup_size(256)
fn ncc(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let w = i32(pu(0));
    let h = i32(pu(1));
    let r = i32(pu(4));
    let s = i32(pu(5));
    let side = 2 * s + 1;
    let bx = bitcast<i32>(pu(2)) + i32(i) % side - s;
    let by = bitcast<i32>(pu(3)) + i32(i) / side - s;
    var sum = 0.0;
    for (var dy = -r; dy <= r; dy++) {
        for (var dx = -r; dx <= r; dx++) {
            sum += B[clamp(by + dy, 0, h - 1) * w + clamp(bx + dx, 0, w - 1)];
        }
    }
    let cnt = f32((2 * r + 1) * (2 * r + 1));
    let m = sum / cnt;
    var num = 0.0;
    var den = 0.0;
    var k = 0u;
    for (var dy = -r; dy <= r; dy++) {
        for (var dx = -r; dx <= r; dx++) {
            let d = B[clamp(by + dy, 0, h - 1) * w + clamp(bx + dx, 0, w - 1)] - m;
            num += A[k] * d;
            den += d * d;
            k++;
        }
    }
    if den < 1e-6 { O[i] = -1.0; } else { O[i] = num / (pf(6) * sqrt(den)); }
}

// ================================================================ draw_motion.rs
// `motion::MotionGraphic::render`: every copy of every layer, bottom first.
// A: records of 32 (see draw_motion.rs), W: icon and text pictures.
// 0 w 1 h 2 copies 3-6 background (premultiplied)
fn remf(x: f32, m: f32) -> f32 { return x - floor(x / m) * m; }

fn mg_sdf(kind: u32, p0: f32, p1: f32, p2: f32, x: f32, y: f32, trim: f32) -> f32 {
    switch kind {
        case 0u: {
            let hw = p0 / 2.0;
            let hh = p1 / 2.0;
            let r = max(min(min(p2, hw), hh), 0.0);
            let qx = abs(x) - (hw - r);
            let qy = abs(y) - (hh - r);
            let d = sqrt(max(qx, 0.0) * max(qx, 0.0) + max(qy, 0.0) * max(qy, 0.0)) + min(max(qx, qy), 0.0) - r;
            return max(d, x - (-hw + p0 * trim));
        }
        case 1u: {
            let a = max(p0 / 2.0, 0.5);
            let b = max(p1 / 2.0, 0.5);
            let d = (sqrt((x / a) * (x / a) + (y / b) * (y / b)) - 1.0) * min(a, b);
            if trim < 0.999 && (atan2(y, x) + PI) / TAU > trim { return max(d, 1.0); }
            return d;
        }
        case 2u: {
            let n = max(p0, 2.0);
            let r = sqrt(x * x + y * y);
            let a = atan2(y, x) + PI / 2.0;
            let f = abs(remf(a * n / TAU, 1.0) * 2.0 - 1.0);
            return r - (p1 + (p2 - p1) * f) * max(trim, 0.0);
        }
        case 3u: {
            let n = max(p0, 3.0);
            let a = atan2(y, x) + PI / 2.0;
            let seg = TAU / n;
            let k = cos(seg / 2.0) / cos(remf(a, seg) - seg / 2.0);
            return sqrt(x * x + y * y) - p1 * k * max(trim, 0.0);
        }
        case 4u: {
            let x0 = -p0 / 2.0;
            let x1 = x0 + p0 * trim;
            let cx = clamp(x, x0, max(x1, x0));
            return sqrt((x - cx) * (x - cx) + y * y) - p1 / 2.0;
        }
        default: {
            let r = sqrt(x * x + y * y);
            let d = abs(r - p0) - p1 / 2.0;
            if trim < 0.999 && remf(atan2(x, -y) / TAU, 1.0) > trim { return max(d, 1.0); }
            return d;
        }
    }
}

fn atlas_px(off: u32, w: i32, h: i32, x: i32, y: i32) -> vec4<f32> {
    if x < 0 || y < 0 || x >= w || y >= h { return vec4<f32>(0.0); }
    let i = off + u32(y * w + x);
    return vec4<f32>(W[4u * i], W[4u * i + 1u], W[4u * i + 2u], W[4u * i + 3u]);
}

// `Img::sample`: bilinear, transparent outside
fn atlas_sample(off: u32, w: i32, h: i32, u: f32, v: f32) -> vec4<f32> {
    let fx = u - 0.5;
    let fy = v - 0.5;
    let x0 = floor(fx);
    let y0 = floor(fy);
    let tx = fx - x0;
    let ty = fy - y0;
    let xi = i32(x0);
    let yi = i32(y0);
    let a = atlas_px(off, w, h, xi, yi);
    let b = atlas_px(off, w, h, xi + 1, yi);
    let c = atlas_px(off, w, h, xi, yi + 1);
    let d = atlas_px(off, w, h, xi + 1, yi + 1);
    let top = a + (b - a) * tx;
    let bot = c + (d - c) * tx;
    return top + (bot - top) * ty;
}

@compute @workgroup_size(256)
fn mg(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let w = pu(0);
    let xi = i % w;
    let yi = i / w;
    let x = f32(xi);
    let y = f32(yi);
    var p = vec4<f32>(pf(3), pf(4), pf(5), pf(6));
    for (var k = 0u; k < pu(2); k++) {
        let r = k * 32u;
        if x < A[r + 1u] || y < A[r + 2u] || x >= A[r + 3u] || y >= A[r + 4u] { continue; }
        let kind = u32(A[r]);
        let additive = A[r + 14u] > 0.5;
        if kind == 7u {
            // a text copy drawn on the CPU (cropped), composited as `img::composite`
            let s = atlas_px(bitcast<u32>(A[r + 25u]), i32(A[r + 3u] - A[r + 1u]), i32(A[r + 4u] - A[r + 2u]), i32(x - A[r + 1u]), i32(y - A[r + 2u]));
            let sa = s.w;
            if sa <= 1e-6 { continue; }
            if !additive {
                p = vec4<f32>(s.xyz + p.xyz * (1.0 - sa), sa + p.w * (1.0 - sa));
            } else {
                let da = p.w;
                let sc = s.xyz / s.w;
                var dc = vec3<f32>(0.0);
                if da > 1e-6 { dc = p.xyz / da; }
                let c = (1.0 - da) * sc + da * min(dc + sc, vec3<f32>(1.0));
                p = vec4<f32>(sa * c + (1.0 - sa) * p.xyz, sa + da * (1.0 - sa));
            }
            continue;
        }
        let dx = x + 0.5 - A[r + 5u];
        let dy = y + 0.5 - A[r + 6u];
        let rs = A[r + 7u];
        let rc = A[r + 8u];
        let inv = A[r + 9u];
        let lx = (dx * rc + dy * rs) * inv - A[r + 10u];
        let ly = (-dx * rs + dy * rc) * inv - A[r + 11u];
        let op = A[r + 12u];
        let trim = A[r + 13u];
        var c = vec3<f32>(0.0);
        var a = 0.0;
        if kind == 6u {
            let rw = i32(A[r + 26u]);
            let rh = i32(A[r + 27u]);
            let half = A[r + 28u];
            let rpx = A[r + 29u];
            let u = (lx + half) * rpx;
            let v = (ly + half) * rpx;
            if u < -1.0 || v < -1.0 || u > f32(rw) + 1.0 || v > f32(rh) + 1.0 { continue; }
            var reveal = 1.0;
            if trim < 0.999 { reveal = clamp((trim * f32(rw) - u) * 0.5 + 0.5, 0.0, 1.0); }
            let s = atlas_sample(bitcast<u32>(A[r + 25u]), rw, rh, u, v);
            a = s.w * op * reveal;
            c = s.xyz * (op * reveal);
        } else {
            let pxl = A[r + 15u];
            let fill = vec4<f32>(A[r + 16u], A[r + 17u], A[r + 18u], A[r + 19u]);
            let stroke = vec4<f32>(A[r + 20u], A[r + 21u], A[r + 22u], A[r + 23u]);
            let sw = A[r + 24u];
            let d = mg_sdf(kind, A[r + 25u], A[r + 26u], A[r + 27u], lx, ly, trim) / pxl;
            let fa = fill.w * clamp(0.5 - d, 0.0, 1.0);
            var sa = 0.0;
            if sw > 0.0 { sa = stroke.w * clamp(0.5 - (abs(d * pxl) - sw / 2.0) / pxl, 0.0, 1.0); }
            a = (sa + fa * (1.0 - sa)) * op;
            c = (stroke.xyz * sa + fill.xyz * fa * (1.0 - sa)) * op;
        }
        if a <= 0.001 { continue; }
        if additive {
            p = min(p + vec4<f32>(c, a), vec4<f32>(1.0));
        } else {
            p = vec4<f32>(c + p.xyz * (1.0 - a), a + p.w * (1.0 - a));
        }
    }
    put(i, p);
}
