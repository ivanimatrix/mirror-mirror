//! Path autocomplete functionality for folder and file path editing.
//!
//! The module parses the directory being typed, lists its entries (locally or
//! in a background thread for remote sources and git snapshots) and builds the
//! suggestion rows used by both the folder comparison path bar and the tab file
//! header path field.

use crate::*;
use eframe::egui::{self, vec2, Color32, RichText};
use std::sync::Arc;

/// Sugerencia de autocompletado para el campo de ruta.
#[derive(Clone)]
pub(crate) struct PathSuggestion {
    pub(crate) name: String,
    pub(crate) full: String,
    pub(crate) is_dir: bool,
}

pub(crate) type PathDirRows = Vec<(String, bool)>;
pub(crate) type PathSugRx =
    Arc<std::sync::Mutex<std::sync::mpsc::Receiver<(String, Result<PathDirRows, String>)>>>;

/// Estado del campo de ruta de un lado: último valor confirmado (`source`),
/// borrador (`text`), valor al empezar a editar (`start`), edición activa y
/// sugerencias del directorio que se está escribiendo.
#[derive(Clone)]
pub(crate) struct PathEdit {
    pub(crate) source: String,
    pub(crate) text: String,
    /// Ruta confirmada al entrar en edición; sirve para decidir si al salir
    /// hay un cambio real que aplicar.
    pub(crate) start: String,
    pub(crate) editing: bool,
    pub(crate) focus_pending: bool,
    /// Sugerencia resaltada con las flechas (si la hay).
    pub(crate) sel: Option<usize>,
    /// Clave del directorio cuyas entradas están en `sug_rows`.
    pub(crate) sug_dir_key: String,
    pub(crate) sug_rows: Arc<PathDirRows>,
    /// Petición en segundo plano del listado (solo orígenes no locales).
    pub(crate) sug_rx: Option<PathSugRx>,
}

impl PathEdit {
    pub(crate) fn new(source: String) -> Self {
        Self {
            start: source.clone(),
            text: source.clone(),
            source,
            editing: false,
            focus_pending: false,
            sel: None,
            sug_dir_key: String::new(),
            sug_rows: Arc::new(Vec::new()),
            sug_rx: None,
        }
    }

    pub(crate) fn clear_suggestions(&mut self) {
        self.sel = None;
        self.sug_dir_key.clear();
        self.sug_rows = Arc::new(Vec::new());
        self.sug_rx = None;
    }
}

/// Cómo se interpreta el texto del campo de ruta.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PathQueryMode {
    /// Ruta de archivo (cabecera de pestaña): lista archivos y carpetas.
    AnyEntry,
    /// Ruta de carpeta (comparador de carpetas): solo sugiere carpetas.
    FoldersOnly,
}

/// Parte de la ruta que corresponde al directorio que hay que listar y el
/// prefijo del nombre que se está escribiendo en él.
pub(crate) struct PathQuery {
    pub(crate) dir: String,
    pub(crate) dir_key: String,
    pub(crate) prefix: String,
    /// Texto original hasta antes del prefijo; sirve para reconstruir la
    /// sugerencia completa conservando cómo escribió la ruta el usuario.
    pub(crate) edit_base: String,
    pub(crate) local: bool,
    /// El campo escribe una ruta remota completa e independiente del `root`
    /// del `Spec` (barra de rutas del comparador de carpetas).
    pub(crate) standalone: bool,
    /// Si solo se deben mostrar carpetas.
    pub(crate) dirs_only: bool,
}

pub(crate) fn local_query_parts(text: &str) -> (String, String) {
    if text.is_empty() {
        return (".".into(), String::new());
    }
    let is_sep = |c: char| c == '/' || (cfg!(windows) && c == '\\');
    if text.chars().last().is_some_and(is_sep) {
        return (text.to_string(), String::new());
    }
    if let Some(i) = text.rfind(is_sep) {
        let dir = if i == 0 {
            text[..1].to_string()
        } else if cfg!(windows) && i == 2 && text.as_bytes().get(1) == Some(&b':') {
            text[..=i].to_string()
        } else {
            text[..i].to_string()
        };
        return (dir, text[i + 1..].to_string());
    }
    (".".into(), text.to_string())
}

pub(crate) fn remote_query_parts(rel_part: &str) -> (String, String) {
    if rel_part.is_empty() {
        return (String::new(), String::new());
    }
    if rel_part.ends_with('/') {
        let dir = rel_part.trim_start_matches('/').trim_end_matches('/');
        return (dir.to_string(), String::new());
    }
    if let Some(i) = rel_part.rfind('/') {
        let dir = rel_part[..i].trim_start_matches('/');
        return (dir.to_string(), rel_part[i + 1..].to_string());
    }
    (String::new(), rel_part.to_string())
}

