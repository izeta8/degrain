//! JPEG sin pérdida (ITU T.81 proceso 14), el formato de compresión que usan los DNG.

/// Comprime una tesela CFA de `w`x`h` como dos componentes intercalados y predictor izquierdo.
pub fn encode(px: &[u16], w: usize, h: usize) -> Vec<u8> {
    assert!(w % 2 == 0 && px.len() == w * h);
    let mut diffs = Vec::with_capacity(px.len());
    let mut freq = [0u32; 17];
    for y in 0..h {
        for x in 0..w {
            let p = if x >= 2 {
                px[y * w + x - 2]
            } else if y > 0 {
                px[(y - 1) * w + x]
            } else {
                1 << 15
            };
            let d = px[y * w + x].wrapping_sub(p) as i16 as i32;
            diffs.push(d);
            freq[cat(d) as usize] += 1;
        }
    }
    let (bits, vals) = huffman(&freq);
    let mut code = [(0u32, 0u32); 17];
    let (mut c, mut i) = (0u32, 0);
    for (l, &n) in bits.iter().enumerate() {
        for _ in 0..n {
            code[vals[i] as usize] = (c, l as u32 + 1);
            c += 1;
            i += 1;
        }
        c <<= 1;
    }
    let mut o: Vec<u8> = Vec::with_capacity(px.len());
    let cw = w / 2;
    o.extend([0xFF, 0xD8, 0xFF, 0xC3, 0, 14, 16, (h >> 8) as u8, h as u8, (cw >> 8) as u8, cw as u8, 2]);
    o.extend([0, 0x11, 0, 1, 0x11, 0]);
    o.extend([0xFF, 0xC4, 0, (19 + vals.len()) as u8, 0]);
    o.extend(bits);
    o.extend(&vals);
    o.extend([0xFF, 0xDA, 0, 10, 2, 0, 0, 1, 0, 1, 0, 0]);
    let (mut acc, mut nb) = (0u64, 0u32);
    for d in diffs {
        let s = cat(d);
        let (c, l) = code[s as usize];
        acc = acc << l | c as u64;
        nb += l;
        if s > 0 && s < 16 {
            let v = if d < 0 { (d - 1) as u32 } else { d as u32 } & ((1 << s) - 1);
            acc = acc << s | v as u64;
            nb += s;
        }
        while nb >= 8 {
            nb -= 8;
            let b = (acc >> nb) as u8;
            o.push(b);
            if b == 0xFF {
                o.push(0);
            }
        }
    }
    if nb > 0 {
        let b = ((acc << (8 - nb)) as u8) | ((1 << (8 - nb)) - 1);
        o.push(b);
        if b == 0xFF {
            o.push(0);
        }
    }
    o.extend([0xFF, 0xD9]);
    o
}

#[inline(always)]
fn cat(d: i32) -> u32 {
    32 - d.unsigned_abs().leading_zeros()
}

/// Tabla de Huffman óptima con códigos de 16 bits como máximo (anexo K.2).
fn huffman(freq: &[u32; 17]) -> ([u8; 16], Vec<u8>) {
    let mut f = [0u64; 18];
    for i in 0..17 {
        f[i] = freq[i] as u64;
    }
    f[17] = 1; // reserva el código formado solo por unos
    let mut size = [0usize; 18];
    let mut next = [usize::MAX; 18];
    loop {
        let mut a = usize::MAX;
        let mut b = usize::MAX;
        for i in 0..18 {
            if f[i] == 0 {
                continue;
            }
            if a == usize::MAX || f[i] <= f[a] {
                b = a;
                a = i;
            } else if b == usize::MAX || f[i] <= f[b] {
                b = i;
            }
        }
        if b == usize::MAX {
            break;
        }
        f[b] += f[a];
        f[a] = 0;
        let mut i = b;
        loop {
            size[i] += 1;
            if next[i] == usize::MAX {
                break;
            }
            i = next[i];
        }
        next[i] = a;
        i = a;
        loop {
            size[i] += 1;
            if next[i] == usize::MAX {
                break;
            }
            i = next[i];
        }
    }
    let mut bits = [0i32; 33];
    for s in size {
        if s > 0 {
            bits[s] += 1;
        }
    }
    let mut i = 32;
    while i > 16 {
        while bits[i] > 0 {
            let mut j = i - 2;
            while bits[j] == 0 {
                j -= 1;
            }
            bits[i] -= 2;
            bits[i - 1] += 1;
            bits[j + 1] += 2;
            bits[j] -= 1;
        }
        i -= 1;
    }
    while bits[i] == 0 {
        i -= 1;
    }
    bits[i] -= 1;
    let mut syms: Vec<u8> = (0..17u8).filter(|&s| size[s as usize] > 0).collect();
    syms.sort_by_key(|&s| (size[s as usize], s));
    let mut b = [0u8; 16];
    for l in 0..16 {
        b[l] = bits[l + 1] as u8;
    }
    (b, syms)
}
