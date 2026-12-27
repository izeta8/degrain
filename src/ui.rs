//! La ventana: visor antes/después, ajustes, tira de fotos y exportación.
#[path = "grid.rs"]
mod grid;

use crate::work::{export_all, scan, Job, Msg, Out, Request, Thumbs, Viewer, TILE};
use eframe::egui::{self, *};
use degrain::cull;
use degrain::engine::{tiles, Params, Rect as TileRect};
use degrain::export::Format;
use degrain::load::is_raw;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

const BAR: Color32 = Color32::from_rgb(0x2f, 0x2f, 0x2f);
const DARK: Color32 = Color32::from_rgb(0x1d, 0x1d, 0x1d);
const STRIP: Color32 = Color32::from_rgb(0x2a, 0x2a, 0x2a);
const LINE: Color32 = Color32::from_rgb(0x22, 0x22, 0x22);
const BTN: Color32 = Color32::from_rgb(0x44, 0x44, 0x44);
const BTN_HOVER: Color32 = Color32::from_rgb(0x50, 0x50, 0x50);
const SEL: Color32 = Color32::from_rgb(0x5a, 0x5a, 0x5a);
const AMBER: Color32 = Color32::from_rgb(0xe8, 0xa3, 0x3d);
const AMBER_HOVER: Color32 = Color32::from_rgb(0xf2, 0xb3, 0x55);
const TEXT: Color32 = Color32::from_rgb(0xdd, 0xdd, 0xdd);
const DIM: Color32 = Color32::from_rgb(0xa8, 0xa8, 0xa8);
const RED: Color32 = Color32::from_rgb(0xf0, 0x85, 0x75);
const GREEN: Color32 = Color32::from_rgb(0x7f, 0xc0, 0x8a);

const THUMB: Vec2 = vec2(154.0, 92.0);
const PITCH: f32 = 164.0;

#[derive(PartialEq)]
enum Status {
    Idle,
    Doing(f32),
    Done,
    Error(String),
}

struct Item {
    id: u64,
    path: PathBuf,
    name: String,
    checked: bool,
    params: Params,
    iso: Option<u32>,
    thumb: Option<TextureHandle>,
    status: Status,
}

struct Export {
    total: usize,
    done: usize,
    errors: usize,
    cur: f32,
    start: Instant,
    stop: Arc<AtomicBool>,
}

struct Open {
    id: u64,
    w: usize,
    h: usize,
    orientation: u16,
    tiles: Vec<TileRect>,
}

#[derive(Clone, Copy, PartialEq)]
enum Zoom {
    Fit,
    Scale(f32),
}

struct Cached {
    gen: u64,
    tex: TextureHandle,
    used: u64,
}

pub struct App {
    items: Vec<Item>,
    sel: Option<usize>,
    next_id: u64,
    rx: Receiver<Msg>,
    out: Out,
    thumbs: Thumbs,
    viewer: Viewer,
    open: Option<Open>,
    open_error: Option<String>,
    gen: u64,
    cache: HashMap<Key, Cached>,
    last_req: Option<Request>,
    zoom: Zoom,
    center: Vec2,
    split: f32,
    drag_split: bool,
    format: Format,
    dest: Option<PathBuf>,
    last_params: Params,
    notice: Option<(String, Instant)>,
    export: Option<Export>,
    summary: Option<(String, bool)>,
    out_dir: Option<PathBuf>,
    reveal: bool,
    frame: u64,
    /// Seleccionar buenas y malas, o quitar grano.
    culling: bool,
    cull: grid::Cull,
}

fn font(size: f32) -> FontId {
    FontId::proportional(size)
}
fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

fn fonts(ctx: &Context) {
    let mut f = FontDefinitions::default();
    let win = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let mut put = |key: &str, options: &[String], family: FontFamily| {
        let base = f.families[&FontFamily::Proportional].clone();
        let list = f.families.entry(family).or_insert(base);
        if let Some(d) = options.iter().find_map(|p| std::fs::read(p).ok()) {
            f.font_data.insert(key.into(), Arc::new(FontData::from_owned(d)));
            list.insert(0, key.into());
        }
    };
    let s = |v: &[&str]| v.iter().map(|p| p.to_string()).collect::<Vec<_>>();
    let mut b = vec![format!("{win}\\Fonts\\seguisb.ttf"), format!("{win}\\Fonts\\segoeuib.ttf")];
    b.extend(s(&["/usr/share/fonts/truetype/ubuntu/Ubuntu-B.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"]));
    put("bold", &b, FontFamily::Name("bold".into()));
    let mut r = vec![format!("{win}\\Fonts\\segoeui.ttf")];
    r.extend(s(&["/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"]));
    put("regular", &r, FontFamily::Proportional);
    ctx.set_fonts(f);
}

