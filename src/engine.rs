//! Une medida, limpieza y revelado. Todo se calcula por teselas: la vista previa solo procesa lo
//! que se ve y la exportación usa exactamente el mismo código con poca memoria.
use crate::bm3d::{self, Block, Spectrum, Tile, MARGIN};
use crate::color::{demosaic, DM};
use crate::load::{Photo, Pixels};
use crate::noise::{fit_linear, sample_plane, Vst};
use rayon::prelude::*;

/// Ajustes del usuario, de 0 a 100.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Params {
    pub luma: f32,
    pub chroma: f32,
    pub detail: f32,
    pub shadows: f32,
    pub hot: bool,
}

impl Params {
    pub const SOFT: Params = Params { luma: 30.0, chroma: 45.0, detail: 60.0, shadows: 0.0, hot: true };
    pub const NORMAL: Params = Params { luma: 50.0, chroma: 50.0, detail: 40.0, shadows: 0.0, hot: true };
    pub const STRONG: Params = Params { luma: 75.0, chroma: 75.0, detail: 15.0, shadows: 0.0, hot: true };
}

/// Fuerza del filtro. Hasta 50 el filtro es siempre el óptimo y lo que cambia es la mezcla con
/// la foto original (ver `mix`): filtrar a medias dejaría motas sueltas en lugar de menos grano.
fn strength(s: f32) -> f32 {
    if s <= 0.0 { 0.0 } else { 1.0 + (s - 50.0).max(0.0) / 50.0 * 0.9 }
}
fn mix(s: f32) -> f32 {
    (s / 50.0).clamp(0.0, 1.0)
}

/// Resultado de medir una foto. Se calcula una sola vez, al abrirla.
pub struct Prep {
    vst: Vec<Vst>,
    m: M4,
    /// Escala de los canales de color (solo JPEG).
    cs: [f32; 2],
    spec: Spectrum,
    low: Low,
    low_spec: Spectrum,
    dark: f32,
    /// Grano medido con luz media, en tanto por ciento de la señal.
    pub noise_pct: f32,
}

/// Copia reducida, para las manchas de color grandes que un bloque de 8x8 no abarca.
struct Low {
    w: usize,
    h: usize,
    ch: Vec<Vec<f32>>,
}
const F: usize = 4;

/// Corrección de baja frecuencia para unos ajustes concretos.
pub struct Coarse {
    w: usize,
    h: usize,
    delta: Vec<Vec<f32>>,
}

const H: f32 = 0.5;
const S2: f32 = std::f32::consts::FRAC_1_SQRT_2;

type M4 = [[f32; 4]; 4];
/// Giro ortonormal cuyo primer eje es el gris neutro de esta foto. Así un borde gris solo tiene
/// brillo, y quitar grano de color no puede teñirlo. Al ser un giro, el grano no cambia.
fn basis(neutral: [f32; 4]) -> M4 {
    let mut m = [neutral, [S2, 0.0, 0.0, -S2], [H, -H, -H, H], [0.0, S2, -S2, 0.0]];
    for i in 0..4 {
        for j in 0..i {
            let d: f32 = (0..4).map(|k| m[i][k] * m[j][k]).sum();
            for k in 0..4 {
                m[i][k] -= d * m[j][k];
            }
        }
        let n = m[i].iter().map(|v| v * v).sum::<f32>().sqrt();
        m[i].iter_mut().for_each(|v| *v /= n);
    }
    m
}
#[inline(always)]
fn fwd4(m: &M4, v: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2] + m[i][3] * v[3])
}
#[inline(always)]
fn inv4(m: &M4, v: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|i| m[0][i] * v[0] + m[1][i] * v[1] + m[2][i] * v[2] + m[3][i] * v[3])
}
const S3: f32 = 0.57735027;
const S6: f32 = 0.40824829;
#[inline(always)]
fn fwd3(r: f32, g: f32, b: f32) -> [f32; 3] {
    [(r + g + b) * S3, (r - b) * S2, (r + b - 2.0 * g) * S6]
}
#[inline(always)]
fn inv3(v: [f32; 3]) -> [f32; 3] {
    let (y, c, d) = (v[0] * S3, v[1] * S2, v[2] * S6);
    [y + c + d, y - 2.0 * d, y - c + d]
}

