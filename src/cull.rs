//! Selección de fotos: agrupa RAW y JPEG, recuerda lo marcado y separa los archivos en carpetas.
//! Nunca borra ni pisa una foto: solo la cambia de sitio, y antes deja apuntado cómo volver atrás.
use crate::load::{is_raw, is_supported};
use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};

pub const GOOD: &str = "onak";
pub const BAD: &str = "deskartiak";
pub const CLEAN: &str = "limpias";
const RAW: &str = "RAW";
const JPEG: &str = "JPEG";
/// Se guarda dentro de la carpeta de fotos: lo marcado y la última separación.
const STATE: &str = ".degrain-seleccion.txt";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Mark {
    #[default]
    None,
    Good,
    Bad,
}

/// Una foto: su RAW, su JPEG o los dos, con los archivos .xmp que la acompañen.
#[derive(Clone, Debug)]
pub struct Shot {
    /// Ruta relativa sin extensión.
    pub key: String,
    pub name: String,
    pub files: Vec<PathBuf>,
    pub mark: Mark,
}
impl Shot {
    pub fn raw(&self) -> Option<&PathBuf> {
        self.files.iter().find(|p| is_raw(p))
    }
    pub fn jpeg(&self) -> Option<&PathBuf> {
        self.files.iter().find(|p| is_supported(p) && !is_raw(p))
    }
}

/// Movimientos hechos: (antes, después), relativos a la carpeta.
pub type Journal = Vec<(String, String)>;

pub struct Folder {
    pub root: PathBuf,
    pub shots: Vec<Shot>,
    pub journal: Journal,
}

#[derive(Default, Debug)]
pub struct Report {
    pub good: usize,
    pub bad: usize,
    /// Archivos que han cambiado de sitio.
    pub moved: Journal,
    /// Nombre y motivo de lo que no se ha podido mover.
    pub problems: Vec<(String, String)>,
}

fn name_is(p: &Path, names: &[&str]) -> bool {
    p.file_name().is_some_and(|n| names.iter().any(|m| n.eq_ignore_ascii_case(m)))
}

/// Carpeta `onak` o `deskartiak` a la que pertenece un archivo ya separado.
pub fn sorted_dir(p: &Path) -> Option<&Path> {
    let kind = p.parent()?;
    let top = kind.parent()?;
    (name_is(kind, &[RAW, JPEG]) && name_is(top, &[GOOD, BAD])).then_some(top)
}

/// Igual para el RAW y el JPEG de una misma foto, estén juntos o ya separados.
pub fn pair_key(p: &Path) -> PathBuf {
    match (sorted_dir(p), p.file_stem()) {
        (Some(d), Some(s)) => d.join(s),
        _ => p.with_extension(""),
    }
}

fn relative(root: &Path, p: &Path) -> Option<String> {
    let v: Option<Vec<&str>> = p.strip_prefix(root).ok()?.iter().map(|c| c.to_str()).collect();
    Some(v?.join("/")).filter(|s| !s.contains(['\t', '\n', '\r']))
}

/// El archivo de estado puede venir de fuera: no se aceptan rutas que salgan de la carpeta.
fn inside(s: &str) -> bool {
    !s.is_empty() && Path::new(s).components().all(|c| matches!(c, Component::Normal(_)))
}

pub fn open(root: &Path) -> Result<Folder, String> {
    if name_is(root, &[GOOD, BAD]) {
        return Err("Esta carpeta ya está separada. Abre la carpeta que la contiene.".into());
    }
    fn walk(d: &Path, depth: usize, v: &mut Vec<PathBuf>) -> std::io::Result<()> {
        for e in std::fs::read_dir(d)?.flatten() {
            let p = e.path();
            if e.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if p.is_dir() {
                if depth < 3 && !name_is(&p, &[GOOD, BAD, CLEAN]) {
                    let _ = walk(&p, depth + 1, v);
                }
            } else {
                v.push(p);
            }
        }
        Ok(())
    }
    let mut all = vec![];
    walk(root, 0, &mut all).map_err(|e| format!("No se puede abrir la carpeta: {e}"))?;
    all.sort();
    let id = |p: &Path| p.to_string_lossy().to_lowercase();
    let mut groups: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    let (photos, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|p| is_supported(p));
    for p in photos {
        groups.entry(id(&p.with_extension(""))).or_default().push(p);
    }
    for p in rest.into_iter().filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("xmp"))) {
        // Lightroom escribe FOTO.xmp; otros programas, FOTO.ARW.xmp.
        let a = p.with_extension("");
        let b = if is_supported(&a) { a.with_extension("") } else { a };
        if let Some(g) = groups.get_mut(&id(&b)) {
            g.push(p);
        }
    }
    let (marks, journal) = read_state(root);
    let shots = groups.into_values().map(|files| {
        let base = files[0].with_extension("");
        let key = relative(root, &base).unwrap_or_default();
        let mark = marks.get(&key.to_lowercase()).map_or(Mark::None, |m| m.1);
        Shot { name: base.file_name().unwrap_or_default().to_string_lossy().into_owned(), key, files, mark }
    }).collect();
    Ok(Folder { root: root.into(), shots, journal })
}

