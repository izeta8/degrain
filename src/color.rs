//! Revelado para la vista previa y para TIFF/JPEG: interpolación del mosaico, color y tono.
use crate::load::{Decoded, Photo, Pixels};

#[derive(Clone)]
pub struct Look {
    /// Cámara (con balance de blancos) → sRGB lineal.
    pub m: [[f32; 3]; 3],
    /// Curva de tono: raíz cuadrada del valor lineal → sRGB codificado 0..1.
    pub curve: Vec<f32>,
}

const CN: usize = 1024;

fn srgb(x: f32) -> f32 {
    if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
}

impl Look {
    pub fn identity() -> Look {
        Look { m: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], curve: Vec::new() }
    }

    /// Copia el brillo y contraste del JPEG que la propia cámara guardó dentro del RAW.
    pub fn for_raw(p: &Photo, prev: Option<&Decoded>) -> Look {
        let Pixels::Raw { data, sw, black, white, wb, xyz2cam, .. } = &p.px else { return Look::identity() };
        let m = cam_matrix(xyz2cam);
        let std: Vec<f32> = (0..CN).map(|i| srgb((i as f32 / (CN - 1) as f32).powi(2))).collect();
        let mut look = Look { m, curve: std };
        let Some(j) = prev.filter(|j| {
            let (a, b) = (j.w as f32 / j.h as f32, p.w as f32 / p.h as f32);
            (a / b - 1.0).abs() < 0.03
        }) else {
            return look;
        };
        const S: usize = 16;
        let mut a = Vec::new();
        for y in (0..p.h - S).step_by(S) {
            for x in (0..p.w - S).step_by(S) {
                let mut c = [0f32; 3];
                for yy in 0..S {
                    for xx in 0..S {
                        let v = data[(p.oy + y + yy) * sw + p.ox + x + xx] as f32 - black;
                        c[(yy & 1) + (xx & 1)] += v;
                    }
                }
                let n = (S * S / 4) as f32 * (white - black);
                let c = [(c[0] / n * wb[0]).min(1.0), (c[1] / n / 2.0).min(1.0), (c[2] / n * wb[2]).min(1.0)];
                let o = mul(&m, c);
                a.push((0.2126 * o[0] + 0.7152 * o[1] + 0.0722 * o[2]).clamp(0.0, 1.0).sqrt());
            }
        }
        let mut b = Vec::new();
        let f = (j.w / (p.w / S)).max(1);
        for y in (0..j.h - f).step_by(f) {
            for x in (0..j.w - f).step_by(f) {
                let mut c = [0u32; 3];
                for yy in 0..f {
                    for xx in 0..f {
                        for k in 0..3 {
                            c[k] += j.rgb[((y + yy) * j.w + x + xx) * 3 + k] as u32;
                        }
                    }
                }
                let n = (f * f) as f32 * 255.0;
                b.push((0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32) / n);
            }
        }
        a.sort_by(f32::total_cmp);
        b.sort_by(f32::total_cmp);
        let q = |v: &[f32], t: f32| v[((v.len() - 1) as f32 * t) as usize];
        // Correspondencia de percentiles, suavizada y siempre creciente.
        let mut kx = vec![0.0f32];
        let mut ky = vec![0.0f32];
        for i in 0..=24 {
            let t = 0.005 + 0.99 * i as f32 / 24.0;
            let (x, y) = (q(&a, t), q(&b, t));
            if x > kx[kx.len() - 1] + 0.012 && x < 0.97 {
                kx.push(x);
                ky.push(y.max(ky[ky.len() - 1] + 0.001).min(0.995));
            }
        }
        if kx.len() < 6 {
            return look;
        }
        kx.push(1.0);
        ky.push(1.0);
        let mut c = vec![0f32; CN];
        let mut k = 0;
        for i in 0..CN {
            let x = i as f32 / (CN - 1) as f32;
            while k + 2 < kx.len() && x > kx[k + 1] {
                k += 1;
            }
            c[i] = ky[k] + (ky[k + 1] - ky[k]) * (x - kx[k]) / (kx[k + 1] - kx[k]);
        }
        for _ in 0..3 {
            let r = 24i32;
            c = (0..CN as i32)
                .map(|i| {
                    let rr = r.min(i).min(CN as i32 - 1 - i);
                    (i - rr..=i + rr).map(|j| c[j as usize]).sum::<f32>() / (2 * rr + 1) as f32
                })
                .collect();
        }
        look.curve = c;
        look
    }

    #[inline(always)]
    pub fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        let o = mul(&self.m, [c[0].min(1.0), c[1].min(1.0), c[2].min(1.0)]);
        o.map(|v| {
            let p = v.clamp(0.0, 1.0).sqrt() * (CN - 1) as f32;
            let i = (p as usize).min(CN - 2);
            self.curve[i] + (self.curve[i + 1] - self.curve[i]) * (p - i as f32)
        })
    }
}

#[inline(always)]
fn mul(m: &[[f32; 3]; 3], c: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * c[0] + m[0][1] * c[1] + m[0][2] * c[2],
        m[1][0] * c[0] + m[1][1] * c[1] + m[1][2] * c[2],
        m[2][0] * c[0] + m[2][1] * c[1] + m[2][2] * c[2],
    ]
}