pub fn prepare(p: &Photo) -> Prep {
    match &p.px {
        Pixels::Raw { data, sw, sh, black, white, wb, .. } => {
            let (hw, hh) = (sw / 2, sh / 2);
            let range = white - black;
            let fits: Vec<(f32, f32)> = (0..4usize)
                .into_par_iter()
                .map(|c| {
                    let mut pl = Vec::with_capacity(hw * hh);
                    for y in 0..hh {
                        let row = &data[(2 * y + c / 2) * sw..][..*sw];
                        pl.extend((0..hw).map(|x| row[2 * x + c % 2] as f32 - black));
                    }
                    fit_linear(sample_plane(&pl, hw, hh, range * 0.92))
                })
                .collect();
            let vst: Vec<Vst> = fits
                .iter()
                .map(|&(a, b)| {
                    let lo = -(8.0 * b.sqrt()).max(64.0).min(*black);
                    Vst::new(lo, range * 1.05, move |x| (a * x.max(0.0) + b).sqrt())
                })
                .collect();
            let grey = |t: f32| [0usize, 1, 2, 3].map(|c| vst[c].f(range * t / [wb[0], 1.0, 1.0, wb[2]][c]));
            let (g0, g1) = (grey(0.02), grey(0.3));
            let m = basis([0, 1, 2, 3].map(|c: usize| g1[c] - g0[c]));
            let low = lower(hw, hh, 4, |x, y| {
                let v = |c: usize| vst[c].f(data[(2 * y + c / 2) * sw + 2 * x + c % 2] as f32 - black);
                fwd4(&m, [v(0), v(1), v(2), v(3)])
            });
            let mid = range * 0.05;
            let (a, b) = fits[1];
            Prep {
                dark: fwd4(&m, grey(0.03))[0],
                m,
                noise_pct: 100.0 * (a * mid + b).sqrt() / mid,
                vst,
                cs: [1.0; 2],
                spec: bm3d::white(),
                low,
                low_spec: bm3d::white(),
            }
        }
        Pixels::Jpeg { data, .. } => {
            let (w, h) = (p.w, p.h);
            let px = |x: usize, y: usize| {
                let i = (y * w + x) * 3;
                fwd3(data[i] as f32, data[i + 1] as f32, data[i + 2] as f32)
            };
            let max = 255.0 * 3f32.sqrt();
            let (lv, sy, cs) = measure(w, h, &|x, y| px(x, y), max);
            let vst = Vst::new(0.0, max, move |x| {
                let t = (x / max * lv.len() as f32 - 0.5).clamp(0.0, lv.len() as f32 - 1.001);
                let i = t as usize;
                lv[i] + (lv[i + 1] - lv[i]) * (t - i as f32)
            });
            let low = lower(w, h, 3, |x, y| {
                let v = px(x, y);
                [vst.f(v[0]), v[1] / cs[0], v[2] / cs[1], 0.0]
            });
            // La copia reducida puede tener más o menos grano del previsto: se vuelve a medir.
            let (_, mut ls, lc) = {
                let l = &low;
                let top = l.ch[0].iter().fold(1f32, |a, &b| a.max(b));
                let (lv, mut s, c) = measure(l.w, l.h, &|x, y| [l.ch[0][y * l.w + x], l.ch[1][y * l.w + x], l.ch[2][y * l.w + x]], top);
                let m = lv.iter().sum::<f32>() / lv.len() as f32;
                s[0].iter_mut().flatten().for_each(|v| *v *= m.min(1.5));
                (lv, s, c)
            };
            for c in 0..2 {
                ls[c + 1].iter_mut().flatten().for_each(|v| *v *= lc[c].min(2.0));
            }
            let m = vst.f(max * 0.45 + 1.0) - vst.f(max * 0.45);
            Prep { dark: vst.f(max * 0.22), noise_pct: 100.0 / (m.max(1e-3) * max * 0.45), vst: vec![vst], m: [[0.0; 4]; 4], cs, spec: sy, low, low_spec: ls }
        }
    }
}

