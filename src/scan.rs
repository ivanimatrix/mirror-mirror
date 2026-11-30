use crate::remote::{Fs, CANCELLED};
use std::sync::atomic::{AtomicBool, Ordering};
use std::collections::{BTreeSet, HashSet};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Tamaño máximo para la vista de texto.
pub const MAX_TEXT: u64 = 10 * 1024 * 1024;
/// Tamaño máximo para verificar contenido remoto en la comparación profunda.
const DEEP_MAX: u64 = 64 * 1024 * 1024;
/// Tamaño máximo de archivo para averiguar si solo difiere en saltos de línea.
const EOL_MAX: u64 = 8 * 1024 * 1024;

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

/// Pasa CRLF y CR sueltos a LF, para comparar texto sin importar el estilo de saltos de línea.
fn normalize_eol(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\r' {
            out.push(b'\n');
            if b.get(i + 1) == Some(&b'\n') {
                i += 1;
            }
        } else {
            out.push(b[i]);
        }
        i += 1;
    }
    out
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

/// Estado de un archivo que existe en los dos lados: igual, distinto de contenido,
/// distinto solo en saltos de línea, o igual salvo metadatos.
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
                if looks_text(&x) && looks_text(&y) && normalize_eol(&x) == normalize_eol(&y) {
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
    let a = left.list(cancel).map_err(|e| format!("Izquierda: {e}"))?;
    let b = right.list(cancel).map_err(|e| format!("Derecha: {e}"))?;
    let keys: BTreeSet<&PathBuf> = a.keys().chain(b.keys()).collect();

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
        });
    }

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
    Ok(out)
}

/// Convierte bytes en texto para el visor de diferencias.
///
/// Devuelve `(texto, es_utf8_valido)`. Si no es UTF-8 válido se puede ver
/// (con sustituciones) pero no editar, para no corromper el archivo al guardar.
pub fn decode(bytes: Vec<u8>) -> Result<(String, bool), String> {
    if bytes.iter().take(8000).any(|&b| b == 0) {
        return Err("Archivo binario: no hay vista de texto. Puedes copiarlo completo de un lado a otro.".into());
    }
    match String::from_utf8(bytes) {
        Ok(s) => Ok((s, true)),
        Err(e) => Ok((String::from_utf8_lossy(e.as_bytes()).into_owned(), false)),
    }
}
