use crate::remote::{Fs, Listing, Spec, CANCELLED};
use crate::workspace::{DiffExclusion, ExclusionKind};
use regex::Regex;
use std::collections::{BTreeSet, HashSet, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

/// Convierte una lista de textos (uno por línea) en un conjunto de exclusiones.
pub fn parse_text_exclusions(text: &str) -> HashSet<String> {
    text.lines()
        .map(|s| s.to_string())
        .collect::<HashSet<String>>()
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect()
}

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

#[derive(Clone, Default, Debug)]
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

/// Resultado de una comparación de carpetas.
#[derive(Clone, Debug)]
pub struct ScanResult {
    pub entries: Vec<Entry>,
    pub git_l: Option<GitInfo>,
    pub git_r: Option<GitInfo>,
}

/// Mensaje para comunicación progresiva durante la comparación.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum ScanMsg {
    /// Listado inicial de entradas (sin verificar contenido).
    Listed(Vec<Entry>),
    /// Verificación de un archivo específico completada.
    Verified { idx: usize, entry: Entry },
    /// Comparación terminada (éxito con resultado o error).
    Done(ScanResult),
    /// Error ocurrido durante la comparación.
    Error(String),
}

use crate::gitinfo::GitInfo;

#[derive(Clone, Debug)]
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
    /// True para diferencias de texto verificadas (M!), false para M o estado Same.
    pub text_diff: bool,
    /// True si la entrada aún no ha sido verificada (para comparaciones progresivas).
    pub pending: bool,
    /// True si el archivo fue excluido por exclusiones por diferencias.
    pub excluded: bool,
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
/// El salto de línea final (presente o ausente) no cuenta como diferencia.
fn eol_equal(a: &[u8], b: &[u8]) -> bool {
    EolIter {
        b: trim_final_nl(a),
        i: 0,
    }
    .eq(EolIter {
        b: trim_final_nl(b),
        i: 0,
    })
}

/// Recorta un único salto de línea final (`\n`, `\r\n` o `\r`).
fn trim_final_nl(b: &[u8]) -> &[u8] {
    match b.split_last() {
        Some((b'\n', rest)) => match rest.split_last() {
            Some((b'\r', rest2)) => rest2,
            _ => rest,
        },
        Some((b'\r', rest)) => rest,
        _ => b,
    }
}

/// Clasifica dos contenidos de texto ya cargados en memoria aplicando las
/// exclusiones de cada lado (un literal por línea). Devuelve `None` si ambos
/// lados deben ocultarse (solo cambiaron textos excluidos), o `Some((Status, is_text))`
/// indicando si hay diferencia real, solo EOL, o es binario.
pub fn classify_texts(
    a: &[u8],
    b: &[u8],
    excl_l: &HashSet<String>,
    excl_r: &HashSet<String>,
) -> Option<(Status, bool)> {
    let is_text_a = looks_text(a);
    let is_text_b = looks_text(b);
    if !is_text_a || !is_text_b {
        // Binario: no aplicar exclusiones
        return Some((
            if a == b {
                Status::Same
            } else {
                Status::Different
            },
            false,
        ));
    }
    let a_str = String::from_utf8_lossy(a);
    let b_str = String::from_utf8_lossy(b);

    // Aplicar exclusiones: reemplazar cada literal excluido por ""
    let a_clean = excl_l
        .iter()
        .fold(a_str.into_owned(), |acc, s| acc.replace(s, ""));
    let b_clean = excl_r
        .iter()
        .fold(b_str.into_owned(), |acc, s| acc.replace(s, ""));

    if a_clean == b_clean {
        // Después de exclusiones son iguales: iguales (el llamador verifica EOL)
        return Some((Status::Same, true));
    }

    // Restaurar para comparar saltos de línea
    let a_orig = String::from_utf8_lossy(a);
    let b_orig = String::from_utf8_lossy(b);

    // ¿Solo cambian los saltos de línea?
    if eol_equal(a_orig.as_bytes(), b_orig.as_bytes()) {
        return Some((Status::EolOnly, true));
    }

    Some((Status::Different, true))
}

/// Lectura en streaming con los saltos de línea normalizados, para comparar
/// archivos grandes sin cargarlos enteros en memoria.
struct EolStream {
    r: BufReader<File>,
    pos: usize,
    len: usize,
    cr: bool,
    /// Último byte normalizado aún no emitido (para ignorar el salto final).
    prev: Option<u8>,
    done: bool,
}

