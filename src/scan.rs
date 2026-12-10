use crate::remote::{Fs, Listing, CANCELLED};
use std::collections::{BTreeSet, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

/// Tamaño máximo para la vista de texto.
pub const MAX_TEXT: u64 = 10 * 1024 * 1024;
/// Tamaño máximo para verificar contenido remoto en la comparación profunda.
const DEEP_MAX: u64 = 64 * 1024 * 1024;
/// Tamaño máximo de archivo para averiguar si solo difiere en saltos de línea.
const EOL_MAX: u64 = 8 * 1024 * 1024;
/// Hasta este tamaño se lee una sola vez en memoria (comparar contenido y saltos de línea).
const LOCAL_READ: u64 = 2 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Same,
    /// El contenido es distinto.
    Different,
    /// El contenido es idéntico, pero difieren los metadatos (fecha o permisos).
    MetaOnly,
    /// El texto es igual, pero difieren los saltos de línea (LF, CRLF…).
    EolOnly,
    LeftOnly,
    RightOnly,
}

#[derive(Clone, Default)]
pub struct Meta {
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// Permisos (solo donde existen: Unix, SFTP y git).
    pub mode: Option<u32>,
}

/// Tipo de reubicación detectada entre un archivo solo-izquierda y otro
/// solo-derecha con el mismo tamaño y hash completo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelocationKind {
    Renamed,
    Moved,
    MovedModified,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relocation {
    pub counterpart: PathBuf,
    pub kind: RelocationKind,
}

#[derive(Clone)]
pub struct Entry {
    pub rel: PathBuf,
    pub is_dir: bool,
    pub depth: usize,
    pub left: Option<Meta>,
    pub right: Option<Meta>,
    pub status: Status,
    /// Diferente, o carpeta que contiene algo diferente.
    pub has_diff: bool,
    /// Renombrado/movimiento detectado por contenido idéntico (o candidato
    /// secundario para movido+modificado).
    pub relocation: Option<Relocation>,
}

fn read_full(r: &mut impl Read, buf: &mut [u8]) -> usize {
    let mut total = 0;
    while total < buf.len() {
        match r.read(&mut buf[total..]) {
            Ok(0) | Err(_) => break,
            Ok(n) => total += n,
        }
    }
    total
}

/// Comparación en streaming de dos archivos locales.
fn files_equal(a: &Path, b: &Path) -> bool {
    let (Ok(fa), Ok(fb)) = (File::open(a), File::open(b)) else {
        return false;
    };
    let (mut ra, mut rb) = (BufReader::new(fa), BufReader::new(fb));
    let mut ba = vec![0u8; 64 * 1024];
    let mut bb = vec![0u8; 64 * 1024];
    loop {
        let na = read_full(&mut ra, &mut ba);
        let nb = read_full(&mut rb, &mut bb);
        if na != nb || ba[..na] != bb[..nb] {
            return false;
        }
        if na == 0 {
            return true;
        }
    }
}

fn looks_text(b: &[u8]) -> bool {
    !b.iter().take(8000).any(|&x| x == 0)
}

/// Iterador que normaliza CRLF y CR sueltos a LF sin reservar memoria.
struct EolIter<'a> {
    b: &'a [u8],
    i: usize,
}

impl Iterator for EolIter<'_> {
    type Item = u8;
    fn next(&mut self) -> Option<u8> {
        let c = *self.b.get(self.i)?;
        self.i += 1;
        if c == b'\r' {
            if self.b.get(self.i) == Some(&b'\n') {
                self.i += 1;
            }
            Some(b'\n')
        } else {
            Some(c)
        }
    }
}

/// ¿El mismo texto ignorando el estilo de saltos de línea? Sin copias.
fn eol_equal(a: &[u8], b: &[u8]) -> bool {
    EolIter { b: a, i: 0 }.eq(EolIter { b, i: 0 })
}

/// Lectura en streaming con los saltos de línea normalizados, para comparar
/// archivos grandes sin cargarlos enteros en memoria.
struct EolStream {
    r: BufReader<File>,
    pos: usize,
    len: usize,
    cr: bool,
    done: bool,
}