/// Separa una ruta remota escrita como ruta de carpeta (`/var/www/si` o
/// `www/si`) en el directorio a listar y el prefijo que se está escribiendo.
fn folder_remote_query_parts(text: &str) -> (String, String) {
    if text.is_empty() {
        return (String::new(), String::new());
    }
    if text.ends_with('/') {
        let dir = if text.chars().all(|c| c == '/') {
            "/".to_string()
        } else {
            text.trim_end_matches('/').to_string()
        };
        return (dir, String::new());
    }
    if let Some(i) = text.rfind('/') {
        let dir = if i == 0 {
            "/".to_string()
        } else {
            text[..i].to_string()
        };
        return (dir, text[i + 1..].to_string());
    }
    (String::new(), text.to_string())
}

fn spec_dir_key(spec: &Spec, local: bool, dir: &str) -> String {
    if local {
        return format!("l:{dir}");
    }
    match spec {
        Spec::Sftp(c) => format!("s:{}@{}:{}:{dir}", c.user, c.host, c.port),
        Spec::Ftp(c) => format!("f:{}@{}:{}:{dir}", c.user, c.host, c.port),
        Spec::Git { dir: root, branch } => {
            format!("g:{}:{branch}:{dir}", root.display())
        }
        Spec::Local(root) => format!("l:{}:{dir}", root.display()),
    }
}

fn make_query(spec: &Spec, text: &str, mode: PathQueryMode) -> Option<PathQuery> {
    let suffix = mode == PathQueryMode::FoldersOnly;
    match spec {
        Spec::Local(_) if !suffix => {
            let (dir, prefix) = local_query_parts(text);
            let edit_base = text[..text.len() - prefix.len()].to_string();
            Some(PathQuery {
                dir_key: spec_dir_key(spec, true, &dir),
                dir,
                prefix,
                edit_base,
                local: true,
                standalone: false,
                dirs_only: false,
            })
        }
        _ if suffix && !spec.is_remote() => {
            // En el comparador de carpetas el campo escribe la ruta local de
            // la carpeta aunque la comparación actual sea de una rama git.
            let (dir, prefix) = local_query_parts(text);
            let edit_base = text[..text.len() - prefix.len()].to_string();
            Some(PathQuery {
                dir_key: spec_dir_key(spec, true, &dir),
                dir,
                prefix,
                edit_base,
                local: true,
                standalone: false,
                dirs_only: true,
            })
        }
        _ if suffix => {
            let (dir, prefix) = folder_remote_query_parts(text);
            let edit_base = text[..text.len() - prefix.len()].to_string();
            Some(PathQuery {
                dir_key: spec_dir_key(spec, false, &dir),
                dir,
                prefix,
                edit_base,
                local: false,
                standalone: true,
                dirs_only: true,
            })
        }
        _ => {
            let base = spec.describe();
            let base = base.trim_end_matches('/');
            let rel_part = if let Some(rel) = text
                .strip_prefix(base)
                .and_then(|rest| rest.strip_prefix('/'))
            {
                rel
            } else if text == base || (spec.is_remote() && text.contains("://")) {
                // Otra URI o el origen sin ruta de archivo: sin sugerencias.
                return None;
            } else {
                text
            };
            let (dir, prefix) = remote_query_parts(rel_part);
            let edit_base = text[..text.len() - prefix.len()].to_string();
            Some(PathQuery {
                dir_key: spec_dir_key(spec, false, &dir),
                dir,
                prefix,
                edit_base,
                local: false,
                standalone: false,
                dirs_only: false,
            })
        }
    }
}

pub(crate) fn path_query(spec: &Spec, text: &str) -> Option<PathQuery> {
    make_query(spec, text, PathQueryMode::AnyEntry)
}

/// Consulta de autocompletado para el campo de ruta de una carpeta: lista
/// solo carpetas y, en orígenes remotos, interpreta el texto como la ruta
/// remota completa escrita por el usuario.
pub(crate) fn folder_path_query(spec: &Spec, text: &str) -> Option<PathQuery> {
    make_query(spec, text, PathQueryMode::FoldersOnly)
}

pub(crate) fn sort_path_rows(rows: &mut PathDirRows) {
    rows.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
    });
}

