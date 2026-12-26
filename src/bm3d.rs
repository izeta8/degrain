//! BM3D multicanal. Busca en la misma foto trozos de 8x8 casi iguales, los junta y elimina lo que
//! no se repite entre ellos (el grano). Es estadística clásica: no hay modelo entrenado y la
//! salida es una media ponderada de datos de la foto.
use std::arch::x86_64::*;

pub const MAX_CH: usize = 4;
// Zona de búsqueda alrededor de cada trozo.
const RX: usize = 8;
const RY: usize = 9;
const GROUP: usize = 16;
const STEP: usize = 4;
/// Por debajo de estas veces el grano, en la primera pasada un dato se considera grano.
const THR: f32 = 3.1;
/// Margen necesario alrededor de una tesela para que las uniones no se noten.
pub const MARGIN: usize = 32;

pub type Block = [[f32; 8]; 8];
type V = __m256;
type B = [V; 8];

/// Reparto del grano por frecuencias (1 = grano blanco) para cada canal.
pub type Spectrum = [Block; MAX_CH];

pub fn white() -> Spectrum {
    [[[1.0; 8]; 8]; MAX_CH]
}

// SAFETY (todo el módulo): el programa se compila para x86-64-v3 y `main` comprueba el
// procesador al arrancar. Los accesos a memoria pasan por porciones con límites comprobados.
#[inline(always)]
fn set(v: f32) -> V {
    unsafe { _mm256_set1_ps(v) }
}
#[inline(always)]
fn add(a: V, b: V) -> V {
    unsafe { _mm256_add_ps(a, b) }
}
#[inline(always)]
fn sub(a: V, b: V) -> V {
    unsafe { _mm256_sub_ps(a, b) }
}
#[inline(always)]
fn mul(a: V, b: V) -> V {
    unsafe { _mm256_mul_ps(a, b) }
}
/// a·b + c
#[inline(always)]
fn fma(a: V, b: V, c: V) -> V {
    unsafe { _mm256_fmadd_ps(a, b, c) }
}
#[inline(always)]
fn get(p: &[f32]) -> V {
    let p = &p[..8];
    unsafe { _mm256_loadu_ps(p.as_ptr()) }
}
#[inline(always)]
fn put(p: &mut [f32], v: V) {
    let p = &mut p[..8];
    unsafe { _mm256_storeu_ps(p.as_mut_ptr(), v) }
}
#[inline(always)]
fn sum(v: V) -> f32 {
    let a: [f32; 8] = unsafe { std::mem::transmute(v) };
    (a[0] + a[4]) + (a[1] + a[5]) + (a[2] + a[6]) + (a[3] + a[7])
}

const C0: f32 = 0.35355339; // 1/sqrt(8)
const C1: f32 = 0.49039264;
const C2: f32 = 0.46193977;
const C3: f32 = 0.41573481;
const C5: f32 = 0.27778512;
const C6: f32 = 0.19134172;
const C7: f32 = 0.09754516;