impl EolStream {
    fn new(f: File) -> Self {
        Self {
            r: BufReader::new(f),
            pos: 0,
            len: 0,
            cr: false,
            done: false,
        }
    }

    fn ensure(&mut self) -> bool {
        if self.pos < self.len {
            return true;
        }
        if self.done {
            return false;
        }
        if self.len > 0 {
            self.r.consume(self.len);
            self.len = 0;
            self.pos = 0;
        }
        match self.r.fill_buf() {
            Ok(b) if !b.is_empty() => {
                self.len = b.len();
                self.pos = 0;
                true
            }
            _ => {
                self.done = true;
                false
            }
        }
    }
}

impl Iterator for EolStream {
    type Item = u8;
    fn next(&mut self) -> Option<u8> {
        if self.cr {
            self.cr = false;
            if self.ensure() && self.r.buffer()[self.pos] == b'\n' {
                self.pos += 1;
            }
            return Some(b'\n');
        }
        if !self.ensure() {
            return None;
        }
        let c = self.r.buffer()[self.pos];
        self.pos += 1;
        if c == b'\r' {
            self.cr = true;
            return self.next();
        }
        Some(c)
    }
}

/// Igualdad de texto (ignorando saltos de línea) en streaming; un byte NUL
/// delata un binario y corta la comparación.
fn files_eol_equal(pa: &Path, pb: &Path) -> bool {
    let (Ok(fa), Ok(fb)) = (File::open(pa), File::open(pb)) else {
        return false;
    };
    let (mut a, mut b) = (EolStream::new(fa), EolStream::new(fb));
    loop {
        match (a.next(), b.next()) {
            (Some(x), Some(y)) if x == y && x != 0 => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

/// ¿Difieren los metadatos (permisos o fecha de modificación)?
fn meta_differs(left: &dyn Fs, right: &dyn Fs, m1: &Meta, m2: &Meta) -> bool {
    if let (Some(a), Some(b)) = (m1.mode, m2.mode) {
        if a & 0o777 != b & 0o777 {
            return true;
        }
    }
    if left.has_real_mtime() && right.has_real_mtime() {
        if let (Some(a), Some(b)) = (m1.modified, m2.modified) {
            let tolerance = left.mtime_tolerance().max(right.mtime_tolerance());
            let diff = match a.duration_since(b) {
                Ok(d) => d,
                Err(e) => e.duration(),
            };
            if diff.as_secs() > tolerance {
                return true;
            }
        }
    }
    false
}

/// ¿Difieren los metadatos locales (permisos o fecha de modificación)?
fn local_meta_differs(m1: &Meta, m2: &Meta) -> bool {
    if let (Some(a), Some(b)) = (m1.mode, m2.mode) {
        if a & 0o777 != b & 0o777 {
            return true;
        }
    }
    if let (Some(a), Some(b)) = (m1.modified, m2.modified) {
        // LocalFs considera iguales fechas con 2 s de diferencia.
        let diff = match a.duration_since(b) {
            Ok(d) => d,
            Err(e) => e.duration(),
        };
        if diff.as_secs() > 2 {
            return true;
        }
    }
    false
}

/// Clasifica dos archivos locales leyendo cada uno una sola vez.
/// Se usa en paralelo desde varios hilos, sin tocar los orígenes (`Fs`).
fn classify_local(pa: &Path, pb: &Path, m1: &Meta, m2: &Meta, meta_check: bool) -> Status {
    let max = m1.size.max(m2.size);

    // Camino rápido para tamaños pequeños: una sola lectura de cada archivo.
    if max <= LOCAL_READ {
        if let (Ok(x), Ok(y)) = (std::fs::read(pa), std::fs::read(pb)) {
            if x == y {
                return if meta_check && local_meta_differs(m1, m2) {
                    Status::MetaOnly
                } else {
                    Status::Same
                };
            }
            // Aunque el tamaño difiera (CRLF vs LF), puede ser el mismo texto.
            if looks_text(&x) && looks_text(&y) && eol_equal(&x, &y) {
                return Status::EolOnly;
            }
            return Status::Different;
        }
    }

    // Archivos grandes: igualdad por streaming.
    if m1.size == m2.size && files_equal(pa, pb) {
        return if meta_check && local_meta_differs(m1, m2) {
            Status::MetaOnly
        } else {
            Status::Same
        };
    }

    // El tamaño difiere o el contenido no es idéntico: ¿solo cambian los saltos
    // de línea? Comparación normalizada en streaming (sin cargar los archivos).
    if max <= EOL_MAX && files_eol_equal(pa, pb) {
        return Status::EolOnly;
    }
    Status::Different
}

fn classify_file(
    left: &mut dyn Fs,
    right: &mut dyn Fs,
    k: &Path,
    m1: &Meta,
    m2: &Meta,
    deep: bool,
    meta_check: bool,
) -> Status {
    let can_read = deep || (!left.is_remote() && !right.is_remote());
    let local_both = left.local_path(k).zip(right.local_path(k));

    // ¿Mismo contenido? `None` = no se pudo comprobar (se da por igual si el tamaño coincide).
    let same_content: Option<bool> = if m1.size != m2.size {
        Some(false)
    } else if let Some((pa, pb)) = &local_both {
        Some(files_equal(pa, pb))
    } else if can_read {
        match (left.read(k, DEEP_MAX), right.read(k, DEEP_MAX)) {
            (Ok(x), Ok(y)) => Some(x == y),
            _ => None,
        }
    } else {
        None
    };

    if same_content == Some(false) {
        // ¿El texto es igual y solo cambian los saltos de línea?
        if can_read && m1.size.max(m2.size) <= EOL_MAX {
            if let (Ok(x), Ok(y)) = (left.read(k, EOL_MAX), right.read(k, EOL_MAX)) {
                if looks_text(&x) && looks_text(&y) && eol_equal(&x, &y) {
                    return Status::EolOnly;
                }
            }
        }
        return Status::Different;
    }
    if meta_check && meta_differs(&*left, &*right, m1, m2) {
        Status::MetaOnly
    } else {
        Status::Same
    }
}

/// Compara dos orígenes (locales o remotos).
///
/// - Ambos baratos de leer (carpeta local o rama git): se compara el contenido real.
/// - Si alguno es remoto: se compara el tamaño; con `deep` se descargan los
///   archivos de igual tamaño (hasta 64 MB) para comparar su contenido.
/// - Con `meta_check`, un archivo de contenido idéntico pero distinta fecha o permisos se
///   marca como `MetaOnly`; si solo cambian los saltos de línea, como `EolOnly`.
pub fn compare(
    left: &mut dyn Fs,
    right: &mut dyn Fs,
    deep: bool,
    meta_check: bool,
    cancel: &AtomicBool,
) -> Result<Vec<Entry>, String> {
    // Lista las dos carpetas en paralelo (cada una en su propio hilo).
    let (a, b) = std::thread::scope(|s| -> Result<(Listing, Listing), String> {
        let ha = s.spawn(|| left.list(cancel));
        let hb = s.spawn(|| right.list(cancel));
        let a = ha
            .join()
            .map_err(|_| "Izquierda: falló el listado".to_string())?
            .map_err(|e| format!("Izquierda: {e}"))?;
        let b = hb
            .join()
            .map_err(|_| "Derecha: falló el listado".to_string())?
            .map_err(|e| format!("Derecha: {e}"))?;
        Ok((a, b))
    })?;
    let keys: BTreeSet<&PathBuf> = a.keys().chain(b.keys()).collect();

    struct Pending {
        idx: usize,
        pa: PathBuf,
        pb: PathBuf,
        m1: Meta,
        m2: Meta,
    }
    let mut pending: Vec<Pending> = Vec::new();
    let mut out = Vec::with_capacity(keys.len());
    for k in keys {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        let (la, rb) = (a.get(k), b.get(k));
        let is_dir = la.or(rb).map(|x| x.0).unwrap_or(false);
        let status = match (la, rb) {
            (Some(_), None) => Status::LeftOnly,
            (None, Some(_)) => Status::RightOnly,
            (Some((d1, m1)), Some((d2, m2))) => {
                if d1 != d2 {
                    Status::Different
                } else if *d1 {
                    Status::Same
                } else if let (Some(pa), Some(pb)) = (left.local_path(k), right.local_path(k)) {
                    // Archivos locales en ambos lados: se clasifican después, en paralelo.
                    let idx = out.len();
                    pending.push(Pending {
                        idx,
                        pa,
                        pb,
                        m1: m1.clone(),
                        m2: m2.clone(),
                    });
                    Status::Same
                } else {
                    classify_file(left, right, k, m1, m2, deep, meta_check)
                }
            }
            _ => continue,
        };
        out.push(Entry {
            rel: k.clone(),
            is_dir,
            depth: k.components().count().saturating_sub(1),
            left: la.map(|x| x.1.clone()),
            right: rb.map(|x| x.1.clone()),
            status,
            has_diff: false,
            relocation: None,
        });
    }

    // Compara en paralelo el contenido de los archivos locales (lo más costoso).
    if !pending.is_empty() {
        let nthreads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .clamp(1, 8)
            .min(pending.len());
        let chunk = pending.len().div_ceil(nthreads);
        let results: Vec<(usize, Status)> = std::thread::scope(|s| {
            let mut handles = Vec::new();
            for part in pending.chunks(chunk) {
                handles.push(s.spawn(move || {
                    part.iter()
                        .map(|p| {
                            (
                                p.idx,
                                classify_local(&p.pa, &p.pb, &p.m1, &p.m2, meta_check),
                            )
                        })
                        .collect::<Vec<_>>()
                }));
            }
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_default())
                .collect()
        });
        for (idx, status) in results {
            if let Some(e) = out.get_mut(idx) {
                e.status = status;
            }
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
    }

    detect_relocations(left, right, &mut out, cancel);

    // Marca las carpetas que contienen diferencias.
    let mut dirty: HashSet<PathBuf> = HashSet::new();
    for e in &out {
        if e.status != Status::Same {
            for anc in e.rel.ancestors().skip(1) {
                if anc.as_os_str().is_empty() {
                    break;
                }
                dirty.insert(anc.to_path_buf());
            }
        }
    }
    for e in &mut out {
        e.has_diff = e.status != Status::Same || dirty.contains(&e.rel);
    }
    sort_entries_like_explorer(&mut out);
    Ok(out)
}

/// Detecta renombrados y movimientos usando tamaño + hash completo.
///
/// La similitud solo se usa como modalidad secundaria para marcar posibles
/// movimientos con modificación; nunca convierte una coincidencia de tamaño en
/// un renombrado.
fn detect_relocations(
    left: &mut dyn Fs,
    right: &mut dyn Fs,
    entries: &mut [Entry],
    cancel: &AtomicBool,
) {
    let left_only: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            !entry.is_dir && entry.status == Status::LeftOnly && entry.left.is_some()
        })
        .map(|(index, _)| index)
        .collect();
    let right_only: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            !entry.is_dir && entry.status == Status::RightOnly && entry.right.is_some()
        })
        .map(|(index, _)| index)
        .collect();
    if left_only.is_empty() || right_only.is_empty() {
        return;
    }

    let mut used_right: HashSet<usize> = HashSet::new();
    let mut hashes: std::collections::HashMap<usize, [u8; 32]> = std::collections::HashMap::new();
    for &li in &left_only {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let Some(left_meta) = entries[li].left.as_ref() else {
            continue;
        };
        let size = left_meta.size;
        let candidates: Vec<usize> = right_only
            .iter()
            .copied()
            .filter(|index| {
                !used_right.contains(index)
                    && entries[*index]
                        .right
                        .as_ref()
                        .is_some_and(|meta| meta.size == size)
            })
            .collect();
        if candidates.is_empty() {
            continue;
        }
        let left_hash = *hashes
            .entry(li)
            .or_insert_with(|| hash_entry(left, &entries[li].rel, size, cancel).unwrap_or([0; 32]));
        if left_hash == [0; 32] {
            continue;
        }
        let mut matched = None;
        for ri in candidates {
            let right_hash = *hashes.entry(ri).or_insert_with(|| {
                hash_entry(right, &entries[ri].rel, size, cancel).unwrap_or([0; 32])
            });
            if right_hash == left_hash && right_hash != [0; 32] {
                matched = Some(ri);
                break;
            }
        }
        if let Some(ri) = matched {
            used_right.insert(ri);
            let left_rel = entries[li].rel.clone();
            let right_rel = entries[ri].rel.clone();
            let kind = if left_rel.parent() == right_rel.parent() {
                RelocationKind::Renamed
            } else {
                RelocationKind::Moved
            };
            entries[li].relocation = Some(Relocation {
                counterpart: right_rel.clone(),
                kind,
            });
            entries[ri].relocation = Some(Relocation {
                counterpart: left_rel,
                kind,
            });
        }
    }

    // Modalidad secundaria: mismo nombre base, carpeta distinta y tamaño
    // parecido, sin hash idéntico. Se marca como posible movido+modificado.
    let mut used_left: HashSet<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.relocation.is_some())
        .map(|(index, _)| index)
        .collect();
    let moved_candidates: Vec<usize> = right_only
        .iter()
        .copied()
        .filter(|index| !used_right.contains(index) && entries[*index].relocation.is_none())
        .collect();
    for li in left_only {
        if used_left.contains(&li) || cancel.load(Ordering::Relaxed) {
            continue;
        }
        let Some(left_meta) = entries[li].left.as_ref() else {
            continue;
        };
        let Some(left_name) = entries[li].rel.file_name() else {
            continue;
        };
        for &ri in &moved_candidates {
            if used_right.contains(&ri) {
                continue;
            }
            let Some(right_meta) = entries[ri].right.as_ref() else {
                continue;
            };
            if entries[ri].rel.file_name() != Some(left_name) {
                continue;
            }
            let (small, large) = (
                left_meta.size.min(right_meta.size),
                left_meta.size.max(right_meta.size),
            );
            if large == 0 || small * 10 < large * 8 {
                continue;
            }
            let left_rel = entries[li].rel.clone();
            let right_rel = entries[ri].rel.clone();
            entries[li].relocation = Some(Relocation {
                counterpart: right_rel.clone(),
                kind: RelocationKind::MovedModified,
            });
            entries[ri].relocation = Some(Relocation {
                counterpart: left_rel,
                kind: RelocationKind::MovedModified,
            });
            used_left.insert(li);
            used_right.insert(ri);
            break;
        }
    }
}

