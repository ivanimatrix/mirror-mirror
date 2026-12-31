#![allow(unused_imports)]
use crate::*;
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, FontId, Frame, Layout, Margin, Painter, Rect,
    RichText, Rounding, Sense, Stroke, Ui, Visuals,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Instant, SystemTime};

/// Tamaño recursivo (bytes, número de archivos) de una carpeta en un lado,
/// calculado a partir de las entradas ya escaneadas.
pub(crate) fn folder_size(entries: &[Entry], rel: &Path, left: bool) -> (u64, usize) {
    let mut bytes = 0u64;
    let mut files = 0usize;
    for e in entries {
        if e.is_dir || !e.rel.starts_with(rel) {
            continue;
        }
        let m = if left { &e.left } else { &e.right };
        if let Some(m) = m {
            bytes += m.size;
            files += 1;
        }
    }
    (bytes, files)
}
/// Estados que representan una diferencia real de contenido (o de presencia),
/// no solo de metadatos o saltos de línea.
pub(crate) fn is_content_diff_status(status: Status) -> bool {
    matches!(
        status,
        Status::Different | Status::LeftOnly | Status::RightOnly
    )
}
/// Conjunto de rutas que representan diferencias de contenido (o de presencia),
/// incluidas sus carpetas contenedoras. Se omiten los archivos que solo difieren
/// en metadatos (`MetaOnly`), en saltos de línea (`EolOnly`) o que han sido
/// excluidos por las exclusiones por diferencias.
pub(crate) fn content_diff_paths(entries: &[Entry]) -> HashSet<PathBuf> {
    let mut vis: HashSet<PathBuf> = HashSet::new();
    for e in entries {
        if e.excluded || !is_content_diff_status(e.status) {
            continue;
        }
        vis.insert(e.rel.clone());
        for anc in e.rel.ancestors().skip(1) {
            if anc.as_os_str().is_empty() {
                break;
            }
            vis.insert(anc.to_path_buf());
        }
    }
    vis
}
/// Une una carpeta remota con un nombre, usando siempre «/».
pub(crate) fn join_remote(base: &str, name: &str) -> String {
    let b = base.trim();
    if b.is_empty() {
        name.to_string()
    } else if b == "/" {
        format!("/{name}", name = name)
    } else {
        format!("{}/{}", b.trim_end_matches('/'), name)
    }
}
/// Carpeta padre de una ruta remota (para el botón «Subir»).
pub(crate) fn parent_remote(path: &str) -> String {
    let p = path.trim();
    if p.is_empty() || p == "/" {
        return if p.is_empty() {
            String::new()
        } else {
            "/".to_string()
        };
    }
    let p = p.trim_end_matches('/');
    match p.rfind('/') {
        Some(0) => "/".to_string(),
        Some(i) => p[..i].to_string(),
        None => String::new(),
    }
}
/// Lanza en segundo plano el listado de la carpeta actual del explorador.
pub(crate) fn start_browse_list(b: &mut RemoteBrowser, ctx: &egui::Context) {
    if b.host.trim().is_empty() {
        b.loading = false;
        b.error = Some(crate::i18n::tr("Falta el host del servidor").into());
        return;
    }
    let info = b.conn_info(&b.path);
    let spec = if b.kind == SrcKind::Sftp {
        Spec::Sftp(info)
    } else {
        Spec::Ftp(info)
    };
    let (tx, rx) = channel();
    b.rx = Some(rx);
    b.loading = true;
    b.error = None;
    b.selected = None;
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let run = || -> Result<(String, Vec<(String, bool)>), String> {
            let cancel = AtomicBool::new(false);
            let mut fs = remote::connect(&spec)?;
            // Ruta absoluta real: permite subir desde el home hasta la raíz.
            let abs = fs.real_dir(Path::new("")).unwrap_or_default();
            let rows = fs.list_dir(Path::new(""), &cancel)?;
            Ok((abs, rows))
        };
        let _ = tx.send(run());
        ctx.request_repaint();
    });
}
pub(crate) fn copy_one(
    s: &mut dyn Fs,
    d: &mut dyn Fs,
    it: &CopyItem,
    ensured: &mut HashSet<PathBuf>,
) -> Result<(), String> {
    if it.is_dir {
        if ensured.insert(it.rel.clone()) {
            d.mkdir_all(&it.rel)?;
        }
        return Ok(());
    }
    if let Some(parent) = it.rel.parent() {
        if !parent.as_os_str().is_empty() && ensured.insert(parent.to_path_buf()) {
            d.mkdir_all(parent)?;
        }
    }
    let data = s.read(&it.rel, COPY_MAX)?;
    d.write(&it.rel, &data, it.mtime)
}

