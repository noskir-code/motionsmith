// Neural-network layers for `nn.rs`: NCHW float tensors, batch 1.
//
// Every kernel shares one layout: 32 u32 parameters, inputs a and b, the
// layer's constants w, and the output.

struct Params { u: array<vec4<u32>, 8> }

@group(0) @binding(0) var<uniform> P: Params;
@group(0) @binding(1) var<storage, read> A: array<f32>;
@group(0) @binding(2) var<storage, read> B: array<f32>;
@group(0) @binding(3) var<storage, read> W: array<f32>;
@group(0) @binding(4) var<storage, read_write> O: array<f32>;

fn pu(i: u32) -> u32 { return P.u[i / 4u][i % 4u]; }
fn pf(i: u32) -> f32 { return bitcast<f32>(pu(i)); }

// Thread number across a 2-D dispatch of 256-wide workgroups.
fn tid(g: vec3<u32>, n: vec3<u32>) -> u32 { return g.x + g.y * n.x * 256u; }

fn activate(v: f32, act: u32, c: u32) -> f32 {
    switch act {
        case 1u: { return max(v, 0.0); }
        case 2u: { return select(v * W[pu(17) + c], v, v >= 0.0); }
        case 3u: { return 1.0 / (1.0 + exp(-v)); }
        default: { return v; }
    }
}

// ---------------------------------------------------------------- convolution
// 0 Cin 1 H 2 W 3 Cout 4 OH 5 OW 6 KH 7 KW 8 SH 9 SW 10 PT 11 PL 12 DH 13 DW
// 14 group 15 act 16 bias offset (or none) 17 slope offset 18 subtract b[0]
// 19 total threads. Weights [Cout][Cin/group][KH][KW] at the start of W.
const NONE: u32 = 0xffffffffu;

fn conv_in(c: u32, iy: u32, ix: u32, sub: f32) -> f32 {
    return A[(c * pu(1) + iy) * pu(2) + ix] - sub;
}

// Four output channels per thread (a group's outputs are a multiple of 4).
@compute @workgroup_size(256)
fn conv4(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let hw = pu(4) * pu(5);
    let px = i % hw;
    let oc0 = (i / hw) * 4u;
    let oy = px / pu(5);
    let ox = px % pu(5);
    let cin_g = pu(0) / pu(14);
    let cout_g = pu(3) / pu(14);
    let grp = oc0 / cout_g;
    let kk = pu(6) * pu(7);
    let wst = cin_g * kk;
    var sub = 0.0;
    if pu(18) != 0u { sub = B[0]; }
    var acc = vec4<f32>(0.0);
    for (var ic = 0u; ic < cin_g; ic++) {
        let c = grp * cin_g + ic;
        for (var ky = 0u; ky < pu(6); ky++) {
            let iy = i32(oy * pu(8) + ky * pu(12)) - i32(pu(10));
            if iy < 0 || iy >= i32(pu(1)) { continue; }
            for (var kx = 0u; kx < pu(7); kx++) {
                let ix = i32(ox * pu(9) + kx * pu(13)) - i32(pu(11));
                if ix < 0 || ix >= i32(pu(2)) { continue; }
                let x = conv_in(c, u32(iy), u32(ix), sub);
                let wi = oc0 * wst + ic * kk + ky * pu(7) + kx;
                acc += x * vec4<f32>(W[wi], W[wi + wst], W[wi + 2u * wst], W[wi + 3u * wst]);
            }
        }
    }
    for (var k = 0u; k < 4u; k++) {
        let oc = oc0 + k;
        var v = acc[k];
        if pu(16) != NONE { v += W[pu(16) + oc]; }
        O[oc * hw + px] = activate(v, pu(15), oc);
    }
}

// One output channel per thread (depthwise and odd group sizes).
@compute @workgroup_size(256)
fn conv1(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let hw = pu(4) * pu(5);
    let px = i % hw;
    let oc = i / hw;
    let oy = px / pu(5);
    let ox = px % pu(5);
    let cin_g = pu(0) / pu(14);
    let cout_g = pu(3) / pu(14);
    let grp = oc / cout_g;
    let kk = pu(6) * pu(7);
    var sub = 0.0;
    if pu(18) != 0u { sub = B[0]; }
    var acc = 0.0;
    for (var ic = 0u; ic < cin_g; ic++) {
        let c = grp * cin_g + ic;
        for (var ky = 0u; ky < pu(6); ky++) {
            let iy = i32(oy * pu(8) + ky * pu(12)) - i32(pu(10));
            if iy < 0 || iy >= i32(pu(1)) { continue; }
            for (var kx = 0u; kx < pu(7); kx++) {
                let ix = i32(ox * pu(9) + kx * pu(13)) - i32(pu(11));
                if ix < 0 || ix >= i32(pu(2)) { continue; }
                acc += conv_in(c, u32(iy), u32(ix), sub) * W[(oc * cin_g + ic) * kk + ky * pu(7) + kx];
            }
        }
    }
    if pu(16) != NONE { acc += W[pu(16) + oc]; }
    O[oc * hw + px] = activate(acc, pu(15), oc);
}

