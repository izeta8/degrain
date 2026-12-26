//! Guarda la copia limpia en DNG, TIFF de 16 bits o JPEG. El original nunca se modifica.
use crate::color::orient;
use crate::engine::{clean_mosaic, coarse, prepare, render, tiles, Coarse, Params, Prep, Rect};
use crate::ljpeg;
use crate::load::{load, Meta, Photo, Pixels};
use crate::tiff::{self, Entry, Ifd};
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    Dng,
    Tiff,
    Jpeg,
}

/// Lado de las teselas del DNG.
const T: usize = 512;
/// Lado de cada zona que se limpia de una vez; múltiplo de T.
const B: usize = 1024;
pub const CANCELLED: &str = "Cancelado";

/// Procesa una foto completa y devuelve la ruta creada.
pub fn export(src: &Path, dir: &Path, fmt: Format, pr: &Params, stop: &AtomicBool, progress: &(dyn Fn(f32) + Sync)) -> Result<PathBuf, String> {
    let p = load(src)?;
    let prep = prepare(&p);
    let co = coarse(&prep, pr);
    let raw = matches!(p.px, Pixels::Raw { .. });
    // Un JPEG no se puede convertir en RAW: en ese caso se guarda en TIFF.
    let fmt = if fmt == Format::Dng && !raw { Format::Tiff } else { fmt };
    let bytes = match fmt {
        Format::Dng => dng(&p, &prep, &co, pr, stop, progress)?,
        Format::Tiff => tiff16(&p, &prep, &co, pr, stop, progress)?,
        Format::Jpeg => jpeg(&p, &prep, &co, pr, stop, progress)?,
    };
    std::fs::create_dir_all(dir).map_err(|e| format!("No se puede crear la carpeta: {e}"))?;
    save(&bytes, src, dir, match fmt { Format::Dng => "dng", Format::Tiff => "tif", Format::Jpeg => "jpg" })
}

/// Escribe en un temporal y renombra, sin pisar nunca un archivo que ya exista.
fn save(b: &[u8], src: &Path, dir: &Path, ext: &str) -> Result<PathBuf, String> {
    let stem = src.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let err = |e: std::io::Error| format!("No se puede guardar: {e}");
    for n in 1..10000 {
        let name = if n == 1 { format!("{stem}_limpia.{ext}") } else { format!("{stem}_limpia_{n}.{ext}") };
        let out = dir.join(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&out) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(err(e)),
        }
        let tmp = out.with_extension(format!("{ext}.parcial"));
        let r = std::fs::write(&tmp, b).and_then(|_| std::fs::rename(&tmp, &out));
        if let Err(e) = r {
            let _ = std::fs::remove_file(&tmp);
            let _ = std::fs::remove_file(&out);
            return Err(err(e));
        }
        return Ok(out);
    }
    Err("Demasiadas copias con el mismo nombre".into())
}

struct Count<'a> {
    done: std::sync::atomic::AtomicUsize,
    total: usize,
    stop: &'a AtomicBool,
    f: &'a (dyn Fn(f32) + Sync),
}
impl<'a> Count<'a> {
    fn new(total: usize, stop: &'a AtomicBool, f: &'a (dyn Fn(f32) + Sync)) -> Self {
        Count { done: Default::default(), total, stop, f }
    }
    fn check(&self) -> Result<(), String> {
        if self.stop.load(Ordering::Relaxed) { Err(CANCELLED.into()) } else { Ok(()) }
    }
    fn tick(&self) {
        (self.f)((self.done.fetch_add(1, Ordering::Relaxed) + 1) as f32 / self.total as f32);
    }
}

fn meta_ifd(m: &Meta) -> Ifd {
    let mut d = Ifd { e: m.base.clone(), ..Default::default() };
    d.e.push(Entry::ascii(305, concat!("Degrain ", env!("CARGO_PKG_VERSION"))));
    if !m.exif.is_empty() {
        d.sub.push((34665, Ifd { e: m.exif.clone(), ..Default::default() }));
    }
    if !m.gps.is_empty() {
        d.sub.push((34853, Ifd { e: m.gps.clone(), ..Default::default() }));
    }
    d
}