fn settings_file() -> Option<PathBuf> {
    if cfg!(windows) {
        Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Degrain").join("ajustes.txt"))
    } else {
        let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?;
        Some(base.join("degrain").join("ajustes.txt"))
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Punto de la foto guardada -> punto de la foto girada como se ve.
fn turn(o: u16, w: f32, h: f32, x: f32, y: f32) -> Vec2 {
    match o {
        2 => vec2(w - x, y),
        3 => vec2(w - x, h - y),
        4 => vec2(x, h - y),
        5 => vec2(y, x),
        6 => vec2(h - y, x),
        7 => vec2(h - y, w - x),
        8 => vec2(y, w - x),
        _ => vec2(x, y),
    }
}

fn quad(p: &Painter, tex: TextureId, c: [Pos2; 4]) {
    let mut m = Mesh::with_texture(tex);
    for (pos, uv) in c.into_iter().zip([pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)]) {
        m.vertices.push(epaint::Vertex { pos, uv, color: Color32::WHITE });
    }
    m.indices = vec![0, 1, 2, 0, 2, 3];
    p.add(m);
}

/// Encaja `size` dentro de `r` sin deformar.
fn contain(size: Vec2, r: Rect) -> Rect {
    let k = (r.width() / size.x).min(r.height() / size.y);
    Rect::from_center_size(r.center(), size * k)
}

fn tick(p: &Painter, r: Rect, c: Color32) {
    let at = |x: f32, y: f32| r.min + vec2(x * r.width(), y * r.height());
    p.add(Shape::line(vec![at(0.24, 0.53), at(0.43, 0.71), at(0.77, 0.30)], Stroke::new(2.0_f32, c)));
}

fn checkbox(p: &Painter, r: Rect, on: bool) {
    if on {
        p.rect_filled(r, 3, AMBER);
        tick(p, r, DARK);
    } else {
        p.rect_filled(r, 3, Color32::from_black_alpha(130));
        p.rect_stroke(r, 3, Stroke::new(1.5_f32, Color32::from_gray(150)), StrokeKind::Inside);
    }
}

fn button(ui: &mut Ui, size: Vec2, text: &str, main: bool, enabled: bool) -> Response {
    let (r, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let hover = enabled && resp.hovered();
    let (bg, fg) = match (main, enabled) {
        (true, true) => (if hover { AMBER_HOVER } else { AMBER }, Color32::from_rgb(0x1a, 0x1a, 0x1a)),
        (_, false) => (Color32::from_rgb(0x3a, 0x3a, 0x3a), Color32::from_gray(125)),
        _ => (if hover { BTN_HOVER } else { BTN }, TEXT),
    };
    ui.painter().rect_filled(r, 5, bg);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, text, if main { bold(14.0) } else { font(14.0) }, fg);
    if enabled { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp }
}

fn segmented(ui: &mut Ui, options: &[&str], sel: Option<usize>) -> Option<usize> {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    ui.painter().rect_filled(r, 6, Color32::from_rgb(0x20, 0x20, 0x20));
    let r = r.shrink(3.0);
    let w = r.width() / options.len() as f32;
    let mut hit = None;
    for (i, o) in options.iter().enumerate() {
        let c = Rect::from_min_size(r.min + vec2(w * i as f32, 0.0), vec2(w, r.height()));
        let resp = ui.interact(c, ui.id().with((options[0], i)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        if sel == Some(i) {
            ui.painter().rect_filled(c, 4, SEL);
        }
        let col = if sel == Some(i) || resp.hovered() { Color32::WHITE } else { TEXT };
        ui.painter().text(c.center(), Align2::CENTER_CENTER, o, font(14.0), col);
        if resp.clicked() {
            hit = Some(i);
        }
    }
    hit
}

fn slider(ui: &mut Ui, label: &str, hint: &str, v: &mut f32, default: f32, enabled: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), if enabled { Sense::click_and_drag() } else { Sense::hover() });
    let old = *v;
    if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.is_pointer_button_down_on() || resp.dragged()) {
        *v = ((p.x - r.left()) / r.width() * 100.0).round().clamp(0.0, 100.0);
    }
    if resp.double_clicked() {
        *v = default;
    }
    let p = ui.painter();
    let (fg, val, bar, knob) = if enabled { (TEXT, Color32::WHITE, AMBER, Color32::from_gray(0xf0)) } else { (Color32::from_gray(110), Color32::from_gray(110), Color32::from_gray(90), Color32::from_gray(120)) };
    p.text(r.left_top(), Align2::LEFT_TOP, label, font(14.0), fg);
    p.text(r.right_top(), Align2::RIGHT_TOP, format!("{:.0}", *v), bold(14.0), val);
    let y = r.top() + 28.0;
    let x = r.left() + r.width() * *v / 100.0;
    p.rect_filled(Rect::from_min_max(pos2(r.left(), y - 2.0), pos2(r.right(), y + 2.0)), 2, Color32::from_rgb(0x55, 0x55, 0x55));
    p.rect_filled(Rect::from_min_max(pos2(r.left(), y - 2.0), pos2(x, y + 2.0)), 2, bar);
    p.circle_filled(pos2(x.clamp(r.left() + 8.0, r.right() - 8.0), y), 8.0, knob);
    if enabled && !resp.dragged() {
        resp.on_hover_text(format!("{hint}\nDoble clic: valor normal ({default:.0})"));
    }
    *v != old
}

fn link(ui: &mut Ui, text: &str, on: bool) -> bool {
    let f = if on { bold(14.0) } else { font(14.0) };
    let g = ui.painter().layout_no_wrap(text.into(), f, Color32::PLACEHOLDER);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x, 24.0), Sense::click());
    let c = if on { AMBER } else if resp.hovered() { Color32::WHITE } else { DIM };
    ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, c);
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn pill(p: &Painter, at: Pos2, align: Align2, text: &str, size: f32) {
    let g = p.layout_no_wrap(text.into(), font(size), TEXT);
    let r = align.anchor_size(at, g.size() + vec2(20.0, 10.0));
    p.rect_filled(r, 4, Color32::from_rgba_unmultiplied(0x18, 0x18, 0x18, 215));
    p.galley(r.min + vec2(10.0, 5.0), g, TEXT);
}

fn open_folder(p: &Path) {
    let _ = std::process::Command::new(if cfg!(windows) { "explorer" } else { "xdg-open" }).arg(p).spawn();
}

