//! Point tracking on the GPU: the normalised cross-correlation of
//! `tracking::match_step`, one thread per offset of the search window.

use super::flow::{Builder, NO, Prog, program};

/// The NCC score of the mean-subtracted template `tpl` ((2r+1)², norm
/// `tnorm`) at every offset of the (2·search+1)² window around (cx, cy) in
/// the grey frame `next` (w × h), in the order of `tracking::match_step`.
#[allow(clippy::too_many_arguments)]
pub fn scores(tpl: &[f32], tnorm: f32, next: &[f32], w: usize, h: usize, c: (isize, isize), r: usize, search: usize) -> Option<Vec<f32>> {
    let side = 2 * search + 1;
    let n = side * side;
    if w == 0 || h == 0 || next.len() != w * h || tpl.len() != (2 * r + 1) * (2 * r + 1) || n > w * h * 4 {
        return None;
    }
    let prog = program(format!("ncc {w}x{h} r{r} s{search}"), || {
        let mut bd = Builder::default();
        let t = bd.buf(tpl.len());
        let g = bd.buf(w * h);
        let out = bd.buf(n);
        bd.step("ncc", &[], [t, g, NO, NO], out, n);
        Prog::build(bd, w, h, vec![t, g], out, None)
    })?;
    let mut p = [0u32; 32];
    p[..7].copy_from_slice(&[w as u32, h as u32, c.0 as i32 as u32, c.1 as i32 as u32, r as u32, search as u32, tnorm.to_bits()]);
    p[19] = n as u32;
    prog.run_floats(&[bytemuck::cast_slice(tpl), bytemuck::cast_slice(next)], Some(&[p]), n)
}

/// Whether there is a GPU to score on.
#[cfg(test)]
pub fn available() -> bool {
    super::nn::gpu().is_some()
}
