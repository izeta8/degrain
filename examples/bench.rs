//! Banco de pruebas: añade grano conocido a un RAW limpio y mide cuánto se recupera.
//! bench <foto.ARW> <iso simulado> <carpeta> [x y]
use degrain::{color, engine::*, load::*};
use rayon::prelude::*;
use std::time::Instant;

pub fn ppm(path: &str, d: &[[f32; 3]], w: usize) {
    let mut o = format!("P6 {} {} 255\n", w, d.len() / w).into_bytes();
    o.extend(d.iter().flatten().map(|v| (v * 255.0 + 0.5) as u8));
    std::fs::write(path, o).unwrap();
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let t = Instant::now();
    let mut p = load(a[1].as_ref()).unwrap();
    println!("lectura {:?}", t.elapsed());
    let iso: f32 = a[2].parse().unwrap();
    let mut clean = Vec::new();
    if let Pixels::Raw { data, sw, black, white, .. } = &mut p.px {
        clean = data.clone();
        let (sw, bl, wh) = (*sw, *black, *white);
        if iso > 0.0 {
            // Menos luz: la señal baja y el grano sube, como en una mañana oscura.
            let (ga, gb) = (0.33 * iso / 100.0, (4.0 * (iso / 100.0).powf(0.85)).powi(2));
            data.par_chunks_mut(sw).enumerate().for_each(|(y, r)| {
                let mut s = 0x9E3779B97F4A7C15u64.wrapping_mul(y as u64 + 1);
                let mut u = || {
                    s ^= s << 13;
                    s ^= s >> 7;
                    s ^= s << 17;
                    ((s >> 11) as f64 / (1u64 << 53) as f64).max(1e-12)
                };
                for v in r {
                    let x = *v as f32 - bl;
                    let g = ((-2.0 * u().ln()).sqrt() * (std::f64::consts::TAU * u()).cos()) as f32;
                    *v = (x + bl + g * (ga * x.max(0.0) + gb).sqrt() + 0.5).clamp(0.0, wh + 200.0) as u16;
                }
            });
            println!("grano añadido a={ga} b={gb}");
        }
    }
    let t = Instant::now();
    let prep = prepare(&p);
    println!("medida {:?}  grano {:.1}%", t.elapsed(), prep.noise_pct);
    let Pixels::Raw { data, sw, sh, black, white, .. } = &p.px else { panic!() };
    let (sw, black, range) = (*sw, *black, white - black);
    let ts = tiles(sw, *sh, 512);
    let psnr = |f: &(dyn Fn(usize, usize) -> f32 + Sync)| {
        let s: f64 = (16..sh - 16).into_par_iter().map(|y| (16..sw - 40).map(|x| {
            // En raíz cuadrada, más parecido a cómo se ve la foto.
            let c = ((clean[y * sw + x] as f32 - black).max(0.0) / range).sqrt();
            let d = (f(x, y).max(0.0) / range).sqrt() - c;
            (d * d) as f64
        }).sum::<f64>()).sum();
        -10.0 * (s / ((sh - 32) * (sw - 56)) as f64).log10()
    };
    println!("PSNR con grano {:.2}", psnr(&|x, y| data[y * sw + x] as f32 - black));
    let set = [("suave", Params::SOFT), ("normal", Params::NORMAL), ("fuerte", Params::STRONG)];
    let (cx, cy) = (a.get(4).map_or(2600, |v| v.parse().unwrap()), a.get(5).map_or(1800, |v| v.parse().unwrap()));
    let r = Rect { x: cx, y: cy, w: 900, h: 600 };
    ppm(&format!("{}/antes.ppm", a[3]), &render(&p, &prep, None, r), 900);
    for (n, pr) in set {
        let t = Instant::now();
        let co = coarse(&prep, &pr);
        let tc = t.elapsed();
        let out: Vec<Vec<f32>> = ts.par_iter().map(|&r| clean_mosaic(&p, &prep, &co, &pr, r)).collect();
        let el = t.elapsed();
        let nx = sw.div_ceil(512);
        let q = psnr(&|x, y| { let i = y / 512 * nx + x / 512; out[i][(y % 512) * ts[i].w + x % 512] });
        println!("{n}: PSNR {q:.2}  baja frec. {tc:?}  total {el:?}");
        ppm(&format!("{}/{}.ppm", a[3], n.replace('/', "_")), &render(&p, &prep, Some((&pr, &co)), r), 900);
    }
    if iso > 0.0 {
        if let Pixels::Raw { data, .. } = &mut p.px { *data = clean; }
        ppm(&format!("{}/real.ppm", a[3]), &render(&p, &prep, None, r), 900);
    }
    let _ = color::DM;
}