fn list_local_dir_mode(dir: &str, dirs_only: bool) -> PathDirRows {
    let mut rows = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if dirs_only && !is_dir {
                continue;
            }
            let name = e.file_name().to_string_lossy().to_string();
            rows.push((name, is_dir));
        }
    }
    sort_path_rows(&mut rows);
    rows
}

pub(crate) fn list_local_dir(dir: &str) -> PathDirRows {
    list_local_dir_mode(dir, false)
}

pub(crate) fn poll_path_rows(edit: &mut PathEdit) {
    let Some(rx) = edit.sug_rx.clone() else {
        return;
    };
    let received = match rx.lock() {
        Ok(guard) => Some(guard.try_recv()),
        Err(_) => None,
    };
    match received {
        Some(Ok((dir_key, res))) => {
            edit.sug_rx = None;
            if dir_key == edit.sug_dir_key {
                edit.sug_rows = Arc::new(match res {
                    Ok(mut rows) => {
                        sort_path_rows(&mut rows);
                        rows
                    }
                    Err(_) => Vec::new(),
                });
            }
        }
        Some(Err(std::sync::mpsc::TryRecvError::Empty)) => {}
        Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) | None => {
            edit.sug_rx = None;
        }
    }
}

fn remote_spec_for_dir(spec: &Spec, dir: &str) -> Spec {
    // Una ruta vacía representa la carpeta de inicio del usuario remoto; «.»
    // es la forma portable de pedir su listado.
    let root = if dir.is_empty() { "." } else { dir };
    match spec {
        Spec::Sftp(c) => Spec::Sftp(crate::remote::ConnInfo {
            remote_path: root.to_string(),
            ..c.clone()
        }),
        Spec::Ftp(c) => Spec::Ftp(crate::remote::ConnInfo {
            remote_path: root.to_string(),
            ..c.clone()
        }),
        _ => spec.clone(),
    }
}

/// Mantiene actualizado el listado del directorio que se está escribiendo.
/// En local se lee al momento; en remoto o git se pide en segundo plano y se
/// conserva mientras el usuario escriba dentro del mismo directorio.
fn ensure_path_rows_mode(
    edit: &mut PathEdit,
    spec: &Spec,
    ctx: &egui::Context,
    mode: PathQueryMode,
) -> Option<PathQuery> {
    let query = match mode {
        PathQueryMode::AnyEntry => path_query(spec, &edit.text),
        PathQueryMode::FoldersOnly => folder_path_query(spec, &edit.text),
    };
    match &query {
        Some(q) if q.dir_key != edit.sug_dir_key => {
            edit.sug_dir_key = q.dir_key.clone();
            edit.sug_rows = Arc::new(Vec::new());
            edit.sug_rx = None;
            edit.sel = None;
            if q.local {
                edit.sug_rows = Arc::new(if q.dirs_only {
                    list_local_dir_mode(&q.dir, true)
                } else {
                    list_local_dir(&q.dir)
                });
            } else {
                let (tx, rx) = std::sync::mpsc::channel();
                let dir_key = q.dir_key.clone();
                let ctx = ctx.clone();
                let dirs_only = q.dirs_only;
                let (list_spec, list_dir) = if q.standalone {
                    (remote_spec_for_dir(spec, &q.dir), std::path::PathBuf::new())
                } else {
                    (spec.clone(), std::path::PathBuf::from(&q.dir))
                };
                std::thread::spawn(move || {
                    let cancel = std::sync::atomic::AtomicBool::new(false);
                    let res = crate::remote::connect(&list_spec)
                        .and_then(|mut fs| fs.list_dir(&list_dir, &cancel))
                        .map(|mut rows| {
                            if dirs_only {
                                rows.retain(|(_, is_dir)| *is_dir);
                            }
                            rows
                        });
                    let _ = tx.send((dir_key, res));
                    ctx.request_repaint();
                });
                edit.sug_rx = Some(Arc::new(std::sync::Mutex::new(rx)));
            }
        }
        None => edit.clear_suggestions(),
        _ => {}
    }
    poll_path_rows(edit);
    query
}

/// Mantiene las sugerencias del campo de ruta de archivo (carpetas y archivos).
pub(crate) fn ensure_path_rows(
    edit: &mut PathEdit,
    spec: &Spec,
    ctx: &egui::Context,
) -> Option<PathQuery> {
    ensure_path_rows_mode(edit, spec, ctx, PathQueryMode::AnyEntry)
}

