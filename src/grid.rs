//! Seleccionar: grid de fotos, vista en grande y separación en buenas y malas.
use super::*;
use crate::work::{bigs, cells, open_folder as open_photos, Big, BigJob, CellJob, Pool};
use degrain::cull::{Journal, Mark, Shot};
use std::collections::BTreeMap;

/// Memoria máxima de miniaturas que ya no se ven.
const KEEP: usize = 300 << 20;
/// Lado de los trozos en que se sube la foto grande a la tarjeta gráfica.
const PIECE: usize = 1024;
const TILE_MIN: f32 = 110.0;
const TILE_MAX: f32 = 520.0;
const GAP: f32 = 12.0;
const LABEL: f32 = 24.0;

struct Cell {
    id: u64,
    shot: Shot,
    /// Lado que se pidió y su imagen.
    tex: Option<(usize, TextureHandle)>,
    error: Option<String>,
}

struct Loaded {
    img: Big,
    small: TextureHandle,
    pieces: BTreeMap<usize, TextureHandle>,
}

#[derive(Clone)]
enum Dialog {
    Split,
    Undo,
    Report(String, Vec<(String, String)>),
}

pub struct Cull {
    root: Option<PathBuf>,
    shots: Vec<Cell>,
    journal: Journal,
    cur: Option<usize>,
    /// `None` enseña todas.
    filter: Option<Mark>,
    pub tile: f32,
    cols: usize,
    reveal: bool,
    big: bool,
    /// `None` ajusta la foto a la ventana. Se conserva al pasar de foto, para comparar el enfoque.
    zoom: Option<f32>,
    /// Punto de la foto en el centro de la vista, de 0 a 1.
    center: Vec2,
    loaded: Vec<(u64, bool, Result<Loaded, String>)>,
    cells: Pool<CellJob>,
    bigs: Pool<BigJob>,
    dirty: Option<Instant>,
    /// Abriendo o moviendo archivos.
    busy: Option<&'static str>,
    dialog: Option<Dialog>,
}

impl Cull {
    pub fn new(out: Out) -> Self {
        Cull {
            root: None,
            shots: vec![],
            journal: vec![],
            cur: None,
            filter: None,
            tile: 210.0,
            cols: 1,
            reveal: false,
            big: false,
            zoom: None,
            center: Vec2::splat(0.5),
            loaded: vec![],
            cells: cells(out.clone()),
            bigs: bigs(out),
            dirty: None,
            busy: None,
            dialog: None,
        }
    }

    pub fn set_tile(&mut self, v: &str) {
        if let Some(t) = v.parse::<f32>().ok().filter(|t| t.is_finite()) {
            self.tile = t.clamp(TILE_MIN, TILE_MAX);
        }
    }

    fn visible(&self) -> Vec<usize> {
        (0..self.shots.len()).filter(|&i| self.filter.is_none_or(|f| f == self.shots[i].shot.mark)).collect()
    }

    fn count(&self, m: Mark) -> usize {
        self.shots.iter().filter(|c| c.shot.mark == m).count()
    }

    fn go(&mut self, i: Option<usize>) {
        self.cur = i;
        self.reveal = true;
        self.big &= i.is_some();
    }

    /// Cambia el filtro y se queda en la foto visible más cercana.
    fn set_filter(&mut self, f: Option<Mark>) {
        self.filter = f;
        let v = self.visible();
        let c = self.cur.unwrap_or(0);
        self.go(v.iter().copied().find(|&i| i >= c).or(v.last().copied()));
    }

    /// Marca la foto actual y salta a la siguiente.
    fn mark(&mut self, m: Mark) {
        let Some(c) = self.cur else { return };
        let next = self.visible().into_iter().find(|&i| i > c);
        self.set_mark(c, m);
        let v = self.visible();
        // Si el filtro esconde la recién marcada y era la última, se vuelve a la anterior.
        self.go(next.or(v.contains(&c).then_some(c)).or(v.last().copied()));
    }

    fn set_mark(&mut self, i: usize, m: Mark) {
        // Moviendo archivos no se toca nada: se guardaría encima de lo que se está apuntando.
        if self.busy.is_none() && self.shots[i].shot.mark != m {
            self.shots[i].shot.mark = m;
            self.dirty = Some(Instant::now());
        }
    }