fn lower(w: usize, h: usize, n: usize, f: impl Fn(usize, usize) -> [f32; 4] + Sync) -> Low {
    let (lw, lh) = (w / F, h / F);
    let rows: Vec<Vec<[f32; 4]>> = (0..lh)
        .into_par_iter()
        .map(|y| {
            let mut r = vec![[0f32; 4]; lw];
            for yy in 0..F {
                for (x, o) in r.iter_mut().enumerate() {
                    for xx in 0..F {
                        let v = f(x * F + xx, y * F + yy);
                        for c in 0..4 {
                            o[c] += v[c];
                        }
                    }
                }
            }
            r
        })
        .collect();
    // La media de F² puntos divide el grano entre F; se escala para que vuelva a valer 1.
    let ch = (0..n).map(|c| rows.iter().flat_map(|r| r.iter().map(move |v| v[c] / F as f32)).collect()).collect();
    Low { w: lw, h: lh, ch }
}

type Px<'a> = &'a (dyn Fn(usize, usize) -> [f32; 3] + Sync);

/// Mide el grano de un JPEG en sus zonas más lisas: cantidad según el brillo y reparto por
/// frecuencias, porque la cámara ya lo ha suavizado y no es uniforme.
fn measure(w: usize, h: usize, px: Px, max: f32) -> (Vec<f32>, Spectrum, [f32; 2]) {
    const L: usize = 16;
    let step = if w * h > 4_000_000 { 16 } else { 8 };
    struct B {
        lv: usize,
        e: f32,
        d: [Block; 3],
    }
    let blocks: Vec<B> = (4..h.saturating_sub(12))
        .step_by(step)
        .collect::<Vec<_>>()
        .into_par_iter()
        .flat_map_iter(|y| {
            (4..w.saturating_sub(12)).step_by(step).filter_map(move |x| {
                let mut b = [[[0f32; 8]; 8]; 3];
                for i in 0..8 {
                    for j in 0..8 {
                        let v = px(x + j, y + i);
                        for c in 0..3 {
                            b[c][i][j] = v[c];
                        }
                    }
                }
                let d = b.map(|b| bm3d::dct8x8(&b));
                let mean = d[0][0][0] / 8.0;
                let mut e = 0.0;
                for i in 0..8 {
                    for j in 0..8 {
                        if i + j >= 2 {
                            e += d[0][i][j] * d[0][i][j];
                        }
                    }
                }
                let lv = (mean / max * L as f32) as usize;
                (e > 1e-3 && mean > 0.02 * max && mean < 0.97 * max).then_some(B { lv: lv.min(L - 1), e: e / 61.0, d })
            })
        })
        .collect();
    let mut sig = [0f32; L];
    let mut acc = [[[0f64; 8]; 8]; 3];
    let mut n = 0f64;
    for l in 0..L {
        let mut v: Vec<&B> = blocks.iter().filter(|b| b.lv == l).collect();
        if v.len() < 40 {
            continue;
        }
        v.sort_by(|a, b| a.e.total_cmp(&b.e));
        let v = &v[..(v.len() / 20).max(10)];
        let s2 = v.iter().map(|b| b.e).sum::<f32>() / v.len() as f32 / 0.8;
        sig[l] = s2.sqrt();
        for b in v {
            for c in 0..3 {
                for i in 0..8 {
                    for j in 0..8 {
                        let q = b.d[c][i][j] as f64;
                        acc[c][i][j] += q * q / if c == 0 { s2 as f64 } else { 1.0 };
                    }
                }
            }
            n += 1.0;
        }
    }
    // Rellena los niveles sin muestras con el vecino más próximo y suaviza.
    let known: Vec<usize> = (0..L).filter(|&i| sig[i] > 0.0).collect();
    if known.is_empty() {
        return (vec![0.3; L], [[[1.0; 8]; 8]; 4], [0.3; 2]);
    }
    let full: Vec<f32> = (0..L).map(|i| sig[*known.iter().min_by_key(|&&k| k.abs_diff(i)).unwrap()]).collect();
    let mut t = full.clone();
    t.sort_by(f32::total_cmp);
    let med = t[L / 2];
    let cap: Vec<f32> = full.iter().map(|v| v.clamp(0.4 * med, 2.0 * med).max(0.15)).collect();
    let lv = (0..L).map(|i| (cap[i.saturating_sub(1)] + 2.0 * cap[i] + cap[(i + 1).min(L - 1)]) / 4.0).collect();
    let mut spec = [[[1f32; 8]; 8]; 4];
    let mut cs = [1f32; 2];
    for c in 0..3 {
        let mut tot = 0.0;
        for i in 0..8 {
            for j in 0..8 {
                // Las frecuencias 0 y 1 incluyen degradados reales: se toman de las siguientes.
                let q = |i: usize, j: usize| acc[c][i][j] / n;
                let v = if i + j < 2 { (q(0, 2) + q(2, 0) + q(1, 1)) / 3.0 } else { q(i, j) };
                spec[c][i][j] = (v as f32).sqrt();
                tot += v / 64.0;
            }
        }
        let s = (tot as f32).sqrt().max(0.1);
        if c > 0 {
            cs[c - 1] = s;
        }
        let s = if c > 0 { s } else { 1.0 };
        spec[c].iter_mut().flatten().for_each(|v| *v = (*v / s).max(0.03));
    }
    (lv, spec, cs)
}