fn hash_entry(fs: &mut dyn Fs, rel: &Path, size: u64, cancel: &AtomicBool) -> Option<[u8; 32]> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    if let Some(path) = fs.local_path(rel) {
        let file = File::open(path).ok()?;
        let mut reader = std::io::BufReader::new(file);
        let mut hasher = blake3::Hasher::new();
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let read = read_full(&mut reader, &mut buffer);
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        return Some(*hasher.finalize().as_bytes());
    }
    if size > DEEP_MAX {
        return None;
    }
    let bytes = fs.read(rel, DEEP_MAX).ok()?;
    Some(*blake3::hash(&bytes).as_bytes())
}

/// Recalcula una sola entrada de la comparación sin recorrer los dos árboles.
///
/// Solo lista la carpeta contenedora de `rel` en cada lado y clasifica ese
/// archivo. Se usa tras guardar una comparación de archivos para refrescar
/// únicamente el elemento afectado en la comparación de carpetas.
pub fn compare_entry(
    left: &mut dyn Fs,
    right: &mut dyn Fs,
    rel: &Path,
    saved_left: bool,
    deep: bool,
    meta_check: bool,
) -> Result<Option<Entry>, String> {
    let cancel = AtomicBool::new(false);
    let parent = rel.parent().unwrap_or_else(|| Path::new(""));
    let name = rel
        .file_name()
        .ok_or_else(|| "ruta de archivo vacía".to_string())?;

    // Basta con listar la carpeta que lo contiene. Si el lado guardado no se
    // puede listar, se propaga el error (se refrescará todo); si falta la
    // carpeta en el otro lado, el archivo simplemente no existe allí.
    let children = |fs: &mut dyn Fs| -> Result<Vec<(PathBuf, bool, Meta)>, String> {
        fs.list_children(parent, &cancel).map_err(|e| e.to_string())
    };
    let left_items = match children(left) {
        Ok(items) => items,
        Err(e) if saved_left => return Err(e),
        Err(_) => Vec::new(),
    };
    let right_items = match children(right) {
        Ok(items) => items,
        Err(e) if !saved_left => return Err(e),
        Err(_) => Vec::new(),
    };
    let find = |items: &[(PathBuf, bool, Meta)]| -> Option<(bool, Meta)> {
        items
            .iter()
            .find(|(p, _, _)| p == rel || p.file_name() == Some(name))
            .map(|(_, is_dir, meta)| (*is_dir, meta.clone()))
    };
    let la = find(&left_items);
    let rb = find(&right_items);

    let (is_dir, status) = match (&la, &rb) {
        (None, None) => return Ok(None),
        (Some((d1, _)), None) => (*d1, Status::LeftOnly),
        (None, Some((d2, _))) => (*d2, Status::RightOnly),
        (Some((d1, m1)), Some((d2, m2))) => {
            let status = if d1 != d2 {
                Status::Different
            } else if *d1 {
                Status::Same
            } else if let (Some(pa), Some(pb)) = (left.local_path(rel), right.local_path(rel)) {
                classify_local(&pa, &pb, m1, m2, meta_check)
            } else {
                classify_file(left, right, rel, m1, m2, deep, meta_check)
            };
            (*d1, status)
        }
    };

    Ok(Some(Entry {
        rel: rel.to_path_buf(),
        is_dir,
        depth: rel.components().count().saturating_sub(1),
        left: la.map(|(_, meta)| meta),
        right: rb.map(|(_, meta)| meta),
        status,
        has_diff: status != Status::Same,
        relocation: None,
    }))
}