pub(crate) fn validate_name(name: &str) -> Result<(), String> {
    let n = name.trim();
    if n.is_empty() {
        return Err(crate::i18n::tr("Escribe un nombre").into());
    }
    if n == "." || n == ".." {
        return Err(crate::i18n::tr("Ese nombre no es válido").into());
    }
    if n.contains('/') || n.contains('\\') {
        return Err(crate::i18n::tr("El nombre no puede contener «/» ni «\\»").into());
    }
    if n.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(crate::i18n::tr("El nombre contiene caracteres no válidos").into());
    }
    Ok(())
}
/// Carpeta contenedora para crear un elemento nuevo desde una fila de la tabla,
/// en el lado indicado por `left`.
///
/// Si la carpeta de la fila existe en ese lado, se crea dentro de ella. En caso
/// contrario (la fila solo existe en el otro lado, ya sea archivo o carpeta), se
/// usa el ancestro más cercano que **sí exista** en este lado. Así nunca se crean
/// carpetas ajenas para "igualar" la línea: la creación es independiente.
pub(crate) fn manage_parent(entries: &[Entry], e: &Entry, left: bool) -> PathBuf {
    let exists_here = if left {
        e.left.is_some()
    } else {
        e.right.is_some()
    };
    if e.is_dir && exists_here {
        return e.rel.clone();
    }
    nearest_existing_dir(entries, &e.rel, left)
}
/// Ancestro de `rel` (sin contarse a sí mismo) que existe como carpeta en el lado.
/// Devuelve la raíz (`""`) si ninguno de los ancestros existe en ese lado.
pub(crate) fn nearest_existing_dir(entries: &[Entry], rel: &Path, left: bool) -> PathBuf {
    let exists_dir = |p: &Path| {
        entries.iter().any(|e| {
            e.is_dir
                && e.rel == p
                && if left {
                    e.left.is_some()
                } else {
                    e.right.is_some()
                }
        })
    };
    let mut cur = rel.parent();
    while let Some(p) = cur {
        if p.as_os_str().is_empty() {
            return PathBuf::new();
        }
        if exists_dir(p) {
            return p.to_path_buf();
        }
        cur = p.parent();
    }
    PathBuf::new()
}
/// Coincide una ruta relativa con una lista de patrones glob (uno por línea).
///
/// Un patrón sin `/` se aplica también al nombre del archivo en cualquier nivel
/// (como `.gitignore`); por eso `*.tmp` excluye `dir/a.tmp`.
pub(crate) fn match_exclusions(rel: &Path, exclusions: &str) -> bool {
    let rel_str = rel.to_string_lossy();
    let name = rel.file_name().map(|n| n.to_string_lossy());
    for line in exclusions.lines() {
        let pat = line.trim();
        if pat.is_empty() || pat.starts_with('#') {
            continue;
        }
        if glob_match(&rel_str, pat) {
            return true;
        }
        // Patrón sin separador: se compara con el nombre en cualquier nivel.
        if !pat.contains('/') {
            if let Some(n) = &name {
                if glob_match(n, pat) {
                    return true;
                }
            }
        }
    }
    false
}
/// Coincidencia simple de glob (*, **, ?).
pub(crate) fn glob_match(text: &str, pattern: &str) -> bool {
    // Convertir a regex simple
    let mut regex = String::with_capacity(pattern.len() * 2);
    regex.push('^');
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' => {
                if chars.peek() == Some(&'*') {
                    chars.next(); // consume second *
                    regex.push_str(".*");
                } else {
                    regex.push_str("[^/]*");
                }
            }
            '?' => {
                regex.push_str("[^/]");
            }
            '.' | '+' | '(' | ')' | '|' | '^' | '$' | '[' | ']' | '{' | '}' | '\\' => {
                regex.push('\\');
                regex.push(c);
            }
            c => regex.push(c),
        }
    }
    regex.push('$');
    regex::Regex::new(&regex)
        .map(|re| re.is_match(text))
        .unwrap_or(false)
}