    fn step(&mut self, by: isize) {
        let v = self.visible();
        let at = self.cur.and_then(|c| v.iter().position(|&i| i == c)).unwrap_or(0) as isize;
        if let Some(&i) = v.get((at + by).max(0) as usize).filter(|_| at + by >= 0) {
            self.go(Some(i));
        }
    }
}

fn mark_color(m: Mark) -> Color32 {
    match m {
        Mark::Good => GREEN,
        Mark::Bad => RED,
        Mark::None => DIM,
    }
}

/// Círculo verde con visto o rojo con aspa.
fn badge(p: &Painter, r: Rect, m: Mark) {
    if m == Mark::None {
        return;
    }
    p.circle_filled(r.center(), r.width() / 2.0, mark_color(m));
    if m == Mark::Good {
        tick(p, r, DARK);
    } else {
        let d = r.width() * 0.2;
        for s in [1.0, -1.0] {
            p.line_segment([r.center() + vec2(-d, -d * s), r.center() + vec2(d, d * s)], Stroke::new(2.0_f32, DARK));
        }
    }
}

/// Dibuja una tecla y lo que hace.
fn keycap(ui: &mut Ui, key: &str, what: &str, c: Color32) {
    let k = ui.painter().layout_no_wrap(key.into(), bold(12.5), Color32::WHITE);
    let w = ui.painter().layout_no_wrap(what.into(), font(13.0), c);
    let kw = (k.size().x + 12.0).max(22.0);
    let (r, _) = ui.allocate_exact_size(vec2(kw + 6.0 + w.size().x, 24.0), Sense::hover());
    let cap = Rect::from_min_size(r.left_center() - vec2(0.0, 10.5), vec2(kw, 21.0));
    ui.painter().rect_filled(cap, 4, BTN);
    ui.painter().galley(cap.center() - k.size() / 2.0, k, Color32::WHITE);
    ui.painter().galley(pos2(cap.right() + 6.0, r.center().y - w.size().y / 2.0), w, c);
}

fn plain(ctx: &Context, k: Key_) -> bool {
    ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k))
}

impl App {
    pub(super) fn set_culling(&mut self, on: bool) {
        if self.culling != on {
            self.save_marks(true);
            self.culling = on;
            self.cull.reveal = true;
        }
    }

    pub(super) fn open_cull(&mut self, d: PathBuf) {
        if self.cull.busy.is_none() {
            self.save_marks(true);
            self.cull.busy = Some("Abriendo…");
            open_photos(d, self.out.clone());
        }
    }

    fn pick_cull(&self) {
        let out = self.out.clone();
        std::thread::spawn(move || {
            if let Some(d) = rfd::FileDialog::new().set_title("Abrir carpeta de fotos").pick_folder() {
                out.send(Msg::Picked(d));
            }
        });
    }

    /// Guarda lo marcado un momento después del último cambio, o ya mismo si `now`.
    pub(super) fn save_marks(&mut self, now: bool) {
        let wait = Duration::from_millis(800);
        let Some(at) = self.cull.dirty else { return };
        if !now && at.elapsed() < wait {
            self.out.ctx.request_repaint_after(wait);
            return;
        }
        self.cull.dirty = None;
        if let Some(root) = &self.cull.root {
            let shots: Vec<Shot> = self.cull.shots.iter().map(|c| c.shot.clone()).collect();
            if let Err(e) = cull::save(root, &shots, &self.cull.journal) {
                self.say(e);
            }
        }
    }