pub fn coarse(prep: &Prep, pr: &Params) -> Coarse {
    let l = &prep.low;
    let n = l.ch.len();
    let mut k = vec![strength(pr.chroma); n];
    k[0] = strength(pr.luma) * 0.8;
    let t = 128;
    let tiles: Vec<(usize, usize)> = (0..l.h).step_by(t).flat_map(|y| (0..l.w).step_by(t).map(move |x| (x, y))).collect();
    let parts: Vec<_> = tiles
        .par_iter()
        .map(|&(x, y)| {
            let (x1, y1) = ((x + t).min(l.w), (y + t).min(l.h));
            let (ax, ay) = (x.saturating_sub(MARGIN), y.saturating_sub(MARGIN));
            let (bx, by) = ((x1 + MARGIN).min(l.w), (y1 + MARGIN).min(l.h));
            let src: Vec<Vec<f32>> = l.ch.iter().map(|c| crop(c, l.w, ax, ay, bx - ax, by - ay)).collect();
            let r = bm3d::denoise(&Tile { w: bx - ax, h: by - ay, ch: src.iter().map(|v| &v[..]).collect(), ox: ax, oy: ay }, &prep.low_spec, &k);
            let d: Vec<Vec<f32>> = r
                .iter()
                .zip(&src)
                .map(|(r, s)| {
                    let d: Vec<f32> = r.iter().zip(s).map(|(a, b)| (a - b) / F as f32).collect();
                    crop(&d, bx - ax, x - ax, y - ay, x1 - x, y1 - y)
                })
                .collect();
            (x, y, x1 - x, d)
        })
        .collect();
    let mut delta = vec![vec![0f32; l.w * l.h]; n];
    for (x, y, w, d) in parts {
        for c in 0..n {
            for (i, r) in d[c].chunks(w).enumerate() {
                delta[c][(y + i) * l.w + x..][..w].copy_from_slice(r);
            }
        }
    }
    Coarse { w: l.w, h: l.h, delta }
}

fn crop(p: &[f32], pw: usize, x: usize, y: usize, w: usize, h: usize) -> Vec<f32> {
    let mut o = Vec::with_capacity(w * h);
    for i in 0..h {
        o.extend_from_slice(&p[(y + i) * pw + x..][..w]);
    }
    o
}

impl Coarse {
    #[inline(always)]
    fn at(&self, c: usize, x: usize, y: usize) -> f32 {
        let p = |v: usize, n: usize| {
            let t = ((v as f32 + 0.5) / F as f32 - 0.5).clamp(0.0, (n - 1) as f32);
            let i = (t as usize).min(n.saturating_sub(2));
            (i, t - i as f32)
        };
        let ((i, fx), (j, fy)) = (p(x, self.w), p(y, self.h));
        let d = &self.delta[c][j * self.w + i..];
        let (a, b) = (d[0] + (d[1] - d[0]) * fx, d[self.w] + (d[self.w + 1] - d[self.w]) * fx);
        a + (b - a) * fy
    }
}

