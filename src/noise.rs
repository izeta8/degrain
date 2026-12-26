//! Medida del grano de cada foto y transformación que lo iguala (VST).
//!
//! El grano de un sensor depende de la luz: se mide en la propia foto cuánto grano hay en cada
//! nivel de brillo y se construye una curva que deja el mismo grano (sigma = 1) en todos.

/// Grano en función del nivel, muestreado de forma regular entre `lo` y `hi`.
#[derive(Clone)]
pub struct Vst {
    lo: f32,
    step: f32,
    fwd: Vec<f32>,
    inv_lo: f32,
    inv_step: f32,
    inv: Vec<f32>,
}

const N: usize = 4096;

impl Vst {
    pub fn new(lo: f32, hi: f32, sigma: impl Fn(f32) -> f32) -> Vst {
        let step = (hi - lo) / (N - 1) as f32;
        let s: Vec<f64> = (0..N).map(|i| sigma(lo + step * i as f32).max(1e-6) as f64).collect();
        let mut f = vec![0f64; N];
        for i in 1..N {
            f[i] = f[i - 1] + step as f64 * 0.5 * (1.0 / s[i] + 1.0 / s[i - 1]);
        }
        // Valor medio de f(x + ruido): corrige el sesgo que oscurecería o aclararía las sombras.
        let mut g = vec![0f64; N];
        for i in 0..N {
            let (a, b) = (i.saturating_sub(1), (i + 1).min(N - 1));
            let ds = (s[b] - s[a]) / ((b - a) as f64 * step as f64);
            g[i] = f[i] - 0.5 * ds;
            if i > 0 {
                g[i] = g[i].max(g[i - 1] + 1e-9);
            }
        }
        let (inv_lo, inv_hi) = (g[0], g[N - 1]);
        let inv_step = (inv_hi - inv_lo) / (N - 1) as f64;
        let mut inv = Vec::with_capacity(N);
        let mut j = 0;
        for i in 0..N {
            let y = inv_lo + inv_step * i as f64;
            while j + 2 < N && g[j + 1] < y {
                j += 1;
            }
            let t = ((y - g[j]) / (g[j + 1] - g[j])).clamp(0.0, 1.0);
            inv.push(lo + step * (j as f32 + t as f32));
        }
        Vst {
            lo,
            step,
            fwd: f.iter().map(|&v| v as f32).collect(),
            inv_lo: inv_lo as f32,
            inv_step: inv_step as f32,
            inv,
        }
    }
    #[inline(always)]
    pub fn f(&self, x: f32) -> f32 {
        lut(&self.fwd, (x - self.lo) / self.step)
    }
    #[inline(always)]
    pub fn inv(&self, y: f32) -> f32 {
        lut(&self.inv, (y - self.inv_lo) / self.inv_step)
    }
}

#[inline(always)]
fn lut(t: &[f32], p: f32) -> f32 {
    let p = p.clamp(0.0, (N - 1) as f32 - 0.001);
    let i = p as usize;
    let a = t[i];
    a + (t[i + 1] - a) * (p - i as f32)
}

/// Muestra de grano: nivel medio de un bloque y varianza de su parte más fina.
pub struct Sample {
    pub mean: f32,
    pub var: f32,
}

/// Bloques de 16x16 de un plano; la diferencia diagonal ignora degradados y casi toda la textura.
pub fn sample_plane(p: &[f32], w: usize, h: usize, white: f32) -> Vec<Sample> {
    const B: usize = 16;
    let mut out = Vec::new();
    for by in 0..h / B {
        for bx in 0..w / B {
            let (mut m, mut v, mut top) = (0f32, 0f32, 0f32);
            for y in (0..B).step_by(2) {
                let r0 = &p[(by * B + y) * w + bx * B..][..B];
                let r1 = &p[(by * B + y + 1) * w + bx * B..][..B];
                for x in (0..B).step_by(2) {
                    let (a, b, c, d) = (r0[x], r0[x + 1], r1[x], r1[x + 1]);
                    m += a + b + c + d;
                    let e = (a - b - c + d) * 0.5;
                    v += e * e;
                    top = top.max(a).max(b).max(c).max(d);
                }
            }
            if top < white {
                out.push(Sample { mean: m / (B * B) as f32, var: v / (B * B / 4) as f32 });
            }
        }
    }
    out
}

/// Ajusta varianza = a·nivel + b a los bloques más lisos de cada nivel de brillo.
pub fn fit_linear(mut s: Vec<Sample>) -> (f32, f32) {
    if s.len() < 50 {
        return (1e-6, 1e-6);
    }
    s.sort_by(|a, b| a.mean.total_cmp(&b.mean));
    let nb = (s.len() / 60).clamp(1, 60);
    let per = s.len() / nb;
    let mut pts: Vec<(f64, f64)> = Vec::new();
    for c in s.chunks(per) {
        if c.len() < 30 {
            continue;
        }
        let mut v: Vec<f32> = c.iter().map(|x| x.var).collect();
        v.sort_by(f32::total_cmp);
        // El percentil 15 de 64 muestras de grano puro queda en 0,82 de la varianza real.
        let q = v[v.len() * 15 / 100] / 0.82;
        let m = c.iter().map(|x| x.mean as f64).sum::<f64>() / c.len() as f64;
        if q > 0.0 {
            pts.push((m, q as f64));
        }
    }
    if pts.is_empty() {
        return (1e-6, 1e-6);
    }
    // Recta robusta con error relativo; lo que queda por encima es textura y pesa poco.
    let mut w = vec![1f64; pts.len()];
    let (mut a, mut b) = (0f64, pts.iter().map(|p| p.1).fold(f64::MAX, f64::min));
    for _ in 0..30 {
        let (mut sw, mut sx, mut sy, mut sxx, mut sxy) = (0., 0., 0., 0., 0.);
        for (p, &k) in pts.iter().zip(&w) {
            sw += k;
            sx += k * p.0;
            sy += k * p.1;
            sxx += k * p.0 * p.0;
            sxy += k * p.0 * p.1;
        }
        let det = sw * sxx - sx * sx;
        if det > 1e-12 * sw * sxx {
            a = (sw * sxy - sx * sy) / det;
            b = (sy - a * sx) / sw;
        }
        if a < 0.0 {
            a = 0.0;
            b = sy / sw;
        }
        if b < 0.0 {
            b = 0.0;
            a = sxy / sxx;
        }
        for (p, k) in pts.iter().zip(w.iter_mut()) {
            let m = (a * p.0.max(0.0) + b).max(1e-12);
            let r = (p.1 - m) / m;
            let t = if r > 0.0 { r / 0.12 } else { r / 0.35 };
            *k = 1.0 / (m * m * (1.0 + t * t));
        }
    }
    let floor = pts.iter().map(|p| p.1).fold(f64::MAX, f64::min) * 0.3;
    (a as f32, (b as f32).max(floor as f32).max(1e-9))
}