impl App {
    pub fn new(cc: &eframe::CreationContext, args: Vec<PathBuf>) -> Self {
        fonts(&cc.egui_ctx);
        cc.egui_ctx.set_theme(Theme::Dark);
        cc.egui_ctx.style_mut(|s| {
            s.visuals.panel_fill = BAR;
            s.visuals.window_fill = BAR;
            s.visuals.override_text_color = Some(TEXT);
            s.visuals.selection.bg_fill = AMBER;
            s.interaction.selectable_labels = false;
            s.interaction.tooltip_delay = 0.6;
            s.spacing.item_spacing = vec2(8.0, 8.0);
        });
        // Ctrl +/- cambia el zoom de la foto, no el tamaño de los botones.
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let (tx, rx) = channel();
        let out = Out { tx, ctx: cc.egui_ctx.clone() };
        let mut a = App {
            items: vec![],
            sel: None,
            next_id: 1,
            rx,
            thumbs: Thumbs::new(out.clone()),
            viewer: Viewer::new(out.clone()),
            cull: grid::Cull::new(out.clone()),
            culling: true,
            out,
            open: None,
            open_error: None,
            gen: 1,
            cache: HashMap::new(),
            last_req: None,
            zoom: Zoom::Scale(1.0),
            center: Vec2::ZERO,
            split: 0.5,
            drag_split: false,
            format: Format::Dng,
            dest: None,
            last_params: Params::NORMAL,
            notice: None,
            export: None,
            summary: None,
            out_dir: None,
            reveal: false,
            frame: 0,
        };
        a.load_settings();
        if !args.is_empty() {
            a.dropped(args);
        }
        a
    }

    fn load_settings(&mut self) {
        let Some(t) = settings_file().and_then(|f| std::fs::read_to_string(f).ok()) else { return };
        for (k, v) in t.lines().filter_map(|l| l.split_once('=')) {
            let n = v.parse::<f32>().ok().filter(|n| n.is_finite()).map(|n| n.clamp(0.0, 100.0));
            let p = &mut self.last_params;
            match (k, n) {
                ("grano", Some(n)) => p.luma = n,
                ("color", Some(n)) => p.chroma = n,
                ("detalle", Some(n)) => p.detail = n,
                ("sombras", Some(n)) => p.shadows = n,
                ("puntos", Some(n)) => p.hot = n > 0.0,
                ("formato", _) => self.format = match v { "tiff" => Format::Tiff, "jpeg" => Format::Jpeg, _ => Format::Dng },
                ("miniaturas", _) => self.cull.set_tile(v),
                ("carpeta", _) if Path::new(v).is_dir() => self.dest = Some(v.into()),
                _ => {}
            }
        }
    }

    fn save_settings(&self) {
        let Some(f) = settings_file() else { return };
        let p = &self.last_params;
        let mut t = format!("grano={}\ncolor={}\ndetalle={}\nsombras={}\npuntos={}\nformato={}\n", p.luma, p.chroma, p.detail, p.shadows, p.hot as u8,
            match self.format { Format::Dng => "dng", Format::Tiff => "tiff", Format::Jpeg => "jpeg" });
        if let Some(d) = self.dest.as_ref().and_then(|d| d.to_str()) {
            t += &format!("carpeta={d}\n");
        }
        t += &format!("miniaturas={:.0}\n", self.cull.tile);
        let _ = f.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(f, t);
    }

    fn say(&mut self, t: String) {
        self.notice = Some((t, Instant::now()));
    }

    fn select(&mut self, i: Option<usize>) {
        let same = i.map(|i| self.items[i].id) == self.sel.and_then(|s| self.items.get(s)).map(|i| i.id) && i.is_some();
        self.sel = i;
        self.reveal = true;
        if !same {
            self.reset_view();
        }
    }

    fn reset_view(&mut self) {
        self.open = None;
        self.open_error = None;
        self.cache.clear();
        self.last_req = None;
        self.gen += 1;
    }

    fn remove(&mut self, i: usize) {
        self.items.remove(i);
        let Some(s) = self.sel else { return };
        if i < s {
            self.sel = Some(s - 1);
        } else if i == s {
            self.sel = (!self.items.is_empty()).then(|| s.min(self.items.len() - 1));
            self.reset_view();
        }
    }

    fn dest_for(&self, p: &Path) -> PathBuf {
        // Las ya separadas van juntas a onak/limpias, no a una carpeta dentro de RAW y otra en JPEG.
        let near = cull::sorted_dir(p).or(p.parent()).unwrap_or(Path::new("."));
        self.dest.clone().unwrap_or_else(|| near.join(cull::CLEAN))
    }

