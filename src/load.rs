//! Lectura de fotos RAW (.ARW) y JPEG con sus metadatos.
use crate::color::{self, Look};
use crate::tiff::{find, Entry, Reader};
use std::path::{Path, PathBuf};

/// Metadatos que se conservan en la copia limpia.
#[derive(Clone, Default)]
pub struct Meta {
    pub base: Vec<Entry>,
    pub exif: Vec<Entry>,
    pub gps: Vec<Entry>,
    pub orientation: u16,
    pub iso: Option<u32>,
    pub model: String,
}

pub enum Pixels {
    /// Mosaico RGGB del sensor completo.
    Raw { data: Vec<u16>, sw: usize, sh: usize, active_w: usize, black: f32, white: f32, wb: [f32; 3], xyz2cam: [[f32; 3]; 3] },
    /// RGB de 8 bits, tal como sale de la cámara.
    Jpeg { data: Vec<u8>, icc: Option<Vec<u8>>, exif: Option<Vec<u8>> },
}

pub struct Photo {
    pub path: PathBuf,
    /// Tamaño visible, sin girar.
    pub w: usize,
    pub h: usize,
    /// Origen del recorte visible dentro del sensor (siempre par).
    pub ox: usize,
    pub oy: usize,
    pub px: Pixels,
    pub meta: Meta,
    pub look: Look,
}

/// Datos rápidos para la tira de miniaturas.
pub struct Thumb {
    pub rgb: Vec<u8>,
    pub w: usize,
    pub h: usize,
    pub iso: Option<u32>,
}

pub fn is_raw(p: &Path) -> bool {
    ext(p) == "arw"
}
pub fn is_supported(p: &Path) -> bool {
    matches!(ext(p).as_str(), "arw" | "jpg" | "jpeg")
}
fn ext(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn meta(tiff: &[u8]) -> Meta {
    let mut m = Meta { orientation: 1, ..Default::default() };
    let Some(r) = Reader::new(tiff) else { return m };
    let ifd = r.first();
    let sub = |t| find(&ifd, t).and_then(|e| e.uint(0)).map(|o| r.ifd(o)).unwrap_or_default();
    // Se dejan fuera las notas internas del fabricante: guardan posiciones que dejarían de valer.
    m.exif = sub(34665).into_iter().filter(|e| !matches!(e.tag, 37500 | 40965)).collect();
    m.gps = sub(34853);
    m.base = ifd.iter().filter(|e| matches!(e.tag, 271 | 272 | 306 | 315 | 33432)).cloned().collect();
    m.orientation = find(&ifd, 274).and_then(|e| e.uint(0)).filter(|o| (1..=8).contains(o)).unwrap_or(1) as u16;
    m.iso = find(&m.exif, 34855).and_then(|e| e.uint(0));
    m.model = find(&ifd, 272).map(|e| e.text()).unwrap_or_default();
    m
}

/// JPEG de vista previa que la cámara guarda dentro del RAW (`small` elige la miniatura).
fn embedded(d: &[u8], small: bool) -> Option<&[u8]> {
    let r = Reader::new(d)?;
    let mut ifd = r.first();
    if small {
        let n = u16::from_le_bytes(d.get(r_first(d)?..r_first(d)? + 2)?.try_into().ok()?) as usize;
        let p = r_first(d)? + 2 + 12 * n;
        let next = u32::from_le_bytes(d.get(p..p + 4)?.try_into().ok()?);
        if next != 0 {
            ifd = r.ifd(next);
        }
    }
    let o = find(&ifd, 513)?.uint(0)? as usize;
    let l = find(&ifd, 514)?.uint(0)? as usize;
    d.get(o..o.checked_add(l)?)
}
fn r_first(d: &[u8]) -> Option<usize> {
    Some(u32::from_le_bytes(d.get(4..8)?.try_into().ok()?) as usize)
}

pub struct Decoded {
    pub rgb: Vec<u8>,
    pub w: usize,
    pub h: usize,
    pub icc: Option<Vec<u8>>,
    pub exif: Option<Vec<u8>>,
}

pub fn decode_jpeg(d: &[u8]) -> Result<Decoded, String> {
    use zune_jpeg::zune_core::{colorspace::ColorSpace, options::DecoderOptions};
    let opt = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB).set_strict_mode(false);
    let mut j = zune_jpeg::JpegDecoder::new_with_options(d, opt);
    let rgb = j.decode().map_err(|e| format!("JPEG no válido: {e:?}"))?;
    let i = j.info().ok_or("JPEG sin datos")?;
    Ok(Decoded { rgb, w: i.width as usize, h: i.height as usize, icc: j.icc_profile(), exif: j.exif().cloned() })
}

