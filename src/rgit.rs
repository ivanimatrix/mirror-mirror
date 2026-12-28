//! Detección de un repositorio git en una carpeta remota (SFTP o FTP).
//!
//! En un servidor no se puede ejecutar `git`, pero sí leer los archivos de su carpeta
//! `.git`: `HEAD` dice la rama activa, `refs/heads/` y `packed-refs` listan las ramas.
//! No se puede saber qué archivos están modificados ni leer los mensajes de los commits.

use crate::gitinfo::{Branch, GitInfo};
use crate::remote::Fs;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// Máximo de ramas que se listan y de archivos de referencia que se leen.
const MAX_BRANCHES: usize = 200;
const MAX_REF_READS: usize = 60;

fn is_hash(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn read_text(fs: &mut dyn Fs, rel: &str, max: u64) -> Option<String> {
    fs.read(Path::new(rel), max).ok().and_then(|b| String::from_utf8(b).ok())
}

fn short(hash: &str) -> String {
    hash.chars().take(7).collect()
}

/// Busca un repositorio git en la carpeta remota (o en hasta 5 carpetas superiores).
pub fn detect(fs: &mut dyn Fs) -> Option<GitInfo> {
    let mut found: Option<(String, String)> = None; // (prefijo hacia arriba, contenido de HEAD)
    for up in 0..=5 {
        let prefix = "../".repeat(up);
        if let Some(head) = read_text(fs, &format!("{prefix}.git/HEAD"), 4096) {
            let t = head.trim();
            if t.starts_with("ref:") || is_hash(t) {
                found = Some((prefix, head));
                break;
            }
        }
    }
    let (prefix, head_txt) = found?;
    let git = format!("{prefix}.git");

    let head_txt = head_txt.trim().to_string();
    let (head_name, detached) = match head_txt.strip_prefix("ref:") {
        Some(r) => {
            let r = r.trim();
            (r.strip_prefix("refs/heads/").unwrap_or(r).to_string(), false)
        }
        None => (short(&head_txt), true),
    };

    // Ramas: primero las empaquetadas y después las sueltas (que mandan).
    let mut refs: BTreeMap<String, String> = BTreeMap::new();
    if let Some(packed) = read_text(fs, &format!("{git}/packed-refs"), 4 * 1024 * 1024) {
        for line in packed.lines() {
            if line.starts_with('#') || line.starts_with('^') {
                continue;
            }
            if let Some((hash, name)) = line.split_once(' ') {
                if let Some(n) = name.strip_prefix("refs/heads/") {
                    if is_hash(hash) && refs.len() < MAX_BRANCHES {
                        refs.insert(n.to_string(), hash.to_string());
                    }
                }
            }
        }
    }
    let mut reads = 0;
    let mut stack: Vec<(String, usize)> = vec![(String::new(), 0)];
    while let Some((sub, depth)) = stack.pop() {
        let dir = if sub.is_empty() {
            format!("{git}/refs/heads")
        } else {
            format!("{git}/refs/heads/{sub}")
        };
        let Ok(items) = fs.list_dir(Path::new(&dir)) else {
            continue;
        };
        for (name, is_dir) in items {
            let full = if sub.is_empty() { name } else { format!("{sub}/{name}") };
            if is_dir {
                if depth < 4 {
                    stack.push((full, depth + 1));
                }
            } else if refs.len() < MAX_BRANCHES {
                if reads < MAX_REF_READS {
                    reads += 1;
                    match read_text(fs, &format!("{git}/refs/heads/{full}"), 128) {
                        Some(h) if is_hash(h.trim()) => {
                            refs.insert(full, h.trim().to_string());
                        }
                        _ => {
                            refs.entry(full).or_default();
                        }
                    }
                } else {
                    refs.entry(full).or_default();
                }
            }
        }
    }
    if !detached {
        refs.entry(head_name.clone()).or_default();
    }

    let head_hash = if detached { head_txt.clone() } else { refs.get(&head_name).cloned().unwrap_or_default() };
    let head_summary = if is_hash(&head_hash) {
        crate::trf!("{} (leído de la carpeta .git del servidor)", _0 = short(&head_hash))
    } else {
        String::new()
    };
    let branches: Vec<Branch> = refs
        .into_iter()
        .map(|(name, hash)| Branch {
            is_head: !detached && name == head_name,
            summary: if is_hash(&hash) { short(&hash) } else { String::new() },
            ahead_behind: None,
            name,
        })
        .collect();

    Some(GitInfo {
        root: PathBuf::from(crate::trf!("{git} (en el servidor)", git = git)),
        head: head_name,
        head_summary,
        detached,
        branches,
        dirty: HashSet::new(),
        snapshot: None,
        remote: true,
    })
}