/// Ordena las entradas como un explorador de archivos: en cada nivel las
/// carpetas van antes que los archivos y, dentro de cada grupo, por nombre sin
/// distinguir mayúsculas. Así un archivo oculto (p. ej. «.gitignore») no
/// adelanta a las carpetas y los hijos siguen inmediatamente a su carpeta
/// (orden de árbol que espera la tabla de comparación).
fn sort_entries_like_explorer(out: &mut [Entry]) {
    let dirs: HashSet<PathBuf> = out
        .iter()
        .filter(|e| e.is_dir)
        .map(|e| e.rel.clone())
        .collect();
    out.sort_by_cached_key(|e| {
        e.rel
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let prefix: PathBuf = e.rel.iter().take(i + 1).collect();
                let is_dir = dirs.contains(&prefix);
                (
                    if is_dir { 0u8 } else { 1u8 },
                    c.to_string_lossy().to_lowercase(),
                )
            })
            .collect::<Vec<(u8, String)>>()
    });
}

/// Convierte bytes en texto para el visor de diferencias.
///
/// Devuelve `(texto, es_utf8_valido)`. Si no es UTF-8 válido se puede ver
/// (con sustituciones) pero no editar, para no corromper el archivo al guardar.
pub fn decode(bytes: Vec<u8>) -> Result<(String, bool), String> {
    if bytes.iter().take(8000).any(|&b| b == 0) {
        return Err(
            "Archivo binario: no hay vista de texto. Puedes copiarlo completo de un lado a otro."
                .into(),
        );
    }
    match String::from_utf8(bytes) {
        Ok(s) => Ok((s, true)),
        Err(e) => Ok((String::from_utf8_lossy(e.as_bytes()).into_owned(), false)),
    }
}