    fn messages(&mut self, ctx: &Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Added(paths, skipped) => {
                    let have: HashSet<PathBuf> = self.items.iter().map(|i| i.path.clone()).collect();
                    let first = self.items.len();
                    for path in paths.into_iter().filter(|p| !have.contains(p)) {
                        let id = self.next_id;
                        self.next_id += 1;
                        self.thumbs.push(id, path.clone());
                        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                        self.items.push(Item { id, path, name, checked: true, params: self.last_params, iso: None, thumb: None, status: Status::Idle });
                    }
                    let n = self.items.len() - first;
                    if n == 0 {
                        self.say("No hay fotos nuevas. Se admiten RAW de Sony (.ARW) y JPEG.".into());
                    } else {
                        if self.sel.is_none() {
                            self.select(Some(first));
                        }
                        if skipped > 0 {
                            self.say(format!("{} · De las que están en RAW y JPEG se usa solo el RAW", plural(n, "foto añadida", "fotos añadidas")));
                        }
                    }
                }
                Msg::Dest(d) => self.dest = Some(d),
                Msg::Thumb(id, r) => {
                    if let Some(i) = self.items.iter_mut().find(|i| i.id == id) {
                        match r {
                            Ok(t) => {
                                i.iso = t.iso;
                                i.thumb = Some(ctx.load_texture("mini", ColorImage::from_rgb([t.w, t.h], &t.rgb), TextureOptions::LINEAR));
                            }
                            Err(e) => i.status = Status::Error(e),
                        }
                    }
                }
                Msg::Opened { id, w, h, orientation } => {
                    if self.current().is_some_and(|i| i.id == id) {
                        self.center = if orientation >= 5 { vec2(h as f32, w as f32) } else { vec2(w as f32, h as f32) } / 2.0;
                        self.open = Some(Open { id, w, h, orientation, tiles: tiles(w, h, TILE) });
                    }
                }
                Msg::OpenError(id, e) => {
                    if self.current().is_some_and(|i| i.id == id) {
                        self.open_error = Some(e);
                    }
                }
                Msg::Tile { id, gen, key, w, h, rgb } => {
                    let fresh = self.cache.get(&key).is_none_or(|c| c.gen <= gen);
                    if fresh && self.open.as_ref().is_some_and(|o| o.id == id) {
                        let o = if key.level > 1 { TextureOptions::LINEAR } else { TextureOptions { magnification: TextureFilter::Nearest, ..TextureOptions::LINEAR } };
                        let tex = ctx.load_texture("t", ColorImage::from_rgb([w, h], &rgb), o);
                        self.cache.insert(key, Cached { gen, tex, used: self.frame });
                    }
                }
                Msg::Progress(id, f) => {
                    if let Some(e) = &mut self.export {
                        e.cur = e.cur.max(f);
                    }
                    if let Some(i) = self.items.iter_mut().find(|i| i.id == id) {
                        i.status = Status::Doing(f);
                    }
                }
                Msg::Exported(id, r) => {
                    if let Some(e) = &mut self.export {
                        e.cur = 0.0;
                        match &r {
                            Ok(_) => e.done += 1,
                            Err(_) => e.errors += 1,
                        }
                    }
                    if let Ok(p) = &r {
                        self.out_dir = p.parent().map(Into::into);
                    }
                    if let Some(i) = self.items.iter_mut().find(|i| i.id == id) {
                        // Las ya guardadas se desmarcan para no repetirlas por descuido.
                        i.checked = r.is_err();
                        i.status = r.map_or_else(Status::Error, |_| Status::Done);
                    }
                }
                Msg::Picked(d) => self.open_cull(d),
                Msg::Folder(..) | Msg::Cell(..) | Msg::Big(..) | Msg::Split(..) | Msg::Undone(..) => self.cull_message(ctx, m),
                Msg::ExportEnd { cancelled } => {
                    for i in &mut self.items {
                        if matches!(i.status, Status::Doing(_)) {
                            i.status = Status::Idle;
                        }
                    }
                    if let Some(e) = self.export.take() {
                        let mut t = plural(e.done, "foto guardada", "fotos guardadas");
                        if e.errors > 0 {
                            t += &format!(", {} con error", e.errors);
                        }
                        if cancelled {
                            t = format!("Cancelado: {t}");
                        }
                        self.summary = Some((t, e.errors > 0));
                    }
                }
            }
        }
    }

    fn current(&self) -> Option<&Item> {
        self.sel.and_then(|s| self.items.get(s))
    }

    fn start_export(&mut self) {
        let jobs: Vec<Job> = self.items.iter().filter(|i| i.checked)
            .map(|i| Job { id: i.id, path: i.path.clone(), dir: self.dest_for(&i.path), params: i.params }).collect();
        if jobs.is_empty() || self.export.is_some() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.export = Some(Export { total: jobs.len(), done: 0, errors: 0, cur: 0.0, start: Instant::now(), stop: stop.clone() });
        self.summary = None;
        self.save_settings();
        export_all(jobs, self.format, stop, self.out.clone());
    }

    fn pick(&self, folder: bool) {
        let out = self.out.clone();
        // En un hilo: el diálogo no debe bloquear la ventana.
        std::thread::spawn(move || {
            let d = rfd::FileDialog::new();
            let r = if folder { d.set_title("Añadir carpeta").pick_folders() } else {
                d.set_title("Añadir fotos").add_filter("Fotos", &["arw", "ARW", "jpg", "JPG", "jpeg", "JPEG"]).pick_files()
            };
            if let Some(v) = r {
                scan(v, out);
            }
        });
    }

    fn keys(&mut self, ctx: &Context) {
        if self.culling {
            return self.cull_keys(ctx);
        }
        let k = |k: Key_| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        if let Some(s) = self.sel {
            if k(Key_::ArrowRight) && s + 1 < self.items.len() {
                self.select(Some(s + 1));
            } else if k(Key_::ArrowLeft) && s > 0 {
                self.select(Some(s - 1));
            } else if k(Key_::Space) {
                self.items[s].checked ^= true;
            } else if k(Key_::Delete) {
                self.remove(s);
            }
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key_::A)) {
            self.items.iter_mut().for_each(|i| i.checked = true);
        }
        let step = ctx.input_mut(|i| {
            let up = i.consume_key(Modifiers::COMMAND, Key_::Plus) || i.consume_key(Modifiers::COMMAND, Key_::Equals);
            up as i32 - i.consume_key(Modifiers::COMMAND, Key_::Minus) as i32
        });
        if step != 0 {
            let z = if let Zoom::Scale(z) = self.zoom { z } else { 0.5 };
            self.zoom = Zoom::Scale((z * 2f32.powi(step)).clamp(0.125, 4.0));
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key_::Num0)) {
            self.zoom = Zoom::Fit;
        }
        self.drops(ctx);
    }

    fn drops(&mut self, ctx: &Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if !dropped.is_empty() {
            self.dropped(dropped);
        }
    }

    /// Una carpeta sola se abre para seleccionar; lo demás va a quitar grano.
    fn dropped(&mut self, v: Vec<PathBuf>) {
        if self.culling && v.len() == 1 && v[0].is_dir() {
            self.open_cull(v[0].clone());
        } else {
            self.set_culling(false);
            scan(v, self.out.clone());
        }
    }

    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            ui.label(RichText::new("Degrain").font(bold(15.0)).color(Color32::WHITE));
            ui.add_space(12.0);
            ui.allocate_ui(vec2(230.0, 34.0), |ui| {
                if let Some(i) = segmented(ui, &["Seleccionar", "Quitar grano"], Some(!self.culling as usize)) {
                    self.set_culling(i == 0);
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                if self.culling {
                    return self.cull_header(ui);
                }
                if button(ui, vec2(116.0, 28.0), "Añadir carpeta", false, true).clicked() {
                    self.pick(true);
                }
                if button(ui, vec2(100.0, 28.0), "Añadir fotos", false, true).clicked() {
                    self.pick(false);
                }
            });
        });
    }

    fn settings(&mut self, ui: &mut Ui) {
        let title = |ui: &mut Ui, t: &str| ui.label(RichText::new(t).font(bold(14.5)).color(Color32::WHITE));
        title(ui, "Ajustes");
        let on = self.current().is_some();
        let old = self.current().map_or(self.last_params, |i| i.params);
        let mut p = old;
        let presets = [Params::SOFT, Params::NORMAL, Params::STRONG];
        let same = |q: &Params| Params { hot: p.hot, ..*q } == p;
        if let Some(i) = segmented(ui, &["Suave", "Normal", "Fuerte"], presets.iter().position(same)) {
            p = Params { hot: p.hot, ..presets[i] };
        }
        ui.add_space(4.0);
        let n = Params::NORMAL;
        slider(ui, "Grano (luminosidad)", "Cuánto grano gris se quita. Por encima de 50 puede suavizar texturas finas.", &mut p.luma, n.luma, on);
        slider(ui, "Manchas de color", "Cuánto se quitan los puntos rojos, verdes y azules.", &mut p.chroma, n.chroma, on);
        slider(ui, "Conservar detalle", "En las zonas con textura devuelve parte de la foto original.", &mut p.detail, n.detail, on);
        slider(ui, "Proteger sombras", "Deja algo de grano en lo oscuro para que las sombras no queden planas.", &mut p.shadows, n.shadows, on);
        let raw = self.current().is_none_or(|i| is_raw(&i.path));
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
        let c = Rect::from_min_size(pos2(r.left(), r.center().y - 8.0), Vec2::splat(16.0));
        checkbox(ui.painter(), c, p.hot && raw);
        ui.painter().text(pos2(c.right() + 8.0, r.center().y), Align2::LEFT_CENTER, "Quitar puntos brillantes sueltos", font(13.5), if raw { TEXT } else { Color32::from_gray(110) });
        if resp.clicked() && raw {
            p.hot ^= true;
        }
        resp.on_hover_text("Píxeles defectuosos del sensor, típicos de exposiciones largas. Solo en RAW.");
        if p != old {
            self.last_params = p;
            self.gen += 1;
            if let Some(s) = self.sel {
                self.items[s].params = p;
            }
        }
        let others = self.items.iter().enumerate().filter(|(i, t)| t.checked && Some(*i) != self.sel).count();
        if button(ui, vec2(ui.available_width(), 34.0), "Aplicar a las marcadas", false, on && others > 0).on_hover_text("Copia estos ajustes a todas las fotos marcadas").clicked() {
            self.items.iter_mut().filter(|i| i.checked).for_each(|i| i.params = p);
            self.say(format!("Ajustes copiados a {}", plural(others, "foto más", "fotos más")));
        }
        ui.add_space(6.0);
        title(ui, "Guardar como");
        let f = [Format::Dng, Format::Tiff, Format::Jpeg];
        if let Some(i) = segmented(ui, &["DNG", "TIFF", "JPEG"], f.iter().position(|f| *f == self.format)) {
            self.format = f[i];
        }
        let jpegs = self.items.iter().any(|i| i.checked && !is_raw(&i.path));
        let note = match self.format {
            Format::Dng if jpegs => "RAW limpio para seguir editando. Las fotos JPEG se guardarán en TIFF.",
            Format::Dng => "RAW limpio, para seguir editando.",
            Format::Tiff => "Imagen de 16 bits. Archivos grandes.",
            Format::Jpeg => "Lista para compartir. Peor para editar.",
        };
        ui.label(RichText::new(note).font(font(12.5)).color(DIM));
        let dir = match (&self.dest, self.current()) {
            (Some(d), _) => d.clone(),
            (None, Some(i)) => self.dest_for(&i.path),
            _ => PathBuf::from("limpias"),
        };
        let parts: Vec<_> = dir.iter().map(|c| c.to_string_lossy()).collect();
        let short = parts[parts.len().saturating_sub(2)..].join("/");
        ui.add(Label::new(RichText::new(format!("Carpeta: {short}")).font(font(13.5)).color(DIM)).truncate()).on_hover_text(dir.display().to_string());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            if link(ui, "Cambiar", false) {
                let out = self.out.clone();
                std::thread::spawn(move || {
                    if let Some(d) = rfd::FileDialog::new().set_title("Carpeta para las fotos limpias").pick_folder() {
                        out.send(Msg::Dest(d));
                    }
                });
            }
            if self.dest.is_some() && link(ui, "Junto a las fotos", false) {
                self.dest = None;
            }
        });
    }

    fn footer(&mut self, ui: &mut Ui) {
        let w = ui.available_width();
        if let Some(e) = &self.export {
            let done = e.done + e.errors;
            let f = (done as f32 + e.cur) / e.total as f32;
            let secs = e.start.elapsed().as_secs_f32();
            let left = if f > 0.02 && secs > 2.0 {
                let s = secs / f * (1.0 - f);
                if s >= 90.0 { format!(" · quedan {:.0} min", s / 60.0) } else { format!(" · quedan {:.0} s", s.max(1.0)) }
            } else {
                String::new()
            };
            ui.label(RichText::new(format!("Foto {} de {}{left}", (done + 1).min(e.total), e.total)).font(font(13.5)));
            let (r, _) = ui.allocate_exact_size(vec2(w, 8.0), Sense::hover());
            ui.painter().rect_filled(r, 4, Color32::from_rgb(0x55, 0x55, 0x55));
            ui.painter().rect_filled(r.with_max_x(r.left() + r.width() * f), 4, AMBER);
            let stopping = e.stop.load(Ordering::Relaxed);
            if button(ui, vec2(w, 44.0), if stopping { "Cancelando…" } else { "Cancelar" }, false, !stopping).clicked() {
                e.stop.store(true, Ordering::Relaxed);
            }
            ui.ctx().request_repaint_after(Duration::from_millis(500));
            return;
        }
        if let Some((t, bad)) = &self.summary {
            ui.label(RichText::new(t).font(font(13.5)).color(if *bad { RED } else { GREEN }));
            if let Some(d) = &self.out_dir {
                if link(ui, "Abrir carpeta", true) {
                    open_folder(d);
                }
            }
        }
        let n = self.items.iter().filter(|i| i.checked).count();
        let t = if n == 0 { "Marca alguna foto".into() } else { format!("Exportar {}", plural(n, "foto", "fotos")) };
        if button(ui, vec2(w, 44.0), &t, true, n > 0).clicked() {
            self.start_export();
        }
    }

    fn zoom_row(&mut self, ui: &mut Ui) {
        let r = ui.max_rect();
        let opts = [("Ajustar", Zoom::Fit), ("100 %", Zoom::Scale(1.0)), ("200 %", Zoom::Scale(2.0))];
        ui.scope_builder(UiBuilder::new().max_rect(Rect::from_center_size(r.center(), vec2(196.0, 24.0))).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for (i, (t, z)) in opts.into_iter().enumerate() {
                if i > 0 {
                    ui.label(RichText::new("·").color(DIM));
                }
                if link(ui, t, self.zoom == z) {
                    self.zoom = z;
                }
            }
        });
        if self.items.is_empty() {
            return;
        }
        let n = self.items.iter().filter(|i| i.checked).count();
        ui.painter().text(r.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, format!("{} · {}", plural(self.items.len(), "foto", "fotos"), plural(n, "marcada", "marcadas")), font(13.0), DIM);
        ui.scope_builder(UiBuilder::new().max_rect(r.shrink2(vec2(12.0, 0.0))).layout(Layout::right_to_left(Align::Center)), |ui| {
            let all = n == self.items.len();
            if link(ui, if all { "Desmarcar todas" } else { "Marcar todas" }, false) {
                self.items.iter_mut().for_each(|i| i.checked = !all);
            }
        });
    }

    fn strip(&mut self, ui: &mut Ui) {
        let area = ui.max_rect();
        // La rueda normal del ratón desplaza la tira de lado.
        if ui.rect_contains_pointer(area) {
            ui.input_mut(|i| {
                i.smooth_scroll_delta.x += i.smooth_scroll_delta.y;
                i.smooth_scroll_delta.y = 0.0;
            });
        }
        let (mut pick, mut drop) = (None, None);
        ScrollArea::horizontal().auto_shrink([false, false]).show_viewport(ui, |ui, view| {
            ui.set_width((self.items.len() as f32 * PITCH + 14.0).max(1.0));
            ui.set_height(area.height() - 12.0);
            let o = ui.min_rect().min + vec2(12.0, 12.0);
            if self.reveal {
                self.reveal = false;
                if let Some(s) = self.sel {
                    ui.scroll_to_rect(Rect::from_min_size(o + vec2(s as f32 * PITCH - 12.0, 0.0), vec2(PITCH + 14.0, 40.0)), None);
                }
            }
            let a = (view.left() / PITCH).max(0.0) as usize;
            let b = ((view.right() / PITCH) as usize + 1).min(self.items.len());
            for i in a..b {
                let it = &mut self.items[i];
                let r = Rect::from_min_size(o + vec2(i as f32 * PITCH, 0.0), THUMB);
                let id = Id::new(("foto", it.id));
                let resp = ui.interact(Rect::from_min_size(r.min, THUMB + vec2(0.0, 24.0)), id, Sense::click());
                let cr = Rect::from_min_size(r.min + vec2(6.0, 6.0), Vec2::splat(17.0));
                let cresp = ui.interact(cr.expand(5.0), id.with("c"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                if cresp.clicked() {
                    it.checked ^= true;
                } else if resp.clicked() {
                    pick = Some(i);
                }
                resp.context_menu(|ui| {
                    if ui.button("Quitar de la lista").clicked() {
                        drop = Some(i);
                        ui.close_menu();
                    }
                });
                let p = ui.painter();
                p.rect_filled(r, 3, DARK);
                if let Some(t) = &it.thumb {
                    p.image(t.id(), contain(t.size_vec2(), r), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
                if self.sel == Some(i) {
                    p.rect_stroke(r.expand(1.0), 4, Stroke::new(2.5_f32, AMBER), StrokeKind::Outside);
                }
                checkbox(p, cr, it.checked);
                let q = p.with_clip_rect(Rect::from_min_size(r.left_bottom(), vec2(THUMB.x - 58.0, 24.0)).intersect(p.clip_rect()));
                q.text(r.left_bottom() + vec2(0.0, 6.0), Align2::LEFT_TOP, &it.name, font(12.0), DIM);
                if let Some(iso) = it.iso {
                    p.text(r.right_bottom() + vec2(0.0, 6.0), Align2::RIGHT_TOP, format!("ISO {iso}"), font(12.0), DIM);
                }
                let badge = Rect::from_min_size(r.right_top() + vec2(-23.0, 6.0), Vec2::splat(17.0));
                match &it.status {
                    Status::Idle => {}
                    Status::Doing(f) => {
                        let b = Rect::from_min_max(r.left_bottom() - vec2(0.0, 5.0), r.right_bottom());
                        p.rect_filled(b, 0, Color32::from_black_alpha(160));
                        p.rect_filled(b.with_max_x(b.left() + b.width() * f), 0, AMBER);
                    }
                    Status::Done => {
                        p.circle_filled(badge.center(), 8.5, GREEN);
                        tick(p, badge, DARK);
                    }
                    Status::Error(e) => {
                        p.circle_filled(badge.center(), 8.5, RED);
                        p.text(badge.center(), Align2::CENTER_CENTER, "!", bold(13.0), DARK);
                        resp.on_hover_text(e);
                    }
                }
            }
        });
        if pick.is_some() {
            self.select(pick);
        }
        if let Some(i) = drop {
            self.remove(i);
        }
    }

    fn view(&mut self, ui: &mut Ui) {
        let area = ui.max_rect().shrink(10.0);
        let ctx = ui.ctx().clone();
        let p = ui.painter().with_clip_rect(area);
        let Some(it) = self.current() else {
            let c = area.center();
            p.rect_stroke(Rect::from_center_size(c, vec2(420.0, 170.0)), 10, Stroke::new(1.5_f32, Color32::from_gray(75)), StrokeKind::Inside);
            p.text(c - vec2(0.0, 16.0), Align2::CENTER_CENTER, "Arrastra aquí tus fotos o una carpeta", bold(17.0), TEXT);
            p.text(c + vec2(0.0, 16.0), Align2::CENTER_CENTER, "RAW de Sony (.ARW) y JPEG", font(14.0), DIM);
            return;
        };
        let (id, path, params) = (it.id, it.path.clone(), it.params);
        let thumb = it.thumb.as_ref().map(|t| (t.id(), t.size_vec2()));
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let Some(open) = &self.open else {
            if let Some((t, s)) = thumb {
                p.image(t, contain(s, area), uv, Color32::from_gray(150));
            }
            match &self.open_error {
                Some(e) => pill(&p, area.center(), Align2::CENTER_CENTER, &format!("No se puede abrir: {e}"), 14.0),
                None => pill(&p, area.center(), Align2::CENTER_CENTER, "Abriendo…", 14.0),
            }
            let r = Request { id, path, gen: self.gen, params, keys: vec![] };
            if self.last_req.as_ref().is_none_or(|l| l.id != id) {
                self.viewer.request(r.clone());
                self.last_req = Some(r);
            }
            return;
        };

        let ppp = ctx.pixels_per_point();
        let (w, h, o) = (open.w as f32, open.h as f32, open.orientation);
        let size = if o >= 5 { vec2(h, w) } else { vec2(w, h) };
        let fit = (area.width() * ppp / size.x).min(area.height() * ppp / size.y).min(1.0);
        let scale = |z: Zoom| if let Zoom::Scale(s) = z { s } else { fit };
        let resp = ui.interact(area, Id::new("visor"), Sense::click_and_drag());
        let mut k = scale(self.zoom) / ppp;
        // La barra se coge donde se ve: nunca más allá de los bordes de la foto.
        let (left, right) = photo_span(area, self.center.x, size.x, k);
        let split_x = (area.left() + area.width() * self.split).clamp(left, right);
        let near = |q: Pos2| (q.x - split_x).abs() < 9.0;
        if resp.drag_started() {
            self.drag_split = ctx.input(|i| i.pointer.press_origin()).is_some_and(near);
        }
        if resp.dragged() {
            if self.drag_split {
                if let Some(q) = resp.interact_pointer_pos() {
                    self.split = ((q.x.clamp(left, right) - area.left()) / area.width()).clamp(0.0, 1.0);
                }
            } else {
                self.center -= resp.drag_delta() / k;
            }
        } else if resp.drag_stopped() {
            self.drag_split = false;
        }
        if let Some(q) = resp.hover_pos() {
            ctx.set_cursor_icon(if self.drag_split || (near(q) && !resp.dragged()) { CursorIcon::ResizeHorizontal } else if resp.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
            let (wheel, pinch) = ctx.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            let under = self.center + (q - area.center()) / k;
            let mut to = None;
            let f = pinch * (wheel * 0.0035).exp();
            if f != 1.0 {
                let z = (k * ppp * f).clamp(fit.min(1.0), 4.0);
                to = Some(if z <= fit * 1.001 { Zoom::Fit } else { Zoom::Scale(z) });
            } else if resp.double_clicked() && !near(q) {
                to = Some(if self.zoom == Zoom::Fit { Zoom::Scale(1.0) } else { Zoom::Fit });
            }
            if let Some(z) = to {
                self.zoom = z;
                k = scale(z) / ppp;
                self.center = under - (q - area.center()) / k;
            }
        }
        // Nunca se arrastra la foto fuera de la vista.
        let half = area.size() / k / 2.0;
        for a in 0..2 {
            self.center[a] = if size[a] <= 2.0 * half[a] { size[a] / 2.0 } else { self.center[a].clamp(half[a], size[a] - half[a]) };
        }
        let org = area.center() - self.center * k;
        let org = pos2((org.x * ppp).round() / ppp, (org.y * ppp).round() / ppp);
        let photo = Rect::from_min_size(org, size * k).intersect(area);
        let split_x = (area.left() + area.width() * self.split).clamp(photo.left(), photo.right());

        let level = {
            let mut l = 1;
            while l < 16 && (l * 2) as f32 * k * ppp <= 1.001 {
                l *= 2;
            }
            l
        };
        let corners = |t: &TileRect| {
            let (x, y, x1, y1) = (t.x as f32, t.y as f32, (t.x + t.w) as f32, (t.y + t.h) as f32);
            [(x, y), (x1, y), (x1, y1), (x, y1)].map(|(x, y)| org + turn(o, w, h, x, y) * k)
        };
        if let Some((t, _)) = thumb {
            p.image(t, Rect::from_min_size(org, size * k), uv, Color32::WHITE);
        }
        let mut missing: Vec<(bool, f32, Key)> = vec![];
        for after in [false, true] {
            let side = if after { photo.with_min_x(split_x) } else { photo.with_max_x(split_x) };
            if side.width() < 0.5 {
                continue;
            }
            let sp = p.with_clip_rect(side);
            let seen: Vec<(usize, [Pos2; 4])> = open.tiles.iter().enumerate().map(|(i, t)| (i, corners(t)))
                .filter(|(_, c)| Rect::from_points(c).intersect(side).is_positive()).collect();
            // Debajo, lo que ya hubiera a otros tamaños; encima, el tamaño exacto.
            for l in [16, 8, 4, 2, 1].into_iter().filter(|l| *l != level).chain([level]) {
                for (idx, c) in &seen {
                    let key = Key { after, level: l, idx: *idx };
                    let hit = self.cache.get_mut(&key);
                    if l == level && hit.as_ref().is_none_or(|t| after && t.gen != self.gen) {
                        missing.push((after, Rect::from_points(c).center().distance(side.center()), key));
                    }
                    if let Some(t) = hit {
                        // Lo de otro tamaño con ajustes viejos engañaría.
                        if l == level || !after || t.gen == self.gen {
                            t.used = self.frame;
                            quad(&sp, t.tex.id(), *c);
                        }
                    }
                }
            }
        }
        missing.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let busy = missing.iter().any(|m| m.0);
        let r = Request { id, path, gen: self.gen, params, keys: missing.into_iter().map(|m| m.2).collect() };
        if self.last_req.as_ref() != Some(&r) {
            self.viewer.request(r.clone());
            self.last_req = Some(r);
        }
        if self.cache.len() > 160 {
            let f = self.frame;
            self.cache.retain(|_, c| c.used + 2 >= f);
        }

        p.line_segment([pos2(split_x, photo.top()), pos2(split_x, photo.bottom())], Stroke::new(2.0_f32, Color32::WHITE));
        if split_x - photo.left() > 90.0 {
            pill(&p, photo.left_top() + vec2(14.0, 14.0), Align2::LEFT_TOP, "ANTES", 12.5);
        }
        if photo.right() - split_x > 105.0 {
            pill(&p, photo.right_top() + vec2(-14.0, 14.0), Align2::RIGHT_TOP, "DESPUÉS", 12.5);
        }
        if busy {
            pill(&p, photo.right_bottom() - vec2(14.0, 14.0), Align2::RIGHT_BOTTOM, "Calculando…", 12.5);
        }
    }
}

use egui::Key as Key_;
use crate::work::Key;

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.frame += 1;
        self.messages(ctx);
        self.keys(ctx);
        let fill = |c: Color32, x: i8, y: i8| Frame::new().fill(c).inner_margin(Margin::symmetric(x, y));
        TopBottomPanel::top("cabecera").exact_height(46.0).show_separator_line(false).frame(fill(BAR, 16, 0)).show(ctx, |ui| self.header(ui));
        if self.culling {
            self.cull_update(ctx);
        } else {
            self.clean_update(ctx);
        }
        self.cull_dialogs(ctx);
        let p = ctx.layer_painter(LayerId::background());
        p.hline(ctx.screen_rect().x_range(), 46.0, Stroke::new(1.0_f32, LINE));
    }
}

impl App {
    fn clean_update(&mut self, ctx: &Context) {
        let fill = |c: Color32, x: i8, y: i8| Frame::new().fill(c).inner_margin(Margin::symmetric(x, y));
        SidePanel::right("ajustes").exact_width(280.0).resizable(false).show_separator_line(false).frame(fill(BAR, 0, 0)).show(ctx, |ui| {
            TopBottomPanel::bottom("exportar").show_separator_line(false).frame(fill(BAR, 18, 16)).show_inside(ui, |ui| self.footer(ui));
            CentralPanel::default().frame(fill(BAR, 0, 0)).show_inside(ui, |ui| {
                ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    Frame::new().inner_margin(Margin { left: 18, right: 18, top: 16, bottom: 0 }).show(ui, |ui| self.settings(ui));
                });
            });
        });
        if !self.items.is_empty() {
            TopBottomPanel::bottom("tira").exact_height(142.0).show_separator_line(false).frame(fill(STRIP, 0, 0)).show(ctx, |ui| self.strip(ui));
        }
        TopBottomPanel::bottom("zoom").exact_height(38.0).show_separator_line(false).frame(fill(DARK, 0, 0)).show(ctx, |ui| self.zoom_row(ui));
        CentralPanel::default().frame(fill(DARK, 0, 0)).show(ctx, |ui| {
            self.view(ui);
            self.overlay(ui);
        });
    }

    /// Avisos y marco al arrastrar archivos encima.
    fn overlay(&mut self, ui: &Ui) {
        let ctx = ui.ctx();
        if let Some((t, at)) = &self.notice {
            if at.elapsed() < Duration::from_secs(6) {
                pill(ui.painter(), ui.max_rect().center_bottom() - vec2(0.0, 22.0), Align2::CENTER_BOTTOM, t, 13.5);
                ctx.request_repaint_after(Duration::from_millis(500));
            } else {
                self.notice = None;
            }
        }
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            ui.painter().rect_stroke(ui.max_rect().shrink(6.0), 6, Stroke::new(3.0_f32, AMBER), StrokeKind::Inside);
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.save_marks(true);
        self.save_settings();
    }
}

