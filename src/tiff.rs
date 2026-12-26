//! Lectura mínima de metadatos TIFF/EXIF y escritura de archivos TIFF.

#[derive(Clone, Debug)]
pub struct Entry {
    pub tag: u16,
    pub ty: u16,
    /// Datos en little-endian.
    pub data: Vec<u8>,
}

fn size(ty: u16) -> usize {
    match ty {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 => 8,
        _ => 0,
    }
}
/// Tamaño de la unidad que hay que invertir al cambiar de orden de bytes.
fn unit(ty: u16) -> usize {
    match ty {
        5 | 10 => 4,
        t => size(t),
    }
}

impl Entry {
    pub fn u16(tag: u16, v: &[u16]) -> Entry {
        Entry { tag, ty: 3, data: v.iter().flat_map(|x| x.to_le_bytes()).collect() }
    }
    pub fn u32(tag: u16, v: &[u32]) -> Entry {
        Entry { tag, ty: 4, data: v.iter().flat_map(|x| x.to_le_bytes()).collect() }
    }
    pub fn bytes(tag: u16, ty: u16, v: &[u8]) -> Entry {
        Entry { tag, ty, data: v.to_vec() }
    }
    pub fn ascii(tag: u16, s: &str) -> Entry {
        let mut data = s.as_bytes().to_vec();
        data.push(0);
        Entry { tag, ty: 2, data }
    }
    pub fn rational(tag: u16, v: &[(u32, u32)]) -> Entry {
        Entry { tag, ty: 5, data: v.iter().flat_map(|x| [x.0.to_le_bytes(), x.1.to_le_bytes()].concat()).collect() }
    }
    pub fn srational(tag: u16, v: &[(i32, i32)]) -> Entry {
        Entry { tag, ty: 10, data: v.iter().flat_map(|x| [x.0.to_le_bytes(), x.1.to_le_bytes()].concat()).collect() }
    }
    pub fn uint(&self, i: usize) -> Option<u32> {
        match self.ty {
            3 => self.data.get(2 * i..2 * i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as u32),
            4 | 13 => self.data.get(4 * i..4 * i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
            _ => None,
        }
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.data).trim_matches(['\0', ' ']).to_string()
    }
    fn count(&self) -> u32 {
        (self.data.len() / size(self.ty)) as u32
    }
}

pub struct Reader<'a> {
    d: &'a [u8],
    be: bool,
}

impl<'a> Reader<'a> {
    pub fn new(d: &'a [u8]) -> Option<Reader<'a>> {
        let be = match d.get(..2)? {
            b"II" => false,
            b"MM" => true,
            _ => return None,
        };
        Some(Reader { d, be })
    }
    fn r16(&self, o: usize) -> Option<u16> {
        let b: [u8; 2] = self.d.get(o..o.checked_add(2)?)?.try_into().ok()?;
        Some(if self.be { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) })
    }
    fn r32(&self, o: usize) -> Option<u32> {
        let b: [u8; 4] = self.d.get(o..o.checked_add(4)?)?.try_into().ok()?;
        Some(if self.be { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) })
    }
    pub fn first(&self) -> Vec<Entry> {
        self.r32(4).map(|o| self.ifd(o)).unwrap_or_default()
    }
    pub fn ifd(&self, off: u32) -> Vec<Entry> {
        let o = off as usize;
        let mut v = Vec::new();
        let Some(n) = self.r16(o) else { return v };
        for i in 0..n as usize {
            let e = o + 2 + 12 * i;
            let (Some(tag), Some(ty), Some(cnt)) = (self.r16(e), self.r16(e + 2), self.r32(e + 4)) else { break };
            let Some(len) = size(ty).checked_mul(cnt as usize) else { continue };
            if len == 0 {
                continue;
            }
            let p = if len <= 4 { e + 8 } else { self.r32(e + 8).unwrap_or(u32::MAX) as usize };
            let Some(b) = p.checked_add(len).and_then(|q| self.d.get(p..q)) else { continue };
            let mut data = b.to_vec();
            if self.be && unit(ty) > 1 {
                data.chunks_mut(unit(ty)).for_each(|c| c.reverse());
            }
            v.push(Entry { tag, ty, data });
        }
        v
    }
}

pub fn find(v: &[Entry], tag: u16) -> Option<&Entry> {
    v.iter().find(|e| e.tag == tag)
}

/// Directorio por escribir, con sus subdirectorios y sus bloques de imagen.
#[derive(Default)]
pub struct Ifd {
    pub e: Vec<Entry>,
    pub sub: Vec<(u16, Ifd)>,
    /// (etiqueta de posiciones, etiqueta de tamaños, bloques)
    pub blocks: Option<(u16, u16, Vec<Vec<u8>>)>,
}

/// Escribe un TIFF little-endian completo.
pub fn write(root: Ifd) -> Vec<u8> {
    let mut o = b"II\x2a\0\0\0\0\0".to_vec();
    let p = emit(&mut o, root);
    o[4..8].copy_from_slice(&p.to_le_bytes());
    o
}

fn pad(o: &mut Vec<u8>) {
    if o.len() % 2 == 1 {
        o.push(0);
    }
}

fn emit(o: &mut Vec<u8>, mut d: Ifd) -> u32 {
    for (tag, s) in d.sub {
        let p = emit(o, s);
        d.e.push(Entry::u32(tag, &[p]));
    }
    if let Some((tp, ts, bl)) = d.blocks {
        let (mut pos, mut len) = (Vec::new(), Vec::new());
        for b in bl {
            pad(o);
            pos.push(o.len() as u32);
            len.push(b.len() as u32);
            o.extend(b);
        }
        d.e.push(Entry::u32(tp, &pos));
        d.e.push(Entry::u32(ts, &len));
    }
    d.e.sort_by_key(|e| e.tag);
    let mut table = (d.e.len() as u16).to_le_bytes().to_vec();
    for e in &d.e {
        table.extend(e.tag.to_le_bytes());
        table.extend(e.ty.to_le_bytes());
        table.extend(e.count().to_le_bytes());
        if e.data.len() <= 4 {
            let mut b = e.data.clone();
            b.resize(4, 0);
            table.extend(b);
        } else {
            pad(o);
            table.extend((o.len() as u32).to_le_bytes());
            o.extend(&e.data);
        }
    }
    table.extend([0; 4]);
    pad(o);
    let p = o.len() as u32;
    o.extend(table);
    p
}