/// Mantiene las sugerencias del campo de ruta de carpeta (solo carpetas).
pub(crate) fn ensure_folder_path_rows(
    edit: &mut PathEdit,
    spec: &Spec,
    ctx: &egui::Context,
) -> Option<PathQuery> {
    ensure_path_rows_mode(edit, spec, ctx, PathQueryMode::FoldersOnly)
}

pub(crate) fn path_matches(edit: &PathEdit, query: &PathQuery) -> Vec<PathSuggestion> {
    let prefix = query.prefix.to_lowercase();
    let sep = if query.local {
        std::path::MAIN_SEPARATOR.to_string()
    } else {
        "/".to_string()
    };
    let mut out = Vec::new();
    for (name, is_dir) in edit.sug_rows.iter() {
        if query.dirs_only && !*is_dir {
            continue;
        }
        if !name.to_lowercase().starts_with(&prefix) {
            continue;
        }
        let full = format!(
            "{}{}{}",
            query.edit_base,
            name,
            if *is_dir { sep.as_str() } else { "" }
        );
        // Si ya se completó exactamente ese archivo no hace falta repetirlo.
        if full == edit.text {
            continue;
        }
        out.push(PathSuggestion {
            name: name.clone(),
            full,
            is_dir: *is_dir,
        });
    }
    out.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out.truncate(10);
    out
}

/// Resultado de pintar la lista de sugerencias: la elegida con clic y si el
/// puntero está sobre el desplegable (para no cerrar la edición al pulsar
/// una sugerencia, antes de recibir el clic en el fotograma siguiente).
pub(crate) struct PathSuggestionOutcome {
    pub(crate) picked: Option<String>,
    pub(crate) pointer_over: bool,
}

pub(crate) fn show_path_suggestions_ext(
    ctx: &egui::Context,
    area_id: egui::Id,
    pos: egui::Pos2,
    width: f32,
    matches: &[PathSuggestion],
    selected: Option<usize>,
    palette: &crate::ui::ThemePalette,
) -> PathSuggestionOutcome {
    let mut picked = None;
    let mut pointer_over = false;
    egui::Area::new(area_id)
        .movable(false)
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            let frame = egui::Frame::none()
                .fill(palette.bg_elevated)
                .stroke(egui::Stroke::new(1.0_f32, palette.border_strong))
                .rounding(4.0)
                .inner_margin(egui::Margin::symmetric(4.0, 3.0))
                .show(ui, |ui| {
                    ui.set_width(width);
                    for (i, sug) in matches.iter().enumerate() {
                        let row = ui.horizontal(|ui| {
                            let (rect, icon_resp) =
                                ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::click());
                            let (icon, color) = if sug.is_dir {
                                (Icon::FolderClosed, Color32::from_rgb(222, 174, 68))
                            } else {
                                (Icon::File, palette.text_muted)
                            };
                            crate::icons::paint_icon(ui.painter(), rect, icon, color);
                            let label = ui
                                .selectable_label(
                                    selected == Some(i),
                                    RichText::new(elide(&sug.name, 46))
                                        .monospace()
                                        .size(11.5)
                                        .color(palette.text_primary),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            (icon_resp.clicked() || label.clicked(), label)
                        });
                        if row.inner.0 {
                            picked = Some(sug.full.clone());
                        }
                    }
                });
            let pointer = ui.ctx().input(|i| i.pointer.interact_pos());
            pointer_over = pointer.is_some_and(|p| frame.response.rect.contains(p));
        });
    PathSuggestionOutcome {
        picked,
        pointer_over,
    }
}

pub(crate) fn show_path_suggestions(
    ctx: &egui::Context,
    area_id: egui::Id,
    pos: egui::Pos2,
    width: f32,
    matches: &[PathSuggestion],
    selected: Option<usize>,
    palette: &crate::ui::ThemePalette,
) -> Option<String> {
    show_path_suggestions_ext(ctx, area_id, pos, width, matches, selected, palette).picked
}