    pub(super) fn cull_message(&mut self, ctx: &Context, m: Msg) {
        match m {
            Msg::Folder(Err(e)) => {
                self.cull.busy = None;
                self.say(e);
            }
            Msg::Folder(Ok(f)) => {
                // Lo de la carpeta anterior, antes de soltarla.
                self.save_marks(true);
                let c = &mut self.cull;
                c.busy = None;
                let (n, same) = (f.shots.len(), c.root.as_ref() == Some(&f.root));
                c.shots = f.shots.into_iter().map(|shot| {
                    self.next_id += 1;
                    Cell { id: self.next_id, shot, tex: None, error: None }
                }).collect();
                (c.root, c.journal, c.filter, c.big) = (Some(f.root), f.journal, None, false);
                c.loaded.clear();
                c.zoom = None;
                // Se sigue por la primera que falte por decidir.
                let next = c.shots.iter().position(|s| s.shot.mark == Mark::None).unwrap_or(0);
                c.go((n > 0).then_some(next));
                if !same && n > 0 && next > 0 {
                    self.say("Selección recuperada: sigues donde lo dejaste".into());
                }
            }
            Msg::Cell(id, side, r) => {
                if let Some(c) = self.cull.shots.iter_mut().find(|c| c.id == id) {
                    match r {
                        Ok((rgb, w, h)) => c.tex = Some((side, ctx.load_texture("celda", ColorImage::from_rgb([w, h], &rgb), TextureOptions::LINEAR))),
                        Err(e) => c.error = Some(e),
                    }
                }
            }
            Msg::Big(id, full, r) => {
                if self.cull.shots.iter().any(|c| c.id == id) {
                    let r = r.map(|mut img| {
                        let (rgb, w, h) = std::mem::take(&mut img.small);
                        let small = ctx.load_texture("grande", ColorImage::from_rgb([w, h], &rgb), TextureOptions::LINEAR);
                        Loaded { img, small, pieces: BTreeMap::new() }
                    });
                    self.cull.loaded.push((id, full, r));
                }
            }
            Msg::Split(r) => self.split_done(r),
            Msg::Undone(r) => {
                self.cull.busy = None;
                match r {
                    Err(e) => self.say(e),
                    Ok(r) => {
                        // Las que se habían llevado a quitar grano ya no están ahí.
                        if let Some(root) = self.cull.root.clone() {
                            let gone: HashSet<PathBuf> = r.moved.iter().map(|(a, _)| root.join(a)).collect();
                            self.forget(&gone);
                            self.set_culling(true);
                            self.open_cull(root);
                        }
                        if r.problems.is_empty() {
                            self.say(format!("Deshecho: {} a su sitio", plural(r.moved.len(), "archivo devuelto", "archivos devueltos")));
                        } else {
                            self.cull.dialog = Some(Dialog::Report("Archivos que no se han podido devolver".into(), r.problems));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn forget(&mut self, gone: &HashSet<PathBuf>) {
        for i in (0..self.items.len()).rev() {
            if gone.contains(&self.items[i].path) {
                self.remove(i);
            }
        }
    }

    fn split_done(&mut self, r: Result<cull::Report, String>) {
        self.cull.busy = None;
        let (Some(root), Ok(r)) = (self.cull.root.clone(), r.as_ref()) else {
            return self.say(r.err().unwrap_or_default());
        };
        let gone: HashSet<PathBuf> = r.moved.iter().map(|(a, _)| root.join(a)).collect();
        self.forget(&gone);
        self.open_cull(root.clone());
        if r.good > 0 {
            self.clean_good(&root);
        }
        self.say(format!("{} a {} · {} a {}", r.good, cull::GOOD, r.bad, cull::BAD));
        if !r.problems.is_empty() {
            self.cull.dialog = Some(Dialog::Report(format!("{} sin mover", plural(r.problems.len(), "foto", "fotos")), r.problems.clone()));
        }
    }

    /// Pasa a quitar grano solo con las buenas.
    fn clean_good(&mut self, root: &Path) {
        self.items.clear();
        self.sel = None;
        self.summary = None;
        self.reset_view();
        self.set_culling(false);
        scan(vec![root.join(cull::GOOD)], self.out.clone());
    }

    pub(super) fn cull_keys(&mut self, ctx: &Context) {
        self.drops(ctx);
        if self.cull.dialog.is_some() || self.cull.busy.is_some() {
            return;
        }
        let c = &mut self.cull;
        if c.cur.is_none() {
            return;
        }
        // Sin repetición: dejar pulsada la tecla no debe marcar media carpeta.
        let hit = |k: Key_| ctx.input(|i| i.events.iter().any(|e| matches!(e, Event::Key { key, pressed: true, repeat: false, modifiers, .. } if *key == k && !modifiers.command && !modifiers.alt)));
        for (k, m) in [(Key_::P, Mark::Good), (Key_::X, Mark::Bad), (Key_::U, Mark::None)] {
            if hit(k) {
                c.mark(m);
                return;
            }
        }
        let rows = if c.big { 1 } else { c.cols as isize };
        for (k, by) in [(Key_::ArrowRight, 1), (Key_::ArrowLeft, -1), (Key_::ArrowDown, rows), (Key_::ArrowUp, -rows)] {
            if plain(ctx, k) {
                c.step(by);
            }
        }
        if hit(Key_::Space) || (c.big && plain(ctx, Key_::Escape)) {
            c.big ^= true;
            c.reveal = true;
        }
        if c.big && hit(Key_::Z) {
            c.zoom = if c.zoom.is_none() { Some(1.0) } else { None };
        }
    }

    pub(super) fn cull_header(&mut self, ui: &mut Ui) {
        let free = self.cull.busy.is_none();
        if button(ui, vec2(116.0, 28.0), "Abrir carpeta", false, free).clicked() {
            self.pick_cull();
        }
        // Exportando no se puede: los archivos están en uso.
        if !self.cull.journal.is_empty() && button(ui, vec2(156.0, 28.0), "Deshacer separación", false, free && self.export.is_none()).clicked() {
            self.cull.dialog = Some(Dialog::Undo);
        }
    }

    pub(super) fn cull_update(&mut self, ctx: &Context) {
        self.save_marks(false);
        let fill = |c: Color32, x: i8| Frame::new().fill(c).inner_margin(Margin::symmetric(x, 0));
        if !self.cull.shots.is_empty() {
            TopBottomPanel::top("filtros").exact_height(42.0).show_separator_line(false).frame(fill(STRIP, 16)).show(ctx, |ui| self.cull_bar(ui));
            TopBottomPanel::bottom("leyenda").exact_height(58.0).show_separator_line(false).frame(fill(BAR, 16)).show(ctx, |ui| self.legend(ui));
        }
        CentralPanel::default().frame(fill(DARK, 0)).show(ctx, |ui| {
            if self.cull.shots.is_empty() {
                self.cull_empty(ui);
            } else if self.cull.big {
                self.cull_big(ui);
            } else {
                self.cull_grid(ui);
            }
            self.overlay(ui);
            if let Some(t) = self.cull.busy {
                pill(ui.painter(), ui.max_rect().center(), Align2::CENTER_CENTER, t, 14.0);
            }
        });
    }

    fn cull_empty(&mut self, ui: &mut Ui) {
        let c = ui.max_rect().center();
        let good = self.cull.root.as_ref().filter(|r| r.join(cull::GOOD).is_dir()).cloned();
        let (a, b) = match (&self.cull.root, &good) {
            (Some(_), Some(_)) => ("Todas las fotos están separadas", "Las buenas están en la carpeta onak"),
            (Some(_), None) => ("Aquí no hay fotos", "Se admiten RAW de Sony (.ARW) y JPEG"),
            _ => ("Arrastra aquí la carpeta con tus fotos", "Elige las buenas y las malas, y Degrain las separa"),
        };
        let p = ui.painter();
        p.rect_stroke(Rect::from_center_size(c, vec2(440.0, 200.0)), 10, Stroke::new(1.5_f32, Color32::from_gray(75)), StrokeKind::Inside);
        p.text(c - vec2(0.0, 48.0), Align2::CENTER_CENTER, a, bold(17.0), TEXT);
        p.text(c - vec2(0.0, 18.0), Align2::CENTER_CENTER, b, font(14.0), DIM);
        let free = self.cull.busy.is_none();
        ui.scope_builder(UiBuilder::new().max_rect(Rect::from_center_size(c + vec2(0.0, 40.0), vec2(220.0, 38.0))), |ui| {
            if let Some(r) = good {
                if button(ui, vec2(220.0, 38.0), "Quitar grano a las buenas", true, free && self.export.is_none()).clicked() {
                    self.clean_good(&r);
                }
            } else if button(ui, vec2(220.0, 38.0), "Abrir carpeta", true, free).clicked() {
                self.pick_cull();
            }
        });
    }

    fn cull_bar(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            if self.cull.big {
                if link(ui, "← Volver al grid", false) {
                    self.cull.big = false;
                    self.cull.reveal = true;
                }
            }
            let c = &self.cull;
            let all = [("Todas", None, c.shots.len()), ("Buenas", Some(Mark::Good), c.count(Mark::Good)), ("Malas", Some(Mark::Bad), c.count(Mark::Bad)), ("Sin decidir", Some(Mark::None), c.count(Mark::None))];
            for (t, f, n) in all {
                if link(ui, &format!("{t} {n}"), self.cull.filter == f) {
                    self.cull.set_filter(f);
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.cull.big {
                    for (t, z) in [("100 %", Some(1.0)), ("Ajustar", None)] {
                        if link(ui, t, self.cull.zoom == z) {
                            self.cull.zoom = z;
                        }
                    }
                    return;
                }
                ui.spacing_mut().slider_width = 130.0;
                let r = ui.add(Slider::new(&mut self.cull.tile, TILE_MIN..=TILE_MAX).show_value(false)).on_hover_text("También con Ctrl y la rueda del ratón");
                if r.changed() {
                    self.cull.reveal = true;
                }
                ui.label(RichText::new("Tamaño").font(font(13.0)).color(DIM));
                if let Some(r) = &self.cull.root {
                    let n = r.file_name().unwrap_or(r.as_os_str()).to_string_lossy();
                    ui.add(Label::new(RichText::new(n).font(font(13.0)).color(DIM)).truncate()).on_hover_text(r.display().to_string());
                }
            });
        });
    }

    /// Las teclas, siempre a la vista.
    fn legend(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            keycap(ui, "P", "Buena", GREEN);
            keycap(ui, "X", "Mala", RED);
            keycap(ui, "U", "Sin decidir", TEXT);
            if self.cull.big {
                keycap(ui, "← →", "Pasar foto", TEXT);
                keycap(ui, "Z", "Zoom 100 %", TEXT);
                keycap(ui, "Espacio", "Volver al grid", TEXT);
            } else {
                keycap(ui, "← ↑ ↓ →", "Moverse", TEXT);
                keycap(ui, "Espacio", "Ver en grande", TEXT);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let n = self.cull.count(Mark::Good) + self.cull.count(Mark::Bad);
                let ok = n > 0 && self.cull.busy.is_none() && self.export.is_none();
                let t = if n == 0 { "Separar".into() } else { format!("Separar {}", plural(n, "foto", "fotos")) };
                if button(ui, vec2(170.0, 38.0), &t, true, ok).clicked() {
                    self.cull.dialog = Some(Dialog::Split);
                }
            });
        });
    }

    fn cull_grid(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let area = ui.max_rect();
        if ui.rect_contains_pointer(area) {
            let z = ctx.input(|i| i.zoom_delta());
            if z != 1.0 {
                self.cull.tile = (self.cull.tile * z).clamp(TILE_MIN, TILE_MAX);
                self.cull.reveal = true;
            }
        }
        let c = &mut self.cull;
        let v = c.visible();
        if v.is_empty() {
            ui.painter().text(area.center(), Align2::CENTER_CENTER, "No hay fotos en este filtro", font(15.0), DIM);
            c.cells.want(vec![]);
            return;
        }
        let width = area.width() - 2.0 * GAP - 10.0;
        // Las columnas llenan el ancho: el tamaño elegido es el mínimo.
        c.cols = (((width + GAP) / (c.tile + GAP)) as usize).max(1);
        let w = (width + GAP) / c.cols as f32 - GAP;
        let photo = vec2(w, w * 2.0 / 3.0);
        let pitch = vec2(w + GAP, photo.y + LABEL + GAP);
        let rows = v.len().div_ceil(c.cols);
        let need = match w * ctx.pixels_per_point() {
            s if s <= 256.0 => 256,
            s if s <= 512.0 => 512,
            _ => 1024,
        };
        let (mut clicked, mut open, mut set) = (None, None, None);
        ScrollArea::vertical().id_salt("grid").auto_shrink([false, false]).show_viewport(ui, |ui, view| {
            ui.set_width(area.width() - 10.0);
            ui.set_height(rows as f32 * pitch.y + GAP);
            let o = ui.min_rect().min + Vec2::splat(GAP);
            if std::mem::take(&mut c.reveal) {
                if let Some(at) = c.cur.and_then(|s| v.iter().position(|&i| i == s)) {
                    let y = (at / c.cols) as f32 * pitch.y;
                    ui.scroll_to_rect(Rect::from_min_size(o + vec2(0.0, y - GAP), vec2(10.0, pitch.y + GAP)), None);
                }
            }
            let a = (view.top() / pitch.y).max(0.0) as usize;
            let b = ((view.bottom() / pitch.y) as usize + 1).min(rows);
            // Primero lo que se ve; luego una pantalla por delante y otra por detrás.
            let n = b.saturating_sub(a);
            let span = |a: usize, b: usize| (a * c.cols).min(v.len())..(b * c.cols).min(v.len());
            let near: Vec<usize> = span(a, b).chain(span(b, b + n)).chain(span(a.saturating_sub(n), a)).map(|k| v[k]).collect();
            c.cells.want(near.iter().map(|&i| &c.shots[i]).filter(|s| s.error.is_none() && s.tex.as_ref().is_none_or(|t| t.0 < need))
                .filter_map(|s| Some((s.id, s.shot.raw().or(s.shot.jpeg())?.clone(), need))).collect());
            let used: usize = c.shots.iter().filter_map(|s| s.tex.as_ref()).map(|t| t.1.byte_size()).sum();
            if used > KEEP {
                let near: HashSet<usize> = near.into_iter().collect();
                c.shots.iter_mut().enumerate().filter(|(i, _)| !near.contains(i)).for_each(|(_, s)| s.tex = None);
            }
            for k in span(a, b) {
                let (i, cell) = (v[k], &c.shots[v[k]]);
                let r = Rect::from_min_size(o + vec2((k % c.cols) as f32 * pitch.x, (k / c.cols) as f32 * pitch.y), photo);
                let resp = ui.interact(Rect::from_min_size(r.min, photo + vec2(0.0, LABEL)), Id::new(("celda", cell.id)), Sense::click());
                if resp.double_clicked() {
                    open = Some(i);
                } else if resp.clicked() || resp.secondary_clicked() {
                    clicked = Some(i);
                }
                resp.context_menu(|ui| {
                    for (t, m) in [("Buena", Mark::Good), ("Mala", Mark::Bad), ("Sin decidir", Mark::None)] {
                        if ui.button(t).clicked() {
                            set = Some((i, m));
                            ui.close_menu();
                        }
                    }
                });
                let p = ui.painter();
                let m = cell.shot.mark;
                p.rect_filled(r, 3, STRIP);
                if let Some((_, t)) = &cell.tex {
                    let tint = if m == Mark::Bad { Color32::from_gray(95) } else { Color32::WHITE };
                    p.image(t.id(), contain(t.size_vec2(), r), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), tint);
                } else if cell.error.is_some() {
                    p.text(r.center(), Align2::CENTER_CENTER, "No se puede ver", font(12.5), RED);
                }
                if m != Mark::None {
                    p.rect_stroke(r, 3, Stroke::new(2.0_f32, mark_color(m)), StrokeKind::Inside);
                }
                badge(p, Rect::from_min_size(r.right_top() + vec2(-29.0, 7.0), Vec2::splat(22.0)), m);
                if c.cur == Some(i) {
                    p.rect_stroke(r.expand(2.0), 5, Stroke::new(3.0_f32, AMBER), StrokeKind::Outside);
                }
                let kind = match (cell.shot.raw(), cell.shot.jpeg()) {
                    (Some(_), Some(_)) => "RAW + JPEG",
                    (Some(_), None) => "RAW",
                    _ => "JPEG",
                };
                let kw = p.text(r.right_bottom() + vec2(0.0, 7.0), Align2::RIGHT_TOP, kind, font(11.5), DIM).width();
                let q = p.with_clip_rect(Rect::from_min_size(r.left_bottom(), vec2((w - kw - 8.0).max(0.0), LABEL)).intersect(p.clip_rect()));
                q.text(r.left_bottom() + vec2(0.0, 6.0), Align2::LEFT_TOP, &cell.shot.name, font(12.5), TEXT);
                if let Some(e) = &cell.error {
                    resp.on_hover_text(e);
                }
            }
        });
        if clicked.is_some() {
            c.cur = clicked;
        }
        if let Some((i, m)) = set {
            c.set_mark(i, m);
            c.set_filter(c.filter);
        }
        if open.is_some() {
            c.go(open);
            c.big = true;
        }
    }

