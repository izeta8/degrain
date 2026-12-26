//! Exporta desde la terminal: exporta <foto> <carpeta> <dng|tiff|jpeg> [suave|normal|fuerte]
use degrain::{engine::Params, export::{export, Format}};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let f = match a[3].as_str() { "dng" => Format::Dng, "tiff" => Format::Tiff, _ => Format::Jpeg };
    let p = match a.get(4).map(|s| s.as_str()) { Some("suave") => Params::SOFT, Some("fuerte") => Params::STRONG, _ => Params::NORMAL };
    let t = std::time::Instant::now();
    match export(a[1].as_ref(), a[2].as_ref(), f, &p, &false.into(), &|_| {}) {
        Ok(p) => println!("{} en {:.1?}", p.display(), t.elapsed()),
        Err(e) => println!("ERROR {e}"),
    }
}