/// Rectángulo en puntos de la foto.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

/// Limpia los canales ya igualados y devuelve la zona interior.
fn clean(src: &mut [Vec<f32>], full: Rect, inner: Rect, pr: &Params, prep: &Prep, co: &Coarse) -> Vec<Vec<f32>> {
    let n = src.len();
    let mut k = vec![strength(pr.chroma); n];
    k[0] = strength(pr.luma);
    let cut = |p: &[f32]| crop(p, full.w, inner.x - full.x, inner.y - full.y, inner.w, inner.h);
    let orig: Vec<Vec<f32>> = src.iter().map(|p| cut(p)).collect();
    if co.w > 1 && co.h > 1 {
        for (c, s) in src.iter_mut().enumerate() {
            for y in 0..full.h {
                for x in 0..full.w {
                    s[y * full.w + x] += co.at(c, full.x + x, full.y + y);
                }
            }
        }
    }
    let r = bm3d::denoise(&Tile { w: full.w, h: full.h, ch: src.iter().map(|v| &v[..]).collect(), ox: full.x, oy: full.y }, &prep.spec, &k);
    // Donde hay textura el grano no molesta: ahí se devuelve parte del dato original.
    let tex = texture(&r[0], full.w, full.h);
    let mut out: Vec<Vec<f32>> = r.iter().map(|p| cut(p)).collect();
    let tex = cut(&tex);
    let (g, s, a) = (pr.detail / 100.0 * 0.6, pr.shadows / 100.0, 1.0 - mix(pr.luma));
    for i in 0..tex.len() {
        let l = out[0][i];
        let dark = (1.0 - l / prep.dark).clamp(0.0, 1.0);
        let m = (g * tex[i]).max(s * (dark * 2.0).min(1.0) * 0.8).max(a);
        out[0][i] = l + m * (orig[0][i] - l);
    }
    let a = 1.0 - mix(pr.chroma);
    if a > 0.0 {
        for c in 1..n {
            for (o, v) in out[c].iter_mut().zip(&orig[c]) {
                *o += a * (v - *o);
            }
        }
    }
    out
}

/// 0 en zonas lisas y hacia 1 donde la foto ya limpia tiene textura propia.
fn texture(p: &[f32], w: usize, h: usize) -> Vec<f32> {
    let sq: Vec<f32> = p.iter().map(|v| v * v).collect();
    let (m, q) = (boxf(p, w, h), boxf(&sq, w, h));
    let v: Vec<f32> = m.iter().zip(&q).map(|(m, q)| (q - m * m).max(0.0)).collect();
    boxf(&v, w, h).iter().map(|v| v / (v + 2.0)).collect()
}
fn boxf(p: &[f32], w: usize, h: usize) -> Vec<f32> {
    const R: usize = 2;
    let mut t = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let (a, b) = (x.saturating_sub(R), (x + R).min(w - 1));
            t[y * w + x] = p[y * w + a..=y * w + b].iter().sum::<f32>() / (b - a + 1) as f32;
        }
    }
    let mut o = vec![0f32; w * h];
    for y in 0..h {
        let (a, b) = (y.saturating_sub(R), (y + R).min(h - 1));
        for yy in a..=b {
            for x in 0..w {
                o[y * w + x] += t[yy * w + x] / (b - a + 1) as f32;
            }
        }
    }
    o
}

fn grow(r: Rect, m: usize, w: usize, h: usize) -> Rect {
    let (x, y) = (r.x.saturating_sub(m), r.y.saturating_sub(m));
    Rect { x, y, w: (r.x + r.w + m).min(w) - x, h: (r.y + r.h + m).min(h) - y }
}