type Marks = HashMap<String, (String, Mark)>;

fn read_state(root: &Path) -> (Marks, Journal) {
    let (mut marks, mut journal) = (Marks::new(), vec![]);
    for l in std::fs::read_to_string(root.join(STATE)).unwrap_or_default().lines() {
        let c: Vec<&str> = l.split('\t').collect();
        match c[..] {
            ["buena", k] => drop(marks.insert(k.to_lowercase(), (k.into(), Mark::Good))),
            ["mala", k] => drop(marks.insert(k.to_lowercase(), (k.into(), Mark::Bad))),
            ["movida", a, b] if inside(a) && inside(b) => journal.push((a.into(), b.into())),
            _ => {}
        }
    }
    (marks, journal)
}

fn write_state<'a>(root: &Path, marks: impl Iterator<Item = (&'a str, Mark)>, journal: &Journal) -> Result<(), String> {
    let mut t = String::new();
    for (k, m) in marks.filter(|m| !m.0.is_empty()) {
        match m {
            Mark::Good => t += &format!("buena\t{k}\n"),
            Mark::Bad => t += &format!("mala\t{k}\n"),
            Mark::None => {}
        }
    }
    for (a, b) in journal {
        t += &format!("movida\t{a}\t{b}\n");
    }
    let f = root.join(STATE);
    let r = if t.is_empty() {
        std::fs::remove_file(&f).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
    } else {
        let tmp = root.join(format!("{STATE}.parcial"));
        std::fs::write(&tmp, t).and_then(|_| std::fs::rename(&tmp, &f))
    };
    r.map_err(|e| format!("No se puede guardar la selección en la carpeta: {e}"))
}

pub fn save(root: &Path, shots: &[Shot], journal: &Journal) -> Result<(), String> {
    write_state(root, shots.iter().map(|s| (s.key.as_str(), s.mark)), journal)
}

/// Cambia de sitio sin pisar nunca lo que ya hubiera.
fn rename(a: &Path, b: &Path) -> Result<(), String> {
    if b.symlink_metadata().is_ok() {
        return Err(format!("Ya existe {}", b.display()));
    }
    if let Some(d) = b.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("No se puede crear la carpeta: {e}"))?;
    }
    std::fs::rename(a, b).map_err(|e| e.to_string())
}

fn plan(s: &Shot) -> Vec<(PathBuf, PathBuf)> {
    let top = Path::new(if s.mark == Mark::Good { GOOD } else { BAD });
    let side = if s.raw().is_some() { RAW } else { JPEG };
    s.files.iter().map(|f| {
        let kind = if is_raw(f) { RAW } else if is_supported(f) { JPEG } else { side };
        (f.clone(), top.join(kind).join(f.file_name().unwrap_or_default()))
    }).collect()
}