/// Bordes izquierdo y derecho de la parte de la foto que se ve en `area`.
fn photo_span(area: Rect, center: f32, width: f32, k: f32) -> (f32, f32) {
    let left = area.center().x - center * k;
    let l = left.clamp(area.left(), area.right());
    (l, (left + width * k).clamp(l, area.right()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn giros_dentro_de_la_foto() {
        // La esquina superior izquierda guardada acaba donde dice la norma EXIF.
        let at = |o| turn(o, 30.0, 20.0, 0.0, 0.0);
        assert_eq!(at(1), vec2(0.0, 0.0));
        assert_eq!(at(3), vec2(30.0, 20.0));
        assert_eq!(at(6), vec2(20.0, 0.0));
        assert_eq!(at(8), vec2(0.0, 30.0));
    }

    #[test]
    fn la_barra_se_queda_en_la_foto() {
        let area = Rect::from_min_max(pos2(0.0, 0.0), pos2(1000.0, 500.0));
        // Ajustada, con franjas a los lados: los bordes son los de la foto.
        assert_eq!(photo_span(area, 300.0, 600.0, 1.0), (200.0, 800.0));
        // Ampliada y desplazada: los bordes son los del visor.
        assert_eq!(photo_span(area, 300.0, 600.0, 4.0), (0.0, 1000.0));
    }
}