// ---------------------------------------------------------------- max pooling
// 0 C 1 H 2 W 3 OH 4 OW 5 KH 6 KW 7 SH 8 SW 9 PT 10 PL 19 total
@compute @workgroup_size(256)
fn maxpool(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let hw = pu(3) * pu(4);
    let c = i / hw;
    let oy = (i % hw) / pu(4);
    let ox = i % pu(4);
    var m = -3.4e38;
    for (var ky = 0u; ky < pu(5); ky++) {
        let iy = i32(oy * pu(7) + ky) - i32(pu(9));
        if iy < 0 || iy >= i32(pu(1)) { continue; }
        for (var kx = 0u; kx < pu(6); kx++) {
            let ix = i32(ox * pu(8) + kx) - i32(pu(10));
            if ix < 0 || ix >= i32(pu(2)) { continue; }
            m = max(m, A[(c * pu(1) + u32(iy)) * pu(2) + u32(ix)]);
        }
    }
    O[i] = m;
}

// ---------------------------------------------------------------- element-wise
// 0 kind 1 C 2 HW 19 total
// kinds: 0 copy, 1 relu, 2 sigmoid, 3 channel affine (W = scale[C], bias[C]),
// 4 quantize to u8 (B[0] scale, W[0] zero point)
@compute @workgroup_size(256)
fn unary(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let x = A[i];
    var v = x;
    switch pu(0) {
        case 1u: { v = max(x, 0.0); }
        case 2u: { v = 1.0 / (1.0 + exp(-x)); }
        case 3u: {
            let c = (i / pu(2)) % pu(1);
            v = x * W[c] + W[pu(1) + c];
        }
        case 4u: {
            let s = B[0];
            v = select(0.0, clamp(round(x / s) + W[0], 0.0, 255.0), s > 0.0);
        }
        default: {}
    }
    O[i] = v;
}

// Broadcasting a ∘ b over up to six dimensions.
// 0 kind (0 add, 1 sub, 2 mul, 3 div, 4 prelu) 1..6 output dims
// 7..12 a strides 13..18 b strides 19 total
@compute @workgroup_size(256)
fn binary(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    var r = i;
    var ia = 0u;
    var ib = 0u;
    for (var d = 6u; d >= 1u; d--) {
        let k = r % pu(d);
        r = r / pu(d);
        ia += k * pu(6u + d);
        ib += k * pu(12u + d);
    }
    let a = A[ia];
    let b = B[ib];
    var v = 0.0;
    switch pu(0) {
        case 0u: { v = a + b; }
        case 1u: { v = a - b; }
        case 2u: { v = a * b; }
        case 3u: { v = a / b; }
        default: { v = select(a * b, a, a >= 0.0); }
    }
    O[i] = v;
}

// Axis permutation: 1..6 output dims, 7..12 the input stride of each.
@compute @workgroup_size(256)
fn transpose(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    var r = i;
    var ia = 0u;
    for (var d = 6u; d >= 1u; d--) {
        let k = r % pu(d);
        r = r / pu(d);
        ia += k * pu(6u + d);
    }
    O[i] = A[ia];
}

// Copy one input of a concatenation: 0 input chunk 1 output chunk 2 offset.
@compute @workgroup_size(256)
fn concat(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    O[(i / pu(0)) * pu(1) + pu(2) + i % pu(0)] = A[i];
}

// ---------------------------------------------------------------- resize
// 0 C 1 H 2 W 3 OH 4 OW 5 mode (0 nearest, 1 linear) 6 coordinates
// (0 half_pixel, 1 pytorch_half_pixel, 2 asymmetric, 3 align_corners)
// 7 nearest rounding (0 round_prefer_floor, 1 round_prefer_ceil, 2 floor, 3 ceil)
// 8 scale y 9 scale x (f32)
fn source_coord(o: u32, inn: u32, out: u32, scale: f32) -> f32 {
    let x = f32(o);
    switch pu(6) {
        case 1u: { return select(0.0, (x + 0.5) / scale - 0.5, out > 1u); }
        case 2u: { return x / scale; }
        case 3u: { return select(0.0, x * f32(inn - 1u) / f32(out - 1u), out > 1u); }
        default: { return (x + 0.5) / scale - 0.5; }
    }
}