pub(crate) fn elide(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        s.to_string()
    } else {
        let tail: String = s.chars().skip(n - (max - 1)).collect();
        format!("…{tail}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sftp_spec(remote_path: &str) -> Spec {
        Spec::Sftp(crate::remote::ConnInfo {
            host: "servidor".into(),
            port: 22,
            user: "usuario".into(),
            password: String::new(),
            auth: crate::remote::Auth::Password,
            key_path: String::new(),
            passphrase: String::new(),
            remote_path: remote_path.into(),
            secure: false,
        })
    }

    #[test]
    fn campo_de_carpeta_local_solo_sugiere_carpetas() {
        let dir =
            std::env::temp_dir().join(format!("mirror-mirror-sug-carpetas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Proyectos")).unwrap();
        std::fs::create_dir_all(dir.join("Programas")).unwrap();
        std::fs::write(dir.join("Programa.txt"), "x").unwrap();

        let spec = Spec::Local(PathBuf::from("/base"));
        let text = format!("{}{}Pro", dir.display(), std::path::MAIN_SEPARATOR);
        let q = folder_path_query(&spec, &text).unwrap();
        assert!(q.dirs_only);
        assert_eq!(q.dir, dir.display().to_string());
        assert_eq!(q.prefix, "Pro");
        let mut edit = PathEdit::new(text.clone());
        edit.text = text.clone();
        // Incluso si el listado trajera archivos, el campo de carpeta los filtra.
        edit.sug_rows = Arc::new(list_local_dir(&q.dir));
        let matches = path_matches(&edit, &q);
        let names: Vec<&str> = matches.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["Programas", "Proyectos"]);
        assert!(matches.iter().all(|s| s.is_dir));
        assert!(matches[0].full.ends_with(std::path::MAIN_SEPARATOR));

        // El listado del campo de carpeta tampoco conserva archivos.
        let mut auto = PathEdit::new(text.clone());
        let ctx = egui::Context::default();
        let qa = ensure_folder_path_rows(&mut auto, &spec, &ctx).unwrap();
        let auto_matches = path_matches(&auto, &qa);
        let names: Vec<&str> = auto_matches.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["Programas", "Proyectos"]);

        // También aplica a una comparación de ramas git, cuya ruta se escribe
        // como carpeta local.
        let git = Spec::Git {
            dir: PathBuf::from("/repo"),
            branch: "main".into(),
        };
        let qg = folder_path_query(&git, &text).unwrap();
        assert!(qg.local && qg.dirs_only && !qg.standalone);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn campo_de_carpeta_remoto_interpreta_la_ruta_del_campo() {
        let spec = sftp_spec("/var/www/sitio");
        let q = folder_path_query(&spec, "/var/www/si").unwrap();
        assert_eq!(q.dir, "/var/www");
        assert_eq!(q.prefix, "si");
        assert_eq!(q.edit_base, "/var/www/");
        assert!(q.standalone && q.dirs_only);
        assert!(!q.local);

        let mut edit = PathEdit::new("/var/www/si".into());
        edit.text = "/var/www/si".into();
        edit.sug_rows = Arc::new(vec![
            ("sitio".into(), true),
            ("sitio.txt".into(), false),
            ("sistema".into(), true),
        ]);
        let matches = path_matches(&edit, &q);
        let names: Vec<&str> = matches.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["sistema", "sitio"]);
        assert_eq!(matches[1].full, "/var/www/sitio/");

        // Con barra final lista las subcarpetas de esa ruta.
        let q = folder_path_query(&spec, "/var/www/sitio/").unwrap();
        assert_eq!(q.dir, "/var/www/sitio");
        assert_eq!(q.prefix, "");
        assert_eq!(q.edit_base, "/var/www/sitio/");

        // Una ruta relativa conserva la forma escrita.
        let q = folder_path_query(&spec, "www/si").unwrap();
        assert_eq!(q.dir, "www");
        assert_eq!(q.prefix, "si");
        assert_eq!(q.edit_base, "www/");
        assert!(q.standalone);

        // El listado remoto usa el directorio escrito como raíz temporal sin
        // alterar el origen original; una raíz vacía explora el home («.»).
        let listed = remote_spec_for_dir(&spec, "/var/www");
        match listed {
            Spec::Sftp(c) => assert_eq!(c.remote_path, "/var/www"),
            _ => panic!("debe seguir siendo SFTP"),
        }
        match remote_spec_for_dir(&spec, "") {
            Spec::Sftp(c) => assert_eq!(c.remote_path, "."),
            _ => panic!("debe seguir siendo SFTP"),
        }
        assert_eq!(spec.describe(), "sftp://usuario@servidor:22/var/www/sitio");
    }

    #[test]
    fn campo_de_archivo_conserva_carpetas_y_archivos() {
        let spec = sftp_spec("/var/www/sitio");
        let base = spec.describe();
        let base = base.trim_end_matches('/');
        let text = format!("{base}/tramites/li");
        let q = path_query(&spec, &text).unwrap();
        assert_eq!(q.dir, "tramites");
        assert_eq!(q.prefix, "li");
        assert!(!q.standalone && !q.dirs_only);
    }
}