#[cfg(test)]
mod tests {
    use super::{classify_local, compare, eol_equal, Meta, RelocationKind, Status};
    use std::io::Write;
    use std::path::Path;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn write_tmp(name: &str, bytes: &[u8]) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let mut p = std::env::temp_dir();
        p.push(format!(
            "mirror_mirror_scan_{}_{}_{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed),
            name
        ));
        let mut f = std::fs::File::create(&p).unwrap();
        f.write_all(bytes).unwrap();
        p
    }

    #[test]
    fn detecta_renombrados_y_movimientos_solo_con_hash_completo() {
        use crate::remote::{connect, Spec};
        let left = tempfile::tempdir().expect("izquierda");
        let right = tempfile::tempdir().expect("derecha");
        let write = |dir: &std::path::Path, rel: &str, bytes: &[u8]| {
            let path = dir.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("carpeta");
            }
            std::fs::write(path, bytes).expect("archivo");
        };
        write(left.path(), "docs/nuevo.txt", b"contenido renombrado");
        write(right.path(), "docs/viejo.txt", b"contenido renombrado");
        write(left.path(), "a/movido.txt", b"contenido movido");
        write(right.path(), "b/movido.txt", b"contenido movido");
        write(left.path(), "falso.bin", b"AAAA");
        write(right.path(), "otro.bin", b"BBBB");
        write(left.path(), "x/cambiado.txt", b"contenido original 123456");
        write(right.path(), "y/cambiado.txt", b"contenido distinto 123456");

        let mut l = connect(&Spec::Local(left.path().to_path_buf())).expect("fs izq");
        let mut r = connect(&Spec::Local(right.path().to_path_buf())).expect("fs der");
        let entries =
            compare(&mut *l, &mut *r, true, false, &AtomicBool::new(false)).expect("comparar");
        let find = |rel: &str| entries.iter().find(|entry| entry.rel == Path::new(rel));
        let renamed = find("docs/nuevo.txt").expect("archivo renombrado");
        assert_eq!(
            renamed
                .relocation
                .as_ref()
                .map(|relocation| (relocation.kind, relocation.counterpart.as_path())),
            Some((RelocationKind::Renamed, Path::new("docs/viejo.txt")))
        );
        let moved = find("a/movido.txt").expect("archivo movido");
        assert_eq!(
            moved
                .relocation
                .as_ref()
                .map(|relocation| (relocation.kind, relocation.counterpart.as_path())),
            Some((RelocationKind::Moved, Path::new("b/movido.txt")))
        );
        assert!(find("falso.bin")
            .expect("archivo falso")
            .relocation
            .is_none());
        let modified = find("x/cambiado.txt").expect("movido y modificado");
        assert_eq!(
            modified
                .relocation
                .as_ref()
                .map(|relocation| relocation.kind),
            Some(RelocationKind::MovedModified)
        );
    }

    fn classify(a: &[u8], b: &[u8], meta_check: bool) -> Status {
        let pa = write_tmp("a", a);
        let pb = write_tmp("b", b);
        let m1 = Meta {
            size: a.len() as u64,
            ..Default::default()
        };
        let m2 = Meta {
            size: b.len() as u64,
            ..Default::default()
        };
        let st = classify_local(&pa, &pb, &m1, &m2, meta_check);
        let _ = std::fs::remove_file(&pa);
        let _ = std::fs::remove_file(&pb);
        st
    }

    #[test]
    fn normaliza_saltos_de_linea() {
        assert!(eol_equal(b"a\r\nb\rc\n", b"a\nb\nc\n"));
        assert!(eol_equal(b"", b""));
        assert!(!eol_equal(b"a\n", b"a"));
        assert!(!eol_equal(b"a\r\n", b"a\r\r\n"));
    }

    #[test]
    fn detecta_solo_saltos_de_linea_aunque_cambie_el_tamano() {
        // LF frente a CRLF: mismo texto, tamaño distinto -> EolOnly, no Different.
        assert_eq!(
            classify(b"uno\ndos\ntres\n", b"uno\r\ndos\r\ntres\r\n", false),
            Status::EolOnly
        );
        // Mismo texto y mismo tamaño -> Same.
        assert_eq!(classify(b"uno\ndos\n", b"uno\ndos\n", false), Status::Same);
        // Contenido realmente distinto -> Different.
        assert_eq!(
            classify(b"uno\ndos\n", b"uno\ntres\n", false),
            Status::Different
        );
    }

    /// Por encima de LOCAL_READ la comparación de saltos de línea es en
    /// streaming: no debe cargar los archivos enteros ni fallar en los bordes
    /// de los búferes.
    #[test]
    fn archivos_grandes_solo_saltos_de_linea() {
        let base = "linea de prueba con texto\n".repeat(120_000);
        assert!(base.len() > 2 * 1024 * 1024);
        let crlf = base.replace('\n', "\r\n");
        assert_eq!(
            classify(base.as_bytes(), crlf.as_bytes(), false),
            Status::EolOnly
        );
        let cr = base.replace('\n', "\r");
        assert_eq!(
            classify(base.as_bytes(), cr.as_bytes(), false),
            Status::EolOnly
        );
        let mut otro = base.clone();
        otro.push('x');
        assert_eq!(
            classify(base.as_bytes(), otro.as_bytes(), false),
            Status::Different
        );
    }

    #[test]
    fn recalcula_una_sola_entrada_sin_escanear_todo() {
        use crate::remote::{self, Spec};
        use std::path::Path;

        let base = std::env::temp_dir().join(format!(
            "mirror_mirror_entry_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let (l, r) = (base.join("l"), base.join("r"));
        std::fs::create_dir_all(&l).unwrap();
        std::fs::create_dir_all(&r).unwrap();
        std::fs::write(l.join("a.txt"), b"uno\n").unwrap();
        std::fs::write(r.join("a.txt"), b"uno\n").unwrap();
        std::fs::write(l.join("solo.txt"), b"x").unwrap();

        let mut fl = remote::connect(&Spec::Local(l.clone())).unwrap();
        let mut fr = remote::connect(&Spec::Local(r.clone())).unwrap();

        let e = super::compare_entry(&mut *fl, &mut *fr, Path::new("a.txt"), true, false, true)
            .unwrap()
            .unwrap();
        assert_eq!(e.status, Status::Same);

        // Cambia solo un archivo: la entrada puntual lo detecta sin reescanear.
        std::fs::write(l.join("a.txt"), b"dos\n").unwrap();
        let e = super::compare_entry(&mut *fl, &mut *fr, Path::new("a.txt"), true, false, true)
            .unwrap()
            .unwrap();
        assert_eq!(e.status, Status::Different);

        let e = super::compare_entry(&mut *fl, &mut *fr, Path::new("solo.txt"), true, false, true)
            .unwrap()
            .unwrap();
        assert_eq!(e.status, Status::LeftOnly);
        assert_eq!(e.left.as_ref().map(|m| m.size), Some(1));
        assert!(e.right.is_none());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn ordena_carpetas_antes_que_archivos_en_la_comparacion() {
        use super::{sort_entries_like_explorer, Entry};

        let mk = |rel: &str, is_dir: bool| Entry {
            rel: PathBuf::from(rel),
            is_dir,
            depth: PathBuf::from(rel).components().count().saturating_sub(1),
            left: None,
            right: None,
            status: Status::Same,
            has_diff: false,
            relocation: None,
        };
        // Orden de entrada lexicográfico: los ocultos quedarían primero.
        let mut v = vec![
            mk(".env", false),
            mk("a.txt", false),
            mk("src/main.rs", false),
            mk("src", true),
            mk(".git", true),
        ];
        sort_entries_like_explorer(&mut v);
        let order: Vec<String> = v
            .iter()
            .map(|e| e.rel.to_string_lossy().to_string())
            .collect();
        assert_eq!(
            order,
            vec![".git", "src", "src/main.rs", ".env", "a.txt"],
            "carpetas primero en cada nivel; los ocultos no adelantan a las carpetas"
        );
    }
}
