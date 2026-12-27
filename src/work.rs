//! Hilos de trabajo: miniaturas, vista previa y exportación.
use degrain::engine::{coarse, prepare, render, tiles, Coarse, Params, Prep};
use degrain::color::orient;
use degrain::cull::{self, pair_key, Folder, Report};
use degrain::export::{export, Format, CANCELLED};
use degrain::load::{is_raw, is_supported, load, preview, reduce, thumb, Photo, Thumb};
use rayon::prelude::*;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};

pub const TILE: usize = 512;

/// Trozo de la vista previa: lado (limpio o no), reducción y número de tesela.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Key {
    pub after: bool,
    pub level: usize,
    pub idx: usize,
}

pub enum Msg {
    /// Fotos encontradas y cuántos JPEG se omiten por tener su RAW al lado.
    Added(Vec<PathBuf>, usize),
    Dest(PathBuf),
    Thumb(u64, Result<Thumb, String>),
    Opened { id: u64, w: usize, h: usize, orientation: u16 },
    OpenError(u64, String),
    Tile { id: u64, gen: u64, key: Key, w: usize, h: usize, rgb: Vec<u8> },
    Progress(u64, f32),
    Exported(u64, Result<PathBuf, String>),
    ExportEnd { cancelled: bool },
    /// Carpeta elegida y carpeta ya abierta para seleccionar.
    Picked(PathBuf),
    Folder(Result<Folder, String>),
    /// Miniatura del grid y el tamaño que se pidió.
    Cell(u64, usize, Result<(Vec<u8>, usize, usize), String>),
    Big(u64, bool, Result<Big, String>),
    Split(Result<Report, String>),
    Undone(Result<Report, String>),
}

/// Foto en grande: entera y reducida para verla ajustada a la ventana.
pub struct Big {
    pub rgb: Vec<u8>,
    pub w: usize,
    pub h: usize,
    pub small: (Vec<u8>, usize, usize),
    pub full: (usize, usize),
}

#[derive(Clone)]
pub struct Out {
    pub tx: Sender<Msg>,
    pub ctx: eframe::egui::Context,
}
impl Out {
    pub fn send(&self, m: Msg) {
        let _ = self.tx.send(m);
        self.ctx.request_repaint();
    }
}

fn guard<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    // Un archivo dañado no debe cerrar el programa.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| Err("El archivo está dañado o no se reconoce".into()))
}

/// Busca fotos en archivos y carpetas. Se saltan las "limpias", que son resultados, y las "deskartiak".
pub fn scan(paths: Vec<PathBuf>, out: Out) {
    fn dir(d: &Path, depth: usize, v: &mut Vec<PathBuf>) {
        let mut e: Vec<PathBuf> = std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).collect();
        e.sort();
        for p in e {
            if p.is_dir() {
                if depth < 3 && p.file_name().is_some_and(|n| n != cull::CLEAN && n != cull::BAD) {
                    dir(&p, depth + 1, v);
                }
            } else if is_supported(&p) && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
                v.push(p);
            }
        }
    }
    std::thread::spawn(move || {
        let mut v = vec![];
        for p in paths {
            let p = std::path::absolute(&p).unwrap_or(p);
            if p.is_dir() {
                dir(&p, 0, &mut v);
            } else if is_supported(&p) {
                v.push(p);
            }
        }
        let raws: HashSet<PathBuf> = v.iter().filter(|p| is_raw(p)).map(|p| pair_key(p)).collect();
        let n = v.len();
        let mut seen = HashSet::new();
        v.retain(|p| is_raw(p) || !raws.contains(&pair_key(p)));
        let skipped = n - v.len();
        v.retain(|p| seen.insert(p.clone()));
        out.send(Msg::Added(v, skipped));
    });
}

#[derive(Default)]
struct Shared<T>(Mutex<T>, Condvar);

pub struct Thumbs(Arc<Shared<VecDeque<(u64, PathBuf)>>>);
impl Thumbs {
    pub fn new(out: Out) -> Self {
        let q = Arc::new(Shared::<VecDeque<(u64, PathBuf)>>::default());
        for _ in 0..2 {
            let (q, out) = (q.clone(), out.clone());
            std::thread::spawn(move || loop {
                let (id, path) = {
                    let mut g = q.0.lock().unwrap();
                    loop {
                        match g.pop_front() {
                            Some(v) => break v,
                            None => g = q.1.wait(g).unwrap(),
                        }
                    }
                };
                out.send(Msg::Thumb(id, guard(|| thumb(&path))));
            });
        }
        Thumbs(q)
    }
    pub fn push(&self, id: u64, p: PathBuf) {
        self.0 .0.lock().unwrap().push_back((id, p));
        self.0 .1.notify_one();
    }
}