pub(crate) fn git_for(spec: &Spec) -> Option<GitInfo> {
    let mut g = gitinfo::read(spec.git_dir()?)?;
    if let Spec::Git { branch, .. } = spec {
        g.snapshot = Some(branch.clone());
        g.dirty.clear();
    }
    Some(g)
}
/// Texto corto de un origen guardado (sin contraseña) para mostrarlo en pantalla.
pub(crate) fn describe_profile(p: &Profile, branch: &Option<String>) -> String {
    let base = match p.kind.as_str() {
        "sftp" => format!(
            "sftp://{}@{}:{}/{}",
            p.user,
            p.host,
            p.port,
            p.remote_path.trim_start_matches('/')
        ),
        "ftp" => format!(
            "ftp://{}@{}:{}/{}",
            p.user,
            p.host,
            p.port,
            p.remote_path.trim_start_matches('/')
        ),
        _ => p.path.clone(),
    };
    match branch {
        Some(b) => crate::trf!("{base}  [rama: {b}]", base = base, b = b),
        None => base,
    }
}
/// Rama que este lado tiene abierta (si corresponde a la carpeta del formulario).
pub fn branch_of(cfg: &SourceCfg, spec: &Option<Spec>) -> Option<String> {
    match spec {
        Some(Spec::Git { dir, branch })
            if cfg.kind == SrcKind::Local && Path::new(cfg.path.trim()) == dir.as_path() =>
        {
            Some(branch.clone())
        }
        _ => None,
    }
}
pub(crate) fn chip(ui: &mut Ui, text: &str, fill: Color32, fg: Color32) -> egui::Response {
    Frame::none()
        .fill(fill)
        .stroke(Stroke::new(
            1.0_f32,
            ui.visuals().widgets.noninteractive.bg_stroke.color,
        ))
        .rounding(0.0)
        .inner_margin(Margin::symmetric(8.0, 2.0))
        .show(ui, |ui| ui.label(RichText::new(text).color(fg).size(11.5)))
        .response
}
/// ¿Existe esta entrada en el lado de referencia?
///
/// Con `Both` todo pasa. Con `Left`/`Right` se ocultan las entradas que solo
/// existen en el panel opuesto, de modo que cada panel muestra únicamente lo
/// que coincide con el otro lado.
pub(crate) fn side_matches(e: &Entry, side: DiffSide) -> bool {
    match side {
        DiffSide::Both => true,
        DiffSide::Left => e.left.is_some(),
        DiffSide::Right => e.right.is_some(),
    }
}
/// Índices de las filas con diferencias del lado pedido.
///
/// «Ambos» toma toda diferencia; «Izquierda» y «Derecha» se quedan con las
/// filas que existen en ese lado (las que solo están en el otro se descartan).
pub(crate) fn diff_indices(
    entries: &[Entry],
    side: DiffSide,
    is_hidden: impl Fn(&Entry) -> bool,
) -> BTreeSet<usize> {
    entries
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            !e.is_dir && e.status != Status::Same && !is_hidden(e) && side_matches(e, side)
        })
        .map(|(i, _)| i)
        .collect()
}

/// Carpetas que contienen alguna de las filas seleccionadas (y sus ancestros).
/// Carpetas que contienen alguna de las filas seleccionadas (y sus ancestros).
pub(crate) fn ancestors_of(entries: &[Entry], selected: &BTreeSet<usize>) -> HashSet<PathBuf> {
    let mut out = HashSet::new();
    for &i in selected {
        let Some(e) = entries.get(i) else { continue };
        let mut path = e.rel.clone();
        while let Some(parent) = path.parent() {
            if parent.as_os_str().is_empty() {
                break;
            }
            let parent = parent.to_path_buf();
            if !out.insert(parent.clone()) {
                break;
            }
            path = parent;
        }
    }
    out
}