pub fn thumb(path: &Path) -> Result<Thumb, String> {
    let d = std::fs::read(path).map_err(|e| e.to_string())?;
    let (j, m) = if is_raw(path) {
        let j = embedded(&d, true).map(decode_jpeg).and_then(Result::ok);
        let j = match j {
            Some(j) => j,
            None => decode_jpeg(embedded(&d, false).ok_or("El RAW no tiene miniatura")?)?,
        };
        (j, meta(&d))
    } else {
        // Primero la miniatura del EXIF: evita abrir los 24 MP solo para la tira.
        let e = exif_segment(&d);
        let m = e.map(meta).unwrap_or(Meta { orientation: 1, ..Default::default() });
        let j = e.and_then(|e| embedded_any(e)).and_then(|t| decode_jpeg(t).ok());
        (match j { Some(j) => j, None => decode_jpeg(&d)? }, m)
    };
    // La cámara guarda la miniatura en 4:3 con bandas negras arriba y abajo: se recortan.
    let dark = |y: usize| j.rgb[y * j.w * 3..][..j.w * 3].iter().map(|&v| v as usize).sum::<usize>() < 24 * j.w * 3;
    let band = |a: usize, b: usize| j.h.saturating_sub(j.w * b / a).div_ceil(2);
    let top = if j.w * 3 != j.h * 4 { 0 } else {
        // 16:9 o 3:2, según hasta dónde lleguen las bandas.
        [band(16, 9), band(3, 2)].into_iter().find(|&b| b > 2 && (0..b - 1).all(|y| dark(y) && dark(j.h - 1 - y))).unwrap_or(0)
    };
    let f = (j.w.max(j.h) / 320).max(1);
    let (w, h) = (j.w / f, (j.h - 2 * top) / f);
    let mut rgb = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            for c in 0..3 {
                let mut s = 0u32;
                for yy in 0..f {
                    for xx in 0..f {
                        s += j.rgb[((top + y * f + yy) * j.w + x * f + xx) * 3 + c] as u32;
                    }
                }
                rgb.push((s / (f * f) as u32) as u8);
            }
        }
    }
    let (rgb, w, h) = color::orient(&rgb, w, h, 3, m.orientation);
    Ok(Thumb { rgb, w, h, iso: m.iso })
}

/// Foto entera para mirarla, sin quitarle el grano.
pub struct Preview {
    pub rgb: Vec<u8>,
    pub w: usize,
    pub h: usize,
    /// Tamaño real de la foto. En un RAW la vista de la cámara suele ser más pequeña.
    pub full: (usize, usize),
}

/// Lo que la cámara ya dejó revelado: el JPEG, o la vista previa que lleva dentro el RAW.
pub fn preview(path: &Path) -> Result<Preview, String> {
    use std::io::Read;
    let err = |e: std::io::Error| e.to_string();
    let (j, m) = if is_raw(path) {
        // Suele estar al principio: no hace falta leer los 25 MB o más del archivo.
        let mut d = vec![];
        let mut f = std::fs::File::open(path).map_err(err)?;
        f.by_ref().take(4 << 20).read_to_end(&mut d).map_err(err)?;
        if embedded(&d, false).is_none() {
            f.read_to_end(&mut d).map_err(err)?;
        }
        (decode_jpeg(embedded(&d, false).ok_or("El RAW no tiene vista previa")?)?, meta(&d))
    } else {
        let d = std::fs::read(path).map_err(err)?;
        (decode_jpeg(&d)?, exif_segment(&d).map(meta).unwrap_or(Meta { orientation: 1, ..Default::default() }))
    };
    let side = |t| find(&m.exif, t).and_then(|e| e.uint(0)).unwrap_or(0) as usize;
    let mut full = if is_raw(path) { (side(40962).max(j.w), side(40963).max(j.h)) } else { (j.w, j.h) };
    if m.orientation >= 5 {
        full = (full.1, full.0);
    }
    let (rgb, w, h) = color::orient(&j.rgb, j.w, j.h, 3, m.orientation);
    Ok(Preview { rgb, w, h, full })
}

/// Reduce por media hasta que el lado mayor ronde `side` (nunca menos).
pub fn reduce(rgb: &[u8], w: usize, h: usize, side: usize) -> (Vec<u8>, usize, usize) {
    let f = (w.max(h) / side).max(1);
    if f == 1 {
        return (rgb.to_vec(), w, h);
    }
    let (nw, nh) = ((w / f).max(1), (h / f).max(1));
    let mut o = Vec::with_capacity(nw * nh * 3);
    for y in 0..nh {
        for x in 0..nw {
            let (mut s, mut n) = ([0u32; 3], 0);
            for yy in y * f..((y + 1) * f).min(h) {
                for v in rgb[(yy * w + x * f) * 3..(yy * w + ((x + 1) * f).min(w)) * 3].chunks_exact(3) {
                    (0..3).for_each(|c| s[c] += v[c] as u32);
                    n += 1;
                }
            }
            o.extend(s.map(|v| (v / n) as u8));
        }
    }
    (o, nw, nh)
}