pub fn open_folder(root: PathBuf, out: Out) {
    std::thread::spawn(move || {
        let root = std::path::absolute(&root).unwrap_or(root);
        out.send(Msg::Folder(guard(|| cull::open(&root))));
    });
}

struct Queue<J> {
    todo: VecDeque<J>,
    doing: Vec<J>,
}
/// Hilos que atienden una lista de pedidos por orden. Una lista nueva sustituye a la anterior.
pub struct Pool<J> {
    q: Arc<(Mutex<Queue<J>>, Condvar)>,
    last: Vec<J>,
}
impl<J: Clone + PartialEq + Send + 'static> Pool<J> {
    fn new(threads: usize, out: Out, f: impl Fn(&J) -> Msg + Clone + Send + 'static) -> Self {
        let q = Arc::new((Mutex::new(Queue { todo: VecDeque::<J>::new(), doing: vec![] }), Condvar::new()));
        for _ in 0..threads {
            let (q, out, f) = (q.clone(), out.clone(), f.clone());
            std::thread::spawn(move || loop {
                let j: J = {
                    let mut g = q.0.lock().unwrap();
                    loop {
                        match g.todo.pop_front() {
                            Some(j) if g.doing.contains(&j) => {}
                            Some(j) => {
                                g.doing.push(j.clone());
                                break j;
                            }
                            None => g = q.1.wait(g).unwrap(),
                        }
                    }
                };
                out.send(f(&j));
                q.0.lock().unwrap().doing.retain(|d| *d != j);
            });
        }
        Pool { q, last: vec![] }
    }
    pub fn want(&mut self, v: Vec<J>) {
        if v != self.last {
            self.q.0.lock().unwrap().todo = v.iter().cloned().collect();
            self.q.1.notify_all();
            self.last = v;
        }
    }
}

/// Foto, archivo y lado pedido.
pub type CellJob = (u64, PathBuf, usize);
/// Foto, archivo y si hace falta revelar el RAW a tamaño real.
pub type BigJob = (u64, PathBuf, bool);

pub fn cells(out: Out) -> Pool<CellJob> {
    let n = (std::thread::available_parallelism().map_or(2, |n| n.get()) / 2).clamp(2, 6);
    Pool::new(n, out, |(id, path, side): &CellJob| {
        Msg::Cell(*id, *side, guard(|| preview(path).map(|p| reduce(&p.rgb, p.w, p.h, *side))))
    })
}

pub fn bigs(out: Out) -> Pool<BigJob> {
    Pool::new(1, out, |(id, path, full): &BigJob| Msg::Big(*id, *full, guard(|| big(path, *full))))
}

fn big(path: &Path, full: bool) -> Result<Big, String> {
    let (rgb, w, h, full) = if full {
        let p = load(path)?;
        let prep = prepare(&p);
        let ts = tiles(p.w, p.h, TILE);
        let parts: Vec<_> = ts.par_iter().map(|&t| render(&p, &prep, None, t)).collect();
        let mut rgb = vec![0u8; p.w * p.h * 3];
        for (t, d) in ts.iter().zip(&parts) {
            for (y, r) in d.chunks(t.w).enumerate() {
                let at = ((t.y + y) * p.w + t.x) * 3;
                for (o, v) in rgb[at..at + t.w * 3].chunks_exact_mut(3).zip(r) {
                    (0..3).for_each(|c| o[c] = (v[c] * 255.0 + 0.5) as u8);
                }
            }
        }
        let (rgb, w, h) = orient(&rgb, p.w, p.h, 3, p.meta.orientation);
        (rgb, w, h, (w, h))
    } else {
        let p = preview(path)?;
        (p.rgb, p.w, p.h, p.full)
    };
    let small = reduce(&rgb, w, h, 1600);
    Ok(Big { rgb, w, h, small, full })
}

/// Lo que la ventana necesita ver ahora mismo. Una petición nueva sustituye a la anterior.
#[derive(Clone, PartialEq)]
pub struct Request {
    pub id: u64,
    pub path: PathBuf,
    pub gen: u64,
    pub params: Params,
    pub keys: Vec<Key>,
}