    fn cull_big(&mut self, ui: &mut Ui) {
        let area = ui.max_rect().shrink(10.0);
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let p = ui.painter().with_clip_rect(area);
        let c = &mut self.cull;
        let v = c.visible();
        let Some((cur, at)) = c.cur.and_then(|s| Some((s, v.iter().position(|&i| i == s)?))) else {
            c.big = false;
            return;
        };
        let id = c.shots[cur].id;

        // La actual, la siguiente y la anterior, para que pasar de foto sea inmediato.
        let around: Vec<usize> = [Some(at), Some(at + 1), at.checked_sub(1)].into_iter().flatten().filter_map(|k| v.get(k).copied()).collect();
        let ids: Vec<u64> = around.iter().map(|&i| c.shots[i].id).collect();
        c.loaded.retain(|l| ids.contains(&l.0));
        let has = |id: u64, full: bool| c.loaded.iter().any(|l| l.0 == id && l.1 == full);
        let path = |i: usize| { let s = &c.shots[i].shot; s.jpeg().or(s.raw()).cloned() };
        let mut want: Vec<BigJob> = around.iter().filter(|&&i| !has(c.shots[i].id, false)).filter_map(|&i| Some((c.shots[i].id, path(i)?, false))).collect();
        // Un RAW suelto trae una vista pequeña: solo se revela entero si se amplía.
        let short = c.loaded.iter().any(|l| l.0 == id && !l.1 && l.2.as_ref().is_ok_and(|l| l.img.w * 10 < l.img.full.0 * 9));
        let waiting = c.zoom.is_some() && short && !has(id, true);
        if waiting {
            want.extend(path(cur).map(|p| (id, p, true)));
        }
        c.bigs.want(want);

        let dims = c.loaded.iter().find(|l| l.0 == id && !l.1).and_then(|l| l.2.as_ref().ok()).map(|l| vec2(l.img.full.0 as f32, l.img.full.1 as f32));
        let resp = ui.interact(area, Id::new("grande"), Sense::click_and_drag());
        if let Some(size) = dims {
            let fit = (area.width() * ppp / size.x).min(area.height() * ppp / size.y).min(1.0);
            let mut k = c.zoom.unwrap_or(fit).max(fit) / ppp;
            let mut mid = c.center * size;
            if resp.dragged() {
                mid -= resp.drag_delta() / k;
            }
            if let Some(q) = resp.hover_pos() {
                if c.zoom.is_some() {
                    ctx.set_cursor_icon(if resp.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
                }
                let (wheel, pinch) = ctx.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
                let f = pinch * (wheel * 0.0035).exp();
                let to = if f != 1.0 {
                    let z = (k * ppp * f).clamp(fit, 4.0);
                    Some((z > fit * 1.001).then_some(z))
                } else if resp.double_clicked() {
                    Some(if c.zoom.is_none() { Some(1.0) } else { None })
                } else {
                    None
                };
                if let Some(z) = to {
                    let under = mid + (q - area.center()) / k;
                    c.zoom = z;
                    k = z.unwrap_or(fit) / ppp;
                    mid = under - (q - area.center()) / k;
                }
            }
            let half = area.size() / k / 2.0;
            let mut shown = mid;
            for a in 0..2 {
                shown[a] = if size[a] <= 2.0 * half[a] { size[a] / 2.0 } else { mid[a].clamp(half[a], size[a] - half[a]) };
            }
            if c.zoom.is_some() {
                c.center = shown / size;
            }
            let org = area.center() - shown * k;
            let org = pos2((org.x * ppp).round() / ppp, (org.y * ppp).round() / ppp);
            let whole = Rect::from_min_size(org, size * k);
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            // Primero la vista de la cámara y encima, si está, la revelada a tamaño real.
            for full in [false, true] {
                let Some(l) = c.loaded.iter_mut().find(|l| l.0 == id && l.1 == full).and_then(|l| l.2.as_mut().ok()) else { continue };
                p.image(l.small.id(), whole, uv, Color32::WHITE);
                if whole.width() * ppp <= l.small.size()[0] as f32 * 1.05 || l.small.size()[0] >= l.img.w {
                    l.pieces.clear();
                    continue;
                }
                let s = whole.width() / l.img.w as f32;
                let mag = if s * ppp >= 1.5 { TextureFilter::Nearest } else { TextureFilter::Linear };
                for (n, t) in tiles(l.img.w, l.img.h, PIECE).into_iter().enumerate() {
                    let r = Rect::from_min_size(org + vec2(t.x as f32, t.y as f32) * s, vec2(t.w as f32, t.h as f32) * s);
                    if !r.intersects(area) {
                        l.pieces.remove(&n);
                        continue;
                    }
                    let img = &l.img;
                    let tex = l.pieces.entry(n).or_insert_with(|| {
                        let px = (t.y..t.y + t.h).flat_map(|y| img.rgb[(y * img.w + t.x) * 3..][..t.w * 3].chunks_exact(3)).map(|v| Color32::from_rgb(v[0], v[1], v[2])).collect();
                        ctx.load_texture("trozo", ColorImage { size: [t.w, t.h], pixels: px }, TextureOptions { magnification: mag, ..TextureOptions::LINEAR })
                    });
                    p.image(tex.id(), r, uv, Color32::WHITE);
                }
            }
        } else if let Some((_, t)) = &c.shots[cur].tex {
            p.image(t.id(), contain(t.size_vec2(), area), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }

        let s = &c.shots[cur].shot;
        pill(&p, area.left_top() + vec2(14.0, 14.0), Align2::LEFT_TOP, &format!("{} · {} de {}", s.name, at + 1, v.len()), 13.0);
        badge(&p, Rect::from_min_size(area.right_top() + vec2(-54.0, 14.0), Vec2::splat(40.0)), s.mark);
        if s.mark != Mark::None {
            p.rect_stroke(area, 3, Stroke::new(3.0_f32, mark_color(s.mark)), StrokeKind::Inside);
        }
        let failed = c.loaded.iter().filter(|l| l.0 == id).find_map(|l| l.2.as_ref().err());
        if let Some(e) = failed {
            pill(&p, area.center(), Align2::CENTER_CENTER, &format!("No se puede abrir: {e}"), 14.0);
        } else if waiting || dims.is_none() {
            pill(&p, area.right_bottom() - vec2(14.0, 14.0), Align2::RIGHT_BOTTOM, if waiting { "Revelando a tamaño real…" } else { "Abriendo…" }, 13.0);
        }
    }

    pub(super) fn cull_dialogs(&mut self, ctx: &Context) {
        let Some(d) = self.cull.dialog.clone() else { return };
        let Some(root) = self.cull.root.clone() else { return };
        let (mut yes, mut no) = (false, false);
        let frame = Frame::new().fill(BAR).corner_radius(8).inner_margin(24);
        let m = Modal::new(Id::new("dialogo")).frame(frame).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.spacing_mut().item_spacing.y = 10.0;
            let title = |ui: &mut Ui, t: &str| ui.label(RichText::new(t).font(bold(17.0)).color(Color32::WHITE));
            let line = |ui: &mut Ui, t: String, c: Color32| ui.label(RichText::new(t).font(font(14.0)).color(c));
            let main = match &d {
                Dialog::Split => {
                    title(ui, "Separar las fotos");
                    for (m, dir) in [(Mark::Good, cull::GOOD), (Mark::Bad, cull::BAD)] {
                        let of = || self.cull.shots.iter().filter(move |c| c.shot.mark == m);
                        let (raw, jpeg) = (of().filter(|c| c.shot.raw().is_some()).count(), of().filter(|c| c.shot.jpeg().is_some()).count());
                        line(ui, format!("{} a {dir}  ({raw} RAW, {jpeg} JPEG)", plural(of().count(), "foto", "fotos")), mark_color(m));
                    }
                    let n = self.cull.count(Mark::None);
                    if n > 0 {
                        line(ui, format!("{} sin decidir: no se {}", plural(n, "foto", "fotos"), if n == 1 { "mueve" } else { "mueven" }), AMBER);
                    }
                    line(ui, "Los archivos se mueven, no se copian. No se borra nada y se puede deshacer.".into(), DIM);
                    Some("Separar")
                }
                Dialog::Undo => {
                    title(ui, "Deshacer la separación");
                    line(ui, format!("{} a donde estaban antes de separar.", plural(self.cull.journal.len(), "archivo vuelve", "archivos vuelven")), TEXT);
                    line(ui, "Si ya las has importado en Lightroom, allí aparecerán como perdidas.".into(), DIM);
                    Some("Deshacer")
                }
                Dialog::Report(t, list) => {
                    title(ui, t);
                    ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        for (n, e) in list {
                            line(ui, n.clone(), TEXT);
                            line(ui, e.clone(), DIM);
                        }
                    });
                    None
                }
            };
            ui.add_space(6.0);
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                if let Some(t) = main {
                    yes = button(ui, vec2(120.0, 36.0), t, true, true).clicked() || plain(ctx, Key_::Enter);
                }
                no = button(ui, vec2(100.0, 36.0), if main.is_some() { "Cancelar" } else { "Cerrar" }, false, true).clicked();
            });
        });
        if yes {
            self.cull.dialog = None;
            self.save_marks(true);
            let out = self.out.clone();
            self.cull.busy = Some("Moviendo…");
            if matches!(d, Dialog::Split) {
                let shots: Vec<Shot> = self.cull.shots.iter().map(|c| c.shot.clone()).collect();
                let old = self.cull.journal.clone();
                std::thread::spawn(move || out.send(Msg::Split(cull::split(&root, &shots, &old))));
            } else {
                std::thread::spawn(move || out.send(Msg::Undone(cull::undo(&root))));
            }
        } else if no || m.should_close() {
            self.cull.dialog = None;
        }
    }
}