impl EolStream {
    fn new(f: File) -> Self {
        Self {
            r: BufReader::new(f),
            pos: 0,
            len: 0,
            cr: false,
            prev: None,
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

    /// Lee el siguiente byte normalizando `\r\n` y `\r` sueltos a `\n`.
    /// Devuelve `None` al agotar la entrada.
    fn read_normalized(&mut self) -> Option<u8> {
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
            // Un solo `\n` por `\r\n` o `\r` suelto.
            return self.read_normalized();
        }
        Some(c)
    }
}

impl Iterator for EolStream {
    type Item = u8;
    fn next(&mut self) -> Option<u8> {
        loop {
            match self.read_normalized() {
                Some(c) => {
                    // Retrasa un byte para poder descartar el salto final.
                    if let Some(p) = self.prev.take() {
                        self.prev = Some(c);
                        return Some(p);
                    }
                    self.prev = Some(c);
                }
                None => {
                    // Al agotar: el último byte se emite salvo si es el salto final.
                    return self.prev.take().filter(|&p| p != b'\n');
                }
            }
        }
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
    classify_local_with_exclusions(pa, pb, m1, m2, meta_check, &[], &[]).0
}

/// Clasifica dos archivos locales aplicando posibles exclusiones por diferencias.
/// Devuelve (status, excluded) donde excluded indica si el archivo fue excluido.
fn classify_local_with_exclusions(
    pa: &Path,
    pb: &Path,
    m1: &Meta,
    m2: &Meta,
    meta_check: bool,
    diff_exclusions_l: &[DiffExclusion],
    diff_exclusions_r: &[DiffExclusion],
) -> (Status, bool) {
    let max = m1.size.max(m2.size);

    // Camino rápido para tamaños pequeños: una sola lectura de cada archivo.
    if max <= LOCAL_READ {
        if let (Ok(x), Ok(y)) = (std::fs::read(pa), std::fs::read(pb)) {
            if x == y {
                return (
                    if meta_check && local_meta_differs(m1, m2) {
                        Status::MetaOnly
                    } else {
                        Status::Same
                    },
                    false,
                );
            }
            // Aunque el tamaño difiera (CRLF vs LF), puede ser el mismo texto.
            if looks_text(&x) && looks_text(&y) && eol_equal(&x, &y) {
                return (Status::EolOnly, false);
            }
            // Verificar exclusiones por diferencias
            let excluded = if diff_exclusions_l.is_empty() && diff_exclusions_r.is_empty() {
                false
            } else {
                should_exclude_file(&x, &y, diff_exclusions_l, diff_exclusions_r)
            };
            return (Status::Different, excluded);
        }
    }

    // Archivos grandes: igualdad por streaming.
    if m1.size == m2.size && files_equal(pa, pb) {
        return (
            if meta_check && local_meta_differs(m1, m2) {
                Status::MetaOnly
            } else {
                Status::Same
            },
            false,
        );
    }

    // El tamaño difiere o el contenido no es idéntico: ¿solo cambian los saltos
    // de línea? Comparación normalizada en streaming (sin cargar los archivos).
    if max <= EOL_MAX && files_eol_equal(pa, pb) {
        return (Status::EolOnly, false);
    }
    (Status::Different, false)
}

/// Clasifica dos archivos usando sus orígenes (`Fs`), reutilizando los bytes ya
/// leídos para comparar y para evaluar las exclusiones por diferencias.
///
/// En particular, evita volver a descargar por red un archivo distinto solo
/// para comprobar si sus cambios están excluidos.
#[allow(clippy::too_many_arguments)]
fn classify_remote_with_exclusions(
    left: &mut dyn Fs,
    right: &mut dyn Fs,
    rel: &Path,
    m1: &Meta,
    m2: &Meta,
    meta_check: bool,
    diff_exclusions_l: &[DiffExclusion],
    diff_exclusions_r: &[DiffExclusion],
) -> (Status, bool) {
    let has_exclusions = !diff_exclusions_l.is_empty() || !diff_exclusions_r.is_empty();

    if m1.size != m2.size {
        // Si los tamaños difieren ya hay diferencia. Solo se lee el contenido
        // cuando hay reglas de exclusión que dependan de él.
        let max = m1.size.max(m2.size);
        let excluded = if has_exclusions && max <= DEEP_MAX {
            match (left.read(rel, DEEP_MAX), right.read(rel, DEEP_MAX)) {
                (Ok(l), Ok(r)) => {
                    should_exclude_file(&l, &r, diff_exclusions_l, diff_exclusions_r)
                }
                _ => false,
            }
        } else {
            false
        };
        return (Status::Different, excluded);
    }

    match (left.read(rel, DEEP_MAX), right.read(rel, DEEP_MAX)) {
        (Ok(l), Ok(r)) if l == r => {
            let status = if meta_check && meta_differs(&*left, &*right, m1, m2) {
                Status::MetaOnly
            } else {
                Status::Same
            };
            (status, false)
        }
        (Ok(l), Ok(r)) => {
            let status = if looks_text(&l) && looks_text(&r) && eol_equal(&l, &r) {
                Status::EolOnly
            } else {
                Status::Different
            };
            let excluded = if status == Status::Different && has_exclusions {
                should_exclude_file(&l, &r, diff_exclusions_l, diff_exclusions_r)
            } else {
                false
            };
            (status, excluded)
        }
        // No se pudo leer: se conserva el comportamiento previo.
        _ => (Status::Same, false),
    }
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
#[allow(clippy::too_many_arguments)]
pub fn compare(
    left: &mut dyn Fs,
    right: &mut dyn Fs,
    deep: bool,
    meta_check: bool,
    _exclusions_l: &HashSet<String>,
    _exclusions_r: &HashSet<String>,
    diff_exclusions_l: &[DiffExclusion],
    diff_exclusions_r: &[DiffExclusion],
    cancel: &AtomicBool,
) -> Result<Vec<Entry>, String> {
    // Lista las dos carpetas en paralelo (cada una en su propio hilo).
    let (a, b) = std::thread::scope(|s| -> Result<(Listing, Listing), String> {
        let ha = s.spawn(|| left.list(cancel));
        let hb = s.spawn(|| right.list(cancel));
        let a = ha
            .join()
            .map_err(|_| crate::i18n::tr("Izquierda: falló el listado").to_string())?
            .map_err(|e| crate::trf!("Izquierda: {e}", e = e))?;
        let b = hb
            .join()
            .map_err(|_| crate::i18n::tr("Derecha: falló el listado").to_string())?
            .map_err(|e| crate::trf!("Derecha: {e}", e = e))?;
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
            text_diff: false,
            pending: false,
            excluded: false,
        });
    }

    // Compara en paralelo el contenido de los archivos locales (lo más costoso).
    // Para aplicar exclusiones por diferencias, leer los archivos y verificar.
    let diff_excl_l = diff_exclusions_l.to_vec();
    let diff_excl_r = diff_exclusions_r.to_vec();
    if !pending.is_empty() {
        let nthreads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .clamp(1, 8)
            .min(pending.len());
        let chunk = pending.len().div_ceil(nthreads);
        let results: Vec<(usize, Status, bool)> = std::thread::scope(|s| {
            let mut handles = Vec::new();
            for part in pending.chunks(chunk) {
                let excl_l = diff_excl_l.clone();
                let excl_r = diff_excl_r.clone();
                handles.push(s.spawn(move || {
                    part.iter()
                        .map(|p| {
                            let (status, excluded) = classify_local_with_exclusions(
                                &p.pa, &p.pb, &p.m1, &p.m2, meta_check, &excl_l, &excl_r,
                            );
                            (p.idx, status, excluded)
                        })
                        .collect::<Vec<_>>()
                }));
            }
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_default())
                .collect()
        });
        for (idx, status, excluded) in results {
            if let Some(e) = out.get_mut(idx) {
                e.status = status;
                e.excluded = excluded;
                // Set text_diff when there's a verified text difference
                e.text_diff = !e.is_dir && matches!(status, Status::Different);
            }
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
    }

    detect_relocations(left, right, &mut out, cancel);

    // Marca las carpetas que contienen diferencias (ignorando las entradas
    // excluidas, que no se muestran en la comparación).
    let mut dirty: HashSet<PathBuf> = HashSet::new();
    for e in &out {
        if !e.excluded && e.status != Status::Same {
            for anc in e.rel.ancestors().skip(1) {
                if anc.as_os_str().is_empty() {
                    break;
                }
                dirty.insert(anc.to_path_buf());
            }
        }
    }
    for e in &mut out {
        e.has_diff = (!e.excluded && e.status != Status::Same) || dirty.contains(&e.rel);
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
#[allow(clippy::too_many_arguments)]
pub fn compare_entry(
    left: &mut dyn Fs,
    right: &mut dyn Fs,
    rel: &Path,
    saved_left: bool,
    deep: bool,
    meta_check: bool,
    exclusions_l: &HashSet<String>,
    exclusions_r: &HashSet<String>,
    diff_exclusions_l: &[DiffExclusion],
    diff_exclusions_r: &[DiffExclusion],
) -> Result<Option<Entry>, String> {
    let cancel = AtomicBool::new(false);
    let parent = rel.parent().unwrap_or_else(|| Path::new(""));
    let name = rel
        .file_name()
        .ok_or_else(|| crate::i18n::tr("ruta de archivo vacía").to_string())?;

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

    let (is_dir, status, excluded) = match (&la, &rb) {
        (None, None) => return Ok(None),
        (Some((d1, _)), None) => (*d1, Status::LeftOnly, false),
        (None, Some((d2, _))) => (*d2, Status::RightOnly, false),
        (Some((d1, m1)), Some((d2, m2))) => {
            let (status, excluded) = if d1 != d2 {
                (Status::Different, false)
            } else if *d1 {
                (Status::Same, false)
            } else if let (Some(pa), Some(pb)) = (left.local_path(rel), right.local_path(rel)) {
                // Para archivos locales, leer y comparar con exclusiones
                match (std::fs::read(&pa), std::fs::read(&pb)) {
                    (Ok(a), Ok(b)) => {
                        // Usar classify_texts con exclusiones
                        let st = match classify_texts(&a, &b, exclusions_l, exclusions_r) {
                            None => Status::Same, // Solo cambian textos excluidos
                            Some((st, _)) => {
                                if st == Status::Same && meta_check && local_meta_differs(m1, m2) {
                                    Status::MetaOnly
                                } else {
                                    st
                                }
                            }
                        };
                        // Verificar exclusiones por diferencias para archivos diferentes
                        let excluded = if st != Status::Different {
                            false
                        } else {
                            should_exclude_file(&a, &b, diff_exclusions_l, diff_exclusions_r)
                        };
                        (st, excluded)
                    }
                    _ => {
                        // Fallback: no se puede leer, asumir diferente y no excluido
                        let st = classify_local(&pa, &pb, m1, m2, meta_check);
                        (st, false)
                    }
                }
            } else {
                (
                    classify_file(left, right, rel, m1, m2, deep, meta_check),
                    false,
                )
            };
            (*d1, status, excluded)
        }
    };

    Ok(Some(Entry {
        rel: rel.to_path_buf(),
        is_dir,
        depth: rel.components().count().saturating_sub(1),
        left: la.map(|(_, meta)| meta),
        right: rb.map(|(_, meta)| meta),
        status,
        has_diff: status != Status::Same && !excluded,
        relocation: None,
        text_diff: !is_dir && matches!(status, Status::Different) && !excluded,
        pending: false,
        excluded,
    }))
}

/// Ordena las entradas como un explorador de archivos: en cada nivel las
/// carpetas van antes que los archivos y, dentro de cada grupo, por nombre sin
/// distinguir mayúsculas. Así un archivo oculto (p. ej. «.gitignore») no
/// adelanta a las carpetas y los hijos siguen inmediatamente a su carpeta
/// (orden de árbol que espera la tabla de comparación).
pub(crate) fn sort_entries_like_explorer(out: &mut [Entry]) {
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

/// Convierte bytes en texto para el visor de diferencias y devuelve la
/// codificación detectada.
///
/// Los archivos no UTF-8 se decodifican con UTF-16 (si tienen BOM), Windows-1252
/// o Latin-1, de modo que dos bytes distintos nunca se confundan al comparar.
pub fn decode_encoded(bytes: Vec<u8>) -> Result<(String, crate::analysis::Encoding), String> {
    let encoding = crate::analysis::Encoding::detect(&bytes);
    let utf16 = matches!(
        encoding,
        crate::analysis::Encoding::Utf16Le | crate::analysis::Encoding::Utf16Be
    );
    if !utf16 && bytes.iter().take(8000).any(|&b| b == 0) {
        return Err(
            crate::i18n::tr("Archivo binario: no hay vista de texto. Puedes copiarlo completo de un lado a otro.")
                .into(),
        );
    }
    Ok((encoding.decode(&bytes), encoding))
}

/// Convierte bytes en texto para el visor de diferencias.
///
/// Devuelve `(texto, es_utf8_valido)`. Si no es UTF-8 se puede ver y editar
/// conservando su codificación original al guardar.
#[allow(dead_code)]
pub fn decode(bytes: Vec<u8>) -> Result<(String, bool), String> {
    let (text, encoding) = decode_encoded(bytes)?;
    Ok((text, encoding.is_utf8()))
}

fn matches_block(block: &str, exclusions: &[DiffExclusion]) -> bool {
    if exclusions.is_empty() {
        return false;
    }
    for excl in exclusions {
        match excl.kind {
            ExclusionKind::Literal => {
                if block.contains(&excl.pattern) {
                    return true;
                }
            }
            ExclusionKind::Regex => {
                if let Ok(re) = Regex::new(&excl.pattern) {
                    if re.is_match(block) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

pub fn should_exclude_file(
    a: &[u8],
    b: &[u8],
    excl_l: &[DiffExclusion],
    excl_r: &[DiffExclusion],
) -> bool {
    if excl_l.is_empty() && excl_r.is_empty() {
        return false;
    }
    if !looks_text(a) || !looks_text(b) {
        return false;
    }

    let a_str = String::from_utf8_lossy(a);
    let b_str = String::from_utf8_lossy(b);
    let lines_l: Vec<&str> = a_str.lines().collect();
    let lines_r: Vec<&str> = b_str.lines().collect();

    // Use capture_diff_slices to get line-based changes
    for op in similar::capture_diff_slices(similar::Algorithm::Patience, &lines_l, &lines_r) {
        match op {
            similar::DiffOp::Insert {
                old_index: _,
                new_index,
                new_len,
            } => {
                // Insertions on right side only - ALL lines must match right exclusions
                // If right exclusions is empty, just accept (no right-side filter to apply)
                if excl_r.is_empty() {
                    // No right exclusions configured - no filter means accept the change
                    continue;
                }
                for i in 0..new_len {
                    if !matches_block(lines_r[new_index + i], excl_r) {
                        return false;
                    }
                }
            }
            similar::DiffOp::Delete {
                old_index,
                old_len,
                new_index: _,
            } => {
                // Deletions on left side only - ALL lines must match left exclusions
                // If left exclusions is empty, just accept (no left-side filter to apply)
                if excl_l.is_empty() {
                    // No left exclusions configured - no filter means accept the change
                    continue;
                }
                for i in 0..old_len {
                    if !matches_block(lines_l[old_index + i], excl_l) {
                        return false;
                    }
                }
            }
            similar::DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                // Replace: changes in both sides
                // ALL lines on LEFT that are being replaced must match left exclusions (if any)
                // ALL lines on RIGHT that are being added must match right exclusions (if any)
                if !excl_l.is_empty() {
                    for i in 0..old_len {
                        if !matches_block(lines_l[old_index + i], excl_l) {
                            return false;
                        }
                    }
                }
                if !excl_r.is_empty() {
                    for i in 0..new_len {
                        if !matches_block(lines_r[new_index + i], excl_r) {
                            return false;
                        }
                    }
                }
            }
            similar::DiffOp::Equal { .. } => {}
        }
    }
    true
}

/// Prioridades dinámicas para la verificación progresiva.
///
/// La interfaz puede pedir que una carpeta se compare antes que el resto
/// (por ejemplo, al desplegarla mientras el escaneo sigue en curso). Los
/// trabajadores paralelos consumen estas prioridades sin bloquear la interfaz.
#[derive(Default)]
struct PriorityState {
    dirs: std::sync::Arc<Vec<PathBuf>>,
    epoch: u64,
}

/// Prioridades dinámicas de la verificación progresiva.
///
/// La interfaz puede pedir que una carpeta se compare antes que el resto
/// (por ejemplo, al desplegarla mientras el escaneo sigue en curso). Los
/// trabajadores paralelos consumen estas prioridades sin bloquear la interfaz.
#[derive(Default)]
pub struct ScanPriority {
    state: Mutex<PriorityState>,
}

impl ScanPriority {
    pub fn new() -> Self {
        Self::default()
    }

    /// Marca una carpeta (o un archivo) como prioritaria. Las rutas relativas
    /// bajo ella se verificarán antes que las pendientes normales.
    pub fn prioritize_folder(&self, rel: &Path) {
        if rel.as_os_str().is_empty() {
            return;
        }
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.dirs.iter().any(|p| p == rel) {
            let mut dirs = (*st.dirs).clone();
            dirs.push(rel.to_path_buf());
            st.dirs = std::sync::Arc::new(dirs);
            st.epoch = st.epoch.wrapping_add(1);
        }
    }

    /// Instantánea barata (comparte el `Arc`) de las prioridades y su versión.
    fn snapshot(&self) -> (u64, std::sync::Arc<Vec<PathBuf>>) {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        (st.epoch, std::sync::Arc::clone(&st.dirs))
    }
}

struct LocalTask {
    idx: usize,
    rel: PathBuf,
    pa: PathBuf,
    pb: PathBuf,
    m1: Meta,
    m2: Meta,
}

struct RemoteTask {
    idx: usize,
    rel: PathBuf,
    m1: Meta,
    m2: Meta,
}

trait PendingRel {
    fn rel(&self) -> &Path;
}

impl PendingRel for LocalTask {
    fn rel(&self) -> &Path {
        &self.rel
    }
}

impl PendingRel for RemoteTask {
    fn rel(&self) -> &Path {
        &self.rel
    }
}

/// Cola de trabajo compartida por los hilos de verificación.
///
/// Cuando cambia la versión de prioridades, las tareas bajo las carpetas
/// abiertas se adelantan una sola vez (no en cada extracción), manteniendo el
/// coste total lineal.
struct TaskQueue<T> {
    tasks: Vec<Option<T>>,
    order: VecDeque<usize>,
    applied_epoch: u64,
}

impl<T: PendingRel> TaskQueue<T> {
    fn new(tasks: Vec<T>) -> Self {
        let order = (0..tasks.len()).collect();
        Self {
            tasks: tasks.into_iter().map(Some).collect(),
            order,
            applied_epoch: 0,
        }
    }

    fn pop(&mut self, priorities: &[PathBuf], epoch: u64) -> Option<T> {
        if epoch > self.applied_epoch {
            self.applied_epoch = epoch;
            if !priorities.is_empty() && !self.order.is_empty() {
                let mut urgent = VecDeque::new();
                let mut rest = VecDeque::new();
                while let Some(i) = self.order.pop_front() {
                    let matches = self.tasks.get(i).and_then(|t| t.as_ref()).is_some_and(|t| {
                        let rel = t.rel();
                        priorities.iter().any(|p| rel == p || rel.starts_with(p))
                    });
                    if matches {
                        urgent.push_back(i);
                    } else {
                        rest.push_back(i);
                    }
                }
                urgent.extend(rest);
                self.order = urgent;
            }
        }
        while let Some(i) = self.order.pop_front() {
            if let Some(task) = self.tasks.get_mut(i).and_then(Option::take) {
                return Some(task);
            }
        }
        None
    }
}

type LocalQueue = TaskQueue<LocalTask>;
type RemoteQueue = TaskQueue<RemoteTask>;

/// Aplica un resultado de verificación a una fila y devuelve la entrada
/// actualizada para notificar a la interfaz.
fn apply_verified(
    out: &mut [Entry],
    idx: usize,
    status: Status,
    excluded: bool,
) -> Option<Entry> {
    let entry = out.get_mut(idx)?;
    entry.status = status;
    entry.has_diff = status != Status::Same && !excluded;
    entry.text_diff = !entry.is_dir && matches!(status, Status::Different) && !excluded;
    entry.pending = false;
    entry.excluded = excluded;
    Some(entry.clone())
}

fn spec_is_network_remote(spec: Option<&Spec>) -> bool {
    matches!(spec, Some(Spec::Sftp(_)) | Some(Spec::Ftp(_)))
}

/// Límites del pool remoto: pocas conexiones reutilizadas para no saturar al
/// servidor ni multiplicar el consumo de memoria de archivos grandes.
const REMOTE_WORKERS_SINGLE_SIDE: usize = 4;
const REMOTE_WORKERS_TWO_SIDES: usize = 2;
const REMOTE_WORKERS_FTP: usize = 2;
const REMOTE_BYTES_PER_WORKER: u64 = 512 * 1024;
const REMOTE_LARGE_FILE: u64 = 16 * 1024 * 1024;
const REMOTE_HUGE_FILE: u64 = 48 * 1024 * 1024;

/// Calcula cuántos lectores remotos simultáneos merecen la pena.
///
/// Es deliberadamente conservador:
/// - FTP y escaneos remoto+remoto usan como máximo 2 conexiones por lado
///   (2–4 conexiones totales).
/// - Un solo lado SFTP puede usar hasta 4 si hay suficientes archivos y bytes.
/// - Archivos grandes reducen la concurrencia para acotar la memoria usada.
fn plan_remote_workers(
    network_sides: usize,
    any_ftp: bool,
    heavy_tasks: usize,
    network_bytes: u64,
    max_file: u64,
) -> usize {
    if network_sides == 0 || heavy_tasks < 2 {
        return 1;
    }
    let max_proto = if any_ftp {
        REMOTE_WORKERS_FTP
    } else if network_sides >= 2 {
        REMOTE_WORKERS_TWO_SIDES
    } else {
        REMOTE_WORKERS_SINGLE_SIDE
    };
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, 8);
    let by_bytes = network_bytes
        .div_ceil(REMOTE_BYTES_PER_WORKER)
        .max(1)
        .min(usize::MAX as u64) as usize;
    let mem_cap = if max_file >= REMOTE_HUGE_FILE {
        1
    } else if max_file >= REMOTE_LARGE_FILE {
        2
    } else {
        max_proto
    };
    heavy_tasks
        .min(max_proto)
        .min(cpus)
        .min(by_bytes)
        .min(mem_cap)
        .max(1)
}

#[allow(clippy::too_many_arguments)]
fn remote_worker_loop(
    left: &mut dyn Fs,
    right: &mut dyn Fs,
    queue: &Mutex<RemoteQueue>,
    priority: &ScanPriority,
    cancel: &AtomicBool,
    meta_check: bool,
    diff_exclusions_l: &[DiffExclusion],
    diff_exclusions_r: &[DiffExclusion],
    res_tx: &Sender<(usize, Status, bool)>,
) {
    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let (epoch, dirs) = priority.snapshot();
        let task = {
            let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
            q.pop(&dirs, epoch)
        };
        let Some(task) = task else {
            break;
        };
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let (status, excluded) = classify_remote_with_exclusions(
            left,
            right,
            &task.rel,
            &task.m1,
            &task.m2,
            meta_check,
            diff_exclusions_l,
            diff_exclusions_r,
        );
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if res_tx.send((task.idx, status, excluded)).is_err() {
            break;
        }
    }
}

/// Verificación secuencial para orígenes Git o cuando el trabajo remoto es
/// demasiado pequeño para amortizar conexiones adicionales.
#[allow(clippy::too_many_arguments)]
fn run_remote_sequential(
    left: &mut dyn Fs,
    right: &mut dyn Fs,
    out: &mut [Entry],
    remote_indices: &mut VecDeque<usize>,
    meta_check: bool,
    diff_exclusions_l: &[DiffExclusion],
    diff_exclusions_r: &[DiffExclusion],
    cancel: &AtomicBool,
    priority: &ScanPriority,
    tx: &Sender<ScanMsg>,
) -> Result<(), String> {
    let mut applied_epoch = 0u64;
    while let Some(idx) = {
        let (epoch, dirs) = priority.snapshot();
        if epoch > applied_epoch {
            applied_epoch = epoch;
            if !dirs.is_empty() {
                let mut urgent = VecDeque::new();
                let mut rest = VecDeque::new();
                while let Some(i) = remote_indices.pop_front() {
                    let rel = &out[i].rel;
                    if dirs.iter().any(|p| rel == p || rel.starts_with(p)) {
                        urgent.push_back(i);
                    } else {
                        rest.push_back(i);
                    }
                }
                urgent.extend(rest);
                *remote_indices = urgent;
            }
        }
        remote_indices.pop_front()
    } {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        let Some(entry) = out.get(idx).cloned() else {
            continue;
        };
        let (Some(m1), Some(m2)) = (entry.left.as_ref(), entry.right.as_ref()) else {
            continue;
        };
        let (status, excluded) = classify_remote_with_exclusions(
            left,
            right,
            &entry.rel,
            m1,
            m2,
            meta_check,
            diff_exclusions_l,
            diff_exclusions_r,
        );
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        if let Some(updated) = apply_verified(out, idx, status, excluded) {
            let _ = tx.send(ScanMsg::Verified { idx, entry: updated });
        }
    }
    Ok(())
}

/// Verificación remota en paralelo usando la conexión ya abierta como primer
/// trabajador y abriendo solo las conexiones adicionales necesarias.
#[allow(clippy::too_many_arguments)]
fn run_remote_pool(
    left: &mut dyn Fs,
    right: &mut dyn Fs,
    spec_l: &Spec,
    spec_r: &Spec,
    out: &mut [Entry],
    tasks: Vec<RemoteTask>,
    workers: usize,
    meta_check: bool,
    diff_exclusions_l: &[DiffExclusion],
    diff_exclusions_r: &[DiffExclusion],
    cancel: &AtomicBool,
    priority: &ScanPriority,
    tx: &Sender<ScanMsg>,
) -> Result<(), String> {
    let total = tasks.len();
    let queue = Mutex::new(RemoteQueue::new(tasks));
    let (res_tx, res_rx) = channel::<(usize, Status, bool)>();
    let mut cancelled = false;
    let workers = workers.max(1);
    std::thread::scope(|s| {
        let queue = &queue;
        let res_tx0 = res_tx.clone();
        let left_ref: &mut dyn Fs = &mut *left;
        let right_ref: &mut dyn Fs = &mut *right;
        s.spawn(move || {
            remote_worker_loop(
                left_ref,
                right_ref,
                queue,
                priority,
                cancel,
                meta_check,
                diff_exclusions_l,
                diff_exclusions_r,
                &res_tx0,
            );
        });
        for _ in 1..workers {
            let res_tx = res_tx.clone();
            s.spawn(move || {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                // Si el servidor no permite otra sesión, este trabajador se
                // retira y el primero sigue encargándose de toda la cola.
                let Ok(mut l) = crate::remote::connect(spec_l) else {
                    return;
                };
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(mut r) = crate::remote::connect(spec_r) else {
                    return;
                };
                remote_worker_loop(
                    &mut *l,
                    &mut *r,
                    queue,
                    priority,
                    cancel,
                    meta_check,
                    diff_exclusions_l,
                    diff_exclusions_r,
                    &res_tx,
                );
            });
        }
        drop(res_tx);
        let mut received = 0usize;
        while received < total {
            if cancel.load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            match res_rx.recv_timeout(Duration::from_millis(25)) {
                Ok((idx, status, excluded)) => {
                    received += 1;
                    if let Some(updated) = apply_verified(out, idx, status, excluded) {
                        if tx.send(ScanMsg::Verified { idx, entry: updated }).is_err() {
                            cancelled = true;
                            break;
                        }
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    if cancelled || cancel.load(Ordering::Relaxed) {
        return Err(CANCELLED.into());
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn compare_with_progressive_inner(
    left: &mut dyn Fs,
    right: &mut dyn Fs,
    spec_l: Option<&Spec>,
    spec_r: Option<&Spec>,
    deep: bool,
    meta_check: bool,
    exclusions_l: &HashSet<String>,
    exclusions_r: &HashSet<String>,
    diff_exclusions_l: &[DiffExclusion],
    diff_exclusions_r: &[DiffExclusion],
    cancel: &AtomicBool,
    priority: &ScanPriority,
    tx: Sender<ScanMsg>,
) -> Result<Vec<Entry>, String> {
    // Siempre usar el comportamiento progresivo (listar inmediatamente y verificar después),
    // tanto para carpetas locales como remotas.
    let is_progressive = true;

    // Listar las dos carpetas en paralelo
    let (a, b) = std::thread::scope(|s| -> Result<(Listing, Listing), String> {
        let ha = s.spawn(|| left.list(cancel));
        let hb = s.spawn(|| right.list(cancel));
        let a = ha
            .join()
            .map_err(|_| crate::i18n::tr("Izquierda: falló el listado").to_string())?
            .map_err(|e| crate::trf!("Izquierda: {e}", e = e))?;
        let b = hb
            .join()
            .map_err(|_| crate::i18n::tr("Derecha: falló el listado").to_string())?
            .map_err(|e| crate::trf!("Derecha: {e}", e = e))?;
        Ok((a, b))
    })?;

    let keys: BTreeSet<&PathBuf> = a.keys().chain(b.keys()).collect();

    // Construir entradas iniciales
    let mut out: Vec<Entry> = Vec::with_capacity(keys.len());
    let mut pending_indices: Vec<usize> = Vec::new();

    for k in keys {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        let (la, rb) = (a.get(k), b.get(k));
        let is_dir = la.or(rb).map(|x| x.0).unwrap_or(false);
        let status = match (la, rb) {
            (Some(_), None) => Status::LeftOnly,
            (None, Some(_)) => Status::RightOnly,
            (Some((d1, _m1)), Some((d2, _m2))) => {
                if d1 != d2 {
                    Status::Different
                } else if *d1 {
                    Status::Same
                } else {
                    // Para archivos, inicializar como pending (aún no verificado)
                    pending_indices.push(out.len());
                    Status::Same
                }
            }
            _ => continue,
        };

        let text_diff = if is_progressive {
            false // No verificado aún
        } else {
            !is_dir && matches!(status, Status::Different)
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
            text_diff,
            pending: is_progressive && !is_dir,
            excluded: false,
        });
    }

    // En modo progresivo: enviar el listado inmediatamente y verificar el
    // contenido en segundo plano. Los archivos locales se comparan en varios
    // hilos; los remotos usan un pool acotado de conexiones (reutilizando la
    // ya abierta) o la conexión única si el trabajo es pequeño, respetando
    // siempre las prioridades pedidas desde la interfaz.
    if is_progressive {
        // Enviar el listado inicial
        let _ = tx.send(ScanMsg::Listed(out.clone()));

        let mut local_tasks: Vec<LocalTask> = Vec::new();
        let mut remote_indices: VecDeque<usize> = VecDeque::new();
        for idx in pending_indices {
            let entry = &out[idx];
            if let (Some(pa), Some(pb)) = (
                left.local_path(&entry.rel),
                right.local_path(&entry.rel),
            ) {
                if let (Some(m1), Some(m2)) = (&entry.left, &entry.right) {
                    local_tasks.push(LocalTask {
                        idx,
                        rel: entry.rel.clone(),
                        pa,
                        pb,
                        m1: m1.clone(),
                        m2: m2.clone(),
                    });
                    continue;
                }
            }
            remote_indices.push_back(idx);
        }

        // ── Archivos locales: grupo de trabajadores paralelos ──
        if !local_tasks.is_empty() {
            let total = local_tasks.len();
            let nthreads = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
                .clamp(1, 8)
                .min(total);
            let queue = Mutex::new(LocalQueue::new(local_tasks));
            let (res_tx, res_rx) = channel::<(usize, Status, bool)>();
            let mut cancelled = false;
            std::thread::scope(|s| {
                for _ in 0..nthreads {
                    let res_tx = res_tx.clone();
                    let queue = &queue;
                    s.spawn(move || loop {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let (epoch, dirs) = priority.snapshot();
                        let task = {
                            let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
                            q.pop(&dirs, epoch)
                        };
                        let Some(task) = task else {
                            break;
                        };
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let (status, excluded) = classify_local_with_exclusions(
                            &task.pa,
                            &task.pb,
                            &task.m1,
                            &task.m2,
                            meta_check,
                            diff_exclusions_l,
                            diff_exclusions_r,
                        );
                        if res_tx.send((task.idx, status, excluded)).is_err() {
                            break;
                        }
                    });
                }
                drop(res_tx);
                let mut received = 0usize;
                while received < total {
                    if cancel.load(Ordering::Relaxed) {
                        cancelled = true;
                        break;
                    }
                    match res_rx.recv_timeout(Duration::from_millis(25)) {
                        Ok((idx, status, excluded)) => {
                            received += 1;
                            if let Some(updated) = apply_verified(&mut out, idx, status, excluded) {
                                let _ = tx.send(ScanMsg::Verified { idx, entry: updated });
                            }
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            });
            if cancelled || cancel.load(Ordering::Relaxed) {
                return Err(CANCELLED.into());
            }
        }

        // ── Archivos remotos (o de ramas git) ──
        if !remote_indices.is_empty() {
            let network_sides = usize::from(spec_is_network_remote(spec_l))
                + usize::from(spec_is_network_remote(spec_r));
            let any_ftp = matches!(spec_l, Some(Spec::Ftp(_)))
                || matches!(spec_r, Some(Spec::Ftp(_)));
            let has_diff_exclusions =
                !diff_exclusions_l.is_empty() || !diff_exclusions_r.is_empty();
            let mut heavy_tasks = 0usize;
            let mut network_bytes = 0u64;
            let mut max_file = 0u64;
            for &idx in &remote_indices {
                let Some(entry) = out.get(idx) else {
                    continue;
                };
                let (Some(m1), Some(m2)) = (entry.left.as_ref(), entry.right.as_ref()) else {
                    continue;
                };
                let max = m1.size.max(m2.size);
                // Solo hay descarga si los tamaños coinciden (comparación de
                // contenido) o si hay exclusiones que necesiten leer ambos.
                let will_read = m1.size == m2.size || (has_diff_exclusions && max <= DEEP_MAX);
                if will_read {
                    heavy_tasks += 1;
                    network_bytes = network_bytes
                        .saturating_add(max.saturating_mul(network_sides as u64));
                    max_file = max_file.max(max);
                }
            }
            let workers = if spec_l.is_some() && spec_r.is_some() {
                plan_remote_workers(network_sides, any_ftp, heavy_tasks, network_bytes, max_file)
            } else {
                1
            };
            let use_pool = workers >= 2 && spec_l.is_some() && spec_r.is_some();
            if use_pool {
                let tasks: Vec<RemoteTask> = remote_indices
                    .iter()
                    .filter_map(|&idx| {
                        let entry = out.get(idx)?;
                        let m1 = entry.left.as_ref()?.clone();
                        let m2 = entry.right.as_ref()?.clone();
                        Some(RemoteTask {
                            idx,
                            rel: entry.rel.clone(),
                            m1,
                            m2,
                        })
                    })
                    .collect();
                if tasks.len() == remote_indices.len() {
                    run_remote_pool(
                        left,
                        right,
                        spec_l.expect("spec izquierdo"),
                        spec_r.expect("spec derecho"),
                        &mut out,
                        tasks,
                        workers,
                        meta_check,
                        diff_exclusions_l,
                        diff_exclusions_r,
                        cancel,
                        priority,
                        &tx,
                    )?;
                } else {
                    run_remote_sequential(
                        left,
                        right,
                        &mut out,
                        &mut remote_indices,
                        meta_check,
                        diff_exclusions_l,
                        diff_exclusions_r,
                        cancel,
                        priority,
                        &tx,
                    )?;
                }
            } else {
                run_remote_sequential(
                    left,
                    right,
                    &mut out,
                    &mut remote_indices,
                    meta_check,
                    diff_exclusions_l,
                    diff_exclusions_r,
                    cancel,
                    priority,
                    &tx,
                )?;
            }
        }

        // Marcar carpetas que contienen diferencias (sin contar las excluidas)
        let mut dirty: HashSet<PathBuf> = HashSet::new();
        for e in &out {
            if !e.excluded && e.status != Status::Same {
                for anc in e.rel.ancestors().skip(1) {
                    if anc.as_os_str().is_empty() {
                        break;
                    }
                    dirty.insert(anc.to_path_buf());
                }
            }
        }
        for e in &mut out {
            e.has_diff = (!e.excluded && e.status != Status::Same) || dirty.contains(&e.rel);
        }

        // No usar detect_relocations para fuentes remotas
        sort_entries_like_explorer(&mut out);

        // Devolver el resultado (el llamador calcula git info y envía Done)
        Ok(out)
    } else {
        // Modo no progresivo (ambos locales): usar comparación directa
        compare(
            &mut *left,
            &mut *right,
            deep,
            meta_check,
            exclusions_l,
            exclusions_r,
            diff_exclusions_l,
            diff_exclusions_r,
            cancel,
        )
    }
}


/// Comparación progresiva con prioridades externas (API compatible).
#[allow(clippy::too_many_arguments)]
pub fn compare_with_progressive_priority(
    left: &mut dyn Fs,
    right: &mut dyn Fs,
    deep: bool,
    meta_check: bool,
    exclusions_l: &HashSet<String>,
    exclusions_r: &HashSet<String>,
    diff_exclusions_l: &[DiffExclusion],
    diff_exclusions_r: &[DiffExclusion],
    cancel: &AtomicBool,
    priority: &ScanPriority,
    tx: Sender<ScanMsg>,
) -> Result<Vec<Entry>, String> {
    compare_with_progressive_inner(
        left,
        right,
        None,
        None,
        deep,
        meta_check,
        exclusions_l,
        exclusions_r,
        diff_exclusions_l,
        diff_exclusions_r,
        cancel,
        priority,
        tx,
    )
}

/// Comparación progresiva con orígenes conocidos.
///
/// Reutiliza las conexiones ya abiertas (`left`/`right`) y abre un pool
/// acotado solo cuando hay trabajo remoto suficiente para amortizarlo.
#[allow(clippy::too_many_arguments)]
pub fn compare_with_progressive_specs(
    left: &mut dyn Fs,
    right: &mut dyn Fs,
    spec_l: &Spec,
    spec_r: &Spec,
    deep: bool,
    meta_check: bool,
    exclusions_l: &HashSet<String>,
    exclusions_r: &HashSet<String>,
    diff_exclusions_l: &[DiffExclusion],
    diff_exclusions_r: &[DiffExclusion],
    cancel: &AtomicBool,
    priority: &ScanPriority,
    tx: Sender<ScanMsg>,
) -> Result<Vec<Entry>, String> {
    compare_with_progressive_inner(
        left,
        right,
        Some(spec_l),
        Some(spec_r),
        deep,
        meta_check,
        exclusions_l,
        exclusions_r,
        diff_exclusions_l,
        diff_exclusions_r,
        cancel,
        priority,
        tx,
    )
}

/// Versión compatible de la comparación progresiva sin prioridades externas.
#[allow(dead_code, clippy::too_many_arguments)]
pub fn compare_with_progressive(
    left: &mut dyn Fs,
    right: &mut dyn Fs,
    deep: bool,
    meta_check: bool,
    exclusions_l: &HashSet<String>,
    exclusions_r: &HashSet<String>,
    diff_exclusions_l: &[DiffExclusion],
    diff_exclusions_r: &[DiffExclusion],
    cancel: &AtomicBool,
    tx: Sender<ScanMsg>,
) -> Result<Vec<Entry>, String> {
    let priority = ScanPriority::new();
    compare_with_progressive_priority(
        left,
        right,
        deep,
        meta_check,
        exclusions_l,
        exclusions_r,
        diff_exclusions_l,
        diff_exclusions_r,
        cancel,
        &priority,
        tx,
    )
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
    fn la_prioridad_adelanta_las_tareas_de_la_carpeta_abierta() {
        let task = |idx: usize, rel: &str| super::LocalTask {
            idx,
            rel: PathBuf::from(rel),
            pa: PathBuf::from(rel),
            pb: PathBuf::from(rel),
            m1: Meta::default(),
            m2: Meta::default(),
        };
        let mut queue = super::LocalQueue::new(vec![
            task(0, "a/uno.txt"),
            task(1, "otra/dos.txt"),
            task(2, "abrir/tres.txt"),
            task(3, "abrir/sub/cuatro.txt"),
        ]);
        let priority = super::ScanPriority::new();
        priority.prioritize_folder(Path::new("abrir"));
        let mut order = Vec::new();
        loop {
            let (epoch, dirs) = priority.snapshot();
            let Some(next) = queue.pop(&dirs, epoch) else {
                break;
            };
            order.push(next.rel);
        }
        assert_eq!(order.len(), 4, "no se debe perder ninguna tarea");
        assert_eq!(
            &order[..2],
            &[PathBuf::from("abrir/tres.txt"), PathBuf::from("abrir/sub/cuatro.txt")],
            "las tareas de la carpeta abierta deben ir primero"
        );
        // Una carpeta con prefijo parecido no debe colarse en la prioridad.
        assert!(order[2..].contains(&PathBuf::from("a/uno.txt")));
        assert!(order[2..].contains(&PathBuf::from("otra/dos.txt")));
    }

    #[test]
    fn la_comparacion_progresiva_paralela_verifica_todos_los_archivos() {
        use crate::remote::{connect, Spec};
        use std::sync::mpsc::channel;

        let left = tempfile::tempdir().expect("izquierda");
        let right = tempfile::tempdir().expect("derecha");
        for i in 0..48 {
            let dir = if i % 2 == 0 { "abrir" } else { "resto" };
            let lp = left.path().join(dir).join(format!("f{i}.txt"));
            let rp = right.path().join(dir).join(format!("f{i}.txt"));
            std::fs::create_dir_all(lp.parent().unwrap()).unwrap();
            std::fs::create_dir_all(rp.parent().unwrap()).unwrap();
            std::fs::write(&lp, format!("contenido {i}\n")).unwrap();
            std::fs::write(
                &rp,
                if i % 3 == 0 {
                    format!("contenido {i} distinto\n")
                } else {
                    format!("contenido {i}\n")
                },
            )
            .unwrap();
        }
        let spec_l = Spec::Local(left.path().to_path_buf());
        let spec_r = Spec::Local(right.path().to_path_buf());
        let (tx, rx) = channel();
        let handle = std::thread::spawn(move || {
            let mut l = connect(&spec_l).expect("izq");
            let mut r = connect(&spec_r).expect("der");
            let priority = super::ScanPriority::new();
            priority.prioritize_folder(Path::new("abrir"));
            super::compare_with_progressive_priority(
                &mut *l,
                &mut *r,
                false,
                false,
                &std::collections::HashSet::new(),
                &std::collections::HashSet::new(),
                &[],
                &[],
                &AtomicBool::new(false),
                &priority,
                tx,
            )
            .expect("comparación")
        });

        let mut listed = 0usize;
        let mut verified = 0usize;
        while let Ok(msg) = rx.recv() {
            match msg {
                super::ScanMsg::Listed(entries) => {
                    listed += 1;
                    assert_eq!(entries.iter().filter(|e| e.pending).count(), 48);
                }
                super::ScanMsg::Verified { entry, .. } => {
                    verified += 1;
                    assert!(!entry.pending);
                }
                super::ScanMsg::Done(_) => {}
                super::ScanMsg::Error(e) => panic!("error inesperado: {e}"),
            }
        }
        let entries = handle.join().expect("hilo de comparación");
        assert_eq!(listed, 1);
        assert_eq!(verified, 48, "cada archivo debe verificarse una vez");
        assert_eq!(entries.len(), 50, "48 archivos y 2 carpetas");
        let different = entries
            .iter()
            .filter(|e| !e.is_dir && e.status == super::Status::Different)
            .count();
        assert_eq!(different, 16, "16 archivos (i múltiplo de 3) son distintos");
        assert!(entries.iter().all(|e| !e.pending));
    }

    #[test]
    fn el_plan_remoto_limita_conexiones_y_memoria() {
        use super::plan_remote_workers;
        let cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .clamp(1, 8);
        // Sin lados de red o con un solo archivo pesado no se abren conexiones.
        assert_eq!(plan_remote_workers(0, false, 100, 100_000_000, 1024), 1);
        assert_eq!(plan_remote_workers(1, false, 1, 100_000_000, 1024), 1);
        // Con poco tráfico no compensa el handshake adicional.
        assert_eq!(plan_remote_workers(1, false, 20, 100 * 1024, 1024), 1);
        // Un archivo enorme reduce la concurrencia para acotar memoria.
        assert_eq!(
            plan_remote_workers(1, false, 20, 100_000_000, 60 * 1024 * 1024),
            1
        );
        // SFTP + SFTP y FTP se mantienen en 2 como máximo por lado.
        assert_eq!(
            plan_remote_workers(2, false, 20, 100_000_000, 1024),
            2.min(cpus)
        );
        assert_eq!(
            plan_remote_workers(1, true, 20, 100_000_000, 1024),
            2.min(cpus)
        );
        // Un solo SFTP puede usar hasta 4, siempre acotado por CPUs y trabajo.
        assert_eq!(
            plan_remote_workers(1, false, 20, 4 * 1024 * 1024, 1024),
            cpus.min(4)
        );
        assert_eq!(
            plan_remote_workers(1, false, 3, 4 * 1024 * 1024, 1024),
            cpus.min(4).min(3)
        );
    }

    struct FsQueCuentaLecturas {
        inner: Box<dyn super::Fs>,
        reads: std::sync::Arc<AtomicUsize>,
    }

    impl super::Fs for FsQueCuentaLecturas {
        fn list(
            &mut self,
            cancel: &AtomicBool,
        ) -> Result<crate::remote::Listing, String> {
            self.inner.list(cancel)
        }
        fn list_dir(
            &mut self,
            rel: &Path,
            cancel: &AtomicBool,
        ) -> Result<Vec<(String, bool)>, String> {
            self.inner.list_dir(rel, cancel)
        }
        fn list_children(
            &mut self,
            rel: &Path,
            cancel: &AtomicBool,
        ) -> Result<Vec<(PathBuf, bool, super::Meta)>, String> {
            self.inner.list_children(rel, cancel)
        }
        fn real_dir(&mut self, rel: &Path) -> Result<String, String> {
            self.inner.real_dir(rel)
        }
        fn read(&mut self, rel: &Path, max: u64) -> Result<Vec<u8>, String> {
            self.reads.fetch_add(1, Ordering::Relaxed);
            self.inner.read(rel, max)
        }
        fn mkdir_all(&mut self, rel: &Path) -> Result<(), String> {
            self.inner.mkdir_all(rel)
        }
        fn write(
            &mut self,
            rel: &Path,
            data: &[u8],
            mtime: Option<std::time::SystemTime>,
        ) -> Result<(), String> {
            self.inner.write(rel, data, mtime)
        }
        fn remove_file(&mut self, rel: &Path) -> Result<(), String> {
            self.inner.remove_file(rel)
        }
        fn remove_dir(&mut self, rel: &Path) -> Result<(), String> {
            self.inner.remove_dir(rel)
        }
        fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String> {
            self.inner.rename(from, to)
        }
        fn local_path(&self, rel: &Path) -> Option<PathBuf> {
            self.inner.local_path(rel)
        }
        fn is_remote(&self) -> bool {
            self.inner.is_remote()
        }
        fn has_real_mtime(&self) -> bool {
            self.inner.has_real_mtime()
        }
        fn mtime_tolerance(&self) -> u64 {
            self.inner.mtime_tolerance()
        }
    }

    #[test]
    fn la_verificacion_remota_no_relee_archivos_distintos() {
        use crate::remote::{connect, Spec};
        let left = tempfile::tempdir().expect("izquierda");
        let right = tempfile::tempdir().expect("derecha");
        std::fs::write(left.path().join("igual.txt"), b"aaaa").unwrap();
        std::fs::write(right.path().join("igual.txt"), b"bbbb").unwrap();
        std::fs::write(left.path().join("distinto.txt"), b"corto").unwrap();
        std::fs::write(right.path().join("distinto.txt"), b"mucho mas largo").unwrap();

        let reads_l = std::sync::Arc::new(AtomicUsize::new(0));
        let reads_r = std::sync::Arc::new(AtomicUsize::new(0));
        let mut l = FsQueCuentaLecturas {
            inner: connect(&Spec::Local(left.path().to_path_buf())).unwrap(),
            reads: reads_l.clone(),
        };
        let mut r = FsQueCuentaLecturas {
            inner: connect(&Spec::Local(right.path().to_path_buf())).unwrap(),
            reads: reads_r.clone(),
        };
        let m = |n: u64| super::Meta {
            size: n,
            ..Default::default()
        };

        let (st, excl) = super::classify_remote_with_exclusions(
            &mut l,
            &mut r,
            Path::new("igual.txt"),
            &m(4),
            &m(4),
            false,
            &[],
            &[],
        );
        assert_eq!(st, Status::Different);
        assert!(!excl);
        assert_eq!(reads_l.load(Ordering::Relaxed), 1, "una lectura izquierda");
        assert_eq!(reads_r.load(Ordering::Relaxed), 1, "una lectura derecha");

        let (st, excl) = super::classify_remote_with_exclusions(
            &mut l,
            &mut r,
            Path::new("distinto.txt"),
            &m(5),
            &m(17),
            false,
            &[],
            &[],
        );
        assert_eq!(st, Status::Different);
        assert!(!excl);
        assert_eq!(
            reads_l.load(Ordering::Relaxed),
            1,
            "no debe leer si el tamaño ya decide la diferencia"
        );
        assert_eq!(reads_r.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn el_pool_remoto_verifica_todas_las_tareas_con_dos_trabajadores() {
        use crate::remote::{connect, Spec};
        use std::sync::mpsc::channel;
        let left = tempfile::tempdir().expect("izquierda");
        let right = tempfile::tempdir().expect("derecha");
        let mut out = Vec::new();
        let mut tasks = Vec::new();
        for i in 0..24 {
            let rel = format!("abrir/f{i}.txt");
            let content_l = format!("contenido {i}\n");
            let content_r = if i % 3 == 0 {
                format!("otro {i}\n")
            } else {
                content_l.clone()
            };
            let lp = left.path().join(&rel);
            let rp = right.path().join(&rel);
            std::fs::create_dir_all(lp.parent().unwrap()).unwrap();
            std::fs::create_dir_all(rp.parent().unwrap()).unwrap();
            std::fs::write(&lp, &content_l).unwrap();
            std::fs::write(&rp, &content_r).unwrap();
            let idx = out.len();
            let meta = super::Meta {
                size: content_l.len() as u64,
                ..Default::default()
            };
            out.push(super::Entry {
                rel: PathBuf::from(&rel),
                is_dir: false,
                depth: 1,
                left: Some(meta.clone()),
                right: Some(meta),
                status: Status::Same,
                has_diff: false,
                relocation: None,
                text_diff: false,
                pending: true,
                excluded: false,
            });
            tasks.push(super::RemoteTask {
                idx,
                rel: PathBuf::from(&rel),
                m1: super::Meta {
                    size: content_l.len() as u64,
                    ..Default::default()
                },
                m2: super::Meta {
                    size: content_r.len() as u64,
                    ..Default::default()
                },
            });
        }
        let spec_l = Spec::Local(left.path().to_path_buf());
        let spec_r = Spec::Local(right.path().to_path_buf());
        let mut l = connect(&spec_l).unwrap();
        let mut r = connect(&spec_r).unwrap();
        let (tx, rx) = channel();
        let cancel = AtomicBool::new(false);
        let priority = super::ScanPriority::new();
        priority.prioritize_folder(Path::new("abrir"));
        super::run_remote_pool(
            &mut *l,
            &mut *r,
            &spec_l,
            &spec_r,
            &mut out,
            tasks,
            2,
            false,
            &[],
            &[],
            &cancel,
            &priority,
            &tx,
        )
        .expect("pool");
        drop(tx);
        let verified: Vec<_> = rx.try_iter().collect();
        assert_eq!(verified.len(), 24);
        assert!(out.iter().all(|e| !e.pending));
        assert_eq!(
            out.iter()
                .filter(|e| e.status == Status::Different)
                .count(),
            8,
            "i múltiplo de 3"
        );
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
        let entries = compare(
            &mut *l,
            &mut *r,
            true,
            false,
            &std::collections::HashSet::new(),
            &std::collections::HashSet::new(),
            &[],
            &[],
            &AtomicBool::new(false),
        )
        .expect("comparar");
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
        // El salto final presente o ausente no cuenta como diferencia.
        assert!(eol_equal(b"a\n", b"a"));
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
        use std::collections::HashSet;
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

        let e = super::compare_entry(
            &mut *fl,
            &mut *fr,
            Path::new("a.txt"),
            true,
            false,
            true,
            &HashSet::new(),
            &HashSet::new(),
            &[],
            &[],
        )
        .unwrap()
        .unwrap();
        assert_eq!(e.status, Status::Same);

        // Cambia solo un archivo: la entrada puntual lo detecta sin reescanear.
        std::fs::write(l.join("a.txt"), b"dos\n").unwrap();
        let e = super::compare_entry(
            &mut *fl,
            &mut *fr,
            Path::new("a.txt"),
            true,
            false,
            true,
            &HashSet::new(),
            &HashSet::new(),
            &[],
            &[],
        )
        .unwrap()
        .unwrap();
        assert_eq!(e.status, Status::Different);

        let e = super::compare_entry(
            &mut *fl,
            &mut *fr,
            Path::new("solo.txt"),
            true,
            false,
            true,
            &HashSet::new(),
            &HashSet::new(),
            &[],
            &[],
        )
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
            text_diff: false,
            pending: false,
            excluded: false,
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

    #[test]
    fn should_exclude_file_sin_diferencias() {
        // No differences - should not be excluded
        assert!(!super::should_exclude_file(
            b"same content",
            b"same content",
            &[],
            &[]
        ));
    }

    #[test]
    fn should_exclude_file_sin_exclusiones() {
        // Has differences but no exclusions configured
        assert!(!super::should_exclude_file(
            b"left content",
            b"right content",
            &[],
            &[]
        ));
    }

    #[test]
    fn should_exclude_file_insertion_literal() {
        // Insertion on right side matches exclusion
        let excl_l: Vec<super::DiffExclusion> = vec![];
        let excl_r: Vec<super::DiffExclusion> = vec![super::DiffExclusion {
            pattern: "new line".to_string(),
            kind: super::ExclusionKind::Literal,
        }];
        assert!(super::should_exclude_file(
            b"old content",
            b"old content\nnew line",
            &excl_l,
            &excl_r
        ));
    }

    #[test]
    fn should_exclude_file_deletion_literal() {
        // Deletion on left side matches exclusion
        let excl_l: Vec<super::DiffExclusion> = vec![super::DiffExclusion {
            pattern: "old line".to_string(),
            kind: super::ExclusionKind::Literal,
        }];
        let excl_r: Vec<super::DiffExclusion> = vec![];
        assert!(super::should_exclude_file(
            b"old line\nother content",
            b"other content",
            &excl_l,
            &excl_r
        ));
    }

    #[test]
    fn should_exclude_file_replacement_literal() {
        // Replacement on both sides matches both exclusions
        let excl_l: Vec<super::DiffExclusion> = vec![super::DiffExclusion {
            pattern: "old".to_string(),
            kind: super::ExclusionKind::Literal,
        }];
        let excl_r: Vec<super::DiffExclusion> = vec![super::DiffExclusion {
            pattern: "new".to_string(),
            kind: super::ExclusionKind::Literal,
        }];
        assert!(super::should_exclude_file(
            b"old content",
            b"new content",
            &excl_l,
            &excl_r
        ));
    }

    #[test]
    fn should_exclude_file_insertion_regex() {
        // Insertion matches regex pattern
        let excl_l: Vec<super::DiffExclusion> = vec![];
        let excl_r: Vec<super::DiffExclusion> = vec![super::DiffExclusion {
            pattern: r"\d{4}-\d{2}-\d{2}".to_string(), // Date pattern YYYY-MM-DD
            kind: super::ExclusionKind::Regex,
        }];
        assert!(super::should_exclude_file(
            b"log entry",
            b"log entry\n2024-01-15 event",
            &excl_l,
            &excl_r
        ));
    }

    #[test]
    fn should_exclude_file_falso_positivo_literal() {
        // Text not in diff should not match - exclusion pattern is in file but not in diff
        // Left side has "secret" but it's part of a line that's not being deleted/replaced
        let excl_l: Vec<super::DiffExclusion> = vec![super::DiffExclusion {
            pattern: "secret".to_string(),
            kind: super::ExclusionKind::Literal,
        }];
        let excl_r: Vec<super::DiffExclusion> = vec![];
        // The difference is "content" vs "different" - "secret" appears in left but not in differing lines
        assert!(!super::should_exclude_file(
            b"line with secret\nline one",
            b"line with secret\nline two",
            &excl_l,
            &excl_r
        ));
    }

    #[test]
    fn should_exclude_file_todos_los_blocks_deben_coincidir() {
        // For exclusion, ALL diff blocks must match their respective criteria
        // Multiple changes - only one matches exclusion, should NOT exclude
        let excl_l: Vec<super::DiffExclusion> = vec![];
        let excl_r: Vec<super::DiffExclusion> = vec![super::DiffExclusion {
            pattern: "change1".to_string(),
            kind: super::ExclusionKind::Literal,
        }];
        // When block has multiple lines, each line must match:
        // - "change1" matches, but "other" doesn't - should NOT exclude
        assert!(!super::should_exclude_file(
            b"base",
            b"base\nchange1\nother",
            &excl_l,
            &excl_r
        ));
    }

    #[test]
    fn excluye_archivo_includes_both_lados() {
        // Binary files should not be excluded
        assert!(!super::should_exclude_file(
            b"\x00\x01\x02\x03", // Binary data
            b"\x00\x01\x02\x03",
            &[],
            &[]
        ));
    }

    #[test]
    fn matches_block_vacio_no_coincide() {
        // Empty exclusions should not match any block
        let excl: Vec<super::DiffExclusion> = vec![];
        assert!(!super::matches_block("any text", &excl));
    }

    #[test]
    fn matches_block_literal_coincide() {
        // Literal matching is case-sensitive
        let excl: Vec<super::DiffExclusion> = vec![super::DiffExclusion {
            pattern: "Error".to_string(), // Match exact case
            kind: super::ExclusionKind::Literal,
        }];
        assert!(super::matches_block("Error: something went wrong", &excl));
    }

    #[test]
    fn matches_block_literal_no_coincide() {
        let excl: Vec<super::DiffExclusion> = vec![super::DiffExclusion {
            pattern: "error".to_string(),
            kind: super::ExclusionKind::Literal,
        }];
        assert!(!super::matches_block("success message", &excl));
    }

    #[test]
    fn matches_block_regex_valido() {
        let excl: Vec<super::DiffExclusion> = vec![super::DiffExclusion {
            pattern: r"ERROR_\d{4}".to_string(),
            kind: super::ExclusionKind::Regex,
        }];
        assert!(super::matches_block("ERROR_1234 occurred", &excl));
        assert!(!super::matches_block("error_1234 occurred", &excl)); // Case sensitive
    }

    #[test]
    fn matches_block_regex_invalido_no_crash() {
        // Invalid regex should not crash, just not match
        let excl: Vec<super::DiffExclusion> = vec![super::DiffExclusion {
            pattern: r"[invalid(regex".to_string(),
            kind: super::ExclusionKind::Regex,
        }];
        assert!(!super::matches_block("any text", &excl));
    }

    #[test]
    fn multiple_criteria_panel_l() {
        // Multiple exclusion criteria in left panel - ANY matches
        let excl_l: Vec<super::DiffExclusion> = vec![
            super::DiffExclusion {
                pattern: "error".to_string(),
                kind: super::ExclusionKind::Literal,
            },
            super::DiffExclusion {
                pattern: "warning".to_string(),
                kind: super::ExclusionKind::Literal,
            },
        ];
        let excl_r: Vec<super::DiffExclusion> = vec![];
        // Deletion of "error message" matches first criterion
        assert!(super::should_exclude_file(
            b"error message\nother",
            b"other",
            &excl_l,
            &excl_r
        ));
    }

    #[test]
    fn exclusion_requiere_ambos_lados_coincidir() {
        // Exclusion works on each side independently: if a side has exclusions
        // and all its changed lines match, the file is excluded (other side can be empty)
        let excl_l: Vec<super::DiffExclusion> = vec![super::DiffExclusion {
            pattern: "old".to_string(),
            kind: super::ExclusionKind::Literal,
        }];
        let excl_r: Vec<super::DiffExclusion> = vec![]; // Empty - no right-side filter
                                                        // With the fix: left-side exclusion matches, so file IS excluded
        assert!(super::should_exclude_file(
            b"old content",
            b"new content",
            &excl_l,
            &excl_r
        ));

        // Both sides must match if both have exclusions
        let excl_r2: Vec<super::DiffExclusion> = vec![super::DiffExclusion {
            pattern: "new".to_string(),
            kind: super::ExclusionKind::Literal,
        }];
        assert!(super::should_exclude_file(
            b"old content",
            b"new content",
            &excl_l,
            &excl_r2
        ));

        // If right exclusions don't match, file should NOT be excluded
        let excl_r3: Vec<super::DiffExclusion> = vec![super::DiffExclusion {
            pattern: "other".to_string(),
            kind: super::ExclusionKind::Literal,
        }];
        assert!(!super::should_exclude_file(
            b"old content",
            b"new content",
            &excl_l,
            &excl_r3
        ));
    }

    #[test]
    fn decodifica_archivos_no_utf8_sin_perder_bytes() {
        let (texto, utf8) = super::decode(b"caf\xe9\n".to_vec()).unwrap();
        assert!(!utf8);
        assert_eq!(texto, "café\n");

        // Dos bytes inválidos distintos deben seguir siendo distintos.
        let (otro, _) = super::decode(b"caf\xe8\n".to_vec()).unwrap();
        assert_ne!(texto, otro);

        // UTF-16 con BOM se muestra como texto con su codificación detectada.
        let (utf16, utf8) = super::decode(vec![0xFF, 0xFE, b'h', 0, b'i', 0]).unwrap();
        assert_eq!(utf16, "hi");
        assert!(!utf8);
    }

    #[test]
    fn clasificacion_con_exclusiones_mantiene_mismo_status() {
        // classify_local_with_exclusions should return Same status for identical files
        let temp_dir = tempfile::tempdir().unwrap();
        let pa = temp_dir.path().join("a.txt");
        let pb = temp_dir.path().join("b.txt");
        std::fs::write(&pa, "test content\n").unwrap();
        std::fs::write(&pb, "test content\n").unwrap();

        let m1 = super::Meta {
            size: 14,
            modified: None,
            mode: None,
        };
        let m2 = super::Meta {
            size: 14,
            modified: None,
            mode: None,
        };

        let (status, excluded) =
            super::classify_local_with_exclusions(&pa, &pb, &m1, &m2, false, &[], &[]);
        assert_eq!(status, super::Status::Same);
        assert!(!excluded);
    }
}