pub struct Viewer(Arc<Shared<Option<Request>>>);
impl Viewer {
    pub fn new(out: Out) -> Self {
        let s = Arc::new(Shared::<Option<Request>>::default());
        let s2 = s.clone();
        std::thread::spawn(move || viewer(&s2, &out));
        Viewer(s)
    }
    pub fn request(&self, r: Request) {
        *self.0 .0.lock().unwrap() = Some(r);
        self.0 .1.notify_one();
    }
}

fn viewer(s: &Shared<Option<Request>>, out: &Out) {
    let mut open: Option<(u64, Result<(Photo, Prep), String>)> = None;
    let mut co: Option<((u32, u32), Coarse)> = None;
    let mut last: (u64, Vec<Key>) = (0, vec![]);
    let mut req: Option<Request> = None;
    loop {
        {
            let mut g = s.0.lock().unwrap();
            if g.is_none() && req.is_none() {
                g = s.1.wait_while(g, |g| g.is_none()).unwrap();
            }
            if let Some(n) = g.take() {
                req = Some(n);
            }
        }
        let r = req.as_mut().unwrap();
        if open.as_ref().is_none_or(|o| o.0 != r.id) {
            drop(open.take()); // libera la foto anterior antes de abrir otra
            co = None;
            let p = guard(|| load(&r.path)).and_then(|p| guard(|| Ok(prepare(&p))).map(|q| (p, q)));
            match &p {
                Ok((p, _)) => out.send(Msg::Opened { id: r.id, w: p.w, h: p.h, orientation: p.meta.orientation }),
                Err(e) => out.send(Msg::OpenError(r.id, e.clone())),
            }
            open = Some((r.id, p));
            // Quizá ya se quiere ver otra cosa.
            req = None;
            continue;
        }
        let Some((_, Ok((p, prep)))) = &open else {
            req = None;
            continue;
        };
        if last.0 == r.gen {
            r.keys.retain(|k| !last.1.contains(k));
        }
        let Some(first) = r.keys.first().copied() else {
            req = None;
            continue;
        };
        let ck = (r.params.luma.to_bits(), r.params.chroma.to_bits());
        if first.after && co.as_ref().is_none_or(|c| c.0 != ck) {
            co = Some((ck, coarse(prep, &r.params)));
        }
        let n = rayon::current_num_threads();
        let batch: Vec<Key> = r.keys.iter().copied().take_while(|k| k.after == first.after).take(if first.after { n } else { 4 * n }).collect();
        let ts = tiles(p.w, p.h, TILE);
        let with = first.after.then(|| (&r.params, &co.as_ref().unwrap().1));
        batch.par_iter().for_each(|&key| {
            let Some(&t) = ts.get(key.idx) else { return };
            let Ok((w, h, rgb)) = guard(|| Ok(shrink(&render(p, prep, with, t), t.w, t.h, key.level))) else { return };
            out.send(Msg::Tile { id: r.id, gen: r.gen, key, w, h, rgb });
        });
        r.keys.retain(|k| !batch.contains(k));
        last = (r.gen, batch);
    }
}

/// Reduce por media de `f`×`f` puntos.
fn shrink(img: &[[f32; 3]], w: usize, h: usize, f: usize) -> (usize, usize, Vec<u8>) {
    let (nw, nh) = (w.div_ceil(f), h.div_ceil(f));
    let mut o = Vec::with_capacity(nw * nh * 3);
    for y in 0..nh {
        for x in 0..nw {
            let (mut s, mut n) = ([0f32; 3], 0.0);
            for r in img.chunks(w).skip(y * f).take(f) {
                for v in &r[x * f..((x + 1) * f).min(w)] {
                    (0..3).for_each(|c| s[c] += v[c]);
                    n += 1.0;
                }
            }
            o.extend(s.map(|v| (v / n * 255.0 + 0.5) as u8));
        }
    }
    (nw, nh, o)
}

pub struct Job {
    pub id: u64,
    pub path: PathBuf,
    pub dir: PathBuf,
    pub params: Params,
}

/// Exporta las fotos una tras otra; cada una usa todos los núcleos.
pub fn export_all(jobs: Vec<Job>, fmt: Format, stop: Arc<AtomicBool>, out: Out) {
    std::thread::spawn(move || {
        for j in jobs {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let r = guard(|| export(&j.path, &j.dir, fmt, &j.params, &stop, &|f| out.send(Msg::Progress(j.id, f))));
            if r.as_ref().is_err_and(|e| e == CANCELLED) {
                break;
            }
            out.send(Msg::Exported(j.id, r));
        }
        out.send(Msg::ExportEnd { cancelled: stop.load(Ordering::Relaxed) });
    });
}