/// DNG con el mosaico del sensor ya limpio: el editor lo trata como un RAW normal.
fn dng(p: &Photo, prep: &Prep, co: &Coarse, pr: &Params, stop: &AtomicBool, f: &(dyn Fn(f32) + Sync)) -> Result<Vec<u8>, String> {
    let Pixels::Raw { sw, sh, active_w, black, white, wb, xyz2cam, .. } = &p.px else { unreachable!() };
    let (sw, sh) = (*sw, *sh);
    let ts = tiles(sw, sh, B);
    let c = Count::new(ts.len(), stop, f);
    // Un bit extra respecto al sensor, para no perder la suavidad ganada al promediar.
    const GAIN: f32 = 2.0;
    let blocks = ts
        .par_iter()
        .map(|&r| {
            c.check()?;
            let m = clean_mosaic(p, prep, co, pr, r);
            let mut v = Vec::new();
            for q in tiles(r.w, r.h, T) {
                let mut t = vec![0u16; T * T];
                for y in 0..T {
                    // Fuera de la foto se repite el borde respetando el orden de colores.
                    let sy = q.y + if y < q.h { y } else { q.h - 2 + (y & 1) };
                    for x in 0..T {
                        let sx = q.x + if x < q.w { x } else { q.w - 2 + (x & 1) };
                        t[y * T + x] = ((m[sy * r.w + sx] + black) * GAIN + 0.5).clamp(0.0, 65535.0) as u16;
                    }
                }
                v.push(((r.y + q.y, r.x + q.x), ljpeg::encode(&t, T, T)));
            }
            c.tick();
            Ok(v)
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mut blocks = blocks.concat();
    blocks.sort_by_key(|b| b.0);
    let blocks = blocks.into_iter().map(|b| b.1).collect();

    let raw = Ifd {
        e: vec![
            Entry::u32(254, &[0]),
            Entry::u32(256, &[sw as u32]),
            Entry::u32(257, &[sh as u32]),
            Entry::u16(258, &[16]),
            Entry::u16(259, &[7]),
            Entry::u16(262, &[32803]),
            Entry::u16(277, &[1]),
            Entry::u16(284, &[1]),
            Entry::u32(322, &[T as u32]),
            Entry::u32(323, &[T as u32]),
            Entry::u16(33421, &[2, 2]),
            Entry::bytes(33422, 1, &[0, 1, 1, 2]),
            Entry::bytes(50710, 1, &[0, 1, 2]),
            Entry::u16(50711, &[1]),
            Entry::u16(50713, &[1, 1]),
            Entry::u32(50714, &[(black * GAIN) as u32]),
            Entry::u32(50717, &[(white * GAIN) as u32]),
            Entry::u32(50719, &[p.ox as u32, p.oy as u32]),
            Entry::u32(50720, &[p.w as u32, p.h as u32]),
            Entry::u32(50829, &[0, 0, sh as u32, *active_w as u32]),
        ],
        blocks: Some((324, 325, blocks)),
        ..Default::default()
    };

    let (prev, pw, ph) = preview(p, prep);
    let mut d = meta_ifd(&p.meta);
    let model = if p.meta.model.is_empty() { "Sony".into() } else { format!("Sony {}", p.meta.model) };
    let n = |v: f32| (v * 10000.0).round() as i32;
    d.e.extend([
        Entry::u32(254, &[1]),
        Entry::u32(256, &[pw as u32]),
        Entry::u32(257, &[ph as u32]),
        Entry::u16(258, &[8, 8, 8]),
        Entry::u16(259, &[7]),
        Entry::u16(262, &[6]),
        Entry::u16(274, &[p.meta.orientation]),
        Entry::u16(277, &[3]),
        Entry::u32(278, &[ph as u32]),
        Entry::u16(284, &[1]),
        Entry::u16(530, &[1, 1]),
        Entry::rational(529, &[(299, 1000), (587, 1000), (114, 1000)]),
        Entry::rational(532, &[(0, 1), (255, 1), (128, 1), (255, 1), (128, 1), (255, 1)]),
        Entry::bytes(50706, 1, &[1, 4, 0, 0]),
        Entry::bytes(50707, 1, &[1, 1, 0, 0]),
        Entry::ascii(50708, &model),
        Entry::srational(50721, &xyz2cam.iter().flatten().map(|&v| (n(v), 10000)).collect::<Vec<_>>()),
        Entry::rational(50728, &wb.map(|v| ((1e6 / v).round() as u32, 1_000_000))),
        Entry::srational(50730, &[(0, 1)]),
        Entry::u16(50778, &[21]),
        Entry::u32(50970, &[1]),
    ]);
    d.blocks = Some((273, 279, vec![prev]));
    d.sub.push((330, raw));
    Ok(tiff::write(d))
}

/// Vista previa pequeña para el explorador de archivos.
fn preview(p: &Photo, prep: &Prep) -> (Vec<u8>, usize, usize) {
    let f = (p.w / 1000).max(1);
    let (w, h) = (p.w / f, p.h / f);
    // Al reducir tanto, el promedio ya elimina el grano: basta con el original.
    let rows: Vec<Vec<u8>> = (0..h)
        .into_par_iter()
        .map(|y| {
            let r = render(p, prep, None, Rect { x: 0, y: y * f, w: w * f, h: f });
            let mut o = vec![[0f32; 3]; w];
            for (i, v) in r.iter().enumerate() {
                for c in 0..3 {
                    o[i % (w * f) / f][c] += v[c];
                }
            }
            o.iter().flatten().map(|v| (v / (f * f) as f32 * 255.0 + 0.5) as u8).collect()
        })
        .collect();
    let mut out = Vec::new();
    let mut e = jpeg_encoder::Encoder::new(&mut out, 88);
    e.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_4_4);
    let _ = e.encode(&rows.concat(), w as u16, h as u16, jpeg_encoder::ColorType::Rgb);
    (out, w, h)
}

/// Foto completa limpia, procesada por teselas y convertida con `conv`.
fn full<V: Copy + Default + Send>(p: &Photo, prep: &Prep, co: &Coarse, pr: &Params, stop: &AtomicBool, f: &(dyn Fn(f32) + Sync), conv: impl Fn(f32, usize, usize) -> V + Sync) -> Result<Vec<V>, String> {
    let ts = tiles(p.w, p.h, B);
    let c = Count::new(ts.len(), stop, f);
    let mut img = vec![V::default(); p.w * p.h * 3];
    let slots = img.par_chunks_mut(p.w * 3 * B).zip(ts.par_chunks(p.w.div_ceil(B)));
    slots.try_for_each(|(band, row)| {
        let parts = row
            .par_iter()
            .map(|&r| {
                c.check()?;
                let v = render(p, prep, Some((pr, co)), r);
                c.tick();
                Ok(v.iter().enumerate().map(|(i, v)| v.map(|q| conv(q, r.x + i % r.w, r.y + i / r.w))).collect::<Vec<[V; 3]>>())
            })
            .collect::<Result<Vec<_>, String>>()?;
        for (r, v) in row.iter().zip(parts) {
            for (y, line) in v.chunks(r.w).enumerate() {
                let o = (y * p.w + r.x) * 3;
                for (d, s) in band[o..o + r.w * 3].chunks_mut(3).zip(line) {
                    d.copy_from_slice(s);
                }
            }
        }
        Ok::<_, String>(())
    })?;
    Ok(img)
}

fn tiff16(p: &Photo, prep: &Prep, co: &Coarse, pr: &Params, stop: &AtomicBool, f: &(dyn Fn(f32) + Sync)) -> Result<Vec<u8>, String> {
    let img = full(p, prep, co, pr, stop, f, |v, _, _| (v * 65535.0 + 0.5) as u16)?;
    let (img, w, h) = orient(&img, p.w, p.h, 3, p.meta.orientation);
    const ROWS: usize = 64;
    let blocks: Vec<Vec<u8>> = img
        .par_chunks(w * 3 * ROWS)
        .map(|s| {
            let mut b = Vec::with_capacity(s.len() * 2);
            for r in s.chunks(w * 3) {
                for i in 0..r.len() {
                    let d = if i < 3 { r[i] } else { r[i].wrapping_sub(r[i - 3]) };
                    b.extend(d.to_le_bytes());
                }
            }
            use std::io::Write;
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            z.write_all(&b).unwrap();
            z.finish().unwrap()
        })
        .collect();
    let mut d = meta_ifd(&p.meta);
    d.e.extend([
        Entry::u32(256, &[w as u32]),
        Entry::u32(257, &[h as u32]),
        Entry::u16(258, &[16, 16, 16]),
        Entry::u16(259, &[8]),
        Entry::u16(262, &[2]),
        Entry::u16(274, &[1]),
        Entry::u16(277, &[3]),
        Entry::u32(278, &[ROWS as u32]),
        Entry::rational(282, &[(300, 1)]),
        Entry::rational(283, &[(300, 1)]),
        Entry::u16(284, &[1]),
        Entry::u16(296, &[2]),
        Entry::u16(317, &[2]),
    ]);
    if let Pixels::Jpeg { icc: Some(i), .. } = &p.px {
        d.e.push(Entry::bytes(34675, 7, i));
    }
    fix_size(&mut d, w, h, raw_srgb(p));
    d.blocks = Some((273, 279, blocks));
    Ok(tiff::write(d))
}

fn raw_srgb(p: &Photo) -> bool {
    matches!(p.px, Pixels::Raw { .. })
}

/// Actualiza en el EXIF el tamaño final y, si viene de RAW, el espacio de color.
fn fix_size(d: &mut Ifd, w: usize, h: usize, srgb: bool) {
    for (t, s) in &mut d.sub {
        if *t == 34665 {
            s.e.retain(|e| !matches!(e.tag, 40962 | 40963) && !(srgb && e.tag == 40961));
            s.e.extend([Entry::u32(40962, &[w as u32]), Entry::u32(40963, &[h as u32])]);
            if srgb {
                s.e.push(Entry::u16(40961, &[1]));
            }
        }
    }
}

fn jpeg(p: &Photo, prep: &Prep, co: &Coarse, pr: &Params, stop: &AtomicBool, f: &(dyn Fn(f32) + Sync)) -> Result<Vec<u8>, String> {
    // Un tramado de menos de un nivel evita escalones en cielos lisos al pasar a 8 bits.
    let img = full(p, prep, co, pr, stop, f, |v, x, y| {
        let n = 52.982_918 * (0.067_110_56 * x as f32 + 0.005_837_15 * y as f32).fract();
        (v * 255.0 + n.fract()).clamp(0.0, 255.0) as u8
    })?;
    let (img, w, h) = orient(&img, p.w, p.h, 3, p.meta.orientation);
    let mut d = meta_ifd(&p.meta);
    d.e.push(Entry::u16(274, &[1]));
    fix_size(&mut d, w, h, raw_srgb(p));
    let mut exif = b"Exif\0\0".to_vec();
    exif.extend(tiff::write(d));
    let mut out = Vec::new();
    let mut e = jpeg_encoder::Encoder::new(&mut out, 96);
    e.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_4_4);
    e.set_optimized_huffman_tables(true);
    if exif.len() < 65000 {
        e.add_app_segment(1, &exif).map_err(|e| e.to_string())?;
    }
    if let Pixels::Jpeg { icc: Some(i), .. } = &p.px {
        e.add_icc_profile(i).map_err(|e| e.to_string())?;
    }
    e.encode(&img, w as u16, h as u16, jpeg_encoder::ColorType::Rgb).map_err(|e| e.to_string())?;
    Ok(out)
}
