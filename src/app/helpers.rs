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
/// Conjunto de rutas que representan diferencias de contenido (o de presencia),
/// incluidas sus carpetas contenedoras. Se omiten los archivos que solo difieren
/// en metadatos (`MetaOnly`) o en saltos de línea (`EolOnly`).
pub(crate) fn content_diff_paths(entries: &[Entry]) -> HashSet<PathBuf> {
    let mut vis: HashSet<PathBuf> = HashSet::new();
    for e in entries {
        let is_content = matches!(
            e.status,
            Status::Different | Status::LeftOnly | Status::RightOnly
        );
        if !is_content {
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
        format!("/{name}")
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
        b.error = Some("Falta el host del servidor".into());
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
        return Err("Escribe un nombre".into());
    }
    if n == "." || n == ".." {
        return Err("Ese nombre no es válido".into());
    }
    if n.contains('/') || n.contains('\\') {
        return Err("El nombre no puede contener «/» ni «\\»".into());
    }
    if n.chars().any(|c| c == '\0' || c.is_control()) {
        return Err("El nombre contiene caracteres no válidos".into());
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
/// Panel de un lado. Devuelve eventos para listar, navegar, etc.
pub(crate) fn source_panel(
    ui: &mut Ui,
    id: &str,
    label: &str,
    c: &mut SourceCfg,
    sites: &[Profile],
) -> SideEvent {
    let mut list = false;
    let mut browse = false;
    let mut site: Option<usize> = None;
    let mut local_folder = false;

    // ── ComboBox "Lugares": SIEMPRE visible ───────────────────────────────
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).strong());

        egui::ComboBox::new((id, "lugares"), "")
            .width(100.0)
            .selected_text("Lugares")
            .show_ui(ui, |ui| {
                // Opción "Este equipo" - abre diálogo de carpeta local
                if ui.selectable_label(false, "🖥  Este equipo").clicked() {
                    local_folder = true;
                }
                ui.separator();
                // Sitios guardados
                if sites.is_empty() {
                    ui.label(RichText::new("(no hay sitios guardados)").weak());
                    ui.label(RichText::new("Menú «Administrar sitios»").weak().size(11.5));
                } else {
                    for (i, s) in sites.iter().enumerate() {
                        let site_label = format!("🌐  {}", s.name);
                        if ui
                            .selectable_label(false, site_label)
                            .on_hover_text(describe_profile(s, &None))
                            .clicked()
                        {
                            site = Some(i);
                        }
                    }
                }
            });
    });

    // ── Procesar eventos del ComboBox ─────────────────────────────────────
    // Si se seleccionó un sitio o "Este equipo", devolver el evento inmediatamente
    // SIN mostrar el panel simplificado (evita que el panel quede en estado inconsistente)
    if let Some(i) = site {
        return SideEvent {
            list,
            browse,
            site: Some(i),
            local_folder,
        };
    }

    // Si se seleccionó "Este equipo", abrir diálogo de carpeta local
    if local_folder {
        return SideEvent {
            list: false,
            browse: false,
            site: None,
            local_folder: true,
        };
    }

    // ── Panel simplificado cuando site_just_loaded es true ─────────────────
    // Muestra solo: "Sitio cargado: <nombre>", ruta remota, y botones Listar/Navegar
    // Solo se muestra si no hay intentos de cambio de sitio pendientes
    if c.site_just_loaded {
        ui.add_space(4.0);
        // Mostrar nombre del sitio cargado como etiqueta
        ui.horizontal(|ui| {
            ui.label(RichText::new("Sitio cargado:").weak());
            ui.label(RichText::new(&c.site_name).strong());
        });
        ui.horizontal(|ui| {
            ui.label("Ruta remota");
            let w = (ui.available_width() - 190.0).max(80.0);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut c.remote_path)
                    .desired_width(w)
                    .hint_text("/var/www  (vacío = carpeta de inicio)"),
            );
            // Enter en la ruta remota lista esa carpeta (igual que el botón «Listar»).
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                list = true;
            }
            if ui
                .button("Listar")
                .on_hover_text("Se conecta y muestra el contenido de la carpeta remota")
                .clicked()
            {
                list = true;
            }
            if ui
                .button("Navegar…")
                .on_hover_text(
                    "Explora las carpetas del servidor y elige la ruta que quieres cargar",
                )
                .clicked()
            {
                browse = true;
            }
        });
        // Preservar local_folder del ComboBox (para "Este equipo")
        return SideEvent {
            list,
            browse,
            site: None,
            local_folder,
        };
    }

    // ── Panel para sitio remoto (SFTP/FTP) ────────────────────────────────
    // Mostramos directamente los campos de conexión (sin dropdown Local/SFTP/FTP)
    if c.kind != SrcKind::Local {
        // Host y Puerto en una línea
        ui.horizontal(|ui| {
            ui.label("Host");
            ui.add(
                egui::TextEdit::singleline(&mut c.host)
                    .desired_width(180.0)
                    .hint_text("servidor.com"),
            );
            ui.label("Puerto");
            ui.add(egui::TextEdit::singleline(&mut c.port).desired_width(50.0));
        });

        // Usuario y autenticación
        ui.horizontal(|ui| {
            ui.label("Usuario");
            ui.add(egui::TextEdit::singleline(&mut c.user).desired_width(120.0));
            if c.kind == SrcKind::Sftp {
                egui::ComboBox::new((id, "auth"), "")
                    .width(120.0)
                    .selected_text(auth_name(c.auth))
                    .show_ui(ui, |ui| {
                        for a in [Auth::Password, Auth::Key, Auth::Agent] {
                            ui.selectable_value(&mut c.auth, a, auth_name(a));
                        }
                    });
            }
            if c.kind == SrcKind::Ftp || c.auth == Auth::Password {
                ui.label("Contraseña");
                let show_id = egui::Id::new((id, "show_pw"));
                let mut show = ui
                    .ctx()
                    .data(|d| d.get_temp::<bool>(show_id).unwrap_or(false));
                ui.add(
                    egui::TextEdit::singleline(&mut c.password)
                        .password(!show)
                        .desired_width(130.0),
                );
                if ui
                    .small_button(if show { "Ocultar" } else { "Ver" })
                    .on_hover_text("Mostrar u ocultar la contraseña")
                    .clicked()
                {
                    show = !show;
                    ui.ctx().data_mut(|d| d.insert_temp(show_id, show));
                }
            }
        });

        // Clave SSH y frase si es SFTP con clave
        if c.kind == SrcKind::Sftp && c.auth == Auth::Key {
            ui.horizontal(|ui| {
                ui.label("Clave");
                ui.add(egui::TextEdit::singleline(&mut c.key_path).desired_width(220.0));
                if ui.button("Elegir…").clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_file() {
                        c.key_path = p.display().to_string();
                    }
                }
                ui.label("Frase");
                let show_id = egui::Id::new((id, "show_phrase"));
                let mut show = ui
                    .ctx()
                    .data(|d| d.get_temp::<bool>(show_id).unwrap_or(false));
                ui.add(
                    egui::TextEdit::singleline(&mut c.passphrase)
                        .password(!show)
                        .desired_width(110.0),
                );
                if ui
                    .small_button(if show { "Ocultar" } else { "Ver" })
                    .on_hover_text("Mostrar u ocultar la frase de la clave")
                    .clicked()
                {
                    show = !show;
                    ui.ctx().data_mut(|d| d.insert_temp(show_id, show));
                }
            });
        }

        // Recordar contraseña
        if c.kind == SrcKind::Ftp || c.auth != Auth::Agent {
            ui.checkbox(
                &mut c.remember_pw,
                format!(
                    "Recordar contraseña (con la sesión) en {}",
                    profiles::keyring_backend()
                ),
            )
                .on_hover_text(
                    "Se guarda cifrada en el almacén de secretos del sistema cuando guardas la sesión.\nSe rellena sola al cargarla.",
                );
        }

        // Ruta remota + Listar + Navegar
        ui.horizontal(|ui| {
            ui.label("Ruta remota");
            let w = (ui.available_width() - 190.0).max(80.0);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut c.remote_path)
                    .desired_width(w)
                    .hint_text("/var/www  (vacío = carpeta de inicio)"),
            );
            // Enter en la ruta remota lista esa carpeta (igual que el botón «Listar»).
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                list = true;
            }
            if ui
                .button("Listar")
                .on_hover_text("Se conecta y muestra el contenido de la carpeta remota")
                .clicked()
            {
                list = true;
            }
            if ui
                .button("Navegar…")
                .on_hover_text(
                    "Explora las carpetas del servidor y elige la ruta que quieres cargar",
                )
                .clicked()
            {
                browse = true;
            }
        });

        if c.kind == SrcKind::Ftp {
            ui.label(
                RichText::new("FTP no cifra la conexión (la contraseña viaja en claro). Usa SFTP si el servidor lo permite.")
                    .size(11.0)
                    .color(warn_color(ui.visuals().dark_mode)),
            );
        }
    } else {
        // ── Modo Local: campo de ruta con botón Examinar a la derecha ──
        // Asegurarnos de que site_just_loaded esté desactivado en modo Local
        if c.site_just_loaded {
            c.site_just_loaded = false;
            c.site_name.clear();
        }
        ui.horizontal(|ui| {
            // Campo de ruta: ocupa el espacio disponible (egui lo expande naturalmente)
            let resp = ui.add(
                egui::TextEdit::singleline(&mut c.path)
                    .hint_text("Ruta de la carpeta local (Enter para ver su contenido)"),
            );
            if resp.lost_focus() && !c.path.trim().is_empty() {
                list = true;
            }
            // Botón Examinar: egui lo coloca inmediatamente después del campo de texto,
            // quedando alineado a la derecha sin solaparse
            if ui.button("Examinar…").clicked() {
                if let Some(p) = rfd::FileDialog::new().pick_folder() {
                    c.path = p.display().to_string();
                    list = true;
                }
            }
        });
    }

    SideEvent {
        list,
        browse,
        site: None,
        local_folder: false,
    }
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
        Some(b) => format!("{base}  [rama: {b}]"),
        None => base,
    }
}
/// Rama que este lado tiene abierta en solo lectura (si corresponde a la carpeta del formulario).
pub fn branch_of(cfg: &SourceCfg, spec: &Option<Spec>) -> Option<String> {
    match spec {
        Some(Spec::Git { dir, branch })
            if cfg.kind == SrcKind::Local && PathBuf::from(cfg.path.trim()) == *dir =>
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
            if e.is_dir || e.status == Status::Same || is_hidden(e) || !side_matches(e, side) {
                return false;
            }
            true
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
/// Tarjeta de información de git de un lado. Devuelve la rama pulsada, si hay.
pub(crate) fn git_card(ui: &mut Ui, id: &str, info: &Option<GitInfo>, remote: Option<&str>) -> Option<String> {
    let dark = ui.visuals().dark_mode;
    let mut clicked: Option<String> = None;
    Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if let Some(desc) = remote {
            chip(
                ui,
                "servidor remoto",
                ui.visuals().widgets.inactive.bg_fill,
                ui.visuals().text_color(),
            );
            ui.label(RichText::new(desc).weak().size(11.5));
            ui.label(
                RichText::new("La información de git no está disponible en conexiones remotas")
                    .weak()
                    .size(11.0),
            );
            return;
        }
        let Some(g) = info else {
            ui.label(RichText::new("Sin repositorio git").weak());
            return;
        };
        let current = g.snapshot.clone().unwrap_or_else(|| g.head.clone());

        ui.horizontal_wrapped(|ui| {
            let title = if let Some(s) = &g.snapshot {
                format!("rama (solo lectura): {s}")
            } else if g.detached {
                format!("HEAD desacoplado ({})", g.head)
            } else {
                format!("rama: {}", g.head)
            };
            chip(ui, &title, accent(dark), Color32::WHITE);
            if g.snapshot.is_some() {
                ui.label(
                    RichText::new(format!("tu carpeta de trabajo está en «{}»", g.head))
                        .weak()
                        .size(12.0),
                );
            } else {
                if let Some((a, b)) = g
                    .branches
                    .iter()
                    .find(|b| b.is_head)
                    .and_then(|b| b.ahead_behind)
                {
                    if a + b > 0 {
                        ui.label(format!("{a} por delante, {b} por detrás"));
                    }
                }
                let n = g.dirty.len();
                if n > 0 {
                    ui.label(
                        RichText::new(format!("{n} cambios sin confirmar"))
                            .color(warn_color(ui.visuals().dark_mode)),
                    );
                } else {
                    ui.label(RichText::new("Sin cambios pendientes").weak());
                }
            }
        });
        if g.snapshot.is_none() && !g.head_summary.is_empty() {
            ui.label(RichText::new(&g.head_summary).weak().size(12.0));
        }
        if g.branches.len() > 1 || g.snapshot.is_some() {
            // Lista desplegable para elegir la rama que se carga en este lado.
            let current_label = if let Some(s) = &g.snapshot {
                format!("{s} (solo lectura)")
            } else {
                current.clone()
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new("Rama:").weak());
                egui::ComboBox::from_id_salt(id)
                    .selected_text(current_label)
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        for b in &g.branches {
                            let label = if b.is_head && g.snapshot.is_some() {
                                format!("{} (carpeta de trabajo)", b.name)
                            } else {
                                b.name.clone()
                            };
                            let hint = if b.is_head && g.snapshot.is_some() {
                                "Volver a la carpeta de trabajo"
                            } else if b.name == current {
                                "Rama cargada"
                            } else {
                                "Cargar esta rama"
                            };
                            let resp = ui
                                .selectable_label(b.name == current, label)
                                .on_hover_text(format!("{}\n{hint}", b.summary));
                            if resp.clicked() {
                                clicked = Some(b.name.clone());
                            }
                        }
                    });
            });
        }
        ui.label(
            RichText::new(g.root.display().to_string())
                .weak()
                .size(11.0),
        );
    });
    clicked
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_side(
    p: &Painter,
    rect: Rect,
    name: &str,
    depth: usize,
    is_dir: bool,
    open: bool,
    meta: &Meta,
    dirty: bool,
    contains_diff: bool,
    fg: Color32,
    dim: Color32,
    font: &FontId,
    name_col: Color32,
    reserve_icon: bool,
) -> f32 {
    let cy = rect.center().y;
    // En tema claro los ámbar vivos se lavan: se usan tonos más profundos.
    let light = fg.r() < 128;
    if dirty {
        p.circle_filled(pos2(rect.left() + 7.0, cy), 3.0, warn_color(!light));
    }

    // Columnas de metadatos calculadas con el ancho real del texto. Así el
    // peso y la fecha siguen legibles cuando el usuario aumenta la fuente.
    let meta_col = fg.lerp_to_gamma(dim, 0.35);
    let date_text = fmt_time(meta.modified);
    let size_text = if is_dir {
        "—".to_string()
    } else {
        human(meta.size)
    };
    let date_galley = p.layout_no_wrap(date_text, font.clone(), meta_col);
    let size_galley = p.layout_no_wrap(size_text, font.clone(), meta_col);
    let right = rect.right() - 8.0;
    let gap = (font.size * 0.55).clamp(6.0, 16.0);
    let date_left = right - date_galley.size().x;
    let size_right = date_left - gap;
    let size_left = size_right - size_galley.size().x;
    let meta_left = size_left;
    let icon_reserve = if reserve_icon { 28.0 } else { 4.0 };
    let name_right = (meta_left - icon_reserve).max(rect.left() + 48.0);
    let clip = Rect::from_min_max(rect.min, pos2(name_right, rect.bottom()));
    let x0 = rect.left() + 16.0 + depth as f32 * 16.0;
    let tx = x0 + 16.0;
    let icon_rect = Rect::from_center_size(pos2(x0 + 4.0, cy), vec2(13.0, 13.0));
    if is_dir {
        // Carpeta abierta/cerrada según su estado de expansión. Si contiene
        // diferencias, se tiñe de un naranja más intenso para distinguirla de
        // una carpeta realmente igual.
        let folder_col = if light {
            if contains_diff {
                Color32::from_rgb(186, 96, 40)
            } else {
                Color32::from_rgb(168, 122, 34)
            }
        } else if contains_diff {
            Color32::from_rgb(226, 126, 62)
        } else {
            Color32::from_rgb(222, 174, 68)
        };
        let icon = if open {
            Icon::FolderOpen
        } else {
            Icon::FolderClosed
        };
        paint_icon(&p.with_clip_rect(clip), icon_rect, icon, folder_col);
    } else {
        paint_icon(&p.with_clip_rect(clip), icon_rect, Icon::File, fg);
    }
    p.with_clip_rect(clip).text(
        pos2(tx, cy),
        Align2::LEFT_CENTER,
        name.to_string(),
        font.clone(),
        name_col,
    );
    // Metadatos sin negrita, pero con contraste suficiente sobre el tinte de la
    // fila: un punto por debajo del texto principal y muy por encima del gris
    // apagado anterior.
    p.galley(
        pos2(size_left, cy - size_galley.size().y / 2.0),
        size_galley,
        meta_col,
    );
    p.galley(
        pos2(date_left, cy - date_galley.size().y / 2.0),
        date_galley,
        meta_col,
    );
    meta_left
}

