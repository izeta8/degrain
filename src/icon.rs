// Compartido por la ventana (main.rs) y el icono del .exe (build.rs).
/// Icono: mitad con grano, mitad limpia.
fn icon() -> (Vec<u8>, u32) {
    let n = 64i32;
    let mut v = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let (dx, dy) = ((x - 32).abs().max(20) - 20, (y - 32).abs().max(20) - 20);
            let inside = dx * dx + dy * dy <= 121;
            let grain = x < 31 && (x / 4 * 7 + y / 4 * 13 + (x / 4) * (y / 4) * 5) % 5 < 2;
            let c = if (31..33).contains(&x) { [255, 255, 255] } else if grain { [120, 80, 30] } else { [232, 163, 61] };
            v.extend([c[0], c[1], c[2], if inside { 255 } else { 0 }]);
        }
    }
    (v, n as u32)
}
