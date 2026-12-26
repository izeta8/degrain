#![cfg_attr(windows, windows_subsystem = "windows")]
//! Ventana de Degrain. Todo el trabajo pesado va en hilos aparte para que nunca se congele.
include!("icon.rs");
mod ui;
mod work;

use eframe::egui;

/// El programa se compila para procesadores con AVX2 y FMA (Intel 2013 / AMD 2015 en adelante).
fn cpu_ok() -> bool {
    use std::arch::x86_64::{__cpuid, __cpuid_count};
    #[allow(unused_unsafe)]
    unsafe {
        __cpuid(0).eax >= 7 && __cpuid_count(7, 0).ebx & (1 << 5) != 0 && __cpuid(1).ecx & (1 << 12) != 0
    }
}

fn main() {
    if !cpu_ok() {
        rfd::MessageDialog::new()
            .set_title("Degrain")
            .set_description("Este procesador es demasiado antiguo: hace falta uno con AVX2 (2013 o posterior).")
            .show();
        return;
    }
    std::panic::set_hook(Box::new(|_| {})); // los archivos dañados ya se avisan en la lista
    // Un núcleo libre para la ventana y el resto del sistema.
    let n = std::thread::available_parallelism().map_or(2, |n| n.get());
    let _ = rayon::ThreadPoolBuilder::new().num_threads(n.saturating_sub(1).max(1)).build_global();

    let (px, side) = icon();
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Degrain")
            .with_app_id("degrain")
            .with_inner_size([1280.0, 760.0])
            .with_min_inner_size([860.0, 600.0])
            .with_icon(egui::IconData { rgba: px, width: side, height: side }),
        ..Default::default()
    };
    let r = eframe::run_native("Degrain", opts, Box::new(|cc| Ok(Box::new(ui::App::new(cc, std::env::args_os().skip(1).map(Into::into).collect())))));
    if let Err(e) = r {
        rfd::MessageDialog::new().set_title("Degrain").set_description(format!("No se puede abrir la ventana: {e}")).show();
    }
}