/// Mosaico limpio (nivel negro restado) de una zona en coordenadas del sensor, con lados pares.
pub fn clean_mosaic(p: &Photo, prep: &Prep, co: &Coarse, pr: &Params, r: Rect) -> Vec<f32> {
    let Pixels::Raw { data, sw, sh, black, white, .. } = &p.px else { panic!("no es RAW") };
    let inner = Rect { x: r.x / 2, y: r.y / 2, w: r.w / 2, h: r.h / 2 };
    let full = grow(inner, MARGIN, sw / 2, sh / 2);
    let mut src = vec![vec![0f32; full.w * full.h]; 4];
    let at = |x: usize, y: usize| data[y * sw + x] as f32 - black;
    for y in 0..full.h {
        for x in 0..full.w {
            let (sx, sy) = ((full.x + x) * 2, (full.y + y) * 2);
            let mut v = [at(sx, sy), at(sx + 1, sy), at(sx, sy + 1), at(sx + 1, sy + 1)];
            for c in 0..4 {
                v[c] = prep.vst[c].f(v[c]);
            }
            for c in 0..4 {
                src[c][y * full.w + x] = v[c];
            }
        }
    }
    if pr.hot {
        fix_hot(&mut src, full.w, full.h);
    }
    for i in 0..full.w * full.h {
        let o = fwd4(&prep.m, [src[0][i], src[1][i], src[2][i], src[3][i]]);
        for c in 0..4 {
            src[c][i] = o[c];
        }
    }
    let out = clean(&mut src, full, inner, pr, prep, co);
    let mut m = vec![0f32; r.w * r.h];
    let clip = (white - black) * 0.985;
    for y in 0..inner.h {
        for x in 0..inner.w {
            let i = y * inner.w + x;
            let v = inv4(&prep.m, [out[0][i], out[1][i], out[2][i], out[3][i]]);
            for c in 0..4 {
                let (px, py) = (2 * x + c % 2, 2 * y + c / 2);
                let o = at(r.x + px, r.y + py);
                // Lo quemado no lleva grano: se deja como estaba.
                m[py * r.w + px] = if o >= clip { o } else { prep.vst[c].inv(v[c]) };
            }
        }
    }
    m
}

/// Punto suelto muchísimo más brillante que todos sus vecinos en un solo color: fallo del sensor.
/// Una estrella o una luz real ilumina también los otros colores y no se toca.
fn fix_hot(s: &mut [Vec<f32>], w: usize, h: usize) {
    for c in 0..4 {
        let mut fix = Vec::new();
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let i = y * w + x;
                let v = s[c][i];
                if v < s[c][i - 1] + 8.0 {
                    continue;
                }
                let mut nb = [0f32; 8];
                for (k, d) in [-(w as i32) - 1, -(w as i32), 1 - w as i32, -1, 1, w as i32 - 1, w as i32, w as i32 + 1].iter().enumerate() {
                    nb[k] = s[c][(i as i32 + d) as usize];
                }
                nb.sort_by(f32::total_cmp);
                if v < nb[7] + 8.0 {
                    continue;
                }
                let alone = (0..4).filter(|&o| o != c).all(|o| {
                    let base = (s[o][i - 1] + s[o][i + 1] + s[o][i - w] + s[o][i + w]) / 4.0;
                    s[o][i] < base + 4.0
                });
                if alone {
                    fix.push((i, (nb[3] + nb[4]) / 2.0));
                }
            }
        }
        for (i, v) in fix {
            s[c][i] = v;
        }
    }
}