fn nearest(x: f32, inn: u32) -> u32 {
    var v = 0.0;
    switch pu(7) {
        case 1u: { v = select(round(x), floor(x) + 1.0, fract(x) == 0.5); }
        case 2u: { v = floor(x); }
        case 3u: { v = ceil(x); }
        default: { v = select(round(x), floor(x), fract(x) == 0.5); }
    }
    return u32(clamp(v, 0.0, f32(inn - 1u)));
}

@compute @workgroup_size(256)
fn resize(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = tid(g, n);
    if i >= pu(19) { return; }
    let h = pu(1);
    let w = pu(2);
    let oh = pu(3);
    let ow = pu(4);
    let c = i / (oh * ow);
    let oy = (i / ow) % oh;
    let ox = i % ow;
    let base = c * h * w;
    let sy = source_coord(oy, h, oh, pf(8));
    let sx = source_coord(ox, w, ow, pf(9));
    if pu(5) == 0u {
        O[i] = A[base + nearest(sy, h) * w + nearest(sx, w)];
        return;
    }
    let y = clamp(sy, 0.0, f32(h - 1u));
    let x = clamp(sx, 0.0, f32(w - 1u));
    let y0 = u32(floor(y));
    let x0 = u32(floor(x));
    let y1 = min(y0 + 1u, h - 1u);
    let x1 = min(x0 + 1u, w - 1u);
    let fy = y - f32(y0);
    let fx = x - f32(x0);
    let top = A[base + y0 * w + x0] * (1.0 - fx) + A[base + y0 * w + x1] * fx;
    let bot = A[base + y1 * w + x0] * (1.0 - fx) + A[base + y1 * w + x1] * fx;
    O[i] = top * (1.0 - fy) + bot * fy;
}

// ---------------------------------------------------------------- gemm
// Y[M,N] = alpha · A'·B' + beta · C (C in W, broadcast by its strides), one
// workgroup per output summing K across its threads.
// 0 M 1 N 2 K 3 transA 4 transB 5 alpha 6 beta 7 has C 8 C row stride
// 9 C column stride 19 total
var<workgroup> part: array<f32, 256>;

@compute @workgroup_size(256)
fn gemm(@builtin(local_invocation_id) l: vec3<u32>, @builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) n: vec3<u32>) {
    let i = wg.x + wg.y * n.x;
    let m = i / pu(1);
    let col = i % pu(1);
    let k = pu(2);
    var acc = 0.0;
    if i < pu(19) {
        for (var j = l.x; j < k; j += 256u) {
            let a = select(A[m * k + j], A[j * pu(0) + m], pu(3) != 0u);
            let b = select(B[j * pu(1) + col], B[col * k + j], pu(4) != 0u);
            acc += a * b;
        }
    }
    part[l.x] = acc;
    workgroupBarrier();
    for (var s = 128u; s > 0u; s >>= 1u) {
        if l.x < s { part[l.x] += part[l.x + s]; }
        workgroupBarrier();
    }
    if l.x == 0u && i < pu(19) {
        var v = pf(5) * part[0];
        if pu(7) != 0u { v += pf(6) * W[m * pu(8) + col * pu(9)]; }
        O[i] = v;
    }
}

// ---------------------------------------------------------------- dynamic quantization
// min and max (with 0) of a: 256 partial pairs, then the u8 scale or zero point.
var<workgroup> lo: array<f32, 256>;
var<workgroup> hi: array<f32, 256>;

// 0 count; dispatched as 256 workgroups.
@compute @workgroup_size(256)
fn minmax(@builtin(local_invocation_id) l: vec3<u32>, @builtin(workgroup_id) wg: vec3<u32>) {
    var a = 0.0;
    var b = 0.0;
    for (var i = wg.x * 256u + l.x; i < pu(0); i += 65536u) {
        a = min(a, A[i]);
        b = max(b, A[i]);
    }
    lo[l.x] = a;
    hi[l.x] = b;
    workgroupBarrier();
    for (var s = 128u; s > 0u; s >>= 1u) {
        if l.x < s {
            lo[l.x] = min(lo[l.x], lo[l.x + s]);
            hi[l.x] = max(hi[l.x], hi[l.x + s]);
        }
        workgroupBarrier();
    }
    if l.x == 0u {
        O[wg.x * 2u] = lo[0];
        O[wg.x * 2u + 1u] = hi[0];
    }
}

// 0 which (0 scale, 1 zero point); a holds the 256 partial pairs.
@compute @workgroup_size(1)
fn qparams() {
    var a = 0.0;
    var b = 0.0;
    for (var i = 0u; i < 256u; i++) {
        a = min(a, A[2u * i]);
        b = max(b, A[2u * i + 1u]);
    }
    let scale = (b - a) / 255.0;
    if pu(0) == 0u {
        O[0] = scale;
    } else {
        O[0] = select(0.0, clamp(round(-a / scale), 0.0, 255.0), scale > 0.0);
    }
}