/// Lleva las marcadas a `onak` y `deskartiak`. Las que no están decididas no se tocan.
pub fn split(root: &Path, shots: &[Shot], old: &Journal) -> Result<Report, String> {
    let mut r = Report::default();
    let mut jobs = vec![];
    for s in shots.iter().filter(|s| s.mark != Mark::None) {
        let p = plan(s);
        let names: Option<Journal> = p.iter().map(|(a, b)| Some((relative(root, a)?, relative(Path::new(""), b)?))).collect();
        match names {
            Some(n) => jobs.push((s, p, n)),
            None => r.problems.push((s.name.clone(), "El nombre tiene caracteres que no se admiten".into())),
        }
    }
    // Se apunta antes de mover: si se va la luz a medias, se puede deshacer igual.
    save(root, shots, &jobs.iter().flat_map(|j| j.2.clone()).collect())?;
    let mut gone = std::collections::HashSet::new();
    for (s, p, names) in jobs {
        let mut done: Vec<(&PathBuf, PathBuf)> = vec![];
        let mut err = p.iter().map(|(_, b)| root.join(b)).find(|b| b.symlink_metadata().is_ok()).map(|b| format!("Ya existe {}", b.display()));
        if err.is_none() {
            for (a, b) in &p {
                let b = root.join(b);
                if let Err(e) = rename(a, &b) {
                    err = Some(e);
                    break;
                }
                done.push((a, b));
            }
        }
        match err {
            None => {
                if s.mark == Mark::Good { r.good += 1 } else { r.bad += 1 }
                r.moved.extend(names);
                gone.insert(&s.key);
            }
            Some(e) => {
                // Todo o nada: el RAW y su JPEG no se separan por un fallo.
                for (n, (a, b)) in done.iter().enumerate() {
                    if rename(b, a).is_err() {
                        r.moved.push(names[n].clone());
                    }
                }
                r.problems.push((s.name.clone(), e));
            }
        }
    }
    let left = shots.iter().filter(|s| !gone.contains(&s.key)).map(|s| (s.key.as_str(), s.mark));
    if let Err(e) = write_state(root, left, if r.moved.is_empty() { old } else { &r.moved }) {
        r.problems.push((STATE.into(), e));
    }
    Ok(r)
}