#[inline(always)]
fn dot4(a: [V; 4], k: [f32; 4]) -> V {
    fma(a[0], set(k[0]), fma(a[1], set(k[1]), fma(a[2], set(k[2]), mul(a[3], set(k[3])))))
}
#[inline(always)]
fn dct1(x: &B) -> B {
    let s = [add(x[0], x[7]), add(x[1], x[6]), add(x[2], x[5]), add(x[3], x[4])];
    let d = [sub(x[0], x[7]), sub(x[1], x[6]), sub(x[2], x[5]), sub(x[3], x[4])];
    let (a, b, c, e) = (add(s[0], s[3]), add(s[1], s[2]), sub(s[0], s[3]), sub(s[1], s[2]));
    [
        mul(add(a, b), set(C0)),
        dot4(d, [C1, C3, C5, C7]),
        fma(c, set(C2), mul(e, set(C6))),
        dot4(d, [C3, -C7, -C1, -C5]),
        mul(sub(a, b), set(C0)),
        dot4(d, [C5, -C1, C7, C3]),
        fma(c, set(C6), mul(e, set(-C2))),
        dot4(d, [C7, -C5, C3, -C1]),
    ]
}
#[inline(always)]
fn idct1(x: &B) -> B {
    let (a, b) = (mul(add(x[0], x[4]), set(C0)), mul(sub(x[0], x[4]), set(C0)));
    let c = fma(x[2], set(C2), mul(x[6], set(C6)));
    let d = fma(x[2], set(C6), mul(x[6], set(-C2)));
    let (e0, e3, e1, e2) = (add(a, c), sub(a, c), add(b, d), sub(b, d));
    let o = [x[1], x[3], x[5], x[7]];
    let o0 = dot4(o, [C1, C3, C5, C7]);
    let o1 = dot4(o, [C3, -C7, -C1, -C5]);
    let o2 = dot4(o, [C5, -C1, C7, C3]);
    let o3 = dot4(o, [C7, -C5, C3, -C1]);
    [add(e0, o0), add(e1, o1), add(e2, o2), add(e3, o3), sub(e3, o3), sub(e2, o2), sub(e1, o1), sub(e0, o0)]
}
#[inline(always)]
fn transpose(x: &B) -> B {
    unsafe {
        let mut t = *x;
        for i in 0..4 {
            t[2 * i] = _mm256_unpacklo_ps(x[2 * i], x[2 * i + 1]);
            t[2 * i + 1] = _mm256_unpackhi_ps(x[2 * i], x[2 * i + 1]);
        }
        let mut u = t;
        for i in 0..2 {
            let j = 4 * i;
            u[j] = _mm256_shuffle_ps::<0x44>(t[j], t[j + 2]);
            u[j + 1] = _mm256_shuffle_ps::<0xEE>(t[j], t[j + 2]);
            u[j + 2] = _mm256_shuffle_ps::<0x44>(t[j + 1], t[j + 3]);
            u[j + 3] = _mm256_shuffle_ps::<0xEE>(t[j + 1], t[j + 3]);
        }
        for i in 0..4 {
            t[i] = _mm256_permute2f128_ps::<0x20>(u[i], u[i + 4]);
            t[i + 4] = _mm256_permute2f128_ps::<0x31>(u[i], u[i + 4]);
        }
        t
    }
}
/// El resultado queda con filas y columnas intercambiadas, lo que ahorra una trasposición por
/// sentido; `idct2` lo deshace y los pesos por frecuencia se trasponen igual.
#[inline(always)]
fn dct2(x: &B) -> B {
    dct1(&transpose(&dct1(x)))
}
#[inline(always)]
fn idct2(x: &B) -> B {
    idct1(&transpose(&idct1(x)))
}

pub fn dct8x8(x: &Block) -> Block {
    let r = transpose(&dct2(&x.map(|r| get(&r))));
    let mut o = [[0.0; 8]; 8];
    for i in 0..8 {
        put(&mut o[i], r[i]);
    }
    o
}

#[inline(always)]
fn load(p: &[f32], w: usize, x: usize, y: usize) -> B {
    let s = &p[y * w + x..][..7 * w + 8];
    let mut b = [set(0.0); 8];
    for i in 0..8 {
        b[i] = get(&s[i * w..]);
    }
    b
}

/// Haar ortonormal a lo largo del grupo, sobre el mismo sitio. La media queda en g[0].
#[inline(always)]
fn butterfly(g: &mut [B; GROUP], i: usize, s: usize) {
    const S: f32 = std::f32::consts::FRAC_1_SQRT_2;
    for r in 0..8 {
        let (a, b) = (g[i][r], g[i + s][r]);
        g[i][r] = mul(add(a, b), set(S));
        g[i + s][r] = mul(sub(a, b), set(S));
    }
}
#[inline(always)]
fn haar(g: &mut [B; GROUP], n: usize) {
    let mut s = 1;
    while s < n {
        for i in (0..n).step_by(2 * s) {
            butterfly(g, i, s);
        }
        s *= 2;
    }
}
#[inline(always)]
fn ihaar(g: &mut [B; GROUP], n: usize) {
    let mut s = n / 2;
    while s > 0 {
        for i in (0..n).step_by(2 * s) {
            butterfly(g, i, s);
        }
        s /= 2;
    }
}

/// Diferencia entre el trozo `r` y ocho candidatos consecutivos que empiezan en `s`.
#[inline(always)]
fn dist8(s: &[f32], w: usize, r: &Block) -> V {
    let s = &s[..7 * w + 15];
    let mut t = [set(0.0); 4];
    for i in 0..8 {
        let q: &[f32; 15] = s[i * w..i * w + 15].try_into().unwrap();
        for j in 0..8 {
            let d = sub(set(r[i][j]), get(&q[j..]));
            t[j % 4] = fma(d, d, t[j % 4]);
        }
    }
    add(add(t[0], t[1]), add(t[2], t[3]))
}

