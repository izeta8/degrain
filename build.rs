//! En Windows mete el icono y la version dentro del .exe.
use std::{env, fs, path::Path, process::Command};

include!("src/icon.rs");

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = env::var("OUT_DIR").unwrap();
    let out = Path::new(&out);
    fs::write(out.join("icon.ico"), ico()).unwrap();
    let v = env::var("CARGO_PKG_VERSION").unwrap();
    let n = v.replace('.', ",") + ",0";
    let rc = format!(
        r#"1 ICON "icon.ico"
1 VERSIONINFO
FILEVERSION {n}
PRODUCTVERSION {n}
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "0C0A04B0"
    BEGIN
      VALUE "ProductName", "Degrain"
      VALUE "FileDescription", "Degrain"
      VALUE "ProductVersion", "{v}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0C0A, 1200
  END
END
"#
    );
    fs::write(out.join("app.rc"), rc).unwrap();
    let ok = Command::new("x86_64-w64-mingw32-windres")
        .current_dir(out)
        .args(["app.rc", "-O", "coff", "-o", "app.o"])
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "windres ha fallado");
    println!("cargo:rustc-link-arg-bins={}", out.join("app.o").display());
}

/// Un .ico con una sola imagen BGRA sin comprimir.
fn ico() -> Vec<u8> {
    let (px, n) = icon();
    let row = |y: u32| &px[(y * n * 4) as usize..((y + 1) * n * 4) as usize];
    let mask = n.div_ceil(32) * 4 * n;
    let mut v = vec![0, 0, 1, 0, 1, 0, n as u8, n as u8, 0, 0, 1, 0, 32, 0];
    v.extend((40 + n * n * 4 + mask).to_le_bytes());
    v.extend(22u32.to_le_bytes());
    v.extend(40u32.to_le_bytes());
    v.extend(n.to_le_bytes());
    v.extend((n * 2).to_le_bytes()); // imagen + mascara
    v.extend([1, 0, 32, 0]);
    v.extend([0; 24]);
    for y in (0..n).rev() {
        v.extend(row(y).chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]));
    }
    v.resize(v.len() + mask as usize, 0);
    v
}