/// Devuelve a su sitio los archivos de la última separación y recupera cómo estaban marcados.
pub fn undo(root: &Path) -> Result<Report, String> {
    let (mut marks, journal) = read_state(root);
    let mut r = Report::default();
    let mut pending = vec![];
    let known: std::collections::HashSet<PathBuf> = journal.iter().map(|j| root.join(&j.1)).collect();
    for (from, to) in journal {
        let (a, b) = (root.join(&from), root.join(&to));
        let e = if b.exists() { rename(&b, &a) } else { Err(format!("Ya no está en {to}")) };
        if let Err(e) = e {
            r.problems.push((from.clone(), e));
            if b.exists() {
                pending.push((from, to));
            }
            continue;
        }
        // Si Lightroom ha creado un .xmp después de separar, vuelve con su foto.
        let x = b.with_extension("xmp");
        if is_raw(&b) && x.exists() && !known.contains(&x) {
            let _ = rename(&x, &a.with_extension("xmp"));
        }
        if let Some(k) = relative(root, &a.with_extension("")).filter(|_| is_supported(&a)) {
            let good = to.starts_with(GOOD);
            marks.insert(k.to_lowercase(), (k, if good { Mark::Good } else { Mark::Bad }));
        }
        r.moved.push((to, from));
    }
    for top in [GOOD, BAD] {
        // Solo se quitan si han quedado vacías.
        for d in [root.join(top).join(RAW), root.join(top).join(JPEG), root.join(top)] {
            let _ = std::fs::remove_dir(d);
        }
    }
    write_state(root, marks.values().map(|(k, m)| (k.as_str(), *m)), &pending)?;
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(n: &str, files: &[&str]) -> Self {
            let d = std::env::temp_dir().join(format!("degrain-{n}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            for f in files {
                let p = d.join(f);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, f).unwrap();
            }
            Tmp(d)
        }
        fn list(&self) -> Vec<String> {
            fn go(root: &Path, d: &Path, v: &mut Vec<String>) {
                for e in std::fs::read_dir(d).unwrap().flatten() {
                    if e.path().is_dir() { go(root, &e.path(), v) } else { v.push(relative(root, &e.path()).unwrap()) }
                }
            }
            let mut v = vec![];
            go(&self.0, &self.0, &mut v);
            v.retain(|f| f != STATE);
            v.sort();
            v
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn mark(f: &mut Folder, name: &str, m: Mark) {
        f.shots.iter_mut().find(|s| s.name == name).unwrap().mark = m;
    }

    const FILES: [&str; 8] = ["A.ARW", "A.JPG", "A.xmp", "B.arw", "C.jpg", "D.JPG", "nota.txt", "dia2/E.ARW"];

    #[test]
    fn separa_y_deshace() {
        let t = Tmp::new("separa", &FILES);
        let before = t.list();
        let mut f = open(&t.0).unwrap();
        assert_eq!(f.shots.iter().map(|s| s.files.len()).collect::<Vec<_>>(), [3, 1, 1, 1, 1]);
        mark(&mut f, "A", Mark::Good);
        mark(&mut f, "E", Mark::Good);
        mark(&mut f, "B", Mark::Bad);
        mark(&mut f, "C", Mark::Bad);
        let r = split(&t.0, &f.shots, &f.journal).unwrap();
        assert_eq!((r.good, r.bad, r.problems.len()), (2, 2, 0));
        assert_eq!(t.list(), ["D.JPG", "deskartiak/JPEG/C.jpg", "deskartiak/RAW/B.arw", "nota.txt", "onak/JPEG/A.JPG", "onak/RAW/A.ARW", "onak/RAW/A.xmp", "onak/RAW/E.ARW"]);
        let f = open(&t.0).unwrap();
        assert_eq!((f.shots.len(), f.journal.len()), (1, 6));
        // Un .xmp nuevo también vuelve.
        std::fs::write(t.0.join("onak/RAW/E.xmp"), "x").unwrap();
        let r = undo(&t.0).unwrap();
        assert_eq!((r.moved.len(), r.problems.len()), (6, 0));
        let mut want = before;
        want.push("dia2/E.xmp".into());
        want.sort();
        assert_eq!(t.list(), want);
        assert!(!t.0.join(GOOD).exists() && !t.0.join(BAD).exists());
        let f = open(&t.0).unwrap();
        assert_eq!(f.shots.iter().map(|s| s.mark).collect::<Vec<_>>(), [Mark::Good, Mark::Bad, Mark::Bad, Mark::None, Mark::Good]);
        assert!(f.journal.is_empty());
    }

    #[test]
    fn no_pisa_ni_parte_parejas() {
        let t = Tmp::new("pisa", &["A.ARW", "A.JPG", "onak/JPEG/A.JPG", "x/F.JPG", "y/F.JPG"]);
        let mut f = open(&t.0).unwrap();
        f.shots.iter_mut().for_each(|s| s.mark = Mark::Good);
        let r = split(&t.0, &f.shots, &f.journal).unwrap();
        assert_eq!((r.good, r.problems.len()), (1, 2));
        assert_eq!(t.list(), ["A.ARW", "A.JPG", "onak/JPEG/A.JPG", "onak/JPEG/F.JPG", "y/F.JPG"]);
        assert_eq!(std::fs::read_to_string(t.0.join("onak/JPEG/A.JPG")).unwrap(), "onak/JPEG/A.JPG");
        // Lo que no se ha movido sigue marcado.
        assert!(open(&t.0).unwrap().shots.iter().all(|s| s.mark == Mark::Good));
    }

    #[test]
    fn recuerda_lo_marcado() {
        let t = Tmp::new("recuerda", &["A.ARW", "B.JPG"]);
        let mut f = open(&t.0).unwrap();
        mark(&mut f, "B", Mark::Bad);
        save(&t.0, &f.shots, &f.journal).unwrap();
        assert_eq!(open(&t.0).unwrap().shots.iter().map(|s| s.mark).collect::<Vec<_>>(), [Mark::None, Mark::Bad]);
        mark(&mut f, "B", Mark::None);
        save(&t.0, &f.shots, &f.journal).unwrap();
        assert!(!t.0.join(STATE).exists());
    }

    #[test]
    fn rutas_de_fuera_no_valen() {
        assert!(inside("onak/RAW/A.ARW"));
        assert!(!inside("../A.ARW") && !inside("/A.ARW") && !inside(""));
        #[cfg(windows)]
        assert!(!inside("C:\\A.ARW"));
    }

    #[test]
    fn parejas_ya_separadas() {
        assert_eq!(pair_key(Path::new("s/onak/RAW/A.ARW")), pair_key(Path::new("s/onak/JPEG/A.JPG")));
        assert_ne!(pair_key(Path::new("s/x/RAW/A.ARW")), pair_key(Path::new("s/x/JPEG/A.JPG")));
    }
}