/// Zona revelada en sRGB 0..1. Con `pr` = None se devuelve la foto original.
/// `r` está en coordenadas de la foto visible sin girar.
pub fn render(p: &Photo, prep: &Prep, clean_with: Option<(&Params, &Coarse)>, r: Rect) -> Vec<[f32; 3]> {
    match &p.px {
        Pixels::Raw { data, sw, sh, active_w, black, white, wb, .. } => {
            // Zona par con margen para interpolar; fuera del sensor se refleja.
            let (x0, y0) = (p.ox + r.x, p.oy + r.y);
            let (ax, ay) = (x0 & !1, y0 & !1);
            let (bx, by) = ((x0 + r.w + 1) & !1, (y0 + r.h + 1) & !1);
            const M: usize = DM + 2;
            let aw = active_w & !1;
            let s = Rect { x: ax.saturating_sub(M), y: ay.saturating_sub(M), w: 0, h: 0 };
            let s = Rect { w: (bx + M).min(aw) - s.x, h: (by + M).min(*sh) - s.y, ..s };
            let m = match clean_with {
                Some((pr, co)) => clean_mosaic(p, prep, co, pr, s),
                None => {
                    let mut v = Vec::with_capacity(s.w * s.h);
                    for y in s.y..s.y + s.h {
                        v.extend(data[y * sw + s.x..][..s.w].iter().map(|&d| d as f32 - black));
                    }
                    v
                }
            };
            let (tw, th) = (bx - ax + 2 * M, by - ay + 2 * M);
            let range = white - black;
            let refl = |v: i64, n: usize| {
                let n = n as i64;
                (if v < 0 { -v } else if v >= n { 2 * (n - 1) - v } else { v }) as usize
            };
            let mut t = Vec::with_capacity(tw * th);
            for y in 0..th {
                let sy = refl((ay + y) as i64 - M as i64 - s.y as i64, s.h);
                for x in 0..tw {
                    let sx = refl((ax + x) as i64 - M as i64 - s.x as i64, s.w);
                    let g = match (y & 1, x & 1) {
                        (0, 0) => wb[0],
                        (1, 1) => wb[2],
                        _ => 1.0,
                    };
                    t.push(m[sy * s.w + sx] / range * g);
                }
            }
            let rgb = demosaic(&t, tw, th);
            let rw = tw - 2 * DM;
            let (cx, cy) = (x0 - ax + M - DM, y0 - ay + M - DM);
            let mut o = Vec::with_capacity(r.w * r.h);
            for y in 0..r.h {
                o.extend(rgb[(cy + y) * rw + cx..][..r.w].iter().map(|&c| p.look.apply(c)));
            }
            o
        }
        Pixels::Jpeg { data, .. } => {
            let Some((pr, co)) = clean_with else {
                let mut o = Vec::with_capacity(r.w * r.h);
                for y in r.y..r.y + r.h {
                    o.extend(data[(y * p.w + r.x) * 3..][..r.w * 3].chunks(3).map(|c| [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0]));
                }
                return o;
            };
            let full = grow(r, MARGIN, p.w, p.h);
            let mut src = vec![Vec::with_capacity(full.w * full.h); 3];
            for y in full.y..full.y + full.h {
                for c in data[(y * p.w + full.x) * 3..][..full.w * 3].chunks(3) {
                    let v = fwd3(c[0] as f32, c[1] as f32, c[2] as f32);
                    src[0].push(prep.vst[0].f(v[0]));
                    src[1].push(v[1] / prep.cs[0]);
                    src[2].push(v[2] / prep.cs[1]);
                }
            }
            let out = clean(&mut src, full, r, pr, prep, co);
            (0..r.w * r.h)
                .map(|i| inv3([prep.vst[0].inv(out[0][i]), out[1][i] * prep.cs[0], out[2][i] * prep.cs[1]]).map(|v| (v / 255.0).clamp(0.0, 1.0)))
                .collect()
        }
    }
}

/// Divide una superficie en teselas de lado `t`.
pub fn tiles(w: usize, h: usize, t: usize) -> Vec<Rect> {
    (0..h)
        .step_by(t)
        .flat_map(|y| (0..w).step_by(t).map(move |x| Rect { x, y, w: t.min(w - x), h: t.min(h - y) }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cambios_de_color_reversibles() {
        let v = [3.0, -1.0, 7.5, 2.0];
        let m = basis([0.6, 1.0, 1.0, 0.7]);
        for (a, b) in inv4(&m, fwd4(&m, v)).iter().zip(v) {
            assert!((a - b).abs() < 1e-5);
        }
        for (a, b) in inv3(fwd3(3.0, -1.0, 7.5)).iter().zip([3.0, -1.0, 7.5]) {
            assert!((a - b).abs() < 1e-5);
        }
    }
}