fn exif_segment(d: &[u8]) -> Option<&[u8]> {
    let mut p = 2;
    while d.get(p)? == &0xFF {
        let mk = *d.get(p + 1)?;
        if mk == 0xDA {
            return None;
        }
        let l = u16::from_be_bytes([*d.get(p + 2)?, *d.get(p + 3)?]) as usize;
        if mk == 0xE1 && d.get(p + 4..p + 10)? == b"Exif\0\0" {
            return d.get(p + 10..p + 2 + l);
        }
        p += 2 + l;
    }
    None
}
fn embedded_any(e: &[u8]) -> Option<&[u8]> {
    let r = Reader::new(e)?;
    let be = &e[..2] == b"MM";
    let g16 = |o: usize| e.get(o..o + 2).map(|b| if be { u16::from_be_bytes([b[0], b[1]]) } else { u16::from_le_bytes([b[0], b[1]]) });
    let g32 = |o: usize| e.get(o..o + 4).map(|b| if be { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) });
    let o = g32(4)? as usize;
    let next = g32(o + 2 + 12 * g16(o)? as usize)?;
    if next == 0 {
        return None;
    }
    let ifd = r.ifd(next);
    let a = find(&ifd, 513)?.uint(0)? as usize;
    e.get(a..a + find(&ifd, 514)?.uint(0)? as usize)
}

pub fn load(path: &Path) -> Result<Photo, String> {
    let d = std::fs::read(path).map_err(|e| format!("No se puede leer: {e}"))?;
    if is_raw(path) { raw(path, &d) } else { jpeg(path, &d) }
}

fn jpeg(path: &Path, d: &[u8]) -> Result<Photo, String> {
    let j = decode_jpeg(d)?;
    let meta = j.exif.as_deref().map(meta).unwrap_or(Meta { orientation: 1, ..Default::default() });
    Ok(Photo {
        path: path.into(),
        w: j.w,
        h: j.h,
        ox: 0,
        oy: 0,
        px: Pixels::Jpeg { data: j.rgb, icc: j.icc, exif: j.exif },
        meta,
        look: Look::identity(),
    })
}

fn raw(path: &Path, d: &[u8]) -> Result<Photo, String> {
    // El decodificador puede entrar en pánico con archivos dañados; una foto mala no debe parar el lote.
    let r = std::panic::catch_unwind(|| rawloader::decode(&mut std::io::Cursor::new(d)))
        .map_err(|_| "El archivo RAW está dañado".to_string())?
        .map_err(|_| "RAW dañado o no compatible".to_string())?;
    let rawloader::RawImageData::Integer(data) = r.data else { return Err("RAW no compatible".into()) };
    let (sw, sh) = (r.width, r.height);
    if r.cfa.name != "RGGB" || r.cpp != 1 || data.len() != sw * sh || sw % 2 == 1 || sh % 2 == 1 {
        return Err("Tipo de sensor no compatible".into());
    }
    let m = meta(d);
    let active_w = sw - r.crops[1];
    let ex = |t| find(&m.exif, t).and_then(|e| e.uint(0)).map(|v| v as usize);
    let w = ex(40962).filter(|&v| v > 64 && v <= active_w).unwrap_or(active_w) & !1;
    let h = ex(40963).filter(|&v| v > 64 && v <= sh).unwrap_or(sh) & !1;
    let (ox, oy) = ((active_w - w) / 2 & !1, (sh - h) / 2 & !1);
    let g = r.wb_coeffs[1];
    let wb = if g > 0.0 && r.wb_coeffs[..3].iter().all(|v| v.is_finite() && *v > 0.0) {
        [r.wb_coeffs[0] / g, 1.0, r.wb_coeffs[2] / g]
    } else {
        [2.0, 1.0, 1.5]
    };
    let mut xyz2cam = [[0f32; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            xyz2cam[i][j] = r.xyz_to_cam[i][j] / 10000.0;
        }
    }
    let mut p = Photo {
        path: path.into(),
        w,
        h,
        ox,
        oy,
        px: Pixels::Raw { data, sw, sh, active_w, black: r.blacklevels[0] as f32, white: r.whitelevels[0] as f32, wb, xyz2cam },
        meta: m,
        look: Look::identity(),
    };
    let prev = embedded(d, false).and_then(|j| decode_jpeg(j).ok());
    p.look = Look::for_raw(&p, prev.as_ref());
    Ok(p)
}