fn cam_matrix(xyz2cam: &[[f32; 3]; 3]) -> [[f32; 3]; 3] {
    const RGB2XYZ: [[f32; 3]; 3] = [[0.412453, 0.35758, 0.180423], [0.212671, 0.71516, 0.072169], [0.019334, 0.119193, 0.950227]];
    let mut a = [[0f32; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            a[i][j] = (0..3).map(|k| xyz2cam[i][k] * RGB2XYZ[k][j]).sum();
        }
        let s: f32 = a[i].iter().sum();
        a[i].iter_mut().for_each(|v| *v /= s);
    }
    let c = |i: usize, j: usize| {
        let (i1, i2, j1, j2) = ((i + 1) % 3, (i + 2) % 3, (j + 1) % 3, (j + 2) % 3);
        a[i1][j1] * a[i2][j2] - a[i1][j2] * a[i2][j1]
    };
    let det = a[0][0] * c(0, 0) + a[0][1] * c(0, 1) + a[0][2] * c(0, 2);
    let mut o = [[0f32; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            o[i][j] = c(j, i) / det;
        }
    }
    o
}

/// Margen que necesita `demosaic` a cada lado.
pub const DM: usize = 6;

/// Interpola un mosaico RGGB ya balanceado (origen par) siguiendo la dirección de los bordes.
/// Devuelve RGB de la zona interior, sin el margen `DM`.
pub fn demosaic(m: &[f32], w: usize, h: usize) -> Vec<[f32; 3]> {
    let mut g = m.to_vec();
    for y in 2..h - 2 {
        for x in (2 + (y & 1)..w - 2).step_by(2) {
            let i = y * w + x;
            let c = 2.0 * m[i];
            let (lh, lv) = (c - m[i - 2] - m[i + 2], c - m[i - 2 * w] - m[i + 2 * w]);
            let gh = (m[i - 1] - m[i + 1]).abs() + lh.abs();
            let gv = (m[i - w] - m[i + w]).abs() + lv.abs();
            let eh = (m[i - 1] + m[i + 1]) * 0.5 + lh * 0.25;
            let ev = (m[i - w] + m[i + w]) * 0.5 + lv * 0.25;
            let e = 1e-5;
            let (wh, wv) = (1.0 / (gh * gh + e), 1.0 / (gv * gv + e));
            let v = (eh * wh + ev * wv) / (wh + wv);
            // Nunca más allá de los verdes vecinos: evita halos que no estaban en la foto.
            let n = [m[i - 1], m[i + 1], m[i - w], m[i + w]];
            let lo = n.iter().fold(f32::MAX, |a, &b| a.min(b));
            let hi = n.iter().fold(f32::MIN, |a, &b| a.max(b));
            let s = (hi - lo) * 0.5;
            g[i] = v.clamp(lo - s, hi + s);
        }
    }
    let d = |i: usize| m[i] - g[i];
    let mut o = Vec::with_capacity((w - 2 * DM) * (h - 2 * DM));
    for y in DM..h - DM {
        for x in DM..w - DM {
            let i = y * w + x;
            let gi = g[i];
            let hz = || (d(i - 1) + d(i + 1)) * 0.5;
            let vt = || (d(i - w) + d(i + w)) * 0.5;
            let dg = || {
                let (a, b, c, e) = (d(i - w - 1), d(i + w + 1), d(i - w + 1), d(i + w - 1));
                let (p, q) = (1.0 / ((a - b).abs() + 1e-3), 1.0 / ((c - e).abs() + 1e-3));
                ((a + b) * p + (c + e) * q) / (2.0 * (p + q))
            };
            o.push(match (y & 1, x & 1) {
                (0, 0) => [m[i], gi, gi + dg()],
                (0, 1) => [gi + hz(), gi, gi + vt()],
                (1, 0) => [gi + vt(), gi, gi + hz()],
                _ => [gi + dg(), gi, m[i]],
            });
        }
    }
    o
}

/// Gira según la orientación EXIF.
pub fn orient<T: Copy>(d: &[T], w: usize, h: usize, n: usize, o: u16) -> (Vec<T>, usize, usize) {
    if o <= 1 || o > 8 {
        return (d.to_vec(), w, h);
    }
    let (ow, oh) = if o >= 5 { (h, w) } else { (w, h) };
    let mut r = Vec::with_capacity(d.len());
    for y in 0..oh {
        for x in 0..ow {
            let (sx, sy) = unorient(x, y, w, h, o);
            let i = (sy * w + sx) * n;
            r.extend_from_slice(&d[i..i + n]);
        }
    }
    (r, ow, oh)
}

/// Punto de la foto girada → punto de la foto guardada (`w`,`h` sin girar).
pub fn unorient(x: usize, y: usize, w: usize, h: usize, o: u16) -> (usize, usize) {
    match o {
        2 => (w - 1 - x, y),
        3 => (w - 1 - x, h - 1 - y),
        4 => (x, h - 1 - y),
        5 => (y, x),
        6 => (y, h - 1 - x),
        7 => (w - 1 - y, h - 1 - x),
        8 => (w - 1 - y, x),
        _ => (x, y),
    }
}