pub struct Tile<'a> {
    pub w: usize,
    pub h: usize,
    pub ch: Vec<&'a [f32]>,
    /// Posición global de la tesela, para que la rejilla de bloques coincida entre teselas.
    pub ox: usize,
    pub oy: usize,
}

/// `k[c]` multiplica el grano medido en cada canal; 0 deja el canal intacto.
pub fn denoise(t: &Tile, spec: &Spectrum, k: &[f32]) -> Vec<Vec<f32>> {
    if k.iter().all(|&v| v <= 0.0) || t.w < 7 + 2 * RX || t.h < 8 {
        return t.ch.iter().map(|c| c.to_vec()).collect();
    }
    let pilot = pass(t, None, spec, k);
    let p: Vec<&[f32]> = pilot.iter().map(|v| &v[..]).collect();
    pass(t, Some(&p), spec, k)
}

fn grid(o: usize, len: usize) -> Vec<usize> {
    let mut v: Vec<usize> = (0..=len - 8).filter(|p| (p + o) % STEP == 0).collect();
    if v.first() != Some(&0) {
        v.insert(0, 0);
    }
    if v.last() != Some(&(len - 8)) {
        v.push(len - 8);
    }
    v
}

fn pass(t: &Tile, pilot: Option<&[&[f32]]>, spec: &Spectrum, k: &[f32]) -> Vec<Vec<f32>> {
    const KAISER: [f32; 8] = [0.32, 0.57, 0.81, 0.97, 0.97, 0.81, 0.57, 0.32];
    let kaiser = get(&KAISER);
    let (w, h, nc) = (t.w, t.h, t.ch.len());
    let guide = pilot.map_or(t.ch[0], |p| p[0]);
    // Valor y peso acumulados, fila de valores junto a fila de pesos.
    let mut acc = vec![vec![0f32; 2 * w * h]; nc];
    // Umbral de parecido: con ruido, dos trozos iguales ya difieren en 2·64·sigma².
    let limit = if pilot.is_some() { 64.0 * 0.7 } else { 64.0 * 4.0 };
    let empty = [set(0.0); 8];
    let mut g = [empty; GROUP];
    let mut q = [empty; GROUP];
    // Umbral (primera pasada) o varianza (segunda) por canal y frecuencia.
    let lev: Vec<B> = (0..nc)
        .map(|c| {
            let mut b = empty;
            for i in 0..8 {
                let r: [f32; 8] = std::array::from_fn(|j| {
                    let s = k[c] * spec[c][j][i];
                    if pilot.is_some() { s * s + 1e-9 } else { THR * s }
                });
                b[i] = get(&r);
            }
            b
        })
        .collect();
    let abs = unsafe { _mm256_castsi256_ps(_mm256_set1_epi32(0x7fff_ffff)) };
    let one = set(1.0);
    let xs = grid(t.ox, w);
    for y in grid(t.oy, h) {
        for &x in &xs {
            let mut r = [[0f32; 8]; 8];
            for i in 0..8 {
                r[i].copy_from_slice(&guide[(y + i) * w + x..][..8]);
            }
            let mut best = [(f32::MAX, 0usize, 0usize); GROUP];
            best[0] = (-1.0, x, y);
            let mut n = 1;
            let mut lim = limit;
            let x0 = x.saturating_sub(RX).min(w - 7 - 2 * RX);
            for yy in y.saturating_sub(RY)..=(y + RY).min(h - 8) {
                for gx in (x0..x0 + 2 * RX).step_by(8) {
                    let d = dist8(&guide[yy * w + gx..], w, &r);
                    let mut m = unsafe { _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_LT_OQ>(d, set(lim))) } as u32;
                    if m == 0 {
                        continue;
                    }
                    let mut ds = [0f32; 8];
                    put(&mut ds, d);
                    while m != 0 {
                        let k = m.trailing_zeros() as usize;
                        m &= m - 1;
                        let (d, xx) = (ds[k], gx + k);
                        if d >= lim || (xx == x && yy == y) {
                            continue;
                        }
                        let mut i = if n < GROUP { n } else { GROUP - 1 };
                        while i > 1 && best[i - 1].0 > d {
                            best[i] = best[i - 1];
                            i -= 1;
                        }
                        best[i] = (d, xx, yy);
                        n = (n + 1).min(GROUP);
                        if n == GROUP {
                            lim = best[GROUP - 1].0;
                        }
                    }
                }
            }
            let n = 1 << n.ilog2();
            for c in 0..nc {
                for i in 0..n {
                    g[i] = dct2(&load(t.ch[c], w, best[i].1, best[i].2));
                }
                haar(&mut g, n);
                let mut e = set(0.0);
                let mut flat = false;
                if let Some(p) = pilot {
                    for i in 0..n {
                        q[i] = dct2(&load(p[c], w, best[i].1, best[i].2));
                    }
                    haar(&mut q, n);
                    let keep = g[0][0];
                    for i in 0..n {
                        for a in 0..8 {
                            let p2 = mul(q[i][a], q[i][a]);
                            let wi = unsafe { _mm256_div_ps(p2, add(p2, lev[c][a])) };
                            g[i][a] = mul(g[i][a], wi);
                            e = fma(wi, wi, e);
                        }
                    }
                    // La media del grupo nunca se atenúa: apagaría los colores suaves.
                    g[0][0] = unsafe { _mm256_blend_ps::<1>(g[0][0], keep) };
                } else {
                    let keep = g[0][0];
                    let mut any = set(0.0);
                    for i in 0..n {
                        for a in 0..8 {
                            unsafe {
                                let on = _mm256_cmp_ps::<_CMP_GT_OQ>(_mm256_and_ps(g[i][a], abs), lev[c][a]);
                                g[i][a] = _mm256_and_ps(g[i][a], on);
                                e = add(e, _mm256_and_ps(on, one));
                                if i > 0 {
                                    any = _mm256_or_ps(any, on);
                                }
                            }
                        }
                    }
                    g[0][0] = unsafe { _mm256_blend_ps::<1>(g[0][0], keep) };
                    flat = unsafe { _mm256_movemask_ps(any) } == 0;
                }
                let wt = set(1.0 / sum(e).max(1.0));
                if flat {
                    // Todos los trozos son iguales: basta con calcular uno.
                    let s = set(1.0 / (n as f32).sqrt());
                    let b = idct2(&g[0]).map(|v| mul(v, s));
                    g[..n].fill(b);
                } else {
                    ihaar(&mut g, n);
                    for b in &mut g[..n] {
                        *b = idct2(b);
                    }
                }
                let win: [V; 8] = std::array::from_fn(|a| mul(mul(wt, set(KAISER[a])), kaiser));
                for i in 0..n {
                    let (bx, by) = (best[i].1, best[i].2);
                    let dst = &mut acc[c][2 * by * w..][..16 * w];
                    for a in 0..8 {
                        let nn = &mut dst[2 * a * w + bx..];
                        put(nn, fma(win[a], g[i][a], get(nn)));
                        let dd = &mut dst[(2 * a + 1) * w + bx..];
                        put(dd, add(win[a], get(dd)));
                    }
                }
            }
        }
    }
    acc.iter()
        .map(|a| {
            let mut o = Vec::with_capacity(w * h);
            for r in a.chunks(2 * w) {
                let (n, d) = r.split_at(w);
                o.extend(n.iter().zip(d).map(|(n, d)| n / d));
            }
            o
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dct_ida_y_vuelta() {
        let mut b = [[0.0; 8]; 8];
        for i in 0..64 {
            b[i / 8][i % 8] = ((i * 37) % 11) as f32;
        }
        let d = dct8x8(&b);
        for u in 0..8 {
            for v in 0..8 {
                let mut s = 0f64;
                for i in 0..8 {
                    for j in 0..8 {
                        let c = |k: usize, n: usize| {
                            let a = if k == 0 { 0.125f64.sqrt() } else { 0.5 };
                            a * (std::f64::consts::PI * (2 * n + 1) as f64 * k as f64 / 16.0).cos()
                        };
                        s += b[i][j] as f64 * c(u, i) * c(v, j);
                    }
                }
                assert!((s - d[u][v] as f64).abs() < 1e-3);
            }
        }
        let r = idct2(&dct2(&b.map(|r| get(&r))));
        for i in 0..8 {
            let mut o = [0.0; 8];
            put(&mut o, r[i]);
            for j in 0..8 {
                assert!((o[j] - b[i][j]).abs() < 1e-3);
            }
        }
    }
}
