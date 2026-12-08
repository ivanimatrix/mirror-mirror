#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod analysis;
mod dbcompare;
mod diffview;
mod gitinfo;
mod help;
pub use mirror_mirror::highlight;
pub use mirror_mirror::icons;
mod profiles;
mod remote;
mod scan;
pub mod sites;
mod tabs;
mod treeview;
mod update;
mod preferences;

use chrono;
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, FontId, Frame, Layout, Margin, Painter, Rect,
    RichText, Rounding, Sense, Stroke, Ui, Visuals,
};
use gitinfo::GitInfo;
use icons::{icon_button, menu_icon_item, paint_icon, Icon};
use image;
use profiles::{Profile, Session};
use regex;
use remote::{Auth, ConnInfo, Fs, Spec, CANCELLED};
use scan::{Entry, Meta, Status};
use sites::{SessionEditor, SiteEditor};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Instant, SystemTime};
use tabs::{ExtChange, FileRef, FileTab, PathPrompt, PendingSave, TabConfirm};
use treeview::{SideTree, TreeMsg};

/// Nombre de la familia de egui que se registra para la fuente del árbol.
pub(crate) const TREE_FONT_FAMILY: &str = "tree-font";
/// Nombre de la familia de egui que se registra para la fuente de archivos.
pub(crate) const FILE_FONT_FAMILY: &str = "file-font";

fn main() -> eframe::Result<()> {
    let icon = load_icon();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 840.0])
            .with_min_inner_size([900.0, 600.0])
            .with_title("Mirror Mirror")
            .with_icon(icon),
        ..Default::default()
    };
    eframe::run_native(
        "Mirror Mirror",
        options,
        Box::new(|cc| {
            let mut preferences = preferences::Preferences::load();
            let (tree_loaded, file_loaded) = install_fonts_with(
                &cc.egui_ctx,
                preferences
                    .tree_font_path
                    .as_deref()
                    .map(|path| (path, preferences.tree_font_index)),
                preferences
                    .file_font_path
                    .as_deref()
                    .map(|path| (path, preferences.file_font_index)),
            );
            let mut changed = false;
            if preferences.tree_font_path.is_some() && !tree_loaded {
                preferences.tree_font_path = None;
                preferences.tree_font_name = None;
                preferences.tree_font_index = 0;
                changed = true;
            }
            if preferences.file_font_path.is_some() && !file_loaded {
                preferences.file_font_path = None;
                preferences.file_font_name = None;
                preferences.file_font_index = 0;
                changed = true;
            }
            if changed {
                let _ = preferences.save();
            }
            apply_style(&cc.egui_ctx, preferences.dark);
            Ok(Box::new(App::with_preferences(preferences)))
        }),
    )
}

/// Carga el icono de la aplicación desde los assets embebidos.
fn load_icon() -> egui::IconData {
    // Intenta cargar el icono PNG de 256x256 (buen tamaño para ventana/tray).
    let png_bytes = include_bytes!("../assets/icon-256.png");
    let image = image::load_from_memory(png_bytes)
        .expect("icono PNG válido")
        .into_rgba8();
    let (width, height) = image.dimensions();
    egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    }
}

/// Formatea bytes en representación legible (KB, MB, GB).
fn format_bytes(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;
    if bytes >= GB {
        format!("{:.2} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.2} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.2} KB", bytes as f64 / KB as f64)
    } else {
        format!("{} B", bytes)
    }
}

// ───────────────────────────── Estilo ─────────────────────────────

fn accent(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(122, 152, 196)
    } else {
        Color32::from_rgb(47, 101, 160)
    }
}

/// Fuente negrita real para metadatos y jerarquía (egui no trae bold).
#[cfg(test)]
fn install_fonts(ctx: &egui::Context) {
    let _ = install_fonts_with(ctx, None, None);
}

/// Instala las fuentes de la interfaz y las fuentes personalizadas del árbol y
/// de la comparación de archivos. Devuelve si cada una se pudo cargar.
fn install_fonts_with(
    ctx: &egui::Context,
    tree_font: Option<(&str, u32)>,
    file_font: Option<(&str, u32)>,
) -> (bool, bool) {
    let mut defs = egui::FontDefinitions::default();
    defs.font_data.insert(
        "ui-bold".to_owned(),
        egui::FontData::from_static(include_bytes!("../assets/ui-bold.ttf")),
    );
    defs.families.insert(
        egui::FontFamily::Name("ui-bold".into()),
        vec!["ui-bold".to_owned(), "Ubuntu-Light".to_owned()],
    );

    fn add_custom(
        defs: &mut egui::FontDefinitions,
        source: Option<(&str, u32)>,
        slot: &str,
        family: &str,
        fallback: &str,
    ) -> bool {
        let Some((path, index)) = source else {
            return false;
        };
        let Ok(bytes) = std::fs::read(path) else {
            return false;
        };
        if ttf_parser::Face::parse(&bytes, index).is_err() {
            return false;
        }
        let mut data = egui::FontData::from_owned(bytes);
        data.index = index;
        defs.font_data.insert(slot.to_owned(), data);
        defs.families.insert(
            egui::FontFamily::Name(family.into()),
            vec![slot.to_owned(), fallback.to_owned()],
        );
        true
    }

    let tree_loaded = add_custom(
        &mut defs,
        tree_font,
        "tree-font",
        TREE_FONT_FAMILY,
        "Ubuntu-Light",
    );
    let file_loaded = add_custom(&mut defs, file_font, "file-font", FILE_FONT_FAMILY, "Hack");
    ctx.set_fonts(defs);
    (tree_loaded, file_loaded)
}

fn apply_style(ctx: &egui::Context, dark: bool) {
    ctx.set_visuals(if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    });
    ctx.style_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 4.0);
        s.spacing.button_padding = vec2(10.0, 4.0);
        // Estilo plano de la propuesta minimalista: sin esquinas redondeadas.
        let r = Rounding::same(0.0);
        s.visuals.window_rounding = r;
        s.visuals.menu_rounding = r;
        s.visuals.widgets.noninteractive.rounding = r;
        s.visuals.widgets.inactive.rounding = r;
        s.visuals.widgets.hovered.rounding = r;
        s.visuals.widgets.active.rounding = r;
        s.visuals.widgets.open.rounding = r;
        s.visuals.selection.bg_fill = accent(dark);
        s.visuals.panel_fill = if dark {
            Color32::from_rgb(24, 26, 31)
        } else {
            Color32::from_rgb(247, 248, 250)
        };
        s.visuals.extreme_bg_color = if dark {
            Color32::from_rgb(18, 20, 24)
        } else {
            Color32::from_rgb(255, 255, 255)
        };
        // Cabeceras y superficies planas, un punto por encima del fondo.
        s.visuals.widgets.noninteractive.bg_fill = if dark {
            Color32::from_rgb(32, 35, 41)
        } else {
            Color32::from_rgb(236, 238, 242)
        };
        s.visuals.widgets.noninteractive.bg_stroke = Stroke::new(
            1.0_f32,
            if dark {
                Color32::from_rgb(45, 49, 57)
            } else {
                Color32::from_rgb(214, 218, 224)
            },
        );
        s.visuals.widgets.inactive.bg_fill = if dark {
            Color32::from_rgb(38, 42, 49)
        } else {
            Color32::from_rgb(228, 231, 236)
        };
        s.visuals.widgets.hovered.bg_fill = if dark {
            Color32::from_rgb(48, 53, 62)
        } else {
            Color32::from_rgb(218, 222, 228)
        };
        s.visuals.widgets.active.bg_fill = if dark {
            Color32::from_rgb(56, 62, 72)
        } else {
            Color32::from_rgb(206, 211, 219)
        };
    });
}

/// Etiqueta de sección en mayúsculas, sobria.
fn section_label(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .strong()
            .size(9.5)
            .color(ui.visuals().weak_text_color()),
    );
}

/// Protocolo legible a partir de una descripción de origen.
fn proto_label(desc: &str) -> &'static str {
    if desc.starts_with("sftp") {
        "SFTP"
    } else if desc.starts_with("ftp") {
        "FTP"
    } else if desc.starts_with("git:") {
        "GIT"
    } else {
        "LOCAL"
    }
}

/// Relleno translúcido y sobrio de cada estado en la tabla de carpetas.
pub(crate) fn status_color(s: Status, dark: bool) -> Color32 {
    let (r, g, b, ad, al) = match s {
        // Contenido distinto: ámbar cálido.
        Status::Different => (206, 156, 78, 34, 46),
        // Igual contenido, distintos metadatos: violeta empolvado.
        Status::MetaOnly => (150, 128, 198, 32, 40),
        // Mismo texto, distintos saltos de línea: verde azulado.
        Status::EolOnly => (78, 162, 156, 30, 40),
        // Solo a un lado: azul y verde desaturados.
        Status::LeftOnly => (92, 132, 202, 32, 42),
        Status::RightOnly => (82, 156, 118, 30, 40),
        Status::Same => return Color32::TRANSPARENT,
    };
    Color32::from_rgba_unmultiplied(r, g, b, if dark { ad } else { al })
}

/// Ámbar de avisos legible en ambos temas (contraste >= 4.5:1).
pub(crate) fn warn_color(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(224, 170, 72)
    } else {
        Color32::from_rgb(146, 88, 10)
    }
}

/// Color legible de texto/icono para cada estado en el tema actual.
pub(crate) fn status_text(s: Status, dark: bool) -> Color32 {
    let pick = |d: (u8, u8, u8), l: (u8, u8, u8)| {
        let (r, g, b) = if dark { d } else { l };
        Color32::from_rgb(r, g, b)
    };
    match s {
        // Ámbar cálido.
        Status::Different => pick((224, 184, 106), (128, 88, 16)),
        // Violeta empolvado.
        Status::MetaOnly => pick((184, 164, 232), (108, 86, 162)),
        // Verde azulado.
        Status::EolOnly => pick((116, 200, 194), (28, 106, 102)),
        // Azul desaturado.
        Status::LeftOnly => pick((136, 168, 232), (56, 102, 172)),
        // Verde desaturado.
        Status::RightOnly => pick((126, 196, 158), (34, 108, 74)),
        Status::Same => pick((168, 122, 34), (128, 88, 16)),
    }
}

/// Etiqueta de lado (IZQ/DER) con fondo tenue y esquinas suaves.
fn side_tag(ui: &mut Ui, text: &str, col: Color32) {
    Frame::none()
        .fill(col.gamma_multiply(0.20))
        .rounding(6.0)
        .inner_margin(Margin::symmetric(5.0, 1.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).strong().size(8.5).color(col));
        });
}

/// Texto corto del estado de comparación.
fn status_label(status: Status, has_diff: bool) -> &'static str {
    match (status, has_diff) {
        (Status::Same, true) => "distinto",
        (Status::Same, false) => "igual",
        (Status::Different, _) => "distinto",
        (Status::MetaOnly, _) => "metadatos",
        (Status::EolOnly, _) => "saltos",
        (Status::LeftOnly, _) => "solo izq.",
        (Status::RightOnly, _) => "solo der.",
    }
}

/// Chip de estado con los colores ya definidos por la aplicación.
fn status_badge(ui: &mut Ui, status: Status, has_diff: bool, dark: bool) {
    let eff = if status == Status::Same && has_diff {
        Status::Different
    } else {
        status
    };
    let neutral = status == Status::Same && !has_diff;
    let fg = if neutral {
        ui.visuals().weak_text_color()
    } else {
        status_text(eff, dark)
    };
    let fill = if neutral {
        Color32::TRANSPARENT
    } else {
        status_color(eff, dark)
    };
    Frame::none()
        .fill(fill)
        .rounding(9.0)
        .inner_margin(Margin::symmetric(7.0, 2.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(6.0, 6.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 2.5, fg);
                ui.label(
                    RichText::new(status_label(status, has_diff))
                        .size(9.0)
                        .color(fg),
                );
            });
        });
}

/// Diff compacto: solo bloques con cambios (sin líneas de contexto).
fn diff_preview(a: &str, b: &str) -> Vec<PreviewLine> {
    use similar::{ChangeTag, TextDiff};
    // Normaliza saltos de línea para no marcar todo el archivo como cambiado.
    let norm = |t: &str| t.replace("\r\n", "\n").replace('\r', "\n");
    let (a, b) = (norm(a), norm(b));
    let diff = TextDiff::from_lines(&a, &b);
    let mut out: Vec<PreviewLine> = Vec::new();
    for (gi, group) in diff.grouped_ops(0).iter().enumerate() {
        if gi > 0 {
            out.push(PreviewLine {
                old: None,
                new: None,
                kind: 3,
                text: String::new(),
            });
        }
        for op in group {
            for change in diff.iter_changes(op) {
                let (kind, old, new) = match change.tag() {
                    ChangeTag::Delete => (1, change.old_index(), None),
                    ChangeTag::Insert => (2, None, change.new_index()),
                    ChangeTag::Equal => continue,
                };
                out.push(PreviewLine {
                    old: old.map(|i| i + 1),
                    new: new.map(|i| i + 1),
                    kind,
                    text: change.value().trim_end_matches(['\n', '\r']).to_string(),
                });
                if out.len() >= 160 {
                    return out;
                }
            }
        }
    }
    // Respaldo: si el motor no devolvió bloques pero los textos difieren,
    // compara línea a línea para no quedarnos sin mostrar nada.
    if out.is_empty() && a != b {
        let al: Vec<&str> = a.lines().collect();
        let bl: Vec<&str> = b.lines().collect();
        let n = al.len().max(bl.len());
        let mut last_was_diff = false;
        for i in 0..n {
            let la = al.get(i).copied();
            let lb = bl.get(i).copied();
            if la != lb {
                if !last_was_diff && !out.is_empty() {
                    out.push(PreviewLine {
                        old: None,
                        new: None,
                        kind: 3,
                        text: String::new(),
                    });
                }
                if let Some(l) = la {
                    out.push(PreviewLine {
                        old: Some(i + 1),
                        new: None,
                        kind: 1,
                        text: l.to_string(),
                    });
                }
                if let Some(l) = lb {
                    out.push(PreviewLine {
                        old: None,
                        new: Some(i + 1),
                        kind: 2,
                        text: l.to_string(),
                    });
                }
                last_was_diff = true;
            } else {
                last_was_diff = false;
            }
            if out.len() >= 160 {
                break;
            }
        }
    }
    out
}

/// Contenido de un único lado (elemento que solo existe en uno).
fn single_preview(a: &str) -> Vec<PreviewLine> {
    a.lines()
        .take(200)
        .enumerate()
        .map(|(i, l)| PreviewLine {
            old: Some(i + 1),
            new: None,
            kind: 0,
            text: l.to_string(),
        })
        .collect()
}

/// Tamaños de ambos lados en una sola línea.
fn size_line(is_dir: bool, left: Option<u64>, right: Option<u64>) -> String {
    let fmt = |s: Option<u64>| s.map(format_bytes).unwrap_or_else(|| "—".to_string());
    if is_dir {
        "carpeta".to_string()
    } else {
        format!("{} — {}", fmt(left), fmt(right))
    }
}

/// Al intercambiar los lados, un elemento que estaba solo a la izquierda pasa a
/// estar solo a la derecha y viceversa. Los demás estados no cambian.
fn swapped_status(s: Status) -> Status {
    match s {
        Status::LeftOnly => Status::RightOnly,
        Status::RightOnly => Status::LeftOnly,
        other => other,
    }
}

/// Ícono central de comparación. Una carpeta con el mismo nombre pero que
/// contiene diferencias se marca como «≠» (no como «=»), aunque ella misma
/// exista igual en ambos lados.
fn status_glyph(status: Status, folder_diff: bool) -> Icon {
    match status {
        // Misma carpeta en ambos lados pero con diferencias dentro -> «≠».
        Status::Same if folder_diff => Icon::Neq,
        Status::Same => Icon::Eq,
        Status::Different => Icon::Neq,
        Status::MetaOnly => Icon::Approx,
        Status::EolOnly => Icon::Return,
        Status::LeftOnly => Icon::TriL,
        Status::RightOnly => Icon::TriR,
    }
}

// ───────────────────────────── Utilidades ─────────────────────────────

fn human(n: u64) -> String {
    const U: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < 3 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

fn fmt_time(t: Option<SystemTime>) -> String {
    t.map(|t| {
        chrono::DateTime::<chrono::Local>::from(t)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    })
    .unwrap_or_default()
}

// ───────────────────────────── Configuración de origen ─────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum SrcKind {
    Local,
    Sftp,
    Ftp,
}

impl SrcKind {
    fn name(self) -> &'static str {
        match self {
            SrcKind::Local => "Local",
            SrcKind::Sftp => "SFTP (SSH)",
            SrcKind::Ftp => "FTP",
        }
    }
}

fn auth_name(a: Auth) -> &'static str {
    match a {
        Auth::Password => "Contraseña",
        Auth::Key => "Clave privada",
        Auth::Agent => "Agente SSH",
    }
}

/// Datos que el usuario escribe para un lado. Las credenciales solo viven en memoria.
#[derive(Clone)]
struct SourceCfg {
    kind: SrcKind,
    path: String,
    host: String,
    port: String,
    user: String,
    password: String,
    auth: Auth,
    key_path: String,
    passphrase: String,
    remote_path: String,
    /// Guardar la contraseña en el llavero del sistema junto con la sesión.
    remember_pw: bool,
    /// Se pone en true cuando se carga un sitio desde el desplegable; el panel
    /// se simplifica para mostrar solo Ruta remota + Listar + Navegar.
    site_just_loaded: bool,
    /// Nombre del sitio cargado (para mostrarlo en la etiqueta).
    site_name: String,
}

impl SourceCfg {
    fn new() -> Self {
        Self {
            kind: SrcKind::Local,
            path: String::new(),
            host: String::new(),
            port: "22".into(),
            user: String::new(),
            password: String::new(),
            auth: Auth::Password,
            key_path: "~/.ssh/id_ed25519".into(),
            passphrase: String::new(),
            remote_path: String::new(),
            remember_pw: false,
            site_just_loaded: false,
            site_name: String::new(),
        }
    }

    fn to_spec(&self) -> Result<Spec, String> {
        if self.kind == SrcKind::Local {
            let p = PathBuf::from(self.path.trim());
            return if p.is_dir() {
                Ok(Spec::Local(p))
            } else {
                Err("la ruta local no es una carpeta existente".into())
            };
        }
        let host = self.host.trim().to_string();
        if host.is_empty() {
            return Err("falta el host".into());
        }
        let port: u16 = self
            .port
            .trim()
            .parse()
            .map_err(|_| "puerto inválido".to_string())?;
        let info = ConnInfo {
            host,
            port,
            user: self.user.trim().to_string(),
            password: self.password.clone(),
            auth: self.auth,
            key_path: self.key_path.trim().to_string(),
            passphrase: self.passphrase.clone(),
            remote_path: self.remote_path.trim().to_string(),
        };
        Ok(if self.kind == SrcKind::Sftp {
            Spec::Sftp(info)
        } else {
            Spec::Ftp(info)
        })
    }

    /// Datos de un lado para guardar en una sesión (la contraseña nunca va aquí: va al llavero).
    fn to_profile(&self, name: &str) -> Profile {
        Profile {
            name: name.to_string(),
            kind: match self.kind {
                SrcKind::Local => "local",
                SrcKind::Sftp => "sftp",
                SrcKind::Ftp => "ftp",
            }
            .into(),
            path: self.path.clone(),
            host: self.host.clone(),
            port: self.port.clone(),
            user: self.user.clone(),
            auth: match self.auth {
                Auth::Password => "password",
                Auth::Key => "key",
                Auth::Agent => "agent",
            }
            .into(),
            key_path: self.key_path.clone(),
            remote_path: self.remote_path.clone(),
            remember_pw: self.remember_pw,
            last_used: None,
        }
    }

    /// Secreto que corresponde a este origen (contraseña o frase de la clave).
    fn secret(&self) -> Option<&str> {
        match self.kind {
            SrcKind::Local => None,
            SrcKind::Ftp => Some(&self.password),
            SrcKind::Sftp => match self.auth {
                Auth::Password => Some(&self.password),
                Auth::Key => Some(&self.passphrase),
                Auth::Agent => None,
            },
        }
    }

    /// Rellena el formulario con un perfil. Si el perfil recuerda la contraseña, la
    /// lee del llavero del sistema. Devuelve un aviso si algo falló.
    fn apply_profile(&mut self, p: &Profile) -> Option<String> {
        self.kind = match p.kind.as_str() {
            "sftp" => SrcKind::Sftp,
            "ftp" => SrcKind::Ftp,
            _ => SrcKind::Local,
        };
        self.path = p.path.clone();
        self.host = p.host.clone();
        self.port = if p.port.is_empty() {
            "22".into()
        } else {
            p.port.clone()
        };
        self.user = p.user.clone();
        self.auth = match p.auth.as_str() {
            "key" => Auth::Key,
            "agent" => Auth::Agent,
            _ => Auth::Password,
        };
        if !p.key_path.is_empty() {
            self.key_path = p.key_path.clone();
        }
        self.remote_path = p.remote_path.clone();
        self.password.clear();
        self.passphrase.clear();
        self.remember_pw = p.remember_pw && self.kind != SrcKind::Local;
        if !self.remember_pw {
            return None;
        }
        match profiles::load_secret(&p.name) {
            Ok(Some(s)) => {
                if self.kind == SrcKind::Sftp && self.auth == Auth::Key {
                    self.passphrase = s;
                } else {
                    self.password = s;
                }
                None
            }
            Ok(None) => Some(
                "No hay contraseña guardada en el llavero para este perfil: escríbela de nuevo"
                    .into(),
            ),
            Err(e) => Some(format!(
                "No se pudo leer {}: {e}",
                profiles::keyring_backend()
            )),
        }
    }
}

// ───────────────────────────── Aplicación ─────────────────────────────

#[derive(Clone, Copy)]
enum BranchAction {
    /// Ver el contenido de la rama sin tocar los archivos.
    Snapshot,
    /// `git checkout` real de la carpeta.
    Checkout,
    /// Volver a la carpeta de trabajo.
    Work,
}

#[derive(Clone)]
struct BranchPrompt {
    left: bool,
    branch: String,
    /// La rama pulsada es la que está activa en la carpeta de trabajo.
    is_head: bool,
    dirty: usize,
}

/// Diálogo para guardar una sesión (nuevo nombre o "guardar como").
#[derive(Clone)]
struct SessionSavePrompt {
    /// Nombre propuesto para la sesión.
    name: String,
    /// Si es true, es "Guardar sesión como…"; si false, es "Guardar sesión" para nueva sesión.
    save_as: bool,
    /// Error de validación (nombre vacío, duplicado, etc.).
    error: Option<String>,
}

struct ScanResult {
    entries: Vec<Entry>,
    git_l: Option<GitInfo>,
    git_r: Option<GitInfo>,
}

/// Tamaño máximo de archivo que se copia (se carga entero en memoria).
const COPY_MAX: u64 = 256 * 1024 * 1024;

#[derive(Clone)]
struct CopyItem {
    rel: PathBuf,
    is_dir: bool,
    mtime: Option<SystemTime>,
}

struct CopyPlan {
    from_left: bool,
    items: Vec<CopyItem>,
    new_files: usize,
    replaced: usize,
    dirs: usize,
    skipped: usize,
    bytes: u64,
    src: String,
    dst: String,
    remote: bool,
}

struct CopyReport {
    files: usize,
    dirs: usize,
    errors: Vec<String>,
}

/// Lado cuyas diferencias se van a seleccionar en la tabla de carpetas.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) enum DiffSide {
    #[default]
    Both,
    Left,
    Right,
}

/// Una coincidencia del buscador de carpetas/archivos.
#[derive(Clone)]
struct SearchMatch {
    rel: PathBuf,
    is_dir: bool,
    left: bool,
    right: bool,
    /// Índice en `App::entries` cuando se busca en la tabla de comparación.
    entry: Option<usize>,
}

/// Estado del diálogo de búsqueda en la vista de carpetas.
struct SearchPrompt {
    query: String,
    last_query: String,
    matches: Vec<SearchMatch>,
    sel: usize,
    focus: bool,
    /// 0 = todo, 1 = carpetas, 2 = archivos.
    kind: u8,
    only_diff: bool,
    both: bool,
    exact: bool,
    /// Interpretar la consulta como expresión regular.
    regex: bool,
    last_regex: bool,
    last_exact: bool,
    regex_error: Option<String>,
    /// Diff precargado del resultado seleccionado (ruta, líneas).
    preview: Option<(PathBuf, Vec<PreviewLine>)>,
}

/// Una línea del diff de la vista previa.
#[derive(Clone)]
struct PreviewLine {
    old: Option<usize>,
    new: Option<usize>,
    /// 0 = igual, 1 = eliminada, 2 = añadida, 3 = separador de bloque.
    kind: u8,
    text: String,
}

impl SearchPrompt {
    fn new() -> Self {
        Self {
            query: String::new(),
            last_query: String::new(),
            matches: Vec::new(),
            sel: 0,
            focus: true,
            kind: 0,
            only_diff: false,
            both: false,
            exact: false,
            regex: false,
            last_regex: false,
            last_exact: false,
            regex_error: None,
            preview: None,
        }
    }
}

/// Modo de sincronización.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum SyncMode {
    #[default]
    LeftToRight,
    RightToLeft,
    Bidirectional,
}

/// Opciones de sincronización.
#[derive(Clone)]
struct SyncOptions {
    mode: SyncMode,
    copy_new: bool,
    update_modified: bool,
    delete_orphans: bool,
    exclusions: String, // Patrones glob, uno por línea
}

impl Default for SyncOptions {
    fn default() -> Self {
        // Por defecto se copian nuevos y se actualizan modificados; borrar
        // huérfanos es destructivo y queda desactivado salvo que se pida.
        Self {
            mode: SyncMode::default(),
            copy_new: true,
            update_modified: true,
            delete_orphans: false,
            exclusions: String::new(),
        }
    }
}

/// Plan de sincronización (resultado del dry-run).
struct SyncPlan {
    items: Vec<SyncItem>,
    stats: SyncStats,
    src_desc: String,
    dst_desc: String,
    remote: bool,
}

/// Acción individual en un plan de sincronización.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SyncAction {
    CopyNew,  // Archivo nuevo en origen -> copiar a destino
    Update,   // Archivo modificado -> actualizar en destino
    Delete,   // Archivo solo en destino -> borrar
    Skip,     // Idéntico -> no hacer nada
    Conflict, // Modificado en ambos lados (bidireccional) -> requiere decisión
}

/// Elemento del plan de sincronización.
struct SyncItem {
    rel: PathBuf,
    is_dir: bool,
    action: SyncAction,
    left_meta: Option<Meta>,
    right_meta: Option<Meta>,
    /// Para copiar/actualizar: `true` = copiar de izquierda a derecha.
    /// Para borrar: `true` = borrar del lado izquierdo.
    from_left: bool,
    size: u64,
}

static EMPTY_SYNC_STATS: SyncStats = SyncStats {
    copy_new: 0,
    update: 0,
    delete: 0,
    skip: 0,
    conflict: 0,
    bytes: 0,
};

/// Estadísticas del plan de sincronización.
#[derive(Default)]
struct SyncStats {
    copy_new: usize,
    update: usize,
    delete: usize,
    skip: usize,
    conflict: usize,
    bytes: u64,
}

/// Operaciones de gestión de archivos y carpetas dentro de un lado.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ManageAct {
    NewDir,
    NewFile,
    Rename,
    Delete,
}

#[derive(Clone)]
struct ManagePrompt {
    left: bool,
    act: ManageAct,
    /// Para crear: carpeta contenedora. Para renombrar o borrar: el elemento.
    rel: PathBuf,
    /// Nombre actual (renombrar) o nuevo nombre (crear).
    name: String,
    is_dir: bool,
    error: Option<String>,
    focus: bool,
}

/// Elemento seleccionado para borrado por lotes.
#[derive(Clone)]
struct DeleteItem {
    rel: PathBuf,
    is_dir: bool,
    in_left: bool,
    in_right: bool,
}

/// Diálogo de borrado por lotes de la selección (uno o ambos lados).
struct DeletePrompt {
    items: Vec<DeleteItem>,
    left: bool,
    right: bool,
    error: Option<String>,
}

impl DeletePrompt {
    fn from_selection(
        entries: &[Entry],
        selected: &BTreeSet<usize>,
        can_l: bool,
        can_r: bool,
        side: Option<bool>,
    ) -> Option<Self> {
        let rows: Vec<(PathBuf, bool, bool, bool)> = selected
            .iter()
            .filter_map(|&i| entries.get(i))
            .map(|e| (e.rel.clone(), e.is_dir, e.left.is_some(), e.right.is_some()))
            .collect();
        Self::from_rows(rows, can_l, can_r, side)
    }

    /// Construye el borrado por lotes a partir de `(ruta, es_carpeta, está_izq, está_der)`.
    /// Si se elige una carpeta junto con elementos de su interior, solo se
    /// conserva la carpeta: borrarla ya elimina todo su contenido.
    fn from_rows(
        rows: Vec<(PathBuf, bool, bool, bool)>,
        can_l: bool,
        can_r: bool,
        side: Option<bool>,
    ) -> Option<Self> {
        let mut all: Vec<DeleteItem> = rows
            .into_iter()
            .map(|(rel, is_dir, in_left, in_right)| DeleteItem {
                rel,
                is_dir,
                in_left,
                in_right,
            })
            .collect();
        if all.is_empty() {
            return None;
        }
        // Si el borrado viene de un panel concreto, solo cuentan los elementos
        // que existen en ese panel.
        if let Some(s) = side {
            all.retain(|i| if s { i.in_left } else { i.in_right });
            if all.is_empty() {
                return None;
            }
        }
        // De menos a más profundo, conservando solo los elementos que no
        // estén contenidos en otra carpeta ya seleccionada.
        all.sort_by(|a, b| a.rel.components().count().cmp(&b.rel.components().count()));
        let mut items: Vec<DeleteItem> = Vec::new();
        for it in all {
            if items.iter().any(|kept| it.rel.starts_with(&kept.rel)) {
                continue;
            }
            items.push(it);
        }
        // Profundidad descendente: se borran primero los hijos y luego el padre.
        items.reverse();
        let exists_l = items.iter().any(|i| i.in_left);
        let exists_r = items.iter().any(|i| i.in_right);
        Some(Self {
            items,
            left: can_l && exists_l && side != Some(false),
            right: can_r && exists_r && side != Some(true),
            error: None,
        })
    }
}

/// Diálogo de propiedades (información del archivo/carpeta).
struct PropertiesDialog {
    /// `true` = lado izquierdo, `false` = lado derecho.
    left: bool,
    /// Ruta relativa del elemento.
    rel: PathBuf,
    /// `true` si es carpeta.
    is_dir: bool,
    /// Metadatos del lado correspondiente (si existe en ese lado).
    meta: Option<Meta>,
    /// Ruta absoluta resuelta (para locales/git) o remota.
    abs_path: String,
    /// Para carpetas: (tamaño total recursivo, número de archivos) según el lado.
    dir_size: Option<(u64, usize)>,
}

impl PropertiesDialog {
    fn new(left: bool, e: &Entry, spec: &Option<Spec>, entries: &[Entry]) -> Self {
        let meta = if left { &e.left } else { &e.right };
        let abs = if let Some(spec) = spec {
            match spec {
                Spec::Local(root) => root.join(&e.rel).to_string_lossy().to_string(),
                Spec::Git { dir, .. } => format!("git:{}", dir.join(&e.rel).to_string_lossy()),
                Spec::Sftp(c) | Spec::Ftp(c) => {
                    format!(
                        "{}://{}@{}:{}/{}",
                        if matches!(spec, Spec::Sftp(_)) {
                            "sftp"
                        } else {
                            "ftp"
                        },
                        c.user,
                        c.host,
                        c.port,
                        e.rel.to_string_lossy()
                    )
                }
            }
        } else {
            String::new()
        };
        // Las carpetas no tienen un tamaño propio útil: se suma el de su
        // contenido usando los metadatos ya escaneados (sin E/S adicional).
        let dir_size = if e.is_dir && meta.is_some() {
            Some(folder_size(entries, &e.rel, left))
        } else {
            None
        };
        Self {
            left,
            rel: e.rel.clone(),
            is_dir: e.is_dir,
            meta: meta.clone(),
            abs_path: abs,
            dir_size,
        }
    }
}

/// Tamaño recursivo (bytes, número de archivos) de una carpeta en un lado,
/// calculado a partir de las entradas ya escaneadas.
fn folder_size(entries: &[Entry], rel: &Path, left: bool) -> (u64, usize) {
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
fn content_diff_paths(entries: &[Entry]) -> HashSet<PathBuf> {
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

/// Estado del diálogo de sincronización (dos pasos: dry-run y confirmación).
struct SyncPrompt {
    /// Paso actual: 0 = configuración/dry-run, 1 = revisar plan/confirmar.
    step: usize,
    /// Opciones elegidas por el usuario.
    options: SyncOptions,
    /// Plan calculado en el dry-run (solo en step 1).
    plan: Option<SyncPlan>,
    /// Mensaje de error si el dry-run falla.
    error: Option<String>,
    /// Indica si se está calculando el dry-run.
    loading: bool,
    /// Canal para recibir el resultado del dry-run en segundo plano.
    rx: Option<Receiver<Result<SyncPlan, String>>>,
}

impl SyncPrompt {
    fn new() -> Self {
        Self {
            step: 0,
            options: SyncOptions::default(),
            plan: None,
            error: None,
            loading: false,
            rx: None,
        }
    }
}

/// Explorador de carpetas de un sitio remoto (SFTP/FTP). Permite recorrer el
/// servidor y elegir la carpeta que se cargará en ese lado.
struct RemoteBrowser {
    left: bool,
    kind: SrcKind,
    host: String,
    port: String,
    user: String,
    password: String,
    auth: Auth,
    key_path: String,
    passphrase: String,
    /// Carpeta que se está mostrando (lo que se escribirá en «Ruta remota»).
    path: String,
    /// Texto editable de la ruta (Enter o «Ir» para saltar).
    path_edit: String,
    rows: Vec<(String, bool)>,
    selected: Option<String>,
    loading: bool,
    error: Option<String>,
    rx: Option<Receiver<Result<(String, Vec<(String, bool)>), String>>>,
}

impl RemoteBrowser {
    fn conn_info(&self, path: &str) -> ConnInfo {
        let default_port = if self.kind == SrcKind::Sftp { 22 } else { 21 };
        ConnInfo {
            host: self.host.clone(),
            port: self.port.trim().parse().unwrap_or(default_port),
            user: self.user.clone(),
            password: self.password.clone(),
            auth: self.auth,
            key_path: self.key_path.clone(),
            passphrase: self.passphrase.clone(),
            remote_path: path.trim().to_string(),
        }
    }
}

/// Une una carpeta remota con un nombre, usando siempre «/».
fn join_remote(base: &str, name: &str) -> String {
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
fn parent_remote(path: &str) -> String {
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
fn start_browse_list(b: &mut RemoteBrowser, ctx: &egui::Context) {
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

#[derive(Clone, Copy)]
enum OpKind {
    Copy,
    Save,
    Undo,
    Manage,
}

/// Resultado de una operación en segundo plano.
enum OpOutcome {
    Copy(CopyReport),
    /// Guardado hecho; `prev` es el contenido que tenía el archivo antes (None = no existía).
    Saved {
        prev: Option<Vec<u8>>,
    },
    Restored,
    /// Crear, renombrar o borrar terminó; lleva el mensaje para la barra de estado.
    Managed(String),
}

/// Un guardado que se puede deshacer: contiene lo que había antes en el destino.
struct SaveRecord {
    file: FileRef,
    /// Lado donde se guardó (solo para mostrarlo).
    left: bool,
    prev: Option<Arc<Vec<u8>>>,
    when: String,
}

enum MenuAct {
    ToRight,
    ToLeft,
    Diff,
}

fn copy_one(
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

fn validate_name(name: &str) -> Result<(), String> {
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
fn manage_parent(entries: &[Entry], e: &Entry, left: bool) -> PathBuf {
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
fn nearest_existing_dir(entries: &[Entry], rel: &Path, left: bool) -> PathBuf {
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
fn match_exclusions(rel: &Path, exclusions: &str) -> bool {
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
fn glob_match(text: &str, pattern: &str) -> bool {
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

/// Calcula el plan de sincronización (dry-run).
fn compute_sync_plan(
    entries: Vec<Entry>,
    options: &SyncOptions,
    spec_l: &Spec,
    spec_r: &Spec,
    cancel: &AtomicBool,
) -> Result<SyncPlan, String> {
    let mut items = Vec::new();
    let mut stats = SyncStats::default();

    for e in entries {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }

        // Saltar exclusiones.
        if match_exclusions(&e.rel, &options.exclusions) {
            continue;
        }

        let in_l = e.left.is_some();
        let in_r = e.right.is_some();

        // Decide la acción y de qué lado a cuál se mueve.
        // `from_left` = copiar de izquierda a derecha / borrar de izquierda.
        let (action, from_left): (SyncAction, bool) = match options.mode {
            SyncMode::LeftToRight => {
                if in_l && !in_r {
                    if options.copy_new {
                        (SyncAction::CopyNew, true)
                    } else {
                        (SyncAction::Skip, true)
                    }
                } else if in_l && in_r {
                    if !e.is_dir && e.status != Status::Same && options.update_modified {
                        (SyncAction::Update, true)
                    } else {
                        (SyncAction::Skip, true)
                    }
                } else {
                    // solo a la derecha: huérfano en el destino
                    if options.delete_orphans {
                        (SyncAction::Delete, false) // borrar del lado derecho
                    } else {
                        (SyncAction::Skip, false)
                    }
                }
            }
            SyncMode::RightToLeft => {
                if in_r && !in_l {
                    if options.copy_new {
                        (SyncAction::CopyNew, false)
                    } else {
                        (SyncAction::Skip, false)
                    }
                } else if in_l && in_r {
                    if !e.is_dir && e.status != Status::Same && options.update_modified {
                        (SyncAction::Update, false)
                    } else {
                        (SyncAction::Skip, false)
                    }
                } else {
                    // solo a la izquierda: huérfano en el destino
                    if options.delete_orphans {
                        (SyncAction::Delete, true) // borrar del lado izquierdo
                    } else {
                        (SyncAction::Skip, true)
                    }
                }
            }
            SyncMode::Bidirectional => {
                if in_l && !in_r {
                    if options.copy_new {
                        (SyncAction::CopyNew, true)
                    } else {
                        (SyncAction::Skip, true)
                    }
                } else if in_r && !in_l {
                    if options.copy_new {
                        (SyncAction::CopyNew, false)
                    } else {
                        (SyncAction::Skip, false)
                    }
                } else {
                    // existe en ambos lados
                    if !e.is_dir && e.status != Status::Same {
                        // Sin un ancestro común, un cambio en ambos lados es un
                        // conflicto que se deja para decisión manual.
                        if options.update_modified {
                            (SyncAction::Conflict, true)
                        } else {
                            (SyncAction::Skip, true)
                        }
                    } else {
                        (SyncAction::Skip, true)
                    }
                }
            }
        };

        if action == SyncAction::Skip {
            stats.skip += 1;
            continue;
        }

        // Tamaño: el del archivo origen (copiar) o el del destino (borrar).
        let size = if from_left {
            e.left.as_ref().map_or(0, |m| m.size)
        } else {
            e.right.as_ref().map_or(0, |m| m.size)
        };

        match action {
            SyncAction::CopyNew => stats.copy_new += 1,
            SyncAction::Update => stats.update += 1,
            SyncAction::Delete => stats.delete += 1,
            SyncAction::Conflict => stats.conflict += 1,
            SyncAction::Skip => {}
        }
        stats.bytes += size;

        items.push(SyncItem {
            rel: e.rel.clone(),
            is_dir: e.is_dir,
            action,
            left_meta: e.left.clone(),
            right_meta: e.right.clone(),
            from_left,
            size,
        });
    }

    Ok(SyncPlan {
        items,
        stats,
        src_desc: match options.mode {
            SyncMode::LeftToRight => spec_l.describe(),
            SyncMode::RightToLeft => spec_r.describe(),
            SyncMode::Bidirectional => format!("{} <-> {}", spec_l.describe(), spec_r.describe()),
        },
        dst_desc: match options.mode {
            SyncMode::LeftToRight => spec_r.describe(),
            SyncMode::RightToLeft => spec_l.describe(),
            SyncMode::Bidirectional => format!("{} <-> {}", spec_l.describe(), spec_r.describe()),
        },
        remote: spec_l.is_remote() || spec_r.is_remote(),
    })
}

/// Ejecuta el plan de sincronización real.
fn execute_sync_plan(
    plan: SyncPlan,
    spec_l: &Spec,
    spec_r: &Spec,
    cancel: &AtomicBool,
    progress: &AtomicUsize,
    ctx: &egui::Context,
) -> Result<OpOutcome, String> {
    let mut left_fs = remote::connect(spec_l)?;
    let mut right_fs = remote::connect(spec_r)?;
    let mut ensured = HashSet::new();
    let mut report = CopyReport {
        files: 0,
        dirs: 0,
        errors: Vec::new(),
    };

    // Copias/actualizaciones primero (padres antes que hijos), borrados después
    // (hijos antes que padres) para que las carpetas puedan vaciarse.
    let mut copies: Vec<&SyncItem> = Vec::new();
    let mut deletes: Vec<&SyncItem> = Vec::new();
    for item in &plan.items {
        match item.action {
            SyncAction::CopyNew | SyncAction::Update => copies.push(item),
            SyncAction::Delete => deletes.push(item),
            SyncAction::Conflict | SyncAction::Skip => {}
        }
    }
    deletes.sort_by(|a, b| b.rel.components().count().cmp(&a.rel.components().count()));

    for item in copies {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        let (src_fs, dst_fs): (&mut dyn Fs, &mut dyn Fs) = if item.from_left {
            (&mut *left_fs, &mut *right_fs)
        } else {
            (&mut *right_fs, &mut *left_fs)
        };
        let src_mtime = if item.from_left {
            item.left_meta.as_ref().and_then(|m| m.modified)
        } else {
            item.right_meta.as_ref().and_then(|m| m.modified)
        };
        let copy_item = CopyItem {
            rel: item.rel.clone(),
            is_dir: item.is_dir,
            mtime: src_mtime,
        };
        if let Err(err) = copy_one(src_fs, dst_fs, &copy_item, &mut ensured) {
            report
                .errors
                .push(format!("{}: {}", item.rel.display(), err));
        } else if item.is_dir {
            report.dirs += 1;
        } else {
            report.files += 1;
        }
        progress.fetch_add(1, Ordering::Relaxed);
        ctx.request_repaint();
    }

    for item in deletes {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        let dst_fs: &mut dyn Fs = if item.from_left {
            &mut *left_fs
        } else {
            &mut *right_fs
        };
        if item.is_dir {
            if let Err(err) = dst_fs.remove_dir(&item.rel) {
                report
                    .errors
                    .push(format!("{} (carpeta): {}", item.rel.display(), err));
            } else {
                report.dirs += 1;
            }
        } else if let Err(err) = dst_fs.remove_file(&item.rel) {
            report
                .errors
                .push(format!("{}: {}", item.rel.display(), err));
        } else {
            report.files += 1;
        }
        progress.fetch_add(1, Ordering::Relaxed);
        ctx.request_repaint();
    }

    Ok(OpOutcome::Copy(report))
}

fn git_for(spec: &Spec) -> Option<GitInfo> {
    let mut g = gitinfo::read(spec.git_dir()?)?;
    if let Spec::Git { branch, .. } = spec {
        g.snapshot = Some(branch.clone());
        g.dirty.clear();
    }
    Some(g)
}

/// Rectángulos de widgets registrados durante las pruebas headless de egui.
#[cfg(test)]
#[derive(Default)]
struct DbgRects {
    rows: Vec<Rect>,
    toolbar_delete: Option<Rect>,
    dialog_delete: Option<Rect>,
    context_delete: Option<Rect>,
    search_button: Option<Rect>,
    compare_button: Option<Rect>,
}

struct App {
    cfg_l: SourceCfg,
    cfg_r: SourceCfg,
    sessions: Vec<Session>,
    session_name: String,
    /// Orígenes de la última comparación terminada (los usa «Refrescar»).
    spec_l: Option<Spec>,
    spec_r: Option<Spec>,
    /// Rectángulos de widgets para las pruebas de interacción (solo `cfg(test)`).
    #[cfg(test)]
    dbg: DbgRects,
    /// Orígenes de la comparación en curso.
    pending: Option<(Spec, Spec)>,
    cancel: Arc<AtomicBool>,
    entries: Vec<Entry>,
    /// Sube cada vez que cambian las filas comparadas (invalida cachés de vista).
    entries_version: u64,
    /// Caché del filtro «Solo contenido»: rutas con diferencia real y sus carpetas.
    content_cache: Option<(u64, HashSet<PathBuf>)>,
    git_l: Option<GitInfo>,
    git_r: Option<GitInfo>,
    only_diff: bool,
    /// Con «Solo diferencias», oculta además las que solo difieren en saltos de
    /// línea o metadatos (muestra únicamente diferencias de contenido).
    content_only: bool,
    deep: bool,
    scanning: bool,
    rx: Option<Receiver<Result<ScanResult, String>>>,
    selected: BTreeSet<usize>,
    /// Última fila pulsada en la tabla, para seleccionar rangos con Mayús.
    last_clicked: Option<usize>,
    /// Selección múltiple del modo árbol (rutas relativas).
    tree_selected: HashSet<PathBuf>,
    /// Última fila pulsada en el árbol `(lado, ruta)`, para rangos con Mayús.
    tree_anchor: Option<(bool, PathBuf)>,
    branch_prompt: Option<BranchPrompt>,
    session_save_prompt: Option<SessionSavePrompt>,
    copy_prompt: Option<CopyPlan>,
    manage_prompt: Option<ManagePrompt>,
    /// Diálogo de borrado por lotes de la selección.
    delete_prompt: Option<DeletePrompt>,
    remote_browse: Option<RemoteBrowser>,
    /// Diálogo de propiedades (información del archivo/carpeta).
    properties: Option<PropertiesDialog>,
    /// Diálogo de sincronización (dry-run + confirmación).
    sync_prompt: Option<SyncPrompt>,
    /// Buscador de carpetas y archivos en la vista de comparación.
    search_prompt: Option<SearchPrompt>,
    /// Fila de la tabla a la que hay que desplazarse tras una búsqueda.
    scroll_to_entry: Option<usize>,
    op_rx: Option<Receiver<Result<OpOutcome, String>>>,
    journal: Vec<SaveRecord>,
    pending_save: Option<PendingSave>,
    pending_undo: Option<usize>,
    op_kind: OpKind,
    /// Hay una copia o un guardado en curso.
    copying: bool,
    progress: Arc<AtomicUsize>,
    total: usize,
    /// Se guardó un archivo y la lista de carpetas quedó desactualizada.
    stale: bool,
    carry_msg: String,
    /// Vista de archivo: todo el código (true) o solo diferencias (false).
    diff_show_all: bool,
    diff_context: usize,
    /// Resaltado de sintaxis en la vista de archivos.
    diff_highlight: bool,
    /// Ajuste de líneas largas (word wrap) en la comparación de archivos.
    diff_wrap: bool,
    /// Detectar archivos que solo difieren en metadatos o saltos de línea.
    meta_check: bool,
    /// Carpetas contraídas en la tabla de comparación.
    collapsed: HashSet<PathBuf>,
    /// Al terminar la próxima comparación, plegar todas las carpetas.
    collapse_next: bool,
    /// Último lado elegido en «Seleccionar diferencias».
    diff_side: DiffSide,
    /// Sitios remotos guardados y sus ventanas.
    sites: Vec<Profile>,
    site_editor: Option<SiteEditor>,
    site_manager: bool,
    /// Sesiones de comparación guardadas y su administrador.
    session_manager: bool,
    session_search: String,
    session_selected: Option<usize>,
    session_editor: Option<SessionEditor>,
    /// Confirmación de borrado de sesión (índice pendiente).
    session_delete_confirm: Option<usize>,
    /// Pestañas de archivos abiertas; la pestaña 0 (comparación de carpetas) siempre existe.
    tabs: Vec<FileTab>,
    active: usize,
    next_tab_id: u64,
    tab_confirm: Option<TabConfirm>,
    path_prompt: Option<PathPrompt>,
    /// Archivo abierto que cambió en disco y espera respuesta del usuario.
    ext_prompt: Option<ExtChange>,
    /// Última revisión de cambios externos (se revisa una vez por segundo).
    last_watch: Option<Instant>,
    /// Listado inmediato de cada carpeta (antes de comparar).
    tree_l: SideTree,
    tree_r: SideTree,
    tree_gen_l: u64,
    tree_gen_r: u64,
    tree_mode: bool,
    /// Filtro local de las filas ya listadas en el árbol.
    tree_filter: String,
    /// True si el árbol muestra un listado manual (no el resultado de comparar).
    tree_from_listing: bool,
    /// Mostrar en el árbol solo las filas con diferencias.
    tree_only_diff: bool,
    tree_tx: Sender<TreeMsg>,
    tree_rx: Receiver<TreeMsg>,
    /// Host cuya clave SSH cambió y el usuario puede actualizar.
    host_key_prompt: Option<(String, u16)>,
    msg: String,
    dark: bool,
    autostart: bool,
    show_shortcuts: bool,
    show_about: bool,
    /// Ventana unificada de ayuda (atajos y acerca de).
    show_help: bool,
    /// Ventana de comparación de bases de datos.
    db_compare_open: bool,
    /// Estado de la interfaz de comparación de bases de datos.
    db_ui: mirror_mirror::db::ui::DbUiState,
    /// Pestaña activa de la ayuda: 0 = atajos, 1 = acerca de.
    help_tab: usize,
    /// Comprobación y descarga de actualizaciones.
    updates: update::UpdateUi,
    /// Ventana de preferencias y sección seleccionada.
    show_preferences: bool,
    preferences_section: usize,
    preferences_error: Option<String>,
    /// Fuente elegida para el árbol de carpetas.
    tree_font_path: Option<String>,
    tree_font_name: Option<String>,
    tree_font_index: u32,
    tree_font_size: f32,
    tree_font_loaded: bool,
    /// Fuente elegida para la comparación de archivos.
    file_font_path: Option<String>,
    file_font_name: Option<String>,
    file_font_index: u32,
    file_font_size: f32,
    file_font_loaded: bool,
    /// Fuentes detectadas en el sistema (se cargan al abrir la sección).
    font_choices: Option<Vec<preferences::SystemFont>>,
    font_scan_rx: Option<Receiver<Vec<preferences::SystemFont>>>,
    font_scanning: bool,
    /// Hay fuentes nuevas esperando a que egui las aplique en el próximo fotograma.
    fonts_pending: bool,
    /// Filtro de la lista de sitios.
    site_search: String,
    /// Sitio seleccionado en el administrador.
    site_selected: Option<usize>,
    /// Prueba de conexión en curso y su resultado.
    site_testing: bool,
    site_test: Option<Result<String, String>>,
    site_test_rx: Option<Receiver<Result<String, String>>>,
}

impl App {
    #[cfg(test)]
    fn new() -> Self {
        Self::with_preferences(preferences::Preferences::default())
    }

    fn with_preferences(preferences: preferences::Preferences) -> Self {
        let preferences::Preferences {
            dark,
            tree_font_path,
            tree_font_name,
            tree_font_index,
            tree_font_size,
            file_font_path,
            file_font_name,
            file_font_index,
            file_font_size,
        } = preferences;
        let tree_font_name = tree_font_name.or_else(|| {
            tree_font_path.as_ref().and_then(|path| {
                Path::new(path)
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .map(str::to_string)
            })
        });
        let file_font_name = file_font_name.or_else(|| {
            file_font_path.as_ref().and_then(|path| {
                Path::new(path)
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .map(str::to_string)
            })
        });
        let tree_font_loaded = tree_font_path.is_some();
        let file_font_loaded = file_font_path.is_some();
        // Prepara el motor de resaltado mientras se abre la ventana: el primer
        // archivo con sintaxis ya no paga ese coste.
        crate::highlight::prewarm();
        // Uso: mirror-mirror <carpeta_izq> <carpeta_der>
        let args: Vec<String> = std::env::args().skip(1).collect();
        let autostart = args.len() >= 2;
        let mut cfg_l = SourceCfg::new();
        let mut cfg_r = SourceCfg::new();
        cfg_l.path = args.first().cloned().unwrap_or_default();
        cfg_r.path = args.get(1).cloned().unwrap_or_default();
        let (tree_tx, tree_rx) = channel();
        Self {
            cfg_l,
            cfg_r,
            sessions: profiles::load_sessions(),
            session_name: String::new(),
            spec_l: None,
            spec_r: None,
            #[cfg(test)]
            dbg: DbgRects::default(),
            pending: None,
            cancel: Arc::new(AtomicBool::new(false)),
            entries: vec![],
            entries_version: 0,
            content_cache: None,
            git_l: None,
            git_r: None,
            only_diff: false,
            content_only: false,
            deep: false,
            scanning: false,
            rx: None,
            selected: BTreeSet::new(),
            last_clicked: None,
            tree_selected: HashSet::new(),
            tree_anchor: None,
            branch_prompt: None,
            session_save_prompt: None,
            copy_prompt: None,
            manage_prompt: None,
            delete_prompt: None,
            remote_browse: None,
            properties: None,
            sync_prompt: None,
            search_prompt: None,
            scroll_to_entry: None,
            op_rx: None,
            journal: Vec::new(),
            pending_save: None,
            pending_undo: None,
            op_kind: OpKind::Copy,
            copying: false,
            progress: Arc::new(AtomicUsize::new(0)),
            total: 0,
            stale: false,
            carry_msg: String::new(),
            diff_show_all: true,
            diff_context: 3,
            diff_highlight: true,
            diff_wrap: false,
            meta_check: true,
            collapsed: HashSet::new(),
            collapse_next: true,
            diff_side: DiffSide::default(),
            sites: profiles::load_sites(),
            site_editor: None,
            site_manager: false,
            session_manager: false,
            session_search: String::new(),
            session_selected: None,
            session_editor: None,
            session_delete_confirm: None,
            tabs: Vec::new(),
            active: 0,
            next_tab_id: 0,
            tab_confirm: None,
            path_prompt: None,
            ext_prompt: None,
            last_watch: None,
            tree_l: SideTree::default(),
            tree_r: SideTree::default(),
            tree_gen_l: 0,
            tree_gen_r: 0,
            tree_mode: false,
            tree_filter: String::new(),
            tree_from_listing: false,
            tree_only_diff: false,
            tree_tx,
            tree_rx,
            host_key_prompt: None,
            msg: "Listo".into(),
            dark,
            autostart,
            show_shortcuts: false,
            show_about: false,
            show_help: false,
            db_compare_open: false,
            db_ui: mirror_mirror::db::ui::DbUiState::new(),
            help_tab: 0,
            updates: update::UpdateUi::new(),
            show_preferences: false,
            preferences_section: 0,
            preferences_error: None,
            tree_font_path,
            tree_font_name,
            tree_font_index,
            tree_font_size: if tree_font_size.is_finite() {
                tree_font_size.clamp(8.0, 24.0)
            } else {
                13.0
            },
            tree_font_loaded,
            file_font_path,
            file_font_name,
            file_font_index,
            file_font_size: if file_font_size.is_finite() {
                file_font_size.clamp(8.0, 24.0)
            } else {
                13.0
            },
            file_font_loaded,
            font_choices: None,
            font_scan_rx: None,
            font_scanning: false,
            fonts_pending: false,
            site_search: String::new(),
            site_selected: None,
            site_testing: false,
            site_test: None,
            site_test_rx: None,
        }
    }

    /// Activa las fuentes personalizadas cuando egui ya ha aplicado las nuevas
    /// definiciones al comenzar el fotograma.
    fn activate_pending_fonts(&mut self) {
        if !std::mem::take(&mut self.fonts_pending) {
            return;
        }
        self.tree_font_loaded = self.tree_font_path.is_some();
        self.file_font_loaded = self.file_font_path.is_some();
    }

    /// Fuente y tamaño configurados para las filas del árbol de carpetas.
    pub(crate) fn tree_font(&self) -> egui::FontId {
        let size = if self.tree_font_size.is_finite() {
            self.tree_font_size.clamp(8.0, 24.0)
        } else {
            13.0
        };
        if self.tree_font_loaded {
            egui::FontId::new(
                size,
                egui::FontFamily::Name(crate::TREE_FONT_FAMILY.into()),
            )
        } else {
            egui::FontId::proportional(size)
        }
    }

    /// Fuente y tamaño configurados para la comparación de archivos.
    pub(crate) fn file_font(&self) -> egui::FontId {
        let size = if self.file_font_size.is_finite() {
            self.file_font_size.clamp(8.0, 24.0)
        } else {
            13.0
        };
        if self.file_font_loaded {
            egui::FontId::new(
                size,
                egui::FontFamily::Name(crate::FILE_FONT_FAMILY.into()),
            )
        } else {
            egui::FontId::monospace(size)
        }
    }

    fn busy(&self) -> bool {
        self.scanning || self.copying
    }

    /// Intercambia los lados: el formulario, los orígenes cargados y el contenido
    /// ya comparado (filas, estados y listados de árbol).
    fn swap_sides(&mut self) {
        std::mem::swap(&mut self.cfg_l, &mut self.cfg_r);
        std::mem::swap(&mut self.spec_l, &mut self.spec_r);
        std::mem::swap(&mut self.git_l, &mut self.git_r);

        // Cambia qué lado existe en cada fila y voltea «solo izquierda/derecha»,
        // de modo que la tabla, los recuentos y las acciones queden coherentes.
        for e in &mut self.entries {
            std::mem::swap(&mut e.left, &mut e.right);
            e.status = swapped_status(e.status);
        }
        self.entries_version = self.entries_version.wrapping_add(1);
        self.content_cache = None;

        // Listados de árbol (modo previo a comparar).
        std::mem::swap(&mut self.tree_l, &mut self.tree_r);
        std::mem::swap(&mut self.tree_gen_l, &mut self.tree_gen_r);

        // Los diálogos abiertos describían la orientación anterior.
        self.copy_prompt = None;
        self.branch_prompt = None;
        self.manage_prompt = None;
        self.msg = "Lados intercambiados".into();
    }

    /// Compara los orígenes escritos en el formulario.
    fn start_from_form(&mut self, ctx: &egui::Context) {
        let sl = match self.cfg_l.to_spec() {
            Ok(s) => s,
            Err(e) => {
                self.msg = format!("Izquierda: {e}");
                return;
            }
        };
        let sr = match self.cfg_r.to_spec() {
            Ok(s) => s,
            Err(e) => {
                self.msg = format!("Derecha: {e}");
                return;
            }
        };
        self.collapse_next = true;
        self.run_scan(sl, sr, ctx);
    }

    /// Repite la comparación con los orígenes ya cargados.
    fn refresh(&mut self, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        if let (Some(l), Some(r)) = (self.spec_l.clone(), self.spec_r.clone()) {
            self.collapse_next = false;
            self.run_scan(l, r, ctx);
        }
    }

    /// Reintenta la última conexión solicitada, aunque todavía no hubiera
    /// terminado con éxito (por ejemplo, tras actualizar una clave SSH).
    fn retry_pending(&mut self, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        if let Some((l, r)) = self.pending.clone() {
            self.collapse_next = false;
            self.run_scan(l, r, ctx);
        } else {
            self.refresh(ctx);
        }
    }

    /// Si los dos lados tienen una carpeta válida y alguno cambió respecto a la
    /// comparación actual, lanza la comparación automáticamente.
    /// Devuelve `true` si empezó a comparar.
    fn maybe_autocompare(&mut self, ctx: &egui::Context) -> bool {
        if self.busy() {
            return false;
        }
        let (Ok(l), Ok(r)) = (self.cfg_l.to_spec(), self.cfg_r.to_spec()) else {
            return false;
        };
        if self.spec_l.as_ref() == Some(&l) && self.spec_r.as_ref() == Some(&r) {
            return false; // ya se comparó exactamente esto
        }
        self.collapse_next = true;
        self.run_scan(l, r, ctx);
        true
    }

    fn cancel_all(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        let was_copying = self.copying;
        self.rx = None;
        self.op_rx = None;
        self.pending_save = None;
        self.pending_undo = None;
        self.pending = None;
        self.scanning = false;
        self.copying = false;
        self.msg = if was_copying {
            "Operación cancelada: puede haber archivos ya copiados. Pulsa Refrescar para verlo."
                .into()
        } else {
            "Operación cancelada".into()
        };
    }

    fn run_scan(&mut self, sl: Spec, sr: Spec, ctx: &egui::Context) {
        // Detiene cualquier hilo anterior y crea una bandera nueva.
        self.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();

        let (tx, rx) = channel();
        self.rx = Some(rx);
        self.scanning = true;
        self.selected.clear();
        self.last_clicked = None;
        self.tree_selected.clear();
        self.tree_anchor = None;
        self.tree_gen_l += 1; // descarta listados que aún estén en curso
        self.tree_gen_r += 1;
        self.stale = false;
        self.host_key_prompt = None;
        self.pending = Some((sl.clone(), sr.clone()));
        self.msg = "Conectando y comparando…".into();
        let deep = self.deep;
        let meta_check = self.meta_check;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let run = || -> Result<ScanResult, String> {
                // Conecta los dos lados en paralelo (el handshake remoto puede ser lento).
                let (fl, fr) = std::thread::scope(|s| {
                    let hl = s.spawn(|| remote::connect(&sl));
                    let hr = s.spawn(|| remote::connect(&sr));
                    (
                        hl.join()
                            .unwrap_or_else(|_| Err("Falló la conexión izquierda".into())),
                        hr.join()
                            .unwrap_or_else(|_| Err("Falló la conexión derecha".into())),
                    )
                });
                let mut fl = fl.map_err(|e| format!("Izquierda: {e}"))?;
                let mut fr = fr.map_err(|e| format!("Derecha: {e}"))?;
                let entries = scan::compare(&mut *fl, &mut *fr, deep, meta_check, &cancel)?;
                Ok(ScanResult {
                    entries,
                    git_l: git_for(&sl),
                    git_r: git_for(&sr),
                })
            };
            let _ = tx.send(run());
            ctx.request_repaint();
        });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let got = self.rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(res) = got {
            self.scanning = false;
            self.rx = None;
            match res {
                Ok(res) => {
                    if let Some((l, r)) = self.pending.take() {
                        self.spec_l = Some(l);
                        self.spec_r = Some(r);
                    }
                    let n = res
                        .entries
                        .iter()
                        .filter(|e| !e.is_dir && e.status != Status::Same)
                        .count();
                    let pre = std::mem::take(&mut self.carry_msg);
                    self.msg = format!("{pre}Comparación terminada: {n} archivos con diferencias");
                    self.entries = res.entries;
                    self.entries_version = self.entries_version.wrapping_add(1);
                    self.content_cache = None;
                    self.git_l = res.git_l;
                    self.git_r = res.git_r;
                    // Vista inicial plegada: solo se muestran las raíces.
                    if self.collapse_next {
                        self.collapsed = self
                            .entries
                            .iter()
                            .filter(|e| e.is_dir)
                            .map(|e| e.rel.clone())
                            .collect();
                        self.collapse_next = false;
                    }
                    self.fill_trees_from_entries();
                    self.tree_mode = false;
                }
                Err(e) => {
                    if let Some((host, port, message)) = remote::parse_host_key_mismatch(&e) {
                        // Se conserva `pending` para reintentar exactamente la
                        // misma conexión después de actualizar la clave.
                        self.host_key_prompt = Some((host, port));
                        self.msg = message;
                    } else {
                        self.pending = None;
                        self.msg = format!("Error: {e}");
                    }
                }
            }
        }

        let got = self.op_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(res) = got {
            self.copying = false;
            self.op_rx = None;
            match res {
                Err(e) => {
                    self.pending_save = None;
                    self.pending_undo = None;
                    if matches!(self.op_kind, OpKind::Manage) {
                        // La operación pudo dejar cambios a medias: se vuelve a comparar.
                        self.carry_msg = format!("Error: {e}. ");
                        self.msg = self.carry_msg.clone();
                        self.refresh(ctx);
                    } else {
                        self.msg = format!("Error: {e}");
                    }
                }
                Ok(OpOutcome::Copy(rep)) => {
                    self.carry_msg = if rep.errors.is_empty() {
                        format!("Copiado: {} archivos, {} carpetas. ", rep.files, rep.dirs)
                    } else {
                        format!(
                            "Copiado con {} errores (primero: {}). ",
                            rep.errors.len(),
                            rep.errors[0]
                        )
                    };
                    self.msg = self.carry_msg.clone();
                    self.refresh(ctx);
                }
                Ok(OpOutcome::Saved { prev }) => self.on_saved(prev, ctx),
                Ok(OpOutcome::Restored) => self.on_restored(ctx),
                Ok(OpOutcome::Managed(msg)) => {
                    self.carry_msg = format!("{msg}. ");
                    self.msg = self.carry_msg.clone();
                    self.selected.clear();
                    self.last_clicked = None;
                    self.tree_selected.clear();
                    self.tree_anchor = None;
                    if self.tree_mode || self.entries.is_empty() {
                        // Borrado desde el modo árbol: se vuelven a listar los lados.
                        self.list_side(true, ctx);
                        self.list_side(false, ctx);
                    } else {
                        self.refresh(ctx);
                    }
                }
            }
        }
    }

    /// Limita la memoria que ocupa el historial de guardados.
    fn trim_journal(&mut self) {
        const MAX_RECORDS: usize = 30;
        const MAX_BYTES: usize = 200 * 1024 * 1024;
        let size = |j: &Vec<SaveRecord>| -> usize {
            j.iter()
                .map(|r| r.prev.as_ref().map_or(0, |p| p.len()))
                .sum()
        };
        while self.journal.len() > MAX_RECORDS
            || (self.journal.len() > 1 && size(&self.journal) > MAX_BYTES)
        {
            self.journal.remove(0);
        }
    }

    // ───────────── Copiar entre lados ─────────────

    /// Prepara la copia de la selección y abre el diálogo de confirmación.
    fn request_copy(&mut self, from_left: bool, force: bool) {
        match self.plan_copy(from_left, force) {
            Ok(p) => self.copy_prompt = Some(p),
            Err(e) => self.msg = e,
        }
    }

    fn plan_copy(&self, from_left: bool, force: bool) -> Result<CopyPlan, String> {
        let (Some(sl), Some(sr)) = (&self.spec_l, &self.spec_r) else {
            return Err("No hay ninguna comparación cargada".into());
        };
        let (src, dst) = if from_left { (sl, sr) } else { (sr, sl) };
        if !dst.writable() {
            return Err(
                "El destino es una rama de git en solo lectura: no se puede modificar".into(),
            );
        }
        let sel: Vec<&PathBuf> = self
            .selected
            .iter()
            .filter_map(|&i| self.entries.get(i))
            .map(|e| &e.rel)
            .collect();
        if sel.is_empty() {
            return Err("Selecciona algún archivo o carpeta".into());
        }
        let mut plan = CopyPlan {
            from_left,
            items: vec![],
            new_files: 0,
            replaced: 0,
            dirs: 0,
            skipped: 0,
            bytes: 0,
            src: src.describe(),
            dst: dst.describe(),
            remote: src.is_remote() || dst.is_remote(),
        };
        for e in &self.entries {
            // Incluye lo seleccionado y todo lo que cuelga de una carpeta seleccionada.
            if !sel.iter().any(|r| e.rel.starts_with(r.as_path())) {
                continue;
            }
            let (sm, dm) = if from_left {
                (&e.left, &e.right)
            } else {
                (&e.right, &e.left)
            };
            let Some(sm) = sm else { continue }; // no existe en el origen
            if e.is_dir {
                if dm.is_none() {
                    plan.dirs += 1;
                    plan.items.push(CopyItem {
                        rel: e.rel.clone(),
                        is_dir: true,
                        mtime: sm.modified,
                    });
                }
                continue;
            }
            if e.status == Status::Same && !force {
                plan.skipped += 1;
                continue;
            }
            if dm.is_some() {
                plan.replaced += 1;
            } else {
                plan.new_files += 1;
            }
            plan.bytes += sm.size;
            plan.items.push(CopyItem {
                rel: e.rel.clone(),
                is_dir: false,
                mtime: sm.modified,
            });
        }
        if plan.items.is_empty() {
            return Err(format!(
                "Nada que copiar ({} archivos ya son idénticos o no existen en el origen)",
                plan.skipped
            ));
        }
        Ok(plan)
    }

    fn start_copy(&mut self, plan: CopyPlan, ctx: &egui::Context) {
        let (Some(l), Some(r)) = (self.spec_l.clone(), self.spec_r.clone()) else {
            return;
        };
        let (src, dst) = if plan.from_left { (l, r) } else { (r, l) };
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        let (tx, rx) = channel();
        self.op_rx = Some(rx);
        self.op_kind = OpKind::Copy;
        self.copying = true;
        self.total = plan.items.len();
        self.progress.store(0, Ordering::Relaxed);
        self.msg = format!("Copiando 0/{}…", self.total);
        let progress = self.progress.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let run = || -> Result<OpOutcome, String> {
                let mut s = remote::connect(&src).map_err(|e| format!("Origen: {e}"))?;
                let mut d = remote::connect(&dst).map_err(|e| format!("Destino: {e}"))?;
                let mut ensured: HashSet<PathBuf> = HashSet::new();
                let mut rep = CopyReport {
                    files: 0,
                    dirs: 0,
                    errors: vec![],
                };
                for it in &plan.items {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(remote::CANCELLED.into());
                    }
                    match copy_one(&mut *s, &mut *d, it, &mut ensured) {
                        Ok(()) => {
                            if it.is_dir {
                                rep.dirs += 1;
                            } else {
                                rep.files += 1;
                            }
                        }
                        Err(e) => {
                            if rep.errors.len() < 20 {
                                rep.errors.push(format!("{}: {e}", it.rel.display()));
                            }
                        }
                    }
                    progress.fetch_add(1, Ordering::Relaxed);
                    ctx.request_repaint();
                }
                Ok(OpOutcome::Copy(rep))
            };
            let _ = tx.send(run());
            ctx.request_repaint();
        });
    }

    fn copy_window(&mut self, ctx: &egui::Context) {
        let Some(p) = self.copy_prompt.as_ref() else {
            return;
        };
        let deep = self.deep;
        let (mut go, mut close) = (false, false);
        egui::Window::new("Copiar")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(480.0);
                let dir = if p.from_left { "De izquierda a derecha" } else { "De derecha a izquierda" };
                ui.label(RichText::new(dir).strong());
                ui.label(RichText::new(format!("{}\nhacia {}", p.src, p.dst)).weak().size(12.0));
                ui.add_space(2.0);
                let mut parts = vec![];
                if p.new_files > 0 {
                    parts.push(format!("{} archivos nuevos", p.new_files));
                }
                if p.replaced > 0 {
                    parts.push(format!("{} reemplazados", p.replaced));
                }
                if p.dirs > 0 {
                    parts.push(format!("{} carpetas nuevas", p.dirs));
                }
                ui.label(format!("{} · {}", parts.join(", "), human(p.bytes)));
                if p.skipped > 0 {
                    ui.label(RichText::new(format!("{} archivos idénticos se omiten", p.skipped)).weak().size(12.0));
                }
                if p.replaced > 0 {
                    ui.label(
                        RichText::new("Atención: los archivos reemplazados se sobrescriben y no se pueden recuperar.")
                            .color(warn_color(ui.visuals().dark_mode))
                            .size(12.5),
                    );
                }
                if p.remote && !deep {
                    ui.label(
                        RichText::new("Con servidores remotos «idéntico» se decidió por tamaño. Activa «Verificar contenido remoto» y refresca si dudas.")
                            .weak()
                            .size(11.5),
                    );
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button("Copiar").clicked() {
                        go = true;
                    }
                    if ui.button("Cancelar").clicked() {
                        close = true;
                    }
                });
            });
        if close {
            self.copy_prompt = None;
        } else if go {
            if let Some(p) = self.copy_prompt.take() {
                self.start_copy(p, ctx);
            }
        }
    }

    // ───────────── Crear, renombrar y borrar ─────────────

    /// Comprueba el nombre y devuelve la ruta destino de la operación.
    fn validate_manage(&self, p: &ManagePrompt) -> Result<PathBuf, String> {
        let target = match p.act {
            ManageAct::Delete => {
                if p.rel.as_os_str().is_empty() {
                    return Err("No se puede borrar la carpeta raíz".into());
                }
                p.rel.clone()
            }
            ManageAct::Rename => {
                if p.rel.as_os_str().is_empty() {
                    return Err("No se puede renombrar la carpeta raíz".into());
                }
                validate_name(&p.name)?;
                let parent = p.rel.parent().unwrap_or_else(|| Path::new(""));
                let target = parent.join(p.name.trim());
                if target == p.rel {
                    return Err("El nombre es el mismo".into());
                }
                target
            }
            ManageAct::NewDir | ManageAct::NewFile => {
                validate_name(&p.name)?;
                p.rel.join(p.name.trim())
            }
        };
        if !matches!(p.act, ManageAct::Delete) {
            let exists = self.entries.iter().any(|e| {
                e.rel == target
                    && if p.left {
                        e.left.is_some()
                    } else {
                        e.right.is_some()
                    }
            });
            if exists {
                return Err(format!("Ya existe «{}» en este lado", target.display()));
            }
        }
        if matches!(p.act, ManageAct::Rename | ManageAct::Delete) {
            let exists = self.entries.iter().any(|e| {
                e.rel == p.rel
                    && if p.left {
                        e.left.is_some()
                    } else {
                        e.right.is_some()
                    }
            });
            if !exists {
                return Err("Ese elemento no existe en este lado".into());
            }
        }
        Ok(target)
    }

    fn start_manage(&mut self, p: ManagePrompt, target: PathBuf, ctx: &egui::Context) {
        if self.busy() {
            self.msg = "Hay otra operación en curso".into();
            return;
        }
        let spec = if p.left {
            self.spec_l.clone()
        } else {
            self.spec_r.clone()
        };
        let Some(spec) = spec else {
            return;
        };
        if !spec.writable() {
            self.msg = "Ese lado es una rama de git en solo lectura".into();
            return;
        }
        let (tx, rx) = channel();
        self.op_rx = Some(rx);
        self.op_kind = OpKind::Manage;
        self.copying = true;
        self.total = 1;
        self.progress.store(0, Ordering::Relaxed);
        self.msg = match p.act {
            ManageAct::NewDir => "Creando carpeta…",
            ManageAct::NewFile => "Creando archivo…",
            ManageAct::Rename => "Renombrando…",
            ManageAct::Delete => "Borrando…",
        }
        .into();
        let side = if p.left { "izquierda" } else { "derecha" };
        let rel = p.rel.clone();
        let is_dir = p.is_dir;
        let act = p.act;
        let shown = if matches!(act, ManageAct::Rename | ManageAct::Delete) {
            rel.display().to_string()
        } else {
            target.display().to_string()
        };
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let run = || -> Result<OpOutcome, String> {
                let mut fs = remote::connect(&spec)?;
                match act {
                    ManageAct::NewDir => fs.mkdir_all(&target)?,
                    ManageAct::NewFile => {
                        if let Some(parent) = target.parent() {
                            if !parent.as_os_str().is_empty() {
                                fs.mkdir_all(parent)?;
                            }
                        }
                        fs.write(&target, b"", None)?;
                    }
                    ManageAct::Rename => fs.rename(&rel, &target)?,
                    ManageAct::Delete => {
                        if is_dir {
                            fs.remove_dir(&rel)?;
                        } else {
                            fs.remove_file(&rel)?;
                        }
                    }
                }
                let what = match act {
                    ManageAct::NewDir => "Carpeta creada",
                    ManageAct::NewFile => "Archivo creado",
                    ManageAct::Rename => "Renombrado",
                    ManageAct::Delete => "Borrado",
                };
                Ok(OpOutcome::Managed(format!("{what} en la {side}: {shown}")))
            };
            let _ = tx.send(run());
            ctx.request_repaint();
        });
    }

    fn manage_window(&mut self, ctx: &egui::Context) {
        let Some(mut p) = self.manage_prompt.clone() else {
            return;
        };
        let (mut go, mut cancel) = (false, false);
        let title = match p.act {
            ManageAct::NewDir => "Nueva carpeta",
            ManageAct::NewFile => "Nuevo archivo",
            ManageAct::Rename => "Renombrar",
            ManageAct::Delete => "Borrar",
        };
        let side = if p.left { "izquierda" } else { "derecha" };
        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(460.0);
                match p.act {
                    ManageAct::Delete => {
                        ui.label(format!("Se va a borrar de la {side}:"));
                        ui.label(RichText::new(p.rel.display().to_string()).monospace());
                        let warning = if p.is_dir {
                            "Se borrarán también todos los archivos y carpetas que contiene. Esta acción no se puede deshacer."
                        } else {
                            "Esta acción no se puede deshacer."
                        };
                        ui.label(RichText::new(warning).color(warn_color(ui.visuals().dark_mode)).size(12.5));
                    }
                    _ => {
                        let parent = if p.act == ManageAct::Rename {
                            p.rel.parent().map(|x| x.display().to_string()).unwrap_or_default()
                        } else {
                            p.rel.display().to_string()
                        };
                        let where_ = if parent.is_empty() { "(raíz)".to_string() } else { parent };
                        ui.label(format!("Lado {side}. Ubicación: {where_}"));
                        ui.add_space(4.0);
                        ui.label("Nombre:");
                        let resp = ui.add(egui::TextEdit::singleline(&mut p.name).desired_width(400.0));
                        if p.focus {
                            resp.request_focus();
                            p.focus = false;
                        }
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            go = true;
                        }
                    }
                }
                if let Some(e) = &p.error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(e).color(warn_color(ui.visuals().dark_mode)).size(12.5));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let label = match p.act {
                        ManageAct::Delete => "Borrar",
                        ManageAct::Rename => "Renombrar",
                        _ => "Crear",
                    };
                    let button = if p.act == ManageAct::Delete {
                        egui::Button::new(RichText::new(label).color(Color32::from_rgb(230, 90, 90)))
                    } else {
                        egui::Button::new(label)
                    };
                    if ui.add(button).clicked() {
                        go = true;
                    }
                    if ui.button("Cancelar").clicked() {
                        cancel = true;
                    }
                });
            });
        if cancel {
            self.manage_prompt = None;
        } else if go {
            match self.validate_manage(&p) {
                Ok(target) => {
                    self.manage_prompt = None;
                    self.start_manage(p, target, ctx);
                }
                Err(e) => {
                    p.error = Some(e);
                    self.manage_prompt = Some(p);
                }
            }
        } else {
            // Conserva lo que se está escribiendo mientras la ventana siga abierta.
            self.manage_prompt = Some(p);
        }
    }

    /// Ventana de confirmación para borrar la selección (uno o ambos lados).
    fn delete_window(&mut self, ctx: &egui::Context) {
        let Some(p) = self.delete_prompt.take() else {
            return;
        };
        let exists_l = p.items.iter().any(|i| i.in_left);
        let exists_r = p.items.iter().any(|i| i.in_right);
        let target = match (p.left, p.right) {
            (true, true) => "ambos lados",
            (true, false) => "el lado izquierdo",
            (false, true) => "el lado derecho",
            (false, false) => "ningún lado",
        };

        let mut close = false;
        let mut go = false;
        egui::Window::new("Borrar selección")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_min_width(460.0);
                ui.label(
                    RichText::new(format!(
                        "Se borrarán {} elemento(s) de {target}.",
                        p.items.len()
                    ))
                    .strong(),
                );
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .id_salt("delete_list")
                    .max_height(200.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for it in p.items.iter().take(300) {
                            let suffix = if it.is_dir { " (carpeta)" } else { "" };
                            ui.label(
                                RichText::new(format!("{}{}", it.rel.display(), suffix))
                                    .monospace()
                                    .size(12.0),
                            );
                        }
                        if p.items.len() > 300 {
                            ui.label(
                                RichText::new(format!("… y {} más", p.items.len() - 300)).weak(),
                            );
                        }
                    });
                ui.add_space(4.0);
                let deleting_dir = p.items.iter().any(|i| {
                    i.is_dir && ((p.left && i.in_left) || (p.right && i.in_right))
                });
                let warning = if deleting_dir {
                    "Las carpetas se borran con todo su contenido. Esta acción no se puede deshacer."
                } else {
                    "Esta acción no se puede deshacer."
                };
                ui.label(RichText::new(warning).color(warn_color(ui.visuals().dark_mode)).size(12.5));
                if !p.left && !p.right {
                    ui.label(
                        RichText::new("No hay ningún lado escribible con elementos seleccionados.")
                            .color(warn_color(ui.visuals().dark_mode))
                            .size(12.5),
                    );
                }
                if let Some(e) = &p.error {
                    ui.label(RichText::new(e).color(warn_color(ui.visuals().dark_mode)).size(12.5));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let valid = (p.left && exists_l) || (p.right && exists_r);
                    let button =
                        egui::Button::new(RichText::new("Borrar").color(Color32::from_rgb(230, 90, 90)));
                    let btn = ui.add_enabled(valid, button);
                    #[cfg(test)]
                    {
                        self.dbg.dialog_delete = Some(btn.rect);
                    }
                    if btn.clicked() {
                        go = true;
                    }
                    if ui.button("Cancelar").clicked() {
                        close = true;
                    }
                });
            });

        if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            return;
        }
        if go {
            self.start_batch_delete(p, ctx);
        } else {
            self.delete_prompt = Some(p);
        }
    }

    /// Ejecuta el borrado por lotes en segundo plano.
    fn start_batch_delete(&mut self, p: DeletePrompt, ctx: &egui::Context) {
        if self.busy() {
            self.msg = "Hay otra operación en curso".into();
            return;
        }
        // Puede ocurrir en el modo árbol, antes de haber comparado: los
        // orígenes aún no están cargados pero sí el formulario.
        let spec_l = self.spec_l.clone().or_else(|| self.cfg_l.to_spec().ok());
        let spec_r = self.spec_r.clone().or_else(|| self.cfg_r.to_spec().ok());
        let do_l = p.left && spec_l.as_ref().is_some_and(|s| s.writable());
        let do_r = p.right && spec_r.as_ref().is_some_and(|s| s.writable());
        if !do_l && !do_r {
            self.msg = "No hay ningún lado escribible seleccionado".into();
            return;
        }
        let (spec_l, spec_r) = (
            if do_l { spec_l } else { None },
            if do_r { spec_r } else { None },
        );

        let (tx, rx) = channel();
        self.op_rx = Some(rx);
        self.op_kind = OpKind::Manage;
        self.copying = true;
        self.total = p.items.len();
        self.progress.store(0, Ordering::Relaxed);
        self.msg = "Borrando…".into();
        let progress = self.progress.clone();
        let ctx = ctx.clone();

        std::thread::spawn(move || {
            let run = || -> Result<OpOutcome, String> {
                let mut left_fs = match &spec_l {
                    Some(s) => Some(remote::connect(s).map_err(|e| format!("Izquierda: {e}"))?),
                    None => None,
                };
                let mut right_fs = match &spec_r {
                    Some(s) => Some(remote::connect(s).map_err(|e| format!("Derecha: {e}"))?),
                    None => None,
                };
                let mut files = 0usize;
                let mut dirs = 0usize;
                let mut errors: Vec<String> = Vec::new();

                for it in &p.items {
                    if do_l && it.in_left {
                        if let Some(fs) = left_fs.as_mut() {
                            let res = if it.is_dir {
                                fs.remove_dir(&it.rel)
                            } else {
                                fs.remove_file(&it.rel)
                            };
                            match res {
                                Ok(()) if it.is_dir => dirs += 1,
                                Ok(()) => files += 1,
                                Err(e) if errors.len() < 20 => {
                                    errors.push(format!("izquierda: {}: {e}", it.rel.display()))
                                }
                                Err(_) => {}
                            }
                        }
                    }
                    if do_r && it.in_right {
                        if let Some(fs) = right_fs.as_mut() {
                            let res = if it.is_dir {
                                fs.remove_dir(&it.rel)
                            } else {
                                fs.remove_file(&it.rel)
                            };
                            match res {
                                Ok(()) if it.is_dir => dirs += 1,
                                Ok(()) => files += 1,
                                Err(e) if errors.len() < 20 => {
                                    errors.push(format!("derecha: {}: {e}", it.rel.display()))
                                }
                                Err(_) => {}
                            }
                        }
                    }
                    progress.fetch_add(1, Ordering::Relaxed);
                    ctx.request_repaint();
                }

                let summary = if errors.is_empty() {
                    format!("Borrado: {files} archivos, {dirs} carpetas")
                } else {
                    format!(
                        "Borrado con {} errores (primero: {})",
                        errors.len(),
                        errors[0]
                    )
                };
                Ok(OpOutcome::Managed(summary))
            };
            let _ = tx.send(run());
            ctx.request_repaint();
        });
    }

    /// Abre el explorador de carpetas del sitio remoto de un lado.
    fn open_remote_browse(&mut self, left: bool, ctx: &egui::Context) {
        let c = if left { &self.cfg_l } else { &self.cfg_r };
        if c.kind == SrcKind::Local {
            self.msg = "El explorador remoto solo se usa con SFTP o FTP".into();
            return;
        }
        let path = c.remote_path.trim().to_string();
        let mut b = RemoteBrowser {
            left,
            kind: c.kind,
            host: c.host.trim().to_string(),
            port: c.port.trim().to_string(),
            user: c.user.trim().to_string(),
            password: c.password.clone(),
            auth: c.auth,
            key_path: c.key_path.clone(),
            passphrase: c.passphrase.clone(),
            path: path.clone(),
            path_edit: path,
            rows: Vec::new(),
            selected: None,
            loading: false,
            error: None,
            rx: None,
        };
        start_browse_list(&mut b, ctx);
        self.remote_browse = Some(b);
    }

    /// Abre el diálogo de sincronización.
    fn open_sync(&mut self) {
        if self.spec_l.is_some() && self.spec_r.is_some() {
            self.sync_prompt = Some(SyncPrompt::new());
        } else {
            self.msg = "Primero carga y compara dos carpetas".into();
        }
    }

    /// Ventana modal para recorrer las carpetas del servidor y elegir una ruta.
    fn remote_browse_window(&mut self, ctx: &egui::Context) {
        let Some(mut b) = self.remote_browse.take() else {
            return;
        };

        // Resultado del listado en segundo plano.
        if let Some(rx) = b.rx.take() {
            match rx.try_recv() {
                Ok(res) => {
                    b.loading = false;
                    match res {
                        Ok((abs, rows)) => {
                            b.rows = rows;
                            b.error = None;
                            // Guarda la ruta absoluta para poder subir de nivel.
                            if !abs.is_empty() {
                                b.path = abs.clone();
                                b.path_edit = abs;
                            }
                        }
                        Err(e) => {
                            b.rows.clear();
                            b.error = Some(e);
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => b.rx = Some(rx),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    b.loading = false;
                    b.error = Some("La conexión se cerró inesperadamente".into());
                }
            }
        }

        let title = if b.left {
            "Explorar sitio remoto (izquierda)"
        } else {
            "Explorar sitio remoto (derecha)"
        };
        let (mut close, mut load) = (false, false);
        let mut nav: Option<String> = None;

        egui::Window::new(title)
            .collapsible(false)
            .resizable(true)
            .default_size([640.0, 540.0])
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_min_size(vec2(600.0, 500.0));

                let up_now = parent_remote(&b.path);
                let can_up = !b.path.is_empty() && up_now != b.path;

                ui.horizontal(|ui| {
                    ui.label("Ruta:");
                    let w = (ui.available_width() - 60.0).max(120.0);
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut b.path_edit).desired_width(w),
                    );
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        nav = Some(b.path_edit.trim().to_string());
                    }
                    if ui.button("Ir").clicked() {
                        nav = Some(b.path_edit.trim().to_string());
                    }
                });

                ui.horizontal(|ui| {
                    // Botón dedicado para subir un nivel de carpeta.
                    if icon_button(ui, Icon::ArrowU, "Subir un nivel", can_up)
                        .on_hover_text("Sube a la carpeta superior")
                        .clicked()
                    {
                        nav = Some(up_now.clone());
                    }
                    if ui.button("Recargar").clicked() {
                        nav = Some(b.path.clone());
                    }
                    let shown = if b.path.is_empty() {
                        "(carpeta de inicio)".to_string()
                    } else {
                        b.path.clone()
                    };
                    ui.label(RichText::new(shown).monospace().weak());
                });

                if b.loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Conectando y listando…");
                    });
                }
                if let Some(e) = &b.error {
                    ui.label(RichText::new(e).color(warn_color(ui.visuals().dark_mode)));
                }
                ui.separator();

                let dim = ui.visuals().weak_text_color();
                egui::ScrollArea::vertical()
                    .id_salt("explorador_remoto")
                    .auto_shrink([false, false])
                    .max_height(300.0)
                    .show(ui, |ui| {
                        let rows = b.rows.clone();
                        // Fila «..» para subir un nivel, como en un explorador.
                        if can_up {
                            let resp = ui
                                .horizontal(|ui| {
                                    let (icon_rect, _) = ui.allocate_exact_size(
                                        vec2(18.0, 18.0),
                                        Sense::hover(),
                                    );
                                    paint_icon(ui.painter(), icon_rect, Icon::ArrowU, dim);
                                    ui.selectable_label(false, "..")
                                })
                                .inner;
                            if resp.clicked() {
                                nav = Some(up_now.clone());
                            }
                        }
                        if rows.is_empty() && !b.loading && b.error.is_none() {
                            ui.label(RichText::new("(sin subcarpetas)").weak());
                        }
                        for (name, is_dir) in rows {
                            let selected = b.selected.as_deref() == Some(name.as_str());
                            let resp = ui
                                .horizontal(|ui| {
                                    let (icon_rect, _) = ui.allocate_exact_size(
                                        vec2(18.0, 18.0),
                                        Sense::hover(),
                                    );
                                    let (icon, color) = if is_dir {
                                        (Icon::FolderClosed, Color32::from_rgb(222, 174, 68))
                                    } else {
                                        (Icon::File, dim)
                                    };
                                    paint_icon(ui.painter(), icon_rect, icon, color);
                                    if is_dir {
                                        ui.selectable_label(selected, &name)
                                    } else {
                                        ui.add(egui::Label::new(RichText::new(&name).weak()))
                                    }
                                })
                                .inner;
                            if is_dir {
                                if resp.clicked() {
                                    b.selected = Some(name.clone());
                                }
                                if resp.double_clicked() {
                                    nav = Some(join_remote(&b.path, &name));
                                }
                            }
                        }
                    });

                ui.separator();
                ui.horizontal(|ui| {
                    let chosen = b
                        .selected
                        .as_ref()
                        .map(|n| join_remote(&b.path, n))
                        .unwrap_or_else(|| b.path.clone());
                    if ui
                        .add_enabled(!b.loading, egui::Button::new("Cargar"))
                        .on_hover_text("Carga esta carpeta en el panel para compararla")
                        .clicked()
                    {
                        load = true;
                    }
                    let shown = if chosen.is_empty() {
                        "(carpeta de inicio)".to_string()
                    } else {
                        chosen
                    };
                    ui.label(RichText::new(format!("Se cargará: {shown}")).weak());
                    if ui.button("Cancelar").clicked() {
                        close = true;
                    }
                });
                ui.label(
                    RichText::new(
                        "Doble clic entra en una carpeta. «Cargar» usa la carpeta seleccionada o la actual.",
                    )
                    .weak()
                    .size(11.5),
                );
            });

        if let Some(p) = nav {
            b.path = p;
            b.path_edit = b.path.clone();
            start_browse_list(&mut b, ctx);
            self.remote_browse = Some(b);
            return;
        }
        if load {
            let chosen = b
                .selected
                .as_ref()
                .map(|n| join_remote(&b.path, n))
                .unwrap_or_else(|| b.path.clone());
            if b.left {
                self.cfg_l.remote_path = chosen;
            } else {
                self.cfg_r.remote_path = chosen;
            }
            self.remote_browse = None;
            if !self.maybe_autocompare(ctx) {
                self.list_side(b.left, ctx);
            }
            return;
        }
        if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.remote_browse = None;
        } else {
            self.remote_browse = Some(b);
        }
    }

    /// Ventana modal para mostrar las propiedades del archivo/carpeta.
    fn properties_window(&mut self, ctx: &egui::Context) {
        let Some(p) = self.properties.take() else {
            return;
        };

        let side_str = if p.left { "Izquierda" } else { "Derecha" };
        let type_str = if p.is_dir { "Carpeta" } else { "Archivo" };

        let mut close = false;
        egui::Window::new(format!("Propiedades — {} ({})", type_str, side_str))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_min_width(420.0);
                ui.style_mut().spacing.item_spacing = vec2(8.0, 6.0);

                // Tipo y ruta relativa
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Tipo:").strong());
                    ui.label(type_str);
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Ruta relativa:").strong());
                    ui.label(RichText::new(p.rel.to_string_lossy()).monospace());
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Ruta completa:").strong());
                    ui.label(RichText::new(&p.abs_path).monospace().weak());
                });

                ui.separator();

                // Metadatos si existen
                if let Some(meta) = &p.meta {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Tamaño:").strong());
                        if p.is_dir {
                            if let Some((bytes, files)) = p.dir_size {
                                ui.label(format!("{} ({} archivos)", format_bytes(bytes), files));
                            } else {
                                ui.label("(carpeta)");
                            }
                        } else {
                            ui.label(format_bytes(meta.size));
                        }
                    });
                    if let Some(r#mod) = meta.modified {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Modificado:").strong());
                            ui.label(
                                chrono::DateTime::<chrono::Local>::from(r#mod)
                                    .format("%Y-%m-%d %H:%M:%S")
                                    .to_string(),
                            );
                        });
                    }
                    if let Some(mode) = meta.mode {
                        #[cfg(unix)]
                        {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Permisos:").strong());
                                ui.label(RichText::new(format!("{:o}", mode)).monospace());
                            });
                        }
                        #[cfg(not(unix))]
                        {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Permisos:").strong());
                                ui.label(RichText::new(format!("0x{:x}", mode)).monospace());
                            });
                        }
                    }
                } else {
                    ui.label(RichText::new("(no existe en este lado)").weak().italics());
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Cerrar").clicked() {
                        close = true;
                    }
                });
            });

        if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            // No hacer nada, ya se cerró
        } else {
            self.properties = Some(p);
        }
    }

    /// Ventana modal de sincronización (dos pasos: configuración/dry-run y confirmación).
    fn sync_window(&mut self, ctx: &egui::Context) {
        let Some(mut p) = self.sync_prompt.take() else {
            return;
        };
        self.sync_window_main(&mut p, ctx);
        // Vuelve a guardar el prompt si no se cerró (step 2 = cerrado/ejecutando).
        if p.step < 2 {
            self.sync_prompt = Some(p);
        }
    }

    /// Ventana única de sincronización: opciones a la izquierda y plan a la
    /// derecha, con simulación previa obligatoria antes de escribir.
    fn sync_window_main(&mut self, p: &mut SyncPrompt, ctx: &egui::Context) {
        let (Some(spec_l), Some(spec_r)) = (&self.spec_l, &self.spec_r) else {
            p.error = Some("No hay comparación cargada".into());
            p.step = 2;
            return;
        };
        let can_l = spec_l.writable();
        let can_r = spec_r.writable();
        let dark = ctx.style().visuals.dark_mode;
        let card_bg = if dark {
            Color32::from_rgb(32, 35, 41)
        } else {
            Color32::from_rgb(236, 238, 242)
        };
        let border = ctx.style().visuals.widgets.noninteractive.bg_stroke.color;

        // Descripciones de origen y destino según el modo.
        let left_desc = spec_l.describe();
        let right_desc = spec_r.describe();
        let (src_side, dst_side, src_fallback, dst_fallback) = match p.options.mode {
            SyncMode::LeftToRight => ("Izquierda", "Derecha", &left_desc, &right_desc),
            SyncMode::RightToLeft => ("Derecha", "Izquierda", &right_desc, &left_desc),
            SyncMode::Bidirectional => ("Ambos lados", "Ambos lados", &left_desc, &right_desc),
        };
        let (src_desc, dst_desc) = match &p.plan {
            Some(plan) => (plan.src_desc.clone(), plan.dst_desc.clone()),
            None => (src_fallback.clone(), dst_fallback.clone()),
        };

        let mode_ok = match p.options.mode {
            SyncMode::LeftToRight => can_r,
            SyncMode::RightToLeft => can_l,
            SyncMode::Bidirectional => can_l && can_r,
        };
        let any_action =
            p.options.copy_new || p.options.update_modified || p.options.delete_orphans;

        let mut close = false;
        let mut run_dry = false;
        let mut execute = false;
        let mut open = true;

        let screen = ctx.screen_rect().size();
        // Mitad del ancho de la ventana principal y 15 % menos de alto.
        let w = (screen.x * 0.50).clamp(600.0, 760.0);
        let h = (screen.y * 0.80).clamp(500.0, screen.y * 0.86);
        egui::Window::new("Sincronización")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([w, h])
            .fade_in(false)
            .min_width(580.0)
            .min_height(520.0)
            .max_width((screen.x * 0.62).max(620.0))
            .max_height(screen.y * 0.94)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                // El contenido fija el tamaño: evita que la ventana se encoja o
                // crezca cuadro a cuadro (la "animación" al abrir).
                ui.set_min_size(vec2((w - 26.0).max(540.0), (h - 56.0).max(440.0)));
                ui.style_mut().animation_time = 0.0;
                // Cabecera con pasos.
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Sincronización").strong().size(17.0));
                    ui.add_space(8.0);
                    let step = if p.plan.is_some() { 2 } else { 1 };
                    for (n, name) in [(1, "Opciones"), (2, "Plan"), (3, "Ejecutar")] {
                        let active = n <= step;
                        let col = if active {
                            ui.visuals().selection.bg_fill
                        } else {
                            ui.visuals().weak_text_color()
                        };
                        ui.label(RichText::new(format!("{n}")).strong().size(10.5).color(col));
                        ui.label(RichText::new(name).size(11.5).color(col));
                        if n < 3 {
                            ui.label(RichText::new("-").weak().size(10.5));
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(if p.plan.is_some() {
                                "revisa el plan antes de ejecutar"
                            } else {
                                "nada se escribe hasta confirmar"
                            })
                            .weak()
                            .size(10.5),
                        );
                    });
                });
                ui.separator();

                // Origen → Destino.
                let spacing = ui.spacing().item_spacing.x;
                let gap = 28.0;
                let card_h = 54.0;
                let card_w =
                    ((ui.available_width() - gap - 2.0 * spacing) / 2.0).max(220.0);
                let side_card = |ui: &mut Ui, title: &str, side: &str, desc: &str, origin: bool| {
                    let dot = if origin {
                        status_text(Status::RightOnly, dark)
                    } else {
                        status_text(Status::LeftOnly, dark)
                    };
                    Frame::none()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border))
                        .rounding(0.0)
                        .inner_margin(Margin::symmetric(10.0, 7.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.set_min_height(40.0);
                            ui.horizontal(|ui| {
                                ui.painter().circle_filled(
                                    ui.cursor().left_center() + vec2(4.0, 0.0),
                                    3.0,
                                    dot,
                                );
                                ui.add_space(10.0);
                                ui.label(RichText::new(title).weak().size(10.5));
                                ui.label(RichText::new(side).strong().size(12.5));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(
                                        RichText::new(proto_label(desc)).strong().size(10.0).color(dot),
                                    );
                                });
                            });
                            ui.add(
                                egui::Label::new(RichText::new(desc).monospace().size(10.5).weak())
                                    .truncate(),
                            );
                        });
                };
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        vec2(card_w, card_h),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.set_min_size(vec2(card_w, card_h));
                            side_card(ui, "Origen", src_side, &src_desc, true);
                        },
                    );
                    ui.allocate_ui_with_layout(
                        vec2(gap, card_h),
                        Layout::top_down(Align::Center),
                        |ui| {
                            ui.add_space(card_h / 2.0 - 8.0);
                            let col = ui.visuals().selection.bg_fill;
                            let (r, _) =
                                ui.allocate_exact_size(vec2(gap - 6.0, 16.0), Sense::hover());
                            let p = ui.painter();
                            let y = r.center().y;
                            p.line_segment(
                                [pos2(r.left(), y), pos2(r.right() - 2.0, y)],
                                Stroke::new(1.4_f32, col),
                            );
                            p.line_segment(
                                [pos2(r.right() - 7.0, y - 3.5), pos2(r.right() - 2.0, y)],
                                Stroke::new(1.4_f32, col),
                            );
                            p.line_segment(
                                [pos2(r.right() - 7.0, y + 3.5), pos2(r.right() - 2.0, y)],
                                Stroke::new(1.4_f32, col),
                            );
                        },
                    );
                    ui.allocate_ui_with_layout(
                        vec2(card_w, card_h),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.set_min_size(vec2(card_w, card_h));
                            side_card(ui, "Destino", dst_side, &dst_desc, false);
                        },
                    );
                });
                ui.add_space(8.0);

                // Cuerpo en dos columnas: opciones | resumen y plan.
                let bgap = 18.0;
                let lw = ((ui.available_width() - bgap) * 0.42).max(300.0);
                let rw = (ui.available_width() - bgap - lw).max(320.0);
                let body_h = (ui.available_height() - 46.0).max(240.0);
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), body_h),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                // El cuerpo ocupa su altura aunque aún no haya rejilla: así el
                // pie queda abajo desde el primer cuadro, sin hueco intermedio.
                ui.set_min_height(body_h);
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(vec2(lw, body_h), Layout::top_down(Align::LEFT), |ui| {
                        // Modo.
                        section_label(ui, "MODO DE SINCRONIZACIÓN");
                        let r = ui.radio_value(
                            &mut p.options.mode,
                            SyncMode::LeftToRight,
                            "Izquierda -> Derecha",
                        );
                        let r2 = ui.radio_value(
                            &mut p.options.mode,
                            SyncMode::RightToLeft,
                            "Derecha -> Izquierda",
                        );
                        let r3 = ui.radio_value(
                            &mut p.options.mode,
                            SyncMode::Bidirectional,
                            "Bidireccional",
                        );
                        if r.changed() || r2.changed() || r3.changed() {
                            p.plan = None;
                        }
                        if p.options.mode == SyncMode::Bidirectional {
                            ui.label(RichText::new("los conflictos se omiten").weak().size(10.0));
                        }
                        if !mode_ok {
                            ui.label(
                                RichText::new(
                                    "El destino no es escribible (rama de git en solo lectura)",
                                )
                                .color(warn_color(dark))
                                .size(11.0),
                            );
                        }

                        ui.add_space(6.0);
                        section_label(ui, "OPCIONES");
                        let c1 = ui.checkbox(
                            &mut p.options.copy_new,
                            "Copiar archivos nuevos",
                        );
                        let c2 = ui.checkbox(
                            &mut p.options.update_modified,
                            "Actualizar archivos modificados",
                        );
                        let c3 = ui.checkbox(
                            &mut p.options.delete_orphans,
                            "Eliminar archivos inexistentes en el origen",
                        );
                        if c1.changed() || c2.changed() || c3.changed() {
                            p.plan = None;
                        }
                        if !any_action {
                            ui.label(
                                RichText::new(
                                    "Selecciona al menos una opción (copiar, actualizar o eliminar).",
                                )
                                .color(warn_color(dark))
                                .size(11.0),
                            );
                        }

                        ui.add_space(6.0);
                        section_label(ui, "EXCLUSIONES");
                        let ex = ui.add(
                            egui::TextEdit::multiline(&mut p.options.exclusions)
                                .desired_width(f32::INFINITY)
                                .desired_rows(7)
                                .hint_text("*.tmp\nnode_modules/\n.git/\n*.log"),
                        );
                        if ex.changed() {
                            p.plan = None;
                        }
                        ui.label(RichText::new("Patrones glob, uno por línea.").weak().size(10.0));

                        ui.add_space(8.0);
                        if p.loading {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new("Calculando simulación…").weak().size(11.0));
                            });
                        } else {
                            let label = if p.plan.is_some() {
                                "Volver a simular"
                            } else {
                                "Simular (dry-run)"
                            };
                            if ui
                                .add_enabled(mode_ok && any_action, egui::Button::new(label))
                                .clicked()
                            {
                                p.plan = None;
                                p.error = None;
                                run_dry = true;
                            }
                            ui.label(
                                RichText::new("El dry-run no escribe nada.")
                                    .weak()
                                    .size(10.0),
                            );
                        }
                        if let Some(e) = &p.error {
                            ui.label(RichText::new(e).color(warn_color(dark)).size(11.0));
                        }
                    });
                    ui.add_space(bgap);
                    ui.allocate_ui_with_layout(vec2(rw, body_h), Layout::top_down(Align::LEFT), |ui| {
                        section_label(ui, "RESUMEN DEL PLAN");
                        let (stats, has_plan) = match &p.plan {
                            Some(plan) => (&plan.stats, true),
                            None => (&EMPTY_SYNC_STATS, false),
                        };
                        let stat_w = ((rw - 12.0) / 3.0).max(80.0);
                        let stat = |ui: &mut Ui, value: String, label: &str, col: Color32| {
                            ui.allocate_ui_with_layout(
                                vec2(stat_w, 50.0),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    Frame::none()
                                        .fill(card_bg)
                                        .stroke(Stroke::new(1.0_f32, border))
                                        .rounding(0.0)
                                        .inner_margin(Margin::symmetric(8.0, 6.0))
                                        .show(ui, |ui| {
                                            ui.set_min_size(vec2(stat_w - 16.0, 38.0));
                                            ui.label(
                                                RichText::new(value).strong().size(15.0).color(col),
                                            );
                                            ui.label(RichText::new(label).weak().size(9.5));
                                        });
                                },
                            );
                        };
                        ui.horizontal(|ui| {
                            stat(ui, format!("{}", stats.copy_new), "nuevos", status_text(Status::RightOnly, dark));
                            ui.add_space(6.0);
                            stat(ui, format!("{}", stats.update), "actualizados", status_text(Status::LeftOnly, dark));
                            ui.add_space(6.0);
                            stat(ui, format!("{}", stats.delete), "eliminados", status_text(Status::Different, dark));
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            stat(ui, format!("{}", stats.conflict), "conflictos", warn_color(dark));
                            ui.add_space(6.0);
                            stat(ui, format!("{}", stats.skip), "omitidos", ui.visuals().weak_text_color());
                            ui.add_space(6.0);
                            stat(ui, format_bytes(stats.bytes), "total", ui.visuals().text_color());
                        });

                        if has_plan && stats.delete > 0 {
                            ui.add_space(6.0);
                            Frame::none()
                                .fill(status_color(Status::Different, dark))
                                .stroke(Stroke::new(1.0_f32, status_text(Status::Different, dark)))
                                .rounding(0.0)
                                .inner_margin(Margin::symmetric(8.0, 5.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "Se eliminarán {} archivos en el destino. Esta acción no se puede deshacer.",
                                            stats.delete
                                        ))
                                        .color(warn_color(dark))
                                        .size(11.0),
                                    );
                                });
                        }
                        if has_plan && stats.conflict > 0 {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    "Hay conflictos (modificados en ambos lados); se omitirán en modo bidireccional.",
                                )
                                .color(warn_color(dark))
                                .size(10.5),
                            );
                        }

                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("PLAN DE ACCIONES").strong().size(9.5).color(ui.visuals().weak_text_color()));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if let Some(plan) = &p.plan {
                                    if plan.remote {
                                        ui.label(RichText::new("remoto").weak().size(10.0));
                                    }
                                    ui.label(
                                        RichText::new(format!(
                                            "{} acciones · ordenadas por ruta",
                                            plan.items.len()
                                        ))
                                        .weak()
                                        .size(10.0),
                                    );
                                }
                            });
                        });
                        if p.plan.is_none() {
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Pulsa «Simular» para calcular el plan.")
                                    .weak()
                                    .size(11.5),
                            );
                            ui.label(
                                RichText::new("Verás cada acción y su tamaño antes de escribir nada.")
                                    .weak()
                                    .size(10.5),
                            );
                        } else if let Some(plan) = &p.plan {
                            let inset = 6.0;
                            let gap = 12.0;
                            let action_w = 96.0;
                            let size_w = 62.0;
                            let route_w =
                                (rw - inset - action_w - size_w - 3.0 * gap).max(80.0);
                            let row_h = 24.0;
                            // Celda con ancho fijo; opcionalmente alineada a la derecha.
                            let cell = |ui: &mut Ui, w: f32, txt: RichText, right: bool| {
                                ui.allocate_ui_with_layout(
                                    vec2(w, row_h),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.set_min_size(vec2(w, row_h));
                                        if right {
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.add(egui::Label::new(txt).truncate());
                                                },
                                            );
                                        } else {
                                            ui.add(egui::Label::new(txt).truncate());
                                        }
                                    },
                                );
                            };
                            // Cabecera fija de columnas.
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.horizontal(|ui| {
                                ui.add_space(inset);
                                cell(ui, action_w, RichText::new("Acción").strong().size(10.5), false);
                                ui.add_space(gap);
                                cell(ui, route_w, RichText::new("Ruta").strong().size(10.5), false);
                                ui.add_space(gap);
                                cell(ui, size_w, RichText::new("Tamaño").strong().size(10.5), true);
                            });
                            ui.separator();
                            // La rejilla ocupa el alto restante de su columna.
                            let plan_h = ui.available_height().clamp(200.0, 640.0);
                            egui::ScrollArea::vertical()
                                .id_salt("sync_plan_table")
                                .auto_shrink([false, false])
                                .max_height(plan_h)
                                .show_rows(ui, row_h, plan.items.len(), |ui, range| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    for i in range {
                                        let item = &plan.items[i];
                                        let full_w = ui.available_width();
                                        let (rect, _) = ui.allocate_exact_size(
                                            vec2(full_w, row_h),
                                            Sense::hover(),
                                        );
                                        // Filas cebra, como en la propuesta.
                                        if i % 2 == 1 {
                                            ui.painter().rect_filled(
                                                rect,
                                                0.0,
                                                ui.visuals().faint_bg_color,
                                            );
                                        }
                                        let (action_text, action_color) = match item.action {
                                            SyncAction::CopyNew => ("Copiar (nuevo)", status_text(Status::RightOnly, dark)),
                                            SyncAction::Update => ("Actualizar", status_text(Status::LeftOnly, dark)),
                                            SyncAction::Delete => ("Eliminar", status_text(Status::Different, dark)),
                                            SyncAction::Skip => ("Omitir", ui.visuals().weak_text_color()),
                                            SyncAction::Conflict => ("Conflicto", warn_color(dark)),
                                        };
                                        ui.scope_builder(
                                            egui::UiBuilder::new()
                                                .max_rect(rect)
                                                .layout(Layout::left_to_right(Align::Center)),
                                            |ui| {
                                                ui.add_space(inset);
                                                cell(
                                                    ui,
                                                    action_w,
                                                    RichText::new(action_text)
                                                        .size(11.0)
                                                        .color(action_color),
                                                    false,
                                                );
                                                ui.add_space(gap);
                                                cell(
                                                    ui,
                                                    route_w,
                                                    RichText::new(item.rel.to_string_lossy())
                                                        .monospace()
                                                        .size(11.0),
                                                    false,
                                                );
                                                ui.add_space(gap);
                                                cell(
                                                    ui,
                                                    size_w,
                                                    RichText::new(if item.is_dir {
                                                        "(carpeta)".to_string()
                                                    } else {
                                                        format_bytes(item.size)
                                                    })
                                                    .size(11.0),
                                                    true,
                                                );
                                            },
                                        );
                                    }
                                });
                        }
                    });
                });
                    },
                );
                // Empuje final: el pie siempre al fondo del área.
                let rest = ui.available_height() - 42.0;
                if rest > 0.0 {
                    ui.add_space(rest);
                }

                ui.separator();
                ui.horizontal(|ui| {
                    let step = if p.plan.is_some() { 2 } else { 1 };
                    ui.label(
                        RichText::new(format!(
                            "Paso {step} de 3 · {}",
                            if step == 1 {
                                "ajusta opciones y simula"
                            } else {
                                "revisa el plan antes de ejecutar"
                            }
                        ))
                        .weak()
                        .size(10.5),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let can_exec = p
                            .plan
                            .as_ref()
                            .is_some_and(|pl| pl.stats.copy_new + pl.stats.update + pl.stats.delete > 0);
                        let primary = if p.plan.is_some() {
                            ui.add_enabled(can_exec, egui::Button::new("Confirmar y ejecutar").fill(ui.visuals().selection.bg_fill))
                        } else {
                            ui.add_enabled(
                                mode_ok && any_action && !p.loading,
                                egui::Button::new("Simular (dry-run)").fill(ui.visuals().selection.bg_fill),
                            )
                        };
                        if primary.clicked() {
                            if p.plan.is_some() {
                                execute = true;
                            } else {
                                p.error = None;
                                run_dry = true;
                            }
                        }
                        if ui.button("Cancelar").clicked() {
                            close = true;
                        }
                    });
                });
            });

        if close || !open || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            p.step = 2;
            return;
        }
        if run_dry {
            self.start_sync_dryrun(p, ctx);
        }
        if execute {
            self.start_sync_execute(p, ctx);
        }
    }

    /// Lanza el dry-run en segundo plano.
    fn start_sync_dryrun(&mut self, p: &mut SyncPrompt, ctx: &egui::Context) {
        let (Some(spec_l), Some(spec_r)) = (self.spec_l.clone(), self.spec_r.clone()) else {
            p.error = Some("No hay comparación cargada".into());
            return;
        };
        let entries = self.entries.clone();
        let options = p.options.clone();
        let cancel = self.cancel.clone();
        let ctx = ctx.clone();

        p.loading = true;
        p.error = None;
        p.plan = None;

        let (tx, rx) = channel();
        p.rx = Some(rx);

        std::thread::spawn(move || {
            let res = compute_sync_plan(entries, &options, &spec_l, &spec_r, &cancel);
            let _ = tx.send(res);
            ctx.request_repaint();
        });
    }

    /// Recibe el resultado del dry-run.
    fn poll_sync_dryrun(&mut self) {
        let Some(p) = &mut self.sync_prompt else {
            return;
        };
        if let Some(rx) = p.rx.take() {
            match rx.try_recv() {
                Ok(res) => {
                    p.loading = false;
                    match res {
                        Ok(plan) => {
                            p.plan = Some(plan);
                            p.step = 1;
                        }
                        Err(e) => {
                            p.error = Some(e);
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    p.rx = Some(rx);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    p.loading = false;
                    p.error = Some("El hilo de simulación se cerró inesperadamente".into());
                }
            }
        }
    }

    /// Lanza la ejecución real del plan de sincronización.
    fn start_sync_execute(&mut self, p: &mut SyncPrompt, ctx: &egui::Context) {
        let Some(plan) = p.plan.take() else {
            return;
        };
        let (Some(spec_l), Some(spec_r)) = (self.spec_l.clone(), self.spec_r.clone()) else {
            return;
        };
        let cancel = self.cancel.clone();
        let ctx = ctx.clone();

        p.step = 2; // el diálogo se cierra; la ejecución sigue en segundo plano
        self.copying = true;
        self.op_kind = OpKind::Copy; // Reutilizamos el tipo de operación
        self.progress = Arc::new(AtomicUsize::new(0));
        self.total = plan
            .items
            .iter()
            .filter(|i| !matches!(i.action, SyncAction::Conflict))
            .count();
        self.msg = "Sincronizando…".into();
        let progress = self.progress.clone();

        let (tx, rx) = channel();
        self.op_rx = Some(rx);

        std::thread::spawn(move || {
            let res = execute_sync_plan(plan, &spec_l, &spec_r, &cancel, &progress, &ctx);
            let _ = tx.send(res);
            ctx.request_repaint();
        });
    }

    // ───────────── Sesiones ─────────────

    fn is_filled(cfg: &SourceCfg) -> bool {
        match cfg.kind {
            SrcKind::Local => !cfg.path.trim().is_empty(),
            _ => !cfg.host.trim().is_empty(),
        }
    }

    /// Convierte un lado del formulario en el perfil de la sesión y guarda su contraseña
    /// en el llavero (solo si el usuario marcó «Recordar contraseña»).
    fn persist_side(
        cfg: &SourceCfg,
        session: &str,
        tag: &str,
        label: &str,
        warnings: &mut Vec<String>,
    ) -> Profile {
        let key = format!("sesion:{session}:{tag}");
        let mut p = cfg.to_profile(&key);
        if cfg.kind == SrcKind::Local {
            p.remember_pw = false;
            return p;
        }
        if cfg.remember_pw {
            match cfg.secret() {
                Some(sec) if !sec.is_empty() => {
                    if let Err(e) = profiles::store_secret(&key, sec) {
                        p.remember_pw = false;
                        warnings.push(format!(
                            "{label}: la contraseña no se guardó en {} ({e})",
                            profiles::keyring_backend()
                        ));
                    }
                }
                Some(_) => {
                    if !matches!(profiles::load_secret(&key), Ok(Some(_))) {
                        p.remember_pw = false;
                        warnings.push(format!(
                            "{label}: escribe la contraseña para poder recordarla"
                        ));
                    }
                }
                None => p.remember_pw = false,
            }
        } else {
            let _ = profiles::delete_secret(&key);
        }
        p
    }

    fn save_session(&mut self) {
        let name = self.session_name.trim().to_string();
        if name.is_empty() {
            self.msg = "Escribe un nombre para la sesión".into();
            return;
        }
        if !Self::is_filled(&self.cfg_l) || !Self::is_filled(&self.cfg_r) {
            self.msg = "Completa los dos lados antes de guardar la sesión".into();
            return;
        }
        let mut warnings: Vec<String> = Vec::new();
        let left = Self::persist_side(&self.cfg_l, &name, "izq", "Izquierda", &mut warnings);
        let right = Self::persist_side(&self.cfg_r, &name, "der", "Derecha", &mut warnings);
        let session = Session {
            name: name.clone(),
            left,
            right,
            left_branch: branch_of(&self.cfg_l, &self.spec_l),
            right_branch: branch_of(&self.cfg_r, &self.spec_r),
            only_diff: self.only_diff,
            content_only: self.content_only,
            deep: self.deep,
            meta_check: self.meta_check,
            hide_gitignore_l: self.tree_l.hide_gitignored,
            hide_gitignore_r: self.tree_r.hide_gitignored,
            saved_at: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
        };
        if let Some(x) = self.sessions.iter_mut().find(|s| s.name == name) {
            *x = session;
        } else {
            self.sessions.push(session);
            self.sessions.sort_by_key(|s| s.name.to_lowercase());
        }
        self.msg = match profiles::save_sessions(&self.sessions) {
            Ok(()) if warnings.is_empty() => format!("Sesión «{name}» guardada"),
            Ok(()) => format!("Sesión «{name}» guardada. Aviso: {}", warnings.join("; ")),
            Err(e) => format!("No se pudo guardar la sesión: {e}"),
        };
    }

    fn delete_session(&mut self) {
        let name = self.session_name.trim().to_string();
        if !self.sessions.iter().any(|s| s.name == name) {
            return;
        }
        for tag in ["izq", "der"] {
            let _ = profiles::delete_secret(&format!("sesion:{name}:{tag}"));
        }
        self.sessions.retain(|s| s.name != name);
        self.session_name.clear();
        self.msg = match profiles::save_sessions(&self.sessions) {
            Ok(()) => format!("Sesión «{name}» borrada"),
            Err(e) => format!("No se pudo actualizar las sesiones: {e}"),
        };
    }

    /// Restaura los dos orígenes y las opciones de una sesión, y compara de inmediato.
    fn load_session(&mut self, idx: usize, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        self.db_compare_open = false;
        self.db_ui.leave();
        let Some(s) = self.sessions.get(idx).cloned() else {
            return;
        };
        let mut notes: Vec<String> = Vec::new();
        if let Some(n) = self.cfg_l.apply_profile(&s.left) {
            notes.push(format!("Izquierda: {n}"));
        }
        if let Some(n) = self.cfg_r.apply_profile(&s.right) {
            notes.push(format!("Derecha: {n}"));
        }
        self.only_diff = s.only_diff;
        self.content_only = s.content_only;
        self.deep = s.deep;
        self.meta_check = s.meta_check;
        self.tree_l.hide_gitignored = s.hide_gitignore_l;
        self.tree_r.hide_gitignored = s.hide_gitignore_r;
        self.session_name = s.name.clone();

        let mut sl = match self.cfg_l.to_spec() {
            Ok(x) => x,
            Err(e) => {
                self.msg = format!("Sesión «{}», izquierda: {e}", s.name);
                return;
            }
        };
        let mut sr = match self.cfg_r.to_spec() {
            Ok(x) => x,
            Err(e) => {
                self.msg = format!("Sesión «{}», derecha: {e}", s.name);
                return;
            }
        };
        // Si el lado estaba viendo una rama en solo lectura, se vuelve a abrir esa rama.
        let bl = match (&s.left_branch, &sl) {
            (Some(b), Spec::Local(dir)) => Some(Spec::Git {
                dir: dir.clone(),
                branch: b.clone(),
            }),
            _ => None,
        };
        if let Some(x) = bl {
            sl = x;
        }
        let br = match (&s.right_branch, &sr) {
            (Some(b), Spec::Local(dir)) => Some(Spec::Git {
                dir: dir.clone(),
                branch: b.clone(),
            }),
            _ => None,
        };
        if let Some(x) = br {
            sr = x;
        }
        self.collapse_next = true;
        self.run_scan(sl, sr, ctx);
        if !notes.is_empty() {
            self.carry_msg = format!("{}. ", notes.join(". "));
        }
    }

    // ───────────── Ramas git ─────────────

    fn on_branch_click(&mut self, left: bool, branch: String) {
        let Some(g) = (if left { &self.git_l } else { &self.git_r }) else {
            return;
        };
        let is_head = g.branches.iter().any(|b| b.is_head && b.name == branch);
        if is_head && g.snapshot.is_none() {
            return; // ya es la rama cargada
        }
        self.branch_prompt = Some(BranchPrompt {
            left,
            branch,
            is_head,
            dirty: g.dirty.len(),
        });
    }

    fn apply_branch(
        &mut self,
        left: bool,
        branch: &str,
        action: BranchAction,
        ctx: &egui::Context,
    ) {
        let (Some(l), Some(r)) = (self.spec_l.clone(), self.spec_r.clone()) else {
            return;
        };
        let Some(dir) = (if left { &l } else { &r })
            .git_dir()
            .map(|d| d.to_path_buf())
        else {
            return;
        };
        let new = match action {
            BranchAction::Work => Spec::Local(dir),
            BranchAction::Snapshot => Spec::Git {
                dir,
                branch: branch.to_string(),
            },
            BranchAction::Checkout => match gitinfo::checkout(&dir, branch) {
                Ok(()) => Spec::Local(dir),
                Err(e) => {
                    self.msg = format!("No se pudo cambiar a «{branch}»: {e}");
                    return;
                }
            },
        };
        let (sl, sr) = if left { (new, r) } else { (l, new) };
        self.collapse_next = true;
        self.run_scan(sl, sr, ctx);
    }

    fn branch_window(&mut self, ctx: &egui::Context) {
        let Some(p) = self.branch_prompt.clone() else {
            return;
        };
        let mut action = None;
        let mut close = false;
        egui::Window::new(format!("Rama «{}»", p.branch))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                if p.is_head {
                    ui.label(format!(
                        "Este lado está viendo otra rama en solo lectura. ¿Volver a la carpeta de trabajo (rama «{}»)?",
                        p.branch
                    ));
                    ui.horizontal(|ui| {
                        if ui.button("Volver a la carpeta de trabajo").clicked() {
                            action = Some(BranchAction::Work);
                        }
                        if ui.button("Cancelar").clicked() {
                            close = true;
                        }
                    });
                    return;
                }
                ui.label("¿Cómo quieres cargar esta rama?");
                ui.label(RichText::new("- Ver en solo lectura: compara el contenido de la rama sin tocar tus archivos.").size(12.5));
                ui.label(RichText::new("- Checkout: cambia los archivos de la carpeta a esa rama (git checkout).").size(12.5));
                if p.dirty > 0 {
                    ui.label(
                        RichText::new(format!(
                            "Atención: hay {} cambios sin confirmar. El checkout no sobrescribe nada: fallará si hay conflictos.",
                            p.dirty
                        ))
                        .color(warn_color(ui.visuals().dark_mode))
                        .size(12.5),
                    );
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button("Ver en solo lectura").clicked() {
                        action = Some(BranchAction::Snapshot);
                    }
                    if ui.button("Hacer checkout").clicked() {
                        action = Some(BranchAction::Checkout);
                    }
                    if ui.button("Cancelar").clicked() {
                        close = true;
                    }
                });
            });
        if close {
            self.branch_prompt = None;
        }
        if let Some(a) = action {
            self.branch_prompt = None;
            self.apply_branch(p.left, &p.branch, a, ctx);
        }
    }

    // ───────────── Ventana de guardar sesión ─────────────

    fn session_save_window(&mut self, ctx: &egui::Context) {
        let Some(prompt) = self.session_save_prompt.clone() else {
            return;
        };
        let dark = ctx.style().visuals.dark_mode;
        let warn = warn_color(dark);
        let accent = ctx.style().visuals.selection.bg_fill;

        let mut save = false;
        let mut close = false;
        let title = if prompt.save_as {
            "Guardar sesión como…"
        } else {
            "Guardar sesión"
        };

        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .fade_in(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                ui.set_min_width(380.0);
                ui.vertical(|ui| {
                    ui.add_space(4.0);
                    ui.label(RichText::new("Nombre de la sesión").strong().size(12.5));
                    ui.add_space(4.0);
                    ui.add(
                        egui::TextEdit::singleline(
                            &mut self.session_save_prompt.as_mut().unwrap().name,
                        )
                        .desired_width(f32::INFINITY)
                        .hint_text("Mi proyecto"),
                    );
                    if let Some(e) = &self.session_save_prompt.as_ref().unwrap().error {
                        ui.add_space(4.0);
                        ui.label(RichText::new(e).color(warn).size(11.0));
                    }
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let cancel_btn = ui.button("Cancelar");
                            if cancel_btn.clicked() {
                                close = true;
                            }
                            let save_btn = ui.add(
                                egui::Button::new(
                                    RichText::new("Guardar").strong().color(Color32::WHITE),
                                )
                                .fill(accent),
                            );
                            if save_btn.clicked() {
                                save = true;
                            }
                        });
                    });
                });
            });

        if close {
            self.session_save_prompt = None;
        }
        if save {
            let name = self
                .session_save_prompt
                .as_ref()
                .unwrap()
                .name
                .trim()
                .to_string();
            if name.is_empty() {
                self.session_save_prompt.as_mut().unwrap().error =
                    Some("Escribe un nombre para la sesión".into());
                return;
            }
            // Validar nombre duplicado si es "Guardar como" o sesión nueva
            if self.session_save_prompt.as_ref().unwrap().save_as
                || !self.sessions.iter().any(|s| s.name == name)
            {
                if self.sessions.iter().any(|s| s.name == name) {
                    self.session_save_prompt.as_mut().unwrap().error =
                        Some("Ya existe una sesión con ese nombre".into());
                    return;
                }
            }
            if !Self::is_filled(&self.cfg_l) || !Self::is_filled(&self.cfg_r) {
                self.session_save_prompt.as_mut().unwrap().error =
                    Some("Completa los dos lados antes de guardar la sesión".into());
                return;
            }
            self.session_name = name.clone();
            self.session_save_prompt = None;
            self.save_session();
        }
    }

    // ───────────── Barra superior ─────────────

    fn top_bar(&mut self, ui: &mut Ui) {
        #[cfg(test)]
        {
            self.dbg.compare_button = None;
        }
        let (mut start, mut refresh, mut cancel) = (false, false, false);
        let mut pick_files = false;
        let mut sync = false;
        ui.horizontal(|ui| {
            ui.heading(RichText::new("Mirror Mirror").strong());
            ui.label(
                RichText::new(
                    "comparador de carpetas, archivos, servidores remotos y bases de datos",
                )
                .weak(),
            );
        });
        ui.add_space(2.0);

        // Pestañas: la comparación de carpetas es la pestaña base.
        self.tab_bar(ui);

        // La vista de base de datos sustituye a los paneles de carpetas.
        if self.db_compare_open {
            return;
        }

        // Mostrar nombre de sesión cargada (visible en ambas vistas)
        if !self.session_name.is_empty() {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let accent = ui.ctx().style().visuals.selection.bg_fill;
                ui.label(RichText::new("💾").size(14.0).color(accent));
                ui.label(RichText::new(&self.session_name).strong().size(12.0));
            });
        }

        ui.add_space(2.0);
        if self.active != 0 {
            return;
        }

        let (mut ev_l, mut ev_r) = (SideEvent::default(), SideEvent::default());
        {
            let sites = &self.sites;
            ui.columns(2, |c| {
                ev_l = source_panel(&mut c[0], "izq", "Izquierda", &mut self.cfg_l, sites);
                ev_r = source_panel(&mut c[1], "der", "Derecha  ", &mut self.cfg_r, sites);
            });
        }
        {
            // Un sitio guardado se carga y lista; al elegir una carpeta se lista de inmediato.
            let ctx = ui.ctx().clone();
            if let Some(i) = ev_l.site {
                self.apply_site(true, i, &ctx);
            } else if ev_l.list && !self.maybe_autocompare(&ctx) {
                self.list_side(true, &ctx);
            }
            if let Some(i) = ev_r.site {
                self.apply_site(false, i, &ctx);
            } else if ev_r.list && !self.maybe_autocompare(&ctx) {
                self.list_side(false, &ctx);
            }
            if ev_l.browse {
                self.open_remote_browse(true, &ctx);
            }
            if ev_r.browse {
                self.open_remote_browse(false, &ctx);
            }
            // Manejar "Este equipo" - abrir diálogo de carpeta local.
            // Al elegir carpeta, si ambos lados son válidos, se compara solo.
            if ev_l.local_folder {
                if let Some(p) = rfd::FileDialog::new().pick_folder() {
                    self.cfg_l.path = p.display().to_string();
                    self.cfg_l.kind = SrcKind::Local;
                    self.cfg_l.site_just_loaded = false;
                    self.cfg_l.site_name.clear();
                    if !self.maybe_autocompare(&ctx) {
                        self.list_side(true, &ctx);
                    }
                }
            }
            if ev_r.local_folder {
                if let Some(p) = rfd::FileDialog::new().pick_folder() {
                    self.cfg_r.path = p.display().to_string();
                    self.cfg_r.kind = SrcKind::Local;
                    self.cfg_r.site_just_loaded = false;
                    self.cfg_r.site_name.clear();
                    if !self.maybe_autocompare(&ctx) {
                        self.list_side(false, &ctx);
                    }
                }
            }
        }

        ui.horizontal(|ui| {
            let busy = self.busy();
            // Un único «Comparar», activo solo cuando ambos lados tienen una
            // carpeta/origen válido.
            let both_loaded = self.cfg_l.to_spec().is_ok() && self.cfg_r.to_spec().is_ok();
            let can_compare = !busy && both_loaded;
            let btn = egui::Button::new(RichText::new("Comparar").strong().color(Color32::WHITE))
                .fill(accent(self.dark));
            let response = ui.add_enabled(can_compare, btn);
            #[cfg(test)]
            {
                self.dbg.compare_button = Some(response.rect);
            }
            if response.clicked() {
                start = true;
            }
            // Las acciones que operan sobre el resultado solo tienen sentido
            // cuando ya se generó una comparación.
            let has_comparison = !self.entries.is_empty();
            if has_comparison {
                let can_refresh = !busy && self.spec_l.is_some() && self.spec_r.is_some();
                if ui
                    .add_enabled(can_refresh, egui::Button::new("Refrescar"))
                    .on_hover_text("Repite la comparación con las carpetas ya cargadas (F5)")
                    .clicked()
                {
                    refresh = true;
                }
                if ui
                    .add_enabled(can_refresh && !busy, egui::Button::new("Sincronizar…"))
                    .on_hover_text("Simula (dry-run) y aplica cambios entre los dos lados (Ctrl+Mayús+S)")
                    .clicked()
                {
                    sync = true;
                }
            }
            if busy {
                let stop = egui::Button::new(RichText::new("Cancelar").color(Color32::WHITE))
                    .fill(Color32::from_rgb(200, 70, 70));
                if ui.add(stop).clicked() {
                    cancel = true;
                }
                ui.spinner();
            }
            if ui.add_enabled(!busy, egui::Button::new("Intercambiar")).clicked() {
                self.swap_sides();
            }
            if ui
                .add_enabled(!busy, egui::Button::new("Comparar archivos…"))
                .on_hover_text("Elige dos archivos cualesquiera y ábrelos en una pestaña")
                .clicked()
            {
                pick_files = true;
            }
            if has_comparison {
                ui.checkbox(&mut self.only_diff, "Solo diferencias");
                ui.add_enabled(
                    self.only_diff,
                    egui::Checkbox::new(&mut self.content_only, "Solo contenido"),
                )
                .on_hover_text(
                    "Con «Solo diferencias», oculta además los archivos que solo cambian en\n\
                     saltos de línea o en metadatos: deja únicamente diferencias de contenido.",
                );
                if !self.only_diff {
                    self.content_only = false;
                }
            }
            // Opciones que configuran la comparación: se muestran cuando ambos
            // lados están cargados (para poder ajustarlas antes de comparar) o
            // cuando ya hay una comparación generada.
            if both_loaded || has_comparison {
                ui.checkbox(&mut self.meta_check, "Detectar diferencias de metadatos").on_hover_text(
                    "Marca con otro color y otro icono los archivos que tienen el mismo contenido pero distinta\nfecha o permisos, y los que solo difieren en saltos de línea. Aplica a la siguiente comparación.",
                );
                ui.checkbox(&mut self.deep, "Verificar contenido remoto")
                    .on_hover_text(
                        "Con servidores remotos se compara por tamaño. Activa esto para descargar \
                         los archivos de igual tamaño y comparar su contenido (más lento).",
                    );
            }
        });

        if pick_files {
            let ctx = ui.ctx().clone();
            self.pick_two_files(&ctx);
        }
        if cancel {
            self.cancel_all();
        }
        if refresh {
            self.refresh(ui.ctx());
        }
        if sync {
            self.open_sync();
        }
        if (start || self.autostart) && !self.busy() {
            self.autostart = false;
            self.start_from_form(ui.ctx());
        }
    }

    // ───────────── Vista de carpetas ─────────────

    /// Refresca el árbol de carpetas cargadas tras cambiar la selección de
    /// diferencias: se reconstruye desde las entradas y solo quedan abiertas
    /// las carpetas que contienen archivos seleccionados.
    fn refresh_tree_for_selection(&mut self) {
        let ancestors = ancestors_of(&self.entries, &self.selected);
        self.collapsed = self
            .entries
            .iter()
            .filter(|e| e.is_dir && !ancestors.contains(&e.rel))
            .map(|e| e.rel.clone())
            .collect();
        self.fill_trees_from_entries();
    }

    /// Busca carpetas y archivos por nombre o ruta en ambos lados.
    fn search_matches(
        &self,
        query: &str,
        use_regex: bool,
        exact: bool,
    ) -> (Vec<SearchMatch>, Option<String>) {
        let raw = query.trim();
        if raw.is_empty() {
            return (Vec::new(), None);
        }
        // Matcher común para entradas comparadas y filas del árbol.
        type Matcher = Box<dyn Fn(&str, &str) -> bool>;
        let matcher: Matcher = if use_regex {
            let pattern = if exact {
                format!("^(?:{raw})$")
            } else {
                raw.to_string()
            };
            match regex::RegexBuilder::new(&pattern)
                .case_insensitive(true)
                .build()
            {
                Ok(re) => {
                    Box::new(move |name: &str, full: &str| re.is_match(name) || re.is_match(full))
                }
                Err(e) => return (Vec::new(), Some(format!("Expresión regular inválida: {e}"))),
            }
        } else {
            let q = raw.to_lowercase();
            Box::new(move |name: &str, full: &str| {
                let (n, f) = (name.to_lowercase(), full.to_lowercase());
                if exact {
                    n == q
                } else {
                    n.contains(&q) || f.contains(&q)
                }
            })
        };

        let mut found: BTreeMap<PathBuf, SearchMatch> = BTreeMap::new();
        if !self.entries.is_empty() {
            for (i, e) in self.entries.iter().enumerate() {
                let name = e
                    .rel
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let full = e.rel.to_string_lossy().to_string();
                if matcher(&name, &full) {
                    found.insert(
                        e.rel.clone(),
                        SearchMatch {
                            rel: e.rel.clone(),
                            is_dir: e.is_dir,
                            left: e.left.is_some(),
                            right: e.right.is_some(),
                            entry: Some(i),
                        },
                    );
                }
            }
        } else {
            // Modo árbol: las filas ya cargadas de cada panel.
            for (left, rows) in [(true, &self.tree_l.rows), (false, &self.tree_r.rows)] {
                for r in rows {
                    let name = r
                        .rel
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let full = r.rel.to_string_lossy().to_string();
                    if matcher(&name, &full) {
                        let m = found.entry(r.rel.clone()).or_insert(SearchMatch {
                            rel: r.rel.clone(),
                            is_dir: r.is_dir,
                            left: false,
                            right: false,
                            entry: None,
                        });
                        if left {
                            m.left = true;
                        } else {
                            m.right = true;
                        }
                    }
                }
            }
        }
        (found.into_values().collect(), None)
    }

    /// Cierra el buscador y centra los paneles en el elemento elegido.
    fn search_window(&mut self, ctx: &egui::Context) {
        let Some(mut p) = self.search_prompt.take() else {
            return;
        };
        let recompute =
            p.query != p.last_query || p.regex != p.last_regex || p.exact != p.last_exact;
        if recompute {
            let (matches, err) = self.search_matches(&p.query, p.regex, p.exact);
            p.matches = matches;
            p.regex_error = err;
            p.last_query = p.query.clone();
            p.last_regex = p.regex;
            p.last_exact = p.exact;
            p.sel = 0;
            p.preview = None;
        }
        let dark = ctx.style().visuals.dark_mode;
        let border = ctx.style().visuals.widgets.noninteractive.bg_stroke.color;
        let accent = ctx.style().visuals.selection.bg_fill;

        // Datos de estado por ruta (una sola pasada).
        let infos: HashMap<PathBuf, (Status, bool, Option<u64>, Option<u64>)> = self
            .entries
            .iter()
            .map(|e| {
                (
                    e.rel.clone(),
                    (
                        e.status,
                        e.has_diff,
                        e.left.as_ref().map(|m| m.size),
                        e.right.as_ref().map(|m| m.size),
                    ),
                )
            })
            .collect();
        let local_l: Option<PathBuf> = match &self.spec_l {
            Some(Spec::Local(root)) => Some(root.clone()),
            _ => None,
        };
        let local_r: Option<PathBuf> = match &self.spec_r {
            Some(Spec::Local(root)) => Some(root.clone()),
            _ => None,
        };

        // Ancho fijo: 75 % de la ventana principal.
        let screen = ctx.screen_rect().size();
        let w = (screen.x * 0.75).max(720.0);
        let h = (screen.y * 0.78).clamp(560.0, 760.0);

        let mut open = true;
        let mut close = false;
        let mut accept: Option<SearchMatch> = None;
        let mut open_diff: Option<usize> = None;
        let mut copy: Option<bool> = None;
        let mut current_match: Option<SearchMatch> = None;
        let mut scroll_selected = recompute;
        let focus = p.focus;
        p.focus = false;

        egui::Window::new("Buscar carpetas y archivos")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .fade_in(false)
            .default_size([w, h])
            .min_width(w)
            .max_width(w)
            .min_height(420.0)
            .max_height((screen.y * 0.86).max(460.0))
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                // Ancho interno exacto: evita el ensanchamiento al buscar.
                ui.set_width(w - 26.0);
                ui.set_min_width(w - 26.0);
                ui.set_max_width(w - 26.0);
                ui.set_min_height((h - 56.0).max(380.0));
                ui.style_mut().animation_time = 0.0;

                // Campo de búsqueda.
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Buscar").strong().size(11.5));
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut p.query)
                            .desired_width(ui.available_width() - 50.0)
                            .hint_text(if p.regex {
                                "Expresión regular…"
                            } else {
                                "Nombre o ruta…"
                            }),
                    );
                    if focus {
                        resp.request_focus();
                    }
                    ui.label(RichText::new("Ctrl+F").weak().size(10.0));
                });

                // Resultados filtrados (para el contador y la lista).
                let q = p.query.trim().to_lowercase();
                let name_of = |m: &SearchMatch| {
                    m.rel
                        .file_name()
                        .map(|n| n.to_string_lossy().to_lowercase())
                        .unwrap_or_default()
                };
                let mut shown: Vec<usize> = p
                    .matches
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| {
                        if p.kind == 1 && !m.is_dir {
                            return false;
                        }
                        if p.kind == 2 && m.is_dir {
                            return false;
                        }
                        if p.both && !(m.left && m.right) {
                            return false;
                        }
                        if p.exact && !p.regex && name_of(m) != q {
                            return false;
                        }
                        if p.only_diff {
                            match infos.get(&m.rel) {
                                Some((st, has_diff, _, _)) => *st != Status::Same || *has_diff,
                                None => false,
                            }
                        } else {
                            true
                        }
                    })
                    .map(|(i, _)| i)
                    .collect();
                shown.sort_by_key(|&i| {
                    let m = &p.matches[i];
                    let name = name_of(m);
                    let rank = if !q.is_empty() && name.starts_with(&q) {
                        0
                    } else if !q.is_empty() && name.contains(&q) {
                        1
                    } else {
                        2
                    };
                    (rank, m.rel.components().count())
                });
                if shown.is_empty() {
                    p.sel = 0;
                } else if !shown.contains(&p.sel) {
                    p.sel = shown[0];
                }

                // Filtros.
                let mut filters_changed = false;
                ui.horizontal(|ui| {
                    filters_changed |= ui.selectable_value(&mut p.kind, 0, "Todo").changed();
                    filters_changed |= ui.selectable_value(&mut p.kind, 1, "Carpetas").changed();
                    filters_changed |= ui.selectable_value(&mut p.kind, 2, "Archivos").changed();
                    ui.separator();
                    let diff_col = status_text(Status::Different, dark);
                    let label = RichText::new("Solo diferencias")
                        .size(11.0)
                        .color(if p.only_diff { diff_col } else { ui.visuals().text_color() });
                    if ui
                        .selectable_label(p.only_diff, label)
                        .on_hover_text("Muestra solo lo que cambia entre lados")
                        .clicked()
                    {
                        p.only_diff = !p.only_diff;
                        filters_changed = true;
                    }
                    filters_changed |= ui.checkbox(&mut p.both, "Ambos paneles").changed();
                    filters_changed |= ui
                        .checkbox(&mut p.exact, "Coincidencia exacta")
                        .changed();
                    filters_changed |= ui
                        .checkbox(&mut p.regex, "Regex")
                        .on_hover_text("Interpreta la consulta como expresión regular (sin distinguir mayúsculas)")
                        .changed();
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{} coincidencias", shown.len()))
                                .weak()
                                .size(10.0),
                        );
                    });
                });
                if filters_changed {
                    p.preview = None;
                }
                if let Some(err) = &p.regex_error {
                    ui.label(RichText::new(err).color(warn_color(dark)).size(10.0));
                }
                ui.separator();

                let (up, down, enter, esc) = ui.input(|i| {
                    (
                        i.key_pressed(egui::Key::ArrowUp),
                        i.key_pressed(egui::Key::ArrowDown),
                        i.key_pressed(egui::Key::Enter),
                        i.key_pressed(egui::Key::Escape),
                    )
                });
                let cur_pos = shown.iter().position(|&x| x == p.sel).unwrap_or(0);
                if up && !shown.is_empty() {
                    p.sel = shown[cur_pos.saturating_sub(1)];
                    scroll_selected = true;
                    p.preview = None;
                }
                if down && !shown.is_empty() {
                    p.sel = shown[(cur_pos + 1).min(shown.len() - 1)];
                    scroll_selected = true;
                    p.preview = None;
                }
                if enter && !shown.is_empty() {
                    let m = p.matches[p.sel].clone();
                    // Enter abre la comparación del archivo.
                    if !m.is_dir && m.left && m.right {
                        if let Some(idx) = m.entry {
                            open_diff = Some(idx);
                        } else {
                            accept = Some(m);
                        }
                    } else {
                        accept = Some(m);
                    }
                }
                if esc {
                    close = true;
                }

                let body_h = (ui.available_height() - 44.0).max(220.0);
                let bgap = 14.0;
                let lw = ((ui.available_width() - bgap) * 0.55).max(340.0);
                let rw = (ui.available_width() - bgap - lw).max(300.0);
                ui.horizontal_top(|ui| {
                    // ── Resultados ──
                    ui.allocate_ui_with_layout(vec2(lw, body_h), Layout::top_down(Align::LEFT), |ui| {
                        ui.set_min_height(body_h);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("RESULTADOS").strong().size(9.5).color(ui.visuals().weak_text_color()));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new("ordenados por relevancia").weak().size(9.5));
                            });
                        });
                        ui.add_space(2.0);
                        egui::ScrollArea::vertical()
                            .id_salt("search_results")
                            .auto_shrink([false, false])
                            .max_height(body_h - 22.0)
                            .show(ui, |ui| {
                                for &i in &shown {
                                    let m = &p.matches[i];
                                    let selected = i == p.sel;
                                    let (status, has_diff, size_l, size_r) = infos
                                        .get(&m.rel)
                                        .copied()
                                        .unwrap_or((Status::Same, false, None, None));
                                    let name = m
                                        .rel
                                        .file_name()
                                        .map(|n| n.to_string_lossy().to_string())
                                        .unwrap_or_default();
                                    let parent = m
                                        .rel
                                        .parent()
                                        .map(|p| p.display().to_string())
                                        .unwrap_or_default();
                                    let fill = if selected {
                                        accent.gamma_multiply(0.22)
                                    } else {
                                        ui.visuals().faint_bg_color
                                    };
                                    let stroke = if selected {
                                        Stroke::new(1.5_f32, accent)
                                    } else {
                                        Stroke::new(1.0_f32, border)
                                    };
                                    let resp = Frame::none()
                                        .fill(fill)
                                        .stroke(stroke)
                                        .rounding(0.0)
                                        .inner_margin(Margin::symmetric(8.0, 5.0))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            let icon = if m.is_dir { Icon::FolderClosed } else { Icon::File };
                                            ui.horizontal(|ui| {
                                                let (ir, _) = ui.allocate_exact_size(
                                                    vec2(14.0, 14.0),
                                                    Sense::hover(),
                                                );
                                                paint_icon(ui.painter(), ir, icon, ui.visuals().weak_text_color());
                                                ui.vertical(|ui| {
                                                    ui.label(RichText::new(&name).strong().size(11.5));
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(&parent)
                                                                .monospace()
                                                                .size(9.5)
                                                                .weak(),
                                                        )
                                                        .truncate(),
                                                    );
                                                });
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    status_badge(ui, status, has_diff, dark);
                                                    if m.right {
                                                        side_tag(ui, "DER", status_text(Status::RightOnly, dark));
                                                    }
                                                    if m.left {
                                                        side_tag(ui, "IZQ", status_text(Status::LeftOnly, dark));
                                                    }
                                                });
                                            });
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(size_line(m.is_dir, size_l, size_r))
                                                        .weak()
                                                        .size(9.5),
                                                );
                                            });
                                        })
                                        .response;
                                    if scroll_selected && i == p.sel {
                                        resp.scroll_to_me(Some(egui::Align::Center));
                                        scroll_selected = false;
                                    }
                                    if resp.interact(Sense::click()).clicked() {
                                        p.sel = i;
                                        p.preview = None;
                                    }
                                    if resp.interact(Sense::click()).double_clicked() {
                                        if !m.is_dir && m.left && m.right {
                                            if let Some(idx) = m.entry {
                                                open_diff = Some(idx);
                                            } else {
                                                accept = Some(m.clone());
                                            }
                                        } else {
                                            accept = Some(m.clone());
                                        }
                                    }
                                    ui.add_space(3.0);
                                }
                                if shown.is_empty() {
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new("Sin coincidencias con los filtros actuales.")
                                            .weak()
                                            .size(10.5),
                                    );
                                }
                            });
                    });
                    ui.add_space(bgap);
                    // ── Vista previa ──
                    ui.allocate_ui_with_layout(vec2(rw, body_h), Layout::top_down(Align::LEFT), |ui| {
                        ui.set_min_height(body_h);
                        ui.label(RichText::new("VISTA PREVIA").strong().size(9.5).color(ui.visuals().weak_text_color()));
                        ui.add_space(2.0);
                        let sel = shown.iter().position(|&x| x == p.sel).map(|pos| &p.matches[shown[pos]]);
                        let Some(m) = sel else {
                            ui.label(RichText::new("Selecciona un resultado para ver su vista previa.").weak().size(10.5));
                            return;
                        };
                        current_match = Some(m.clone());
                        let (status, has_diff, size_l, size_r) =
                            infos.get(&m.rel).copied().unwrap_or((Status::Same, false, None, None));
                        let name = m
                            .rel
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default();
                        let both = m.left && m.right;
                        let can_copy = if m.left && !m.right {
                            Some(false)
                        } else if m.right && !m.left {
                            Some(true)
                        } else {
                            None
                        };
                        Frame::none()
                            .fill(ui.visuals().faint_bg_color)
                            .stroke(Stroke::new(1.0_f32, border))
                            .rounding(0.0)
                            .inner_margin(Margin::symmetric(8.0, 6.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.set_min_height((body_h - 34.0).max(200.0));
                                let icon = if m.is_dir { Icon::FolderClosed } else { Icon::File };
                                ui.horizontal(|ui| {
                                    let (ir, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                                    paint_icon(ui.painter(), ir, icon, ui.visuals().weak_text_color());
                                    ui.label(RichText::new(&name).strong().size(12.0));
                                    if m.left {
                                        side_tag(ui, "IZQ", status_text(Status::LeftOnly, dark));
                                    }
                                    if m.right {
                                        side_tag(ui, "DER", status_text(Status::RightOnly, dark));
                                    }
                                    status_badge(ui, status, has_diff, dark);
                                });
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(m.rel.display().to_string())
                                            .monospace()
                                            .size(9.5)
                                            .weak(),
                                    )
                                    .truncate(),
                                );
                                ui.add_space(4.0);
                                // Diff del archivo: izquierda frente a derecha.
                                if p.preview.as_ref().map(|(r, _)| r) != Some(&m.rel) {
                                    let read = |root: &Option<PathBuf>| {
                                        root.as_ref().and_then(|r| {
                                            let data = std::fs::read(r.join(&m.rel)).ok()?;
                                            Some(String::from_utf8_lossy(
                                                &data[..data.len().min(200_000)],
                                            )
                                            .to_string())
                                        })
                                    };
                                    let lines = if m.is_dir {
                                        Vec::new()
                                    } else {
                                        let lt = if m.left { read(&local_l) } else { None };
                                        let rt = if m.right { read(&local_r) } else { None };
                                        match (lt, rt) {
                                            (Some(a), Some(b)) => diff_preview(&a, &b),
                                            (Some(a), None) if !m.right => single_preview(&a),
                                            (None, Some(b)) if !m.left => single_preview(&b),
                                            _ => Vec::new(),
                                        }
                                    };
                                    p.preview = Some((m.rel.clone(), lines));
                                }
                                let lines = p
                                    .preview
                                    .as_ref()
                                    .map(|(_, l)| l.clone())
                                    .unwrap_or_default();
                                if !lines.is_empty() {
                                    let blocks = lines.iter().filter(|l| l.kind == 3).count() + 1;
                                    let changed = lines.iter().filter(|l| l.kind != 3).count();
                                    ui.label(
                                        RichText::new(format!(
                                            "Solo diferencias · {blocks} bloques · {changed} líneas"
                                        ))
                                        .weak()
                                        .size(9.0),
                                    );
                                }
                                let content_h = (ui.available_height() - 74.0).max(140.0);
                                let nothing = if m.is_dir {
                                    "Carpeta: sin diferencias de contenido que mostrar."
                                } else if both {
                                    "Sin diferencias de contenido (o no se pudo leer algún lado)."
                                } else {
                                    "Sin contenido disponible para la vista previa."
                                };
                                Frame::none()
                                    .fill(ui.visuals().extreme_bg_color)
                                    .rounding(0.0)
                                    .inner_margin(Margin::symmetric(6.0, 4.0))
                                    .show(ui, |ui| {
                                        ui.set_min_size(vec2(ui.available_width(), content_h));
                                        if lines.is_empty() {
                                            ui.centered_and_justified(|ui| {
                                                ui.label(RichText::new(nothing).weak().size(10.0));
                                            });
                                        } else {
                                            egui::ScrollArea::vertical()
                                                .id_salt("search_preview_scroll")
                                                .auto_shrink([false, false])
                                                .max_height(content_h)
                                                .show(ui, |ui| {
                                                    for line in &lines {
                                                        if line.kind == 3 {
                                                            ui.label(RichText::new("···").weak().size(9.0));
                                                            continue;
                                                        }
                                                        let (bg, fg, sign) = match line.kind {
                                                            1 => (
                                                                Color32::from_rgba_unmultiplied(255, 80, 80, 34),
                                                                Color32::from_rgb(220, 90, 90),
                                                                "-",
                                                            ),
                                                            2 => (
                                                                Color32::from_rgba_unmultiplied(60, 190, 120, 34),
                                                                Color32::from_rgb(70, 170, 105),
                                                                "+",
                                                            ),
                                                            _ => (
                                                                Color32::TRANSPARENT,
                                                                ui.visuals().weak_text_color(),
                                                                " ",
                                                            ),
                                                        };
                                                        Frame::none()
                                                            .fill(bg)
                                                            .rounding(0.0)
                                                            .show(ui, |ui| {
                                                                ui.set_width(ui.available_width());
                                                                let onum = line.old.map(|n| n.to_string()).unwrap_or_default();
                                                                let rnum = line.new.map(|n| n.to_string()).unwrap_or_default();
                                                                ui.label(
                                                                    RichText::new(format!(
                                                                        "{:>4} {:>4} {}{}",
                                                                        onum, rnum, sign, line.text
                                                                    ))
                                                                    .monospace()
                                                                    .size(9.5)
                                                                    .color(fg),
                                                                );
                                                            });
                                                    }
                                                });
                                        }
                                    });
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "Tamaño  {}",
                                                size_line(m.is_dir, size_l, size_r)
                                            ))
                                            .weak()
                                            .size(10.0),
                                        );
                                        ui.label(
                                            RichText::new(format!(
                                                "Estado  {}",
                                                status_label(status, has_diff)
                                            ))
                                            .color(if status == Status::Same && !has_diff {
                                                ui.visuals().weak_text_color()
                                            } else {
                                                status_text(
                                                    if has_diff && status == Status::Same {
                                                        Status::Different
                                                    } else {
                                                        status
                                                    },
                                                    dark,
                                                )
                                            })
                                            .size(10.0),
                                        );
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add_enabled(
                                                both && !m.is_dir,
                                                egui::Button::new(
                                                    RichText::new("Abrir diferencias")
                                                        .strong()
                                                        .color(Color32::WHITE),
                                                )
                                                .fill(if both && !m.is_dir {
                                                    accent
                                                } else {
                                                    ui.visuals().widgets.inactive.bg_fill
                                                })
                                                .min_size(vec2(150.0, 26.0)),
                                            )
                                            .clicked()
                                        {
                                            if let Some(idx) = m.entry {
                                                open_diff = Some(idx);
                                            }
                                        }
                                        if let Some(from_left) = can_copy {
                                            let label = if from_left {
                                                "Copiar a la derecha"
                                            } else {
                                                "Copiar a la izquierda"
                                            };
                                            if ui.button(label).clicked() {
                                                copy = Some(from_left);
                                            }
                                        }
                                    });
                                });
                            });
                    });
                });

                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("↑↓ navegar · Enter abre diferencias · Esc cierra")
                            .weak()
                            .size(10.0),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(!shown.is_empty(), egui::Button::new("Ir al elemento"))
                            .clicked()
                        {
                            accept = Some(p.matches[p.sel].clone());
                        }
                        if ui.button("Cancelar").clicked() {
                            close = true;
                        }
                    });
                });
            });

        let closing = close || accept.is_some() || open_diff.is_some() || copy.is_some();
        if closing || !open {
            self.search_prompt = None;
        } else {
            self.search_prompt = Some(p);
        }
        if let Some(idx) = open_diff {
            let ctx = ctx.clone();
            self.open_entry_tab(idx, &ctx);
            return;
        }
        if let Some(from_left) = copy {
            if let Some(idx) = current_match.as_ref().and_then(|m| m.entry) {
                self.selected.clear();
                self.selected.insert(idx);
                self.last_clicked = Some(idx);
                self.request_copy(from_left, false);
            }
            return;
        }
        if let Some(m) = accept {
            self.focus_on_match(&m);
        }
    }

    fn focus_on_match(&mut self, m: &SearchMatch) {
        if let Some(idx) = m.entry {
            if let Some(e) = self.entries.get(idx) {
                // Quita el plegado de los ancestros y relaja filtros si hacía falta.
                let rel = e.rel.clone();
                self.collapsed.retain(|p| !rel.starts_with(p));
                if !side_matches(e, self.diff_side) {
                    self.diff_side = DiffSide::Both;
                }
                if self.only_diff && !e.has_diff {
                    self.only_diff = false;
                }
                self.tree_l.hide_gitignored = false;
                self.tree_r.hide_gitignored = false;
            }
            self.selected.clear();
            self.selected.insert(idx);
            self.last_clicked = Some(idx);
            self.scroll_to_entry = Some(idx);
            self.tree_mode = false;
        } else {
            // El árbol debe poder mostrar el resultado aunque hubiera un filtro
            // local o estuviera oculto por .gitignore.
            self.tree_filter.clear();
            self.tree_l.hide_gitignored = false;
            self.tree_r.hide_gitignored = false;
            self.tree_selected.clear();
            self.tree_selected.insert(m.rel.clone());
            for (left, tree) in [(true, &mut self.tree_l), (false, &mut self.tree_r)] {
                if (left && m.left) || (!left && m.right) {
                    let mut parent = m.rel.parent();
                    while let Some(p) = parent {
                        if p.as_os_str().is_empty() {
                            break;
                        }
                        tree.expanded.insert(p.to_path_buf());
                        parent = p.parent();
                    }
                    tree.scroll_to = Some(m.rel.clone());
                }
            }
        }
        self.msg = format!("Encontrado: {}", m.rel.display());
    }

    fn folders_view(&mut self, ui: &mut Ui) {
        #[cfg(test)]
        {
            self.dbg.rows.clear();
            self.dbg.toolbar_delete = None;
            self.dbg.context_delete = None;
            self.dbg.search_button = None;
        }
        // Sin comparación todavía, o el usuario acaba de elegir/listar una
        // carpeta (modo árbol): se muestra el listado de cada lado.
        if self.entries.is_empty() || self.tree_mode {
            self.tree_panes(ui);
            return;
        }

        let remote_l = self
            .spec_l
            .as_ref()
            .filter(|s| s.is_remote())
            .map(|s| s.describe());
        let remote_r = self
            .spec_r
            .as_ref()
            .filter(|s| s.is_remote())
            .map(|s| s.describe());
        let can_l = self.spec_l.as_ref().is_some_and(|s| s.writable());
        let can_r = self.spec_r.as_ref().is_some_and(|s| s.writable());
        // Cabeceras por panel: lado, protocolo, ruta, cambios y recuento,
        // con el .gitignore de cada lado, como en la propuesta minimalista.
        let info_l = self.tree_pane_info(true);
        let info_r = self.tree_pane_info(false);
        let n_l = self.entries.iter().filter(|e| e.left.is_some()).count();
        let n_r = self.entries.iter().filter(|e| e.right.is_some()).count();
        ui.columns(2, |c| {
            for idx in 0..2 {
                let col = &mut c[idx];
                let left = idx == 0;
                let info = if left { &info_l } else { &info_r };
                let n = if left { n_l } else { n_r };
                let dk = col.visuals().dark_mode;
                let tag = match info.protocol {
                    "LOCAL" => status_text(Status::RightOnly, dk),
                    "SFTP" => status_text(Status::LeftOnly, dk),
                    "GIT" => status_text(Status::MetaOnly, dk),
                    _ => status_text(Status::Different, dk),
                };
                Frame::none()
                    .fill(col.visuals().widgets.noninteractive.bg_fill)
                    .rounding(0.0)
                    .inner_margin(Margin::symmetric(8.0, 4.0))
                    .show(col, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(if left { "IZQ" } else { "DER" })
                                    .strong()
                                    .size(9.5)
                                    .color(ui.visuals().weak_text_color()),
                            );
                            ui.label(RichText::new(info.protocol).strong().size(9.0).color(tag));
                            ui.add(
                                egui::Label::new(RichText::new(&info.path).size(11.0).weak())
                                    .truncate(),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let t = if left {
                                        &mut self.tree_l
                                    } else {
                                        &mut self.tree_r
                                    };
                                    if t.gitignore.is_some() {
                                        ui.checkbox(&mut t.hide_gitignored, ".gitignore")
                                            .on_hover_text(
                                                "Oculta lo que el .gitignore de este lado ignora",
                                            );
                                    }
                                    ui.label(RichText::new(format!("{n} elem.")).weak().size(10.5));
                                    if info.dirty > 0 {
                                        ui.label(
                                            RichText::new(format!("{} cambios", info.dirty))
                                                .color(warn_color(ui.visuals().dark_mode))
                                                .size(10.5),
                                        );
                                    }
                                },
                            );
                        });
                    });
            }
        });
        ui.add_space(2.0);
        if self.git_l.is_some() || self.git_r.is_some() || remote_l.is_some() || remote_r.is_some()
        {
            let mut clicked: Option<(bool, String)> = None;
            ui.columns(2, |c| {
                if let Some(b) = git_card(&mut c[0], "git_izq", &self.git_l, remote_l.as_deref()) {
                    clicked = Some((true, b));
                }
                if let Some(b) = git_card(&mut c[1], "git_der", &self.git_r, remote_r.as_deref()) {
                    clicked = Some((false, b));
                }
            });
            if let Some((left, b)) = clicked {
                if !self.busy() {
                    self.on_branch_click(left, b);
                }
            }
        }

        // Resumen: un solo recorrido para todos los contadores.
        let dark = ui.visuals().dark_mode;
        let (mut n_same, mut n_diff, mut n_meta, mut n_eol, mut n_left, mut n_right) =
            (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
        for e in &self.entries {
            if e.is_dir || !side_matches(e, self.diff_side) {
                continue;
            }
            match e.status {
                Status::Same => n_same += 1,
                Status::Different => n_diff += 1,
                Status::MetaOnly => n_meta += 1,
                Status::EolOnly => n_eol += 1,
                Status::LeftOnly => n_left += 1,
                Status::RightOnly => n_right += 1,
            }
        }
        ui.horizontal(|ui| {
            chip(ui, &format!("{n_same} iguales"), ui.visuals().widgets.inactive.bg_fill, ui.visuals().text_color());
            chip(ui, &format!("{n_diff} diferentes"), status_color(Status::Different, dark), status_text(Status::Different, dark))
                .on_hover_text("El contenido es distinto");
            if n_meta > 0 {
                chip(ui, &format!("{n_meta} solo metadatos"), status_color(Status::MetaOnly, dark), status_text(Status::MetaOnly, dark))
                    .on_hover_text("Contenido idéntico; difieren la fecha de modificación o los permisos");
            }
            if n_eol > 0 {
                chip(ui, &format!("{n_eol} solo saltos de línea"), status_color(Status::EolOnly, dark), status_text(Status::EolOnly, dark))
                    .on_hover_text("El texto es igual; difieren los saltos de línea (LF, CRLF…)");
            }
            chip(ui, &format!("{n_left} solo a la izquierda"), status_color(Status::LeftOnly, dark), status_text(Status::LeftOnly, dark));
            chip(ui, &format!("{n_right} solo a la derecha"), status_color(Status::RightOnly, dark), status_text(Status::RightOnly, dark));
            ui.label(RichText::new("Clic: seleccionar · Ctrl+clic: varios · Mayús+clic: rango · Doble clic: diferencias · Clic derecho: copiar · Supr: borrar").weak().size(12.0));
        });
        ui.add_space(2.0);

        let busy = self.busy();
        let (
            mut want_copy,
            mut sel_diffs,
            mut sel_all,
            mut clear_sel,
            mut want_undo,
            mut want_search,
        ) = (None::<bool>, None::<DiffSide>, false, false, false, false);
        // Atajos de la vista de carpetas (la pestaña de archivos usa Ctrl+S para guardar).
        let no_text_focus = !ui.ctx().wants_keyboard_input();
        if no_text_focus && !busy && self.search_prompt.is_none() {
            let key_side = ui.input(|i| {
                if !i.modifiers.command || !i.key_pressed(egui::Key::D) {
                    return None;
                }
                if i.modifiers.shift {
                    Some(DiffSide::Left)
                } else if i.modifiers.alt {
                    Some(DiffSide::Right)
                } else {
                    Some(DiffSide::Both)
                }
            });
            if sel_diffs.is_none() {
                sel_diffs = key_side;
            }
            if ui.input(|i| i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::S))
            {
                self.open_sync();
            }
            if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::F)) {
                want_search = true;
            }
        }
        let mut want_delete: Option<Option<bool>> = None;
        let (mut expand_all, mut collapse_all) = (false, false);
        let mut root_manage: Option<(bool, ManageAct)> = None;
        let undo_tip = self
            .journal
            .last()
            .map(|r| {
                format!(
                    "Restaura «{}» ({}) a como estaba antes de guardar a las {}",
                    r.file.rel.display(),
                    if r.left { "izquierda" } else { "derecha" },
                    r.when
                )
            })
            .unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{} seleccionados", self.selected.len()));
            let any = !self.selected.is_empty() && !busy;
            if icon_button(ui, Icon::ArrowR, "Copiar selección", any)
                .on_hover_text("Copia lo seleccionado (archivos o carpetas) de izquierda a derecha")
                .clicked()
            {
                want_copy = Some(true);
            }
            if icon_button(ui, Icon::ArrowL, "Copiar selección", any)
                .on_hover_text("Copia lo seleccionado (archivos o carpetas) de derecha a izquierda")
                .clicked()
            {
                want_copy = Some(false);
            }
            let del_btn = ui
                .add_enabled(any && (can_l || can_r), egui::Button::new("Borrar selección…"))
                .on_hover_text("Borra de un lado o de ambos los archivos y carpetas seleccionados");
            #[cfg(test)]
            {
                self.dbg.toolbar_delete = Some(del_btn.rect);
            }
            if del_btn.clicked() {
                want_delete = Some(None);
            }
            ui.menu_button("Nuevo", |ui| {
                if ui.add_enabled(can_l, egui::Button::new("Carpeta en la izquierda…")).clicked() {
                    root_manage = Some((true, ManageAct::NewDir));
                    ui.close_menu();
                }
                if ui.add_enabled(can_r, egui::Button::new("Carpeta en la derecha…")).clicked() {
                    root_manage = Some((false, ManageAct::NewDir));
                    ui.close_menu();
                }
                ui.separator();
                if ui.add_enabled(can_l, egui::Button::new("Archivo en la izquierda…")).clicked() {
                    root_manage = Some((true, ManageAct::NewFile));
                    ui.close_menu();
                }
                if ui.add_enabled(can_r, egui::Button::new("Archivo en la derecha…")).clicked() {
                    root_manage = Some((false, ManageAct::NewFile));
                    ui.close_menu();
                }
            })
            .response
            .on_hover_text("Crea una carpeta o un archivo en la raíz de un lado");
            let current_side = self.diff_side;
            ui.menu_button("Seleccionar diferencias", |ui| {
                if ui
                    .selectable_label(current_side == DiffSide::Both, "Ambos lados")
                    .on_hover_text("Comportamiento habitual: se muestran y seleccionan todas las diferencias (Ctrl+D)")
                    .clicked()
                {
                    sel_diffs = Some(DiffSide::Both);
                    ui.close_menu();
                }
                if ui
                    .selectable_label(current_side == DiffSide::Left, "Diferencias del lado izquierdo")
                    .on_hover_text("En el panel derecho solo se muestran las carpetas y archivos que también existen en el izquierdo (Ctrl+Mayús+D)")
                    .clicked()
                {
                    sel_diffs = Some(DiffSide::Left);
                    ui.close_menu();
                }
                if ui
                    .selectable_label(current_side == DiffSide::Right, "Diferencias del lado derecho")
                    .on_hover_text("En el panel izquierdo solo se muestran las carpetas y archivos que también existen en el derecho (Ctrl+Alt+D)")
                    .clicked()
                {
                    sel_diffs = Some(DiffSide::Right);
                    ui.close_menu();
                }
            })
            .response
            .on_hover_text("Elige qué panel se usa como referencia para ocultar lo que no coincide (Ctrl+D)");
            if ui
                .button("Seleccionar todo")
                .on_hover_text("Selecciona todas las filas visibles (también Ctrl+A)")
                .clicked()
            {
                sel_all = true;
            }
            if ui.button("Limpiar").clicked() {
                clear_sel = true;
            }
            let search_btn = ui
                .button("Buscar…")
                .on_hover_text("Busca carpetas y archivos en ambos paneles (Ctrl+F)");
            #[cfg(test)]
            {
                self.dbg.search_button = Some(search_btn.rect);
            }
            if search_btn.clicked() {
                want_search = true;
            }
            ui.separator();
            if ui.button("Expandir todo").clicked() {
                expand_all = true;
            }
            if ui.button("Contraer todo").clicked() {
                collapse_all = true;
            }
            ui.separator();
            if ui
                .add_enabled(
                    !busy && !self.journal.is_empty(),
                    egui::Button::new(format!("Deshacer guardado ({})", self.journal.len())),
                )
                .on_hover_text(undo_tip)
                .clicked()
            {
                want_undo = true;
            }
        });
        if want_search {
            self.search_prompt = Some(SearchPrompt::new());
        }
        // Tecla Supr: borrar la selección (si no se está escribiendo en un campo).
        if !busy
            && !self.selected.is_empty()
            && (can_l || can_r)
            && !ui.ctx().wants_keyboard_input()
            && ui.input(|i| i.key_pressed(egui::Key::Delete))
        {
            want_delete = Some(None);
        }
        if let Some((left, act)) = root_manage {
            self.manage_prompt = Some(ManagePrompt {
                left,
                act,
                rel: PathBuf::new(),
                name: String::new(),
                is_dir: act == ManageAct::NewDir,
                error: None,
                focus: true,
            });
        }
        if let Some(side) = sel_diffs {
            self.diff_side = side;
            self.selected = {
                let gi_l = self.tree_l.gitignore.as_ref();
                let gi_r = self.tree_r.gitignore.as_ref();
                let hide_l = self.tree_l.hide_gitignored;
                let hide_r = self.tree_r.hide_gitignored;
                diff_indices(&self.entries, side, |e| {
                    crate::treeview::hidden_by_gitignore(e, gi_l, hide_l, gi_r, hide_r)
                })
            };
            // El árbol de carpetas cargadas se recalcula para mostrar la selección.
            self.refresh_tree_for_selection();
            self.last_clicked = None;
        }
        if clear_sel {
            self.selected.clear();
            self.last_clicked = None;
        }
        if expand_all {
            self.collapsed.clear();
        }
        if collapse_all {
            self.collapsed = self
                .entries
                .iter()
                .filter(|e| e.is_dir)
                .map(|e| e.rel.clone())
                .collect();
        }
        if let Some(from_left) = want_copy {
            self.request_copy(from_left, false);
        }
        if want_undo && !self.journal.is_empty() {
            let ctx = ui.ctx().clone();
            let last = self.journal.len() - 1;
            self.undo_save(last, &ctx);
        }
        ui.add_space(2.0);

        // Filas visibles: se ocultan las de carpetas contraídas y, con el filtro, las iguales.
        // El conjunto de «Solo contenido» se cachea mientras no cambien las filas.
        let content_visible: Option<&HashSet<PathBuf>> = if self.only_diff && self.content_only {
            let v = self.entries_version;
            let stale = !matches!(&self.content_cache, Some((cv, _)) if *cv == v);
            if stale {
                let set = content_diff_paths(&self.entries);
                self.content_cache = Some((v, set));
            }
            self.content_cache.as_ref().map(|(_, set)| set)
        } else {
            None
        };
        let visible: Vec<usize> = {
            let gi_l = self.tree_l.gitignore.as_ref();
            let gi_r = self.tree_r.gitignore.as_ref();
            let hide_gi_l = self.tree_l.hide_gitignored;
            let hide_gi_r = self.tree_r.hide_gitignored;
            let mut v = Vec::new();
            let mut hide_below: Option<usize> = None;
            for (i, e) in self.entries.iter().enumerate() {
                if let Some(d) = hide_below {
                    if e.depth > d {
                        continue;
                    }
                    hide_below = None;
                }
                if crate::treeview::hidden_by_gitignore(e, gi_l, hide_gi_l, gi_r, hide_gi_r) {
                    continue;
                }
                // Filtro por panel de referencia: se ocultan las entradas que no
                // existen en el lado elegido (y todo su subárbol).
                if !side_matches(e, self.diff_side) {
                    if e.is_dir {
                        hide_below = Some(e.depth);
                    }
                    continue;
                }
                if self.only_diff {
                    let keep = if self.content_only {
                        content_visible.is_some_and(|set| set.contains(&e.rel))
                    } else {
                        e.has_diff
                    };
                    if !keep {
                        continue;
                    }
                }
                v.push(i);
                if e.is_dir && self.collapsed.contains(&e.rel) {
                    hide_below = Some(e.depth);
                }
            }
            v
        };
        // Seleccionar todo (botón o Ctrl+A): todas las filas visibles.
        let ctrl_a = !busy
            && !ui.ctx().wants_keyboard_input()
            && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::A));
        if sel_all || ctrl_a {
            self.selected = visible.iter().copied().collect();
            self.last_clicked = visible.last().copied();
        }
        let (mut open, mut click, mut rclick, mut menu_act, mut menu_manage) = (
            None,
            None::<(usize, bool, bool)>,
            None,
            None::<(usize, MenuAct)>,
            None::<(usize, bool, ManageAct)>,
        );
        let mut open_sync = false;
        let mut toggle: Option<PathBuf> = None;
        let fg = ui.visuals().text_color();
        let dim = ui.visuals().weak_text_color();
        let acc = accent(dark);
        let font = self.tree_font();
        let row_h = (27.0 + (font.size - 13.0) * 1.9).max(24.0);

        let scroll_offset = self.scroll_to_entry.as_ref().and_then(|idx| {
            visible
                .iter()
                .position(|&v| v == *idx)
                .map(|row| (row as f32 * row_h - ui.available_height() / 2.0).max(0.0))
        });
        if scroll_offset.is_some() {
            self.scroll_to_entry = None;
        }

        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut area = egui::ScrollArea::vertical()
                .id_salt("tabla_carpetas")
                .auto_shrink([false, false]);
            if let Some(off) = scroll_offset {
                area = area.vertical_scroll_offset(off);
            }
            area.show_rows(ui, row_h, visible.len(), |ui, range| {
                let row_w = ui.available_width();
                let can_l = self.spec_l.as_ref().is_some_and(|s| s.writable());
                let can_r = self.spec_r.as_ref().is_some_and(|s| s.writable());
                for &i in &visible[range] {
                    let e = &self.entries[i];
                    // Reserva la fila para avanzar el cursor (layout) sin capturar
                    // clics: las interacciones reales se hacen por lado más abajo.
                    let (full_rect, _) = ui.allocate_exact_size(vec2(row_w, row_h), Sense::hover());
                    #[cfg(test)]
                    self.dbg.rows.push(full_rect);
                    let p = ui.painter().clone();
                    // Sin tinte de fila: el estado se lee en el nombre y en el glifo central.
                    // Carpeta que contiene diferencias (aunque ella misma exista en ambos lados).
                    let folder_diff = e.is_dir && e.has_diff && e.status == Status::Same;
                    if ui.rect_contains_pointer(full_rect) {
                        p.rect_filled(
                            full_rect,
                            0.0,
                            Color32::from_rgba_unmultiplied(
                                128,
                                128,
                                128,
                                if dark { 22 } else { 30 },
                            ),
                        );
                    }
                    if self.selected.contains(&i) {
                        p.rect_filled(
                            full_rect,
                            0.0,
                            Color32::from_rgba_unmultiplied(
                                96,
                                140,
                                214,
                                if dark { 52 } else { 56 },
                            ),
                        );
                        p.rect_filled(
                            Rect::from_min_size(full_rect.min, vec2(2.0, row_h)),
                            0.0,
                            acc,
                        );
                    }

                    let mid = 40.0;
                    let half = (full_rect.width() - mid) / 2.0;
                    let lr = Rect::from_min_size(full_rect.min, vec2(half, row_h));
                    let rr = Rect::from_min_size(
                        pos2(full_rect.min.x + half + mid, full_rect.min.y),
                        vec2(half, row_h),
                    );
                    let text_col = if folder_diff {
                        status_text(Status::Different, dark)
                    } else if e.status == Status::Same {
                        dim
                    } else {
                        status_text(e.status, dark)
                    };
                    let name = e
                        .rel
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();

                    let open_dir = !self.collapsed.contains(&e.rel);
                    for (side, meta, git) in [
                        (lr, e.left.as_ref(), self.git_l.as_ref()),
                        (rr, e.right.as_ref(), self.git_r.as_ref()),
                    ] {
                        let Some(m) = meta else { continue };
                        let dirty = git.is_some_and(|g| g.dirty.contains(&e.rel));
                        paint_side(
                            &p,
                            side,
                            &name,
                            e.depth,
                            e.is_dir,
                            open_dir,
                            m,
                            dirty,
                            e.is_dir && e.has_diff,
                            fg,
                            dim,
                            &font,
                            text_col,
                            false,
                        );
                        if e.is_dir {
                            let x = side.left() + 7.0 + e.depth as f32 * 16.0;
                            let y = side.center().y;
                            let st = Stroke::new(
                                1.4_f32,
                                if e.has_diff {
                                    status_text(Status::Different, dark)
                                } else {
                                    dim
                                },
                            );
                            if open_dir {
                                p.line_segment([pos2(x - 3.5, y - 1.5), pos2(x, y + 2.0)], st);
                                p.line_segment([pos2(x, y + 2.0), pos2(x + 3.5, y - 1.5)], st);
                            } else {
                                p.line_segment([pos2(x - 1.5, y - 3.5), pos2(x + 2.0, y)], st);
                                p.line_segment([pos2(x + 2.0, y), pos2(x - 1.5, y + 3.5)], st);
                            }
                        }
                    }
                    let glyph = status_glyph(e.status, folder_diff);
                    // El glifo central usa exactamente el mismo color que el nombre.
                    paint_icon(
                        &p,
                        Rect::from_center_size(full_rect.center(), vec2(12.0, 12.0)),
                        glyph,
                        text_col,
                    );

                    // ¿El clic fue sobre el triángulo de una carpeta?
                    let on_tri = |side: Rect| -> bool {
                        let c = pos2(
                            side.left() + 13.0 + e.depth as f32 * 16.0,
                            full_rect.center().y,
                        );
                        ui.input(|inp| inp.pointer.interact_pos())
                            .is_some_and(|pp| {
                                Rect::from_center_size(c, vec2(26.0, row_h)).contains(pp)
                            })
                    };

                    // Interacciones separadas por lado; id único por fila y lado.
                    let resp_l = ui.interact(
                        lr,
                        ui.id().with(("fila_lado", i, "L")),
                        Sense::click_and_drag(),
                    );
                    let resp_r = ui.interact(
                        rr,
                        ui.id().with(("fila_lado", i, "R")),
                        Sense::click_and_drag(),
                    );

                    if resp_l.clicked() {
                        if e.is_dir && on_tri(lr) {
                            toggle = Some(e.rel.clone());
                        } else {
                            click = Some((
                                i,
                                ui.input(|inp| inp.modifiers.command),
                                ui.input(|inp| inp.modifiers.shift),
                            ));
                        }
                    }
                    if resp_r.clicked() {
                        if e.is_dir && on_tri(rr) {
                            toggle = Some(e.rel.clone());
                        } else {
                            click = Some((
                                i,
                                ui.input(|inp| inp.modifiers.command),
                                ui.input(|inp| inp.modifiers.shift),
                            ));
                        }
                    }
                    if resp_l.secondary_clicked() || resp_r.secondary_clicked() {
                        rclick = Some(i);
                    }
                    if resp_l.double_clicked() || resp_r.double_clicked() {
                        if e.is_dir {
                            toggle = Some(e.rel.clone());
                        } else {
                            open = Some(i);
                        }
                    }

                    // Menú contextual: uno por lado (exclusivo del lado clicado)
                    resp_l.context_menu(|ui| {
                        if menu_icon_item(ui, Icon::ArrowR, "Copiar a la derecha", e.left.is_some())
                            .clicked()
                        {
                            menu_act = Some((i, MenuAct::ToRight));
                            ui.close_menu();
                        }
                        if !e.is_dir
                            && ui
                                .add_enabled(
                                    e.left.is_some() && e.right.is_some(),
                                    egui::Button::new("Ver diferencias"),
                                )
                                .clicked()
                        {
                            menu_act = Some((i, MenuAct::Diff));
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(can_l, egui::Button::new("Nueva carpeta…"))
                            .clicked()
                        {
                            menu_manage = Some((i, true, ManageAct::NewDir));
                            ui.close_menu();
                        }
                        if ui
                            .add_enabled(can_l, egui::Button::new("Nuevo archivo…"))
                            .clicked()
                        {
                            menu_manage = Some((i, true, ManageAct::NewFile));
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(can_l && e.left.is_some(), egui::Button::new("Renombrar…"))
                            .clicked()
                        {
                            menu_manage = Some((i, true, ManageAct::Rename));
                            ui.close_menu();
                        }
                        let multi = self.selected.len() > 1;
                        if multi {
                            let sel_btn = ui.add_enabled(
                                can_l,
                                egui::Button::new(format!(
                                    "Borrar selección… ({} elementos)",
                                    self.selected.len()
                                )),
                            );
                            #[cfg(test)]
                            {
                                self.dbg.context_delete = Some(sel_btn.rect);
                            }
                            if sel_btn.clicked() {
                                want_delete = Some(Some(true));
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(
                                    can_l && e.left.is_some(),
                                    egui::Button::new("Borrar solo este…"),
                                )
                                .clicked()
                            {
                                menu_manage = Some((i, true, ManageAct::Delete));
                                ui.close_menu();
                            }
                        } else if ui
                            .add_enabled(can_l && e.left.is_some(), egui::Button::new("Borrar…"))
                            .clicked()
                        {
                            menu_manage = Some((i, true, ManageAct::Delete));
                            ui.close_menu();
                        }
                        ui.separator();
                        if menu_icon_item(ui, Icon::Info, "Propiedades…", true).clicked() {
                            self.properties =
                                Some(PropertiesDialog::new(true, e, &self.spec_l, &self.entries));
                            ui.close_menu();
                        }
                        ui.separator();
                        if menu_icon_item(
                            ui,
                            Icon::Sync,
                            "Sincronización…",
                            self.spec_l.is_some() && self.spec_r.is_some(),
                        )
                        .clicked()
                        {
                            open_sync = true;
                            ui.close_menu();
                        }
                    });
                    resp_r.context_menu(|ui| {
                        if menu_icon_item(
                            ui,
                            Icon::ArrowL,
                            "Copiar a la izquierda",
                            e.right.is_some(),
                        )
                        .clicked()
                        {
                            menu_act = Some((i, MenuAct::ToLeft));
                            ui.close_menu();
                        }
                        if !e.is_dir
                            && ui
                                .add_enabled(
                                    e.left.is_some() && e.right.is_some(),
                                    egui::Button::new("Ver diferencias"),
                                )
                                .clicked()
                        {
                            menu_act = Some((i, MenuAct::Diff));
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(can_r, egui::Button::new("Nueva carpeta…"))
                            .clicked()
                        {
                            menu_manage = Some((i, false, ManageAct::NewDir));
                            ui.close_menu();
                        }
                        if ui
                            .add_enabled(can_r, egui::Button::new("Nuevo archivo…"))
                            .clicked()
                        {
                            menu_manage = Some((i, false, ManageAct::NewFile));
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(
                                can_r && e.right.is_some(),
                                egui::Button::new("Renombrar…"),
                            )
                            .clicked()
                        {
                            menu_manage = Some((i, false, ManageAct::Rename));
                            ui.close_menu();
                        }
                        let multi = self.selected.len() > 1;
                        if multi {
                            let sel_btn = ui.add_enabled(
                                can_r,
                                egui::Button::new(format!(
                                    "Borrar selección… ({} elementos)",
                                    self.selected.len()
                                )),
                            );
                            #[cfg(test)]
                            {
                                self.dbg.context_delete = Some(sel_btn.rect);
                            }
                            if sel_btn.clicked() {
                                want_delete = Some(Some(false));
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(
                                    can_r && e.right.is_some(),
                                    egui::Button::new("Borrar solo este…"),
                                )
                                .clicked()
                            {
                                menu_manage = Some((i, false, ManageAct::Delete));
                                ui.close_menu();
                            }
                        } else if ui
                            .add_enabled(can_r && e.right.is_some(), egui::Button::new("Borrar…"))
                            .clicked()
                        {
                            menu_manage = Some((i, false, ManageAct::Delete));
                            ui.close_menu();
                        }
                        ui.separator();
                        if menu_icon_item(ui, Icon::Info, "Propiedades…", true).clicked() {
                            self.properties =
                                Some(PropertiesDialog::new(false, e, &self.spec_r, &self.entries));
                            ui.close_menu();
                        }
                        ui.separator();
                        if menu_icon_item(
                            ui,
                            Icon::Sync,
                            "Sincronización…",
                            self.spec_l.is_some() && self.spec_r.is_some(),
                        )
                        .clicked()
                        {
                            open_sync = true;
                            ui.close_menu();
                        }
                    });
                }
            });
        });
        if open_sync {
            self.open_sync();
        }
        if let Some(rel) = toggle {
            if !self.collapsed.remove(&rel) {
                self.collapsed.insert(rel);
            }
        }
        if let Some((i, multi, shift)) = click {
            if shift {
                let anchor = self.last_clicked.unwrap_or(i);
                let (a, b) = (anchor.min(i), anchor.max(i));
                self.selected.clear();
                self.selected.extend(a..=b);
            } else if multi {
                if !self.selected.remove(&i) {
                    self.selected.insert(i);
                }
            } else {
                self.selected.clear();
                self.selected.insert(i);
            }
            self.last_clicked = Some(i);
        }
        if let Some(i) = rclick {
            if !self.selected.contains(&i) {
                self.selected.clear();
                self.selected.insert(i);
            }
            self.last_clicked = Some(i);
        }
        if let Some((i, act)) = menu_act {
            match act {
                MenuAct::ToRight => self.request_copy(true, false),
                MenuAct::ToLeft => self.request_copy(false, false),
                MenuAct::Diff => open = Some(i),
            }
        }
        if let Some((i, left, act)) = menu_manage {
            if let Some(e) = self.entries.get(i) {
                let (rel, is_dir, name) = match act {
                    ManageAct::NewDir | ManageAct::NewFile => {
                        // Crear en el lado elegido de forma independiente: si la
                        // carpeta/archivo de esta fila no existe ahí, se usa el
                        // ancestro existente más cercano (nunca se crean carpetas
                        // ajenas para igualar la línea).
                        (
                            manage_parent(&self.entries, e, left),
                            act == ManageAct::NewDir,
                            String::new(),
                        )
                    }
                    ManageAct::Rename => (
                        e.rel.clone(),
                        e.is_dir,
                        e.rel
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default(),
                    ),
                    ManageAct::Delete => (e.rel.clone(), e.is_dir, String::new()),
                };
                self.manage_prompt = Some(ManagePrompt {
                    left,
                    act,
                    rel,
                    name,
                    is_dir,
                    error: None,
                    focus: true,
                });
            }
        }
        // El borrado lanzado desde un menú contextual se procesa después de
        // dibujar las filas (el menú se crea durante ese dibujo).
        if let Some(side) = want_delete {
            if let Some(p) =
                DeletePrompt::from_selection(&self.entries, &self.selected, can_l, can_r, side)
            {
                self.delete_prompt = Some(p);
            }
        }
        if let Some(i) = open {
            let ctx = ui.ctx().clone();
            self.open_entry_tab(i, &ctx);
        }
    }
}

// ───────────────────────────── Widgets auxiliares ─────────────────────────────

/// Panel de un lado. Devuelve eventos para listar, navegar, etc.
fn source_panel(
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

/// Lo que el usuario pidió en el panel de un lado.
#[derive(Default)]
struct SideEvent {
    /// Listar el contenido de la carpeta.
    list: bool,
    /// Abrir el explorador de carpetas del sitio remoto.
    browse: bool,
    /// Cargar el sitio guardado con ese número (deprecated, se usa browse).
    site: Option<usize>,
    /// Abrir el diálogo de carpeta local ("Este equipo").
    local_folder: bool,
}

/// Texto corto de un origen guardado (sin contraseña) para mostrarlo en pantalla.
fn describe_profile(p: &Profile, branch: &Option<String>) -> String {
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

fn chip(ui: &mut Ui, text: &str, fill: Color32, fg: Color32) -> egui::Response {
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
fn diff_indices(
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
fn ancestors_of(entries: &[Entry], selected: &BTreeSet<usize>) -> HashSet<PathBuf> {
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
fn git_card(ui: &mut Ui, id: &str, info: &Option<GitInfo>, remote: Option<&str>) -> Option<String> {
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
fn paint_side(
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

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.activate_pending_fonts();
        self.poll(ctx);
        self.db_ui.poll(ctx);
        self.poll_trees();
        self.poll_tabs(ctx);
        self.poll_external_changes(ctx);
        self.updates.poll();
        if ctx.input(|i| i.key_pressed(egui::Key::F5)) {
            self.refresh(ctx);
        }
        egui::TopBottomPanel::top("menu").show(ctx, |ui| self.menu_bar(ui));
        egui::TopBottomPanel::top("top").show(ctx, |ui| self.top_bar(ui));
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            let text = if self.copying {
                let verb = match self.op_kind {
                    OpKind::Save => "Guardando",
                    OpKind::Undo => "Restaurando",
                    OpKind::Copy => "Copiando",
                    OpKind::Manage => "Modificando",
                };
                format!(
                    "{verb} {}/{}…",
                    self.progress.load(Ordering::Relaxed),
                    self.total
                )
            } else {
                self.msg.clone()
            };
            let prompt = self.host_key_prompt.clone();
            let mut update_key = false;
            let mut discard = false;
            ui.horizontal(|ui| {
                if let Some((host, _port)) = &prompt {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Descartar").clicked() {
                            discard = true;
                        }
                        if ui
                            .button(format!("Actualizar clave de «{host}» y reintentar"))
                            .clicked()
                        {
                            update_key = true;
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(text).weak().size(12.0)).truncate(),
                            );
                        });
                    });
                } else {
                    ui.add(egui::Label::new(RichText::new(text).weak().size(12.0)).truncate());
                }
            });
            if discard {
                self.host_key_prompt = None;
            }
            if update_key {
                if let Some((host, port)) = prompt {
                    match remote::forget_host_key(&host, port) {
                        Ok(()) => {
                            self.host_key_prompt = None;
                            self.msg = "Clave del host actualizada. Reintentando…".into();
                            self.retry_pending(ctx);
                        }
                        Err(error) => {
                            self.host_key_prompt = None;
                            self.msg = format!("No se pudo actualizar la clave del host: {error}");
                        }
                    }
                }
            }
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.db_compare_open {
                self.db_compare_view(ui);
            } else if self.active == 0 {
                self.folders_view(ui);
            } else if self.active <= self.tabs.len() {
                let idx = self.active;
                self.file_view(ui, idx);
            } else {
                self.active = 0;
            }
        });
        self.branch_window(ctx);
        self.session_save_window(ctx);
        self.copy_window(ctx);
        self.manage_window(ctx);
        self.delete_window(ctx);
        self.remote_browse_window(ctx);
        self.properties_window(ctx);
        self.sync_window(ctx);
        self.search_window(ctx);
        self.poll_sync_dryrun();
        self.poll_site_test();
        self.tab_windows(ctx);
        self.help_window(ctx);
        self.preferences_window(ctx);
        self.updates.startup_check(ctx);
        self.db_compare_child_windows(ctx);
        self.db_ui.show_manager(ctx);
        if self.db_ui.take_open_request() {
            self.db_compare_open = true;
        }
        self.site_windows(ctx);
        self.session_windows(ctx);
        self.updates.show(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        content_diff_paths, folder_size, glob_match, join_remote, manage_parent, match_exclusions,
        parent_remote, status_glyph, swapped_status, validate_name, SyncOptions,
    };
    use crate::icons::Icon;
    use crate::scan::{Entry, Meta, Status};
    use std::path::PathBuf;

    #[test]
    fn rutas_del_explorador_remoto() {
        assert_eq!(join_remote("", "var"), "var");
        assert_eq!(join_remote("/", "var"), "/var");
        assert_eq!(join_remote("/var/", "www"), "/var/www");
        assert_eq!(join_remote("/var/www", "html"), "/var/www/html");

        assert_eq!(parent_remote(""), "");
        assert_eq!(parent_remote("/"), "/");
        assert_eq!(parent_remote("/var"), "/");
        assert_eq!(parent_remote("/var/www"), "/var");
        assert_eq!(parent_remote("/var/www/"), "/var");
        assert_eq!(parent_remote("var/www"), "var");
        assert_eq!(parent_remote("var"), "");
    }

    #[test]
    fn intercambiar_lados_voltea_solo_izquierda_derecha() {
        assert_eq!(swapped_status(Status::LeftOnly), Status::RightOnly);
        assert_eq!(swapped_status(Status::RightOnly), Status::LeftOnly);
        // El resto de estados no depende del lado.
        for s in [
            Status::Same,
            Status::Different,
            Status::MetaOnly,
            Status::EolOnly,
        ] {
            assert_eq!(swapped_status(s), s);
        }
    }

    #[test]
    fn carpeta_con_diferencias_muestra_no_igual() {
        // Carpeta misma en ambos lados pero con diferencias dentro -> «≠».
        assert_eq!(status_glyph(Status::Same, true), Icon::Neq);
        // Carpeta realmente igual -> «=».
        assert_eq!(status_glyph(Status::Same, false), Icon::Eq);
        // Un estado distinto conserva su símbolo aunque no sea carpeta con diff.
        assert_eq!(status_glyph(Status::Different, false), Icon::Neq);
        assert_eq!(status_glyph(Status::LeftOnly, true), Icon::TriL);
        assert_eq!(status_glyph(Status::RightOnly, false), Icon::TriR);
    }

    #[test]
    fn valida_nombres_de_archivos_y_carpetas() {
        assert!(validate_name("notas.txt").is_ok());
        assert!(validate_name("  carpeta  ").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name("   ").is_err());
        assert!(validate_name(".").is_err());
        assert!(validate_name("..").is_err());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name("a\\b").is_err());
        assert!(validate_name("a\0b").is_err());
    }

    #[test]
    fn crea_sin_igualar_carpetas_del_otro_lado() {
        let meta = Meta::default();
        let folder_both = Entry {
            rel: PathBuf::from("a"),
            is_dir: true,
            depth: 0,
            left: Some(meta.clone()),
            right: Some(meta.clone()),
            status: Status::Same,
            has_diff: false,
        };
        let folder_right = Entry {
            rel: PathBuf::from("docs"),
            is_dir: true,
            depth: 0,
            left: None,
            right: Some(meta.clone()),
            status: Status::RightOnly,
            has_diff: true,
        };
        let nested_right = Entry {
            rel: PathBuf::from("docs/sub"),
            is_dir: true,
            depth: 1,
            left: None,
            right: Some(meta.clone()),
            status: Status::RightOnly,
            has_diff: true,
        };
        let file_in_right = Entry {
            rel: PathBuf::from("docs/nota.txt"),
            is_dir: false,
            depth: 1,
            left: None,
            right: Some(meta.clone()),
            status: Status::RightOnly,
            has_diff: true,
        };
        let file_in_a = Entry {
            rel: PathBuf::from("a/nota2.txt"),
            is_dir: false,
            depth: 1,
            left: None,
            right: Some(meta.clone()),
            status: Status::RightOnly,
            has_diff: true,
        };
        let file_both = Entry {
            rel: PathBuf::from("a/comun.txt"),
            is_dir: false,
            depth: 1,
            left: Some(meta.clone()),
            right: Some(meta.clone()),
            status: Status::Same,
            has_diff: false,
        };
        let entries = vec![
            folder_both,
            folder_right.clone(),
            nested_right.clone(),
            file_in_right.clone(),
            file_in_a.clone(),
            file_both.clone(),
        ];

        // Carpeta "docs" solo en la derecha: en la izquierda se crea en la raíz;
        // en la derecha se crea dentro de la carpeta.
        assert_eq!(manage_parent(&entries, &folder_right, true), PathBuf::new());
        assert_eq!(
            manage_parent(&entries, &folder_right, false),
            PathBuf::from("docs")
        );

        // Carpeta anidada "docs/sub" solo en la derecha: en la izquierda NO se
        // crea "docs", se usa la raíz (ancestro existente más cercano).
        assert_eq!(manage_parent(&entries, &nested_right, true), PathBuf::new());

        // Archivo "docs/nota.txt" solo en la derecha: en la izquierda NO se crea
        // la carpeta "docs"; se crea en la raíz.
        assert_eq!(
            manage_parent(&entries, &file_in_right, true),
            PathBuf::new()
        );

        // Archivo "a/nota2.txt" solo en la derecha, pero "a" existe en ambos lados:
        // en la izquierda se crea dentro de "a".
        assert_eq!(
            manage_parent(&entries, &file_in_a, true),
            PathBuf::from("a")
        );

        // Archivo presente en ambos lados: se crea junto a él en ambos.
        assert_eq!(
            manage_parent(&entries, &file_both, true),
            PathBuf::from("a")
        );
        assert_eq!(
            manage_parent(&entries, &file_both, false),
            PathBuf::from("a")
        );
    }

    #[test]
    fn patrones_glob_de_exclusion() {
        assert!(glob_match("a.tmp", "*.tmp"));
        assert!(!glob_match("dir/a.tmp", "*.tmp")); // `*` no cruza `/`
        assert!(!glob_match("a.txt", "*.tmp"));
        assert!(glob_match("node_modules/x/y.js", "node_modules/**"));
        assert!(glob_match("a/b/c.log", "**/*.log"));
        assert!(glob_match("x.log", "*.log"));
        assert!(glob_match("file1.txt", "file?.txt"));
        assert!(!glob_match("file10.txt", "file?.txt"));

        let excl = "*.tmp\n# comentario\nnode_modules/**\n";
        assert!(match_exclusions(PathBuf::from("x.tmp").as_path(), excl));
        assert!(match_exclusions(
            PathBuf::from("dir/sub/x.tmp").as_path(),
            excl
        ));
        assert!(match_exclusions(
            PathBuf::from("node_modules/pkg/index.js").as_path(),
            excl
        ));
        assert!(!match_exclusions(
            PathBuf::from("src/main.rs").as_path(),
            excl
        ));
    }

    #[test]
    fn la_comparacion_abre_con_las_carpetas_plegadas() {
        use super::egui;
        use std::sync::mpsc::channel;
        let m = || Some(Meta::default());
        let entries = vec![
            entry("a", true, m(), m(), Status::Same),
            entry("a/x.txt", false, m(), m(), Status::Same),
            entry("b", true, m(), m(), Status::Same),
        ];
        let mut app = super::App::new();
        app.collapse_next = true;
        let (tx, rx) = channel();
        app.rx = Some(rx);
        app.scanning = true;
        tx.send(Ok(super::ScanResult {
            entries,
            git_l: None,
            git_r: None,
        }))
        .unwrap();
        let ctx = egui::Context::default();
        app.poll(&ctx);
        // Las carpetas de la tabla quedan plegadas; los archivos no se pliegan.
        assert!(app.collapsed.contains(&PathBuf::from("a")));
        assert!(app.collapsed.contains(&PathBuf::from("b")));
        assert!(!app.collapsed.contains(&PathBuf::from("a/x.txt")));
    }

    #[test]
    fn boton_buscar_abre_el_modal() {
        use super::egui;
        use egui::Modifiers;
        let m = || Some(Meta::default());
        let mut app = super::App::new();
        app.entries = vec![entry("a.txt", false, m(), m(), Status::Same)];
        let ctx = egui::Context::default();
        ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
        let rect = app.dbg.search_button.expect("no se dibujó el botón Buscar");
        ui_click(&mut app, &ctx, rect.center(), false, false, false);
        assert!(
            app.search_prompt.is_some(),
            "el botón Buscar no abrió el modal"
        );
    }

    #[test]
    fn buscador_de_carpetas_y_archivos() {
        use crate::treeview::TreeRow;
        let m = || Some(Meta::default());
        let entries = vec![
            entry("src/main.rs", false, m(), m(), Status::Same),
            entry("src/lib.rs", false, m(), None, Status::LeftOnly),
            entry("docs/readme.md", false, None, m(), Status::RightOnly),
        ];
        let mut app = super::App::new();
        app.entries = entries;

        let (hits, _) = app.search_matches("main", false, false);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].rel, PathBuf::from("src/main.rs"));
        assert!(hits[0].left && hits[0].right);

        // La búsqueda no distingue mayúsculas y marca el lado de cada fila.
        let (hits, _) = app.search_matches("LIB", false, false);
        assert_eq!(hits[0].rel, PathBuf::from("src/lib.rs"));
        assert!(hits[0].left && !hits[0].right);

        app.focus_on_match(&hits[0]);
        assert_eq!(app.scroll_to_entry, Some(1));
        assert!(app.selected.contains(&1));

        // Sin tabla de comparación se busca en las filas del árbol.
        app.entries.clear();
        app.tree_l.rows.push(TreeRow {
            rel: PathBuf::from("docs/readme.md"),
            is_dir: false,
            size: 1,
            modified: None,
            depth: 1,
        });
        let (hits, _) = app.search_matches("readme", false, false);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].entry.is_none());
        app.focus_on_match(&hits[0]);
        assert!(app.tree_l.scroll_to.is_some());
        assert!(app.tree_l.expanded.contains(&PathBuf::from("docs")));
    }

    #[test]
    fn atajos_de_seleccion_de_diferencias() {
        use super::egui;
        use egui::{Event, Key, Modifiers};
        let m = || Some(Meta::default());
        let entries = vec![
            entry("a.txt", false, m(), None, Status::LeftOnly),
            entry("b.txt", false, None, m(), Status::RightOnly),
            entry("c.txt", false, m(), m(), Status::Same),
        ];
        let mut app = super::App::new();
        app.entries = entries;
        app.diff_side = super::DiffSide::Right;
        let ctx = egui::Context::default();

        // Ctrl+D: comportamiento normal, ambas diferencias.
        let mods = Modifiers {
            command: true,
            ctrl: true,
            ..Default::default()
        };
        ui_render(
            &mut app,
            &ctx,
            vec![Event::Key {
                key: Key::D,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: mods,
            }],
            mods,
            false,
        );
        assert_eq!(app.diff_side, super::DiffSide::Both);
        assert_eq!(app.selected.len(), 2);

        // Ctrl+Mayús+D: solo se selecciona lo que existe en la izquierda.
        let mods = Modifiers {
            command: true,
            ctrl: true,
            shift: true,
            ..Default::default()
        };
        ui_render(
            &mut app,
            &ctx,
            vec![Event::Key {
                key: Key::D,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: mods,
            }],
            mods,
            false,
        );
        assert_eq!(app.diff_side, super::DiffSide::Left);
        assert_eq!(app.selected.len(), 1);
    }

    #[test]
    fn oculta_entradas_del_panel_opuesto() {
        use super::{side_matches, DiffSide};
        let m = || Some(Meta::default());
        let izq = entry("a.txt", false, m(), None, Status::LeftOnly);
        let der = entry("b.txt", false, None, m(), Status::RightOnly);
        let ambos = entry("c.txt", false, m(), m(), Status::Same);

        assert!(side_matches(&izq, DiffSide::Both));
        assert!(side_matches(&der, DiffSide::Both));
        assert!(side_matches(&ambos, DiffSide::Both));

        // Con referencia izquierda, lo que solo existe a la derecha se oculta.
        assert!(side_matches(&izq, DiffSide::Left));
        assert!(!side_matches(&der, DiffSide::Left));
        assert!(side_matches(&ambos, DiffSide::Left));

        // Y al revés con referencia derecha.
        assert!(!side_matches(&izq, DiffSide::Right));
        assert!(side_matches(&der, DiffSide::Right));
        assert!(side_matches(&ambos, DiffSide::Right));
    }

    #[test]
    fn seleccionar_diferencias_por_lado() {
        use super::{ancestors_of, diff_indices, DiffSide};
        let m = || Some(Meta::default());
        let entries = vec![
            entry("a.txt", false, m(), None, Status::LeftOnly),
            entry("b.txt", false, None, m(), Status::RightOnly),
            entry("c.txt", false, m(), m(), Status::Different),
            entry("d.txt", false, m(), m(), Status::Same),
            entry("src/e.txt", false, m(), None, Status::LeftOnly),
        ];
        let all = |_: &Entry| false;

        assert_eq!(diff_indices(&entries, DiffSide::Both, all).len(), 4);
        assert_eq!(diff_indices(&entries, DiffSide::Left, all).len(), 3);
        assert_eq!(diff_indices(&entries, DiffSide::Right, all).len(), 2);

        // Un archivo oculto por .gitignore no se selecciona en ningún modo.
        let hidden = |e: &Entry| e.rel == PathBuf::from("c.txt");
        assert_eq!(diff_indices(&entries, DiffSide::Both, hidden).len(), 3);

        let anc = ancestors_of(&entries, &diff_indices(&entries, DiffSide::Left, all));
        assert!(anc.contains(&PathBuf::from("src")));
        assert!(!anc.contains(&PathBuf::from("docs")));
    }

    #[test]
    fn refrescar_arbol_tras_seleccionar_diferencias() {
        use std::collections::BTreeSet;
        let m = || Some(Meta::default());
        let entries = vec![
            entry("src", true, m(), m(), Status::Same),
            entry("src/e.txt", false, m(), None, Status::LeftOnly),
            entry("docs", true, m(), m(), Status::Same),
            entry("docs/f.txt", false, None, m(), Status::RightOnly),
        ];
        let mut app = super::App::new();
        app.entries = entries;
        app.selected = BTreeSet::from([1]); // solo src/e.txt
        app.refresh_tree_for_selection();

        assert!(app.collapsed.contains(&PathBuf::from("docs")));
        assert!(!app.collapsed.contains(&PathBuf::from("src")));
        // El árbol se reconstruye solo con el primer nivel.
        assert_eq!(app.tree_l.rows.len(), 2);
        assert_eq!(app.tree_r.rows.len(), 2);
    }

    #[test]
    fn oculta_gitignore_por_lado() {
        let mut b = ignore::gitignore::GitignoreBuilder::new("/repo");
        b.add_line(None, "*.log").unwrap();
        b.add_line(None, "target/").unwrap();
        let gi = b.build().unwrap();
        let meta = || Some(Meta::default());

        let solo_izq_log = entry("a.log", false, meta(), None, Status::LeftOnly);
        let ambos_log = entry("b.log", false, meta(), meta(), Status::Same);
        let normal = entry("c.txt", false, meta(), None, Status::LeftOnly);

        // Sin activar el filtro no se oculta nada.
        assert!(!crate::treeview::hidden_by_gitignore(
            &solo_izq_log,
            Some(&gi),
            false,
            None,
            false
        ));
        // Existe solo en el lado que lo ignora: se oculta.
        assert!(crate::treeview::hidden_by_gitignore(
            &solo_izq_log,
            Some(&gi),
            true,
            None,
            false
        ));
        // Existe en ambos lados: si solo lo ignora uno, sigue visible.
        assert!(!crate::treeview::hidden_by_gitignore(
            &ambos_log,
            Some(&gi),
            true,
            None,
            true
        ));
        // Un archivo no ignorado permanece visible.
        assert!(!crate::treeview::hidden_by_gitignore(
            &normal,
            Some(&gi),
            true,
            None,
            false
        ));
        // El contenido de una carpeta ignorada también se oculta.
        let dentro_de_target = entry("target/debug/x.bin", false, meta(), None, Status::LeftOnly);
        assert!(crate::treeview::hidden_by_gitignore(
            &dentro_de_target,
            Some(&gi),
            true,
            None,
            false
        ));
    }

    fn entry(
        rel: &str,
        is_dir: bool,
        left: Option<Meta>,
        right: Option<Meta>,
        status: Status,
    ) -> Entry {
        Entry {
            rel: PathBuf::from(rel),
            is_dir,
            depth: rel.matches('/').count(),
            left,
            right,
            status,
            has_diff: status != Status::Same,
        }
    }

    fn meta(size: u64) -> Meta {
        Meta {
            size,
            ..Default::default()
        }
    }

    fn plan_for(entries: Vec<Entry>, options: SyncOptions) -> super::SyncPlan {
        use crate::remote::Spec;
        use std::sync::atomic::AtomicBool;
        let cancel = AtomicBool::new(false);
        super::compute_sync_plan(
            entries,
            &options,
            &Spec::Local(PathBuf::from("/l")),
            &Spec::Local(PathBuf::from("/r")),
            &cancel,
        )
        .expect("plan")
    }

    #[test]
    fn plan_izquierda_a_derecha() {
        use super::{SyncAction, SyncMode, SyncOptions};
        let entries = vec![
            entry("nuevo.txt", false, Some(meta(10)), None, Status::LeftOnly),
            entry(
                "cambia.txt",
                false,
                Some(meta(20)),
                Some(meta(5)),
                Status::Different,
            ),
            entry(
                "igual.txt",
                false,
                Some(meta(7)),
                Some(meta(7)),
                Status::Same,
            ),
            entry(
                "huerfano.txt",
                false,
                None,
                Some(meta(9)),
                Status::RightOnly,
            ),
        ];
        let options = SyncOptions {
            mode: SyncMode::LeftToRight,
            copy_new: true,
            update_modified: true,
            delete_orphans: true,
            exclusions: String::new(),
        };
        let plan = plan_for(entries, options);
        assert_eq!(plan.stats.copy_new, 1);
        assert_eq!(plan.stats.update, 1);
        assert_eq!(plan.stats.delete, 1);
        assert_eq!(plan.stats.skip, 1);
        // El total de bytes suma copias y borrados.
        assert_eq!(plan.stats.bytes, 10 + 20 + 9);

        let nuevo = plan
            .items
            .iter()
            .find(|i| i.rel == PathBuf::from("nuevo.txt"))
            .unwrap();
        assert_eq!(nuevo.action, SyncAction::CopyNew);
        assert!(nuevo.from_left);

        let huerfano = plan
            .items
            .iter()
            .find(|i| i.rel == PathBuf::from("huerfano.txt"))
            .unwrap();
        assert_eq!(huerfano.action, SyncAction::Delete);
        // Borrar del lado derecho.
        assert!(!huerfano.from_left);
    }

    #[test]
    fn plan_respeta_exclusiones() {
        use super::{SyncMode, SyncOptions};
        let entries = vec![
            entry("mantener.txt", false, Some(meta(1)), None, Status::LeftOnly),
            entry("basura.tmp", false, Some(meta(2)), None, Status::LeftOnly),
        ];
        let options = SyncOptions {
            mode: SyncMode::LeftToRight,
            copy_new: true,
            update_modified: true,
            delete_orphans: false,
            exclusions: "*.tmp".into(),
        };
        let plan = plan_for(entries, options);
        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.items[0].rel, PathBuf::from("mantener.txt"));
    }

    #[test]
    fn plan_bidireccional_marca_conflictos() {
        use super::{SyncAction, SyncMode, SyncOptions};
        let entries = vec![
            entry("solo_izq.txt", false, Some(meta(1)), None, Status::LeftOnly),
            entry(
                "solo_der.txt",
                false,
                None,
                Some(meta(2)),
                Status::RightOnly,
            ),
            entry(
                "conflicto.txt",
                false,
                Some(meta(3)),
                Some(meta(4)),
                Status::Different,
            ),
            entry(
                "igual.txt",
                false,
                Some(meta(5)),
                Some(meta(5)),
                Status::Same,
            ),
        ];
        let options = SyncOptions {
            mode: SyncMode::Bidirectional,
            copy_new: true,
            update_modified: true,
            delete_orphans: false,
            exclusions: String::new(),
        };
        let plan = plan_for(entries, options);
        assert_eq!(plan.stats.copy_new, 2);
        assert_eq!(plan.stats.conflict, 1);
        assert_eq!(plan.stats.skip, 1);

        let izq = plan
            .items
            .iter()
            .find(|i| i.rel == PathBuf::from("solo_izq.txt"))
            .unwrap();
        assert!(izq.from_left);
        let der = plan
            .items
            .iter()
            .find(|i| i.rel == PathBuf::from("solo_der.txt"))
            .unwrap();
        assert!(!der.from_left);
        let conflicto = plan
            .items
            .iter()
            .find(|i| i.rel == PathBuf::from("conflicto.txt"))
            .unwrap();
        assert_eq!(conflicto.action, SyncAction::Conflict);
    }

    #[test]
    fn tamano_recursivo_de_carpeta() {
        let entries = vec![
            entry("docs", true, Some(meta(0)), Some(meta(0)), Status::Same),
            entry(
                "docs/a.txt",
                false,
                Some(meta(10)),
                Some(meta(10)),
                Status::Same,
            ),
            entry("docs/sub", true, Some(meta(0)), Some(meta(0)), Status::Same),
            entry(
                "docs/sub/b.txt",
                false,
                Some(meta(25)),
                Some(meta(30)),
                Status::Different,
            ),
            entry(
                "otro.txt",
                false,
                Some(meta(99)),
                Some(meta(99)),
                Status::Same,
            ),
        ];
        // Solo cuenta los archivos bajo "docs", por el lado pedido.
        assert_eq!(
            folder_size(&entries, PathBuf::from("docs").as_path(), true),
            (35, 2)
        );
        assert_eq!(
            folder_size(&entries, PathBuf::from("docs").as_path(), false),
            (40, 2)
        );
        // Una carpeta sin archivos da cero.
        assert_eq!(
            folder_size(&entries, PathBuf::from("docs/vacia").as_path(), true),
            (0, 0)
        );
    }

    #[test]
    fn filtro_solo_contenido_omite_metadatos_y_saltos() {
        let entries = vec![
            entry("docs", true, Some(meta(0)), Some(meta(0)), Status::Same),
            entry(
                "docs/eol.txt",
                false,
                Some(meta(1)),
                Some(meta(1)),
                Status::EolOnly,
            ),
            entry(
                "docs/meta.txt",
                false,
                Some(meta(1)),
                Some(meta(1)),
                Status::MetaOnly,
            ),
            entry(
                "docs/real.txt",
                false,
                Some(meta(2)),
                Some(meta(3)),
                Status::Different,
            ),
            entry(
                "docs/nested",
                true,
                Some(meta(0)),
                Some(meta(0)),
                Status::Same,
            ),
            entry(
                "docs/nested/nuevo.txt",
                false,
                Some(meta(4)),
                None,
                Status::LeftOnly,
            ),
            entry(
                "otro.txt",
                false,
                Some(meta(5)),
                Some(meta(5)),
                Status::Same,
            ),
        ];
        let vis = content_diff_paths(&entries);
        // Diferencias reales y sus carpetas contenedoras: visibles.
        assert!(vis.contains(&PathBuf::from("docs/real.txt")));
        assert!(vis.contains(&PathBuf::from("docs/nested/nuevo.txt")));
        assert!(vis.contains(&PathBuf::from("docs")));
        assert!(vis.contains(&PathBuf::from("docs/nested")));
        // Solo metadatos o solo saltos de línea: omitidos.
        assert!(!vis.contains(&PathBuf::from("docs/eol.txt")));
        assert!(!vis.contains(&PathBuf::from("docs/meta.txt")));
        assert!(!vis.contains(&PathBuf::from("otro.txt")));
    }

    #[test]
    fn borrado_por_lotes_ordena_y_detecta_lados() {
        use std::collections::BTreeSet;
        let entries = vec![
            entry("docs", true, Some(meta(0)), Some(meta(0)), Status::Same),
            entry(
                "docs/a.txt",
                false,
                Some(meta(1)),
                Some(meta(1)),
                Status::Same,
            ),
            entry("docs/b.txt", false, Some(meta(2)), None, Status::LeftOnly),
            entry(
                "suelto.txt",
                false,
                Some(meta(3)),
                Some(meta(3)),
                Status::Same,
            ),
        ];
        // Elegir la carpeta junto con sus hijos deja solo la carpeta: borrarla
        // ya elimina todo su contenido. Los hermanos sí se conservan.
        let selected: BTreeSet<usize> = [0, 1, 2, 3].into_iter().collect();
        let p = super::DeletePrompt::from_selection(&entries, &selected, true, true, None).unwrap();
        assert_eq!(p.items.len(), 2);
        assert!(p.items.iter().any(|i| i.rel == PathBuf::from("docs")));
        assert!(p.items.iter().any(|i| i.rel == PathBuf::from("suelto.txt")));
        assert!(p.left && p.right);
        // b.txt solo está a la izquierda; con la derecha en solo lectura queda desmarcada.
        let p2 =
            super::DeletePrompt::from_selection(&entries, &selected, true, false, None).unwrap();
        assert!(p2.left);
        assert!(!p2.right);
        // Restringido a un panel, solo se borra en ese lado.
        let pl = super::DeletePrompt::from_selection(&entries, &selected, true, true, Some(true))
            .unwrap();
        assert!(pl.left && !pl.right && pl.items.iter().all(|i| i.in_left));
        let pr = super::DeletePrompt::from_selection(&entries, &selected, true, true, Some(false))
            .unwrap();
        assert!(!pr.left && pr.right && pr.items.iter().all(|i| i.in_right));
        // Si nada de lo seleccionado existe en ese panel, no hay borrado.
        let solo_izq: BTreeSet<usize> = [2].into_iter().collect();
        assert!(
            super::DeletePrompt::from_selection(&entries, &solo_izq, true, true, Some(false))
                .is_none()
        );
    }

    #[test]
    fn borrado_por_lotes_elimina_en_disco() {
        use std::sync::mpsc::TryRecvError;
        let base = std::env::temp_dir().join(format!("mm_batch_del_{}", std::process::id()));
        let l = base.join("l");
        let r = base.join("r");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(l.join("sub")).unwrap();
        std::fs::create_dir_all(&r).unwrap();
        std::fs::write(l.join("a.txt"), b"x").unwrap();
        std::fs::write(l.join("sub/b.txt"), b"y").unwrap();
        std::fs::write(r.join("a.txt"), b"x").unwrap();
        std::fs::write(r.join("c.txt"), b"z").unwrap();

        let mut app = super::App::new();
        app.spec_l = Some(crate::remote::Spec::Local(l.clone()));
        app.spec_r = Some(crate::remote::Spec::Local(r.clone()));
        app.entries = vec![
            entry("a.txt", false, Some(meta(1)), Some(meta(1)), Status::Same),
            entry("sub", true, Some(meta(0)), None, Status::LeftOnly),
            entry("sub/b.txt", false, Some(meta(1)), None, Status::LeftOnly),
            entry("c.txt", false, None, Some(meta(1)), Status::RightOnly),
        ];
        app.selected = (0..app.entries.len()).collect();
        let p = super::DeletePrompt::from_selection(&app.entries, &app.selected, true, true, None)
            .unwrap();
        let ctx = super::egui::Context::default();
        app.start_batch_delete(p, &ctx);
        assert!(app.op_rx.is_some(), "no arrancó el borrado: {:#?}", app.msg);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match app.op_rx.as_ref().unwrap().try_recv() {
                Ok(res) => {
                    res.expect("el borrado devolvió error");
                    break;
                }
                Err(TryRecvError::Empty) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(e) => panic!("el borrado no terminó: {e:?}"),
            }
        }
        assert!(!l.join("a.txt").exists());
        assert!(!l.join("sub").exists());
        assert!(!r.join("a.txt").exists());
        assert!(!r.join("c.txt").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    fn ui_render(
        app: &mut super::App,
        ctx: &super::egui::Context,
        events: Vec<super::egui::Event>,
        mods: super::egui::Modifiers,
        dialog: bool,
    ) {
        super::install_fonts(ctx);
        let input = super::egui::RawInput {
            screen_rect: Some(super::egui::Rect::from_min_size(
                super::egui::pos2(0.0, 0.0),
                super::egui::vec2(1200.0, 900.0),
            )),
            events,
            modifiers: mods,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            if dialog {
                app.delete_window(ctx);
            } else {
                super::egui::CentralPanel::default().show(ctx, |ui| app.folders_view(ui));
            }
        });
    }

    fn ui_click(
        app: &mut super::App,
        ctx: &super::egui::Context,
        pos: super::egui::Pos2,
        ctrl: bool,
        shift: bool,
        dialog: bool,
    ) {
        let mods = super::egui::Modifiers {
            ctrl,
            command: ctrl,
            shift,
            ..Default::default()
        };
        ui_render(
            app,
            ctx,
            vec![super::egui::Event::PointerMoved(pos)],
            mods,
            dialog,
        );
        ui_render(
            app,
            ctx,
            vec![super::egui::Event::PointerButton {
                pos,
                button: super::egui::PointerButton::Primary,
                pressed: true,
                modifiers: mods,
            }],
            mods,
            dialog,
        );
        ui_render(
            app,
            ctx,
            vec![super::egui::Event::PointerButton {
                pos,
                button: super::egui::PointerButton::Primary,
                pressed: false,
                modifiers: mods,
            }],
            mods,
            dialog,
        );
    }

    #[test]
    fn ui_flujo_borrado_multiple() {
        use super::egui;
        use egui::Modifiers;
        use std::sync::mpsc::TryRecvError;

        let base = std::env::temp_dir().join(format!("mm_ui_del_{}", std::process::id()));
        let l = base.join("l");
        let r = base.join("r");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&l).unwrap();
        std::fs::create_dir_all(&r).unwrap();
        for n in ["a", "b"] {
            std::fs::write(l.join(format!("{n}.txt")), b"x").unwrap();
            std::fs::write(r.join(format!("{n}.txt")), b"x").unwrap();
        }

        let mut app = super::App::new();
        app.spec_l = Some(crate::remote::Spec::Local(l.clone()));
        app.spec_r = Some(crate::remote::Spec::Local(r.clone()));
        app.entries = vec![
            entry("a.txt", false, Some(meta(1)), Some(meta(1)), Status::Same),
            entry("b.txt", false, Some(meta(1)), Some(meta(1)), Status::Same),
        ];

        let ctx = egui::Context::default();
        ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
        let rows = app.dbg.rows.clone();
        assert_eq!(rows.len(), 2, "no se dibujaron las filas");
        // La fila tiene dos mitades (izquierda/derecha) y un hueco central:
        // se pulsa dentro de la mitad izquierda.
        let spots: Vec<egui::Pos2> = rows
            .iter()
            .map(|r| egui::pos2(r.left() + 100.0, r.center().y))
            .collect();

        // Ctrl+clic en las dos filas: selección múltiple.
        ui_click(&mut app, &ctx, spots[0], true, false, false);
        ui_click(&mut app, &ctx, spots[1], true, false, false);
        assert_eq!(app.selected.len(), 2, "Ctrl+clic no selecciona varios");

        // Clic normal + Mayús+clic: rango.
        ui_click(&mut app, &ctx, spots[0], false, false, false);
        assert_eq!(app.selected.len(), 1);
        ui_click(&mut app, &ctx, spots[1], false, true, false);
        assert_eq!(app.selected.len(), 2, "Mayús+clic no selecciona el rango");

        // Pulsar «Borrar selección…».
        let tb = app.dbg.toolbar_delete.expect("no hay botón de borrar");
        ui_click(&mut app, &ctx, tb.center(), false, false, false);
        let prompt = app.delete_prompt.as_ref().expect("no se abrió el diálogo");
        assert_eq!(prompt.items.len(), 2);

        // Pulsar «Borrar» en el diálogo (dos frames para que se asiente).
        ui_render(&mut app, &ctx, vec![], Modifiers::default(), true);
        ui_render(&mut app, &ctx, vec![], Modifiers::default(), true);
        let db = app
            .dbg
            .dialog_delete
            .expect("no hay botón Borrar en el diálogo");
        ui_click(&mut app, &ctx, db.center(), false, false, true);
        assert!(
            app.op_rx.is_some(),
            "el diálogo no inició el borrado: {}",
            app.msg
        );

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match app.op_rx.as_ref().unwrap().try_recv() {
                Ok(res) => {
                    res.expect("el borrado devolvió error");
                    break;
                }
                Err(TryRecvError::Empty) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(e) => panic!("el borrado no terminó: {e:?}"),
            }
        }
        assert!(!l.join("a.txt").exists());
        assert!(!l.join("b.txt").exists());
        assert!(!r.join("a.txt").exists());
        assert!(!r.join("b.txt").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn ui_borrado_contextual_por_panel() {
        use super::egui;
        use egui::{Event, Modifiers, PointerButton};
        use std::sync::mpsc::TryRecvError;

        let base = std::env::temp_dir().join(format!("mm_ui_ctx_{}", std::process::id()));
        let l = base.join("l");
        let r = base.join("r");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&l).unwrap();
        std::fs::create_dir_all(&r).unwrap();
        for n in ["a", "b"] {
            std::fs::write(l.join(format!("{n}.txt")), b"x").unwrap();
            std::fs::write(r.join(format!("{n}.txt")), b"x").unwrap();
        }

        let mut app = super::App::new();
        app.spec_l = Some(crate::remote::Spec::Local(l.clone()));
        app.spec_r = Some(crate::remote::Spec::Local(r.clone()));
        app.entries = vec![
            entry("a.txt", false, Some(meta(1)), Some(meta(1)), Status::Same),
            entry("b.txt", false, Some(meta(1)), Some(meta(1)), Status::Same),
        ];

        let ctx = egui::Context::default();
        ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
        let rows = app.dbg.rows.clone();
        assert_eq!(rows.len(), 2);
        let p0 = egui::pos2(rows[0].left() + 100.0, rows[0].center().y);
        let p1 = egui::pos2(rows[1].left() + 100.0, rows[1].center().y);
        ui_click(&mut app, &ctx, p0, true, false, false);
        ui_click(&mut app, &ctx, p1, true, false, false);
        assert_eq!(app.selected.len(), 2);

        // Clic derecho en la mitad izquierda: menú de ese panel.
        let mods = Modifiers::default();
        for ev in [
            Event::PointerMoved(p0),
            Event::PointerButton {
                pos: p0,
                button: PointerButton::Secondary,
                pressed: true,
                modifiers: mods,
            },
            Event::PointerButton {
                pos: p0,
                button: PointerButton::Secondary,
                pressed: false,
                modifiers: mods,
            },
        ] {
            ui_render(&mut app, &ctx, vec![ev], mods, false);
        }
        ui_render(&mut app, &ctx, vec![], mods, false);
        ui_render(&mut app, &ctx, vec![], mods, false);
        let item = app
            .dbg
            .context_delete
            .expect("no se dibujó «Borrar selección…» en el menú");
        ui_click(&mut app, &ctx, item.center(), false, false, false);

        let prompt = app
            .delete_prompt
            .as_ref()
            .expect("el menú contextual no abrió el diálogo");
        assert!(
            prompt.left && !prompt.right,
            "debe borrar solo el panel izquierdo"
        );
        assert_eq!(prompt.items.len(), 2);

        // Confirmar: solo desaparecen los archivos de la izquierda.
        ui_render(&mut app, &ctx, vec![], Modifiers::default(), true);
        ui_render(&mut app, &ctx, vec![], Modifiers::default(), true);
        let db = app.dbg.dialog_delete.expect("sin botón Borrar");
        ui_click(&mut app, &ctx, db.center(), false, false, true);
        assert!(app.op_rx.is_some(), "no inició el borrado: {}", app.msg);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match app.op_rx.as_ref().unwrap().try_recv() {
                Ok(res) => {
                    res.expect("el borrado devolvió error");
                    break;
                }
                Err(TryRecvError::Empty) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(e) => panic!("el borrado no terminó: {e:?}"),
            }
        }
        assert!(!l.join("a.txt").exists());
        assert!(!l.join("b.txt").exists());
        assert!(r.join("a.txt").exists(), "no debe borrar a la derecha");
        assert!(r.join("b.txt").exists(), "no debe borrar a la derecha");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn ui_flujo_borrado_multiple_en_arbol() {
        use super::egui;
        use crate::treeview::{SideTree, TreeRow};
        use egui::Modifiers;
        use std::sync::mpsc::TryRecvError;

        let base = std::env::temp_dir().join(format!("mm_ui_tree_{}", std::process::id()));
        let l = base.join("l");
        let r = base.join("r");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(l.join("sub")).unwrap();
        std::fs::create_dir_all(r.join("sub")).unwrap();
        for d in [&l, &r] {
            std::fs::write(d.join("a.txt"), b"x").unwrap();
            std::fs::write(d.join("sub/b.txt"), b"y").unwrap();
        }

        let rows = vec![
            TreeRow {
                rel: PathBuf::from("a.txt"),
                is_dir: false,
                size: 1,
                modified: None,
                depth: 0,
            },
            TreeRow {
                rel: PathBuf::from("sub"),
                is_dir: true,
                size: 0,
                modified: None,
                depth: 0,
            },
            TreeRow {
                rel: PathBuf::from("sub/b.txt"),
                is_dir: false,
                size: 1,
                modified: None,
                depth: 1,
            },
        ];

        let mut app = super::App::new();
        app.spec_l = Some(crate::remote::Spec::Local(l.clone()));
        app.spec_r = Some(crate::remote::Spec::Local(r.clone()));
        app.tree_mode = true;
        app.tree_l = SideTree {
            rows: rows.clone(),
            label: "izquierda".into(),
            ..Default::default()
        };
        app.tree_r = SideTree {
            rows,
            label: "derecha".into(),
            ..Default::default()
        };

        let ctx = egui::Context::default();
        ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
        let rects = app.dbg.rows.clone();
        assert!(
            rects.len() >= 4,
            "no se dibujaron las filas del árbol: {}",
            rects.len()
        );

        // Ctrl+clic en «a.txt» y en la carpeta «sub» del panel izquierdo.
        ui_click(&mut app, &ctx, rects[0].center(), true, false, false);
        ui_click(&mut app, &ctx, rects[1].center(), true, false, false);
        assert_eq!(app.tree_selected.len(), 2, "Ctrl+clic en el árbol");

        let tb = app
            .dbg
            .toolbar_delete
            .expect("no hay botón de borrar en el árbol");
        ui_click(&mut app, &ctx, tb.center(), false, false, false);
        let prompt = app.delete_prompt.as_ref().expect("no se abrió el diálogo");
        assert_eq!(prompt.items.len(), 2);

        ui_render(&mut app, &ctx, vec![], Modifiers::default(), true);
        ui_render(&mut app, &ctx, vec![], Modifiers::default(), true);
        let db = app
            .dbg
            .dialog_delete
            .expect("no hay botón Borrar en el diálogo");
        ui_click(&mut app, &ctx, db.center(), false, false, true);
        assert!(
            app.op_rx.is_some(),
            "el diálogo no inició el borrado: {}",
            app.msg
        );

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match app.op_rx.as_ref().unwrap().try_recv() {
                Ok(res) => {
                    res.expect("el borrado devolvió error");
                    break;
                }
                Err(TryRecvError::Empty) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(e) => panic!("el borrado no terminó: {e:?}"),
            }
        }
        assert!(!l.join("a.txt").exists());
        assert!(!l.join("sub").exists());
        assert!(!r.join("a.txt").exists());
        assert!(!r.join("sub").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn ui_filtro_local_del_arbol() {
        use super::egui;
        use crate::treeview::{SideTree, TreeRow};
        use egui::Modifiers;

        let rows = vec![
            TreeRow {
                rel: PathBuf::from("a.txt"),
                is_dir: false,
                size: 1,
                modified: None,
                depth: 0,
            },
            TreeRow {
                rel: PathBuf::from("sub"),
                is_dir: true,
                size: 0,
                modified: None,
                depth: 0,
            },
            TreeRow {
                rel: PathBuf::from("sub/b.txt"),
                is_dir: false,
                size: 1,
                modified: None,
                depth: 1,
            },
        ];

        let mut app = super::App::new();
        app.tree_mode = true;
        app.tree_l = SideTree {
            rows: rows.clone(),
            label: "izquierda".into(),
            ..Default::default()
        };
        app.tree_r = SideTree {
            rows,
            label: "derecha".into(),
            ..Default::default()
        };

        let ctx = egui::Context::default();
        ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
        assert_eq!(
            app.dbg.rows.len(),
            4,
            "sin filtro se ven a.txt y la carpeta sub (plegada) por lado"
        );

        app.tree_filter = "a.txt".into();
        ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
        assert_eq!(
            app.dbg.rows.len(),
            2,
            "el filtro local debe ocultar las filas que no coinciden en cada lado"
        );

        // Al filtrar por una carpeta se muestran también sus descendientes,
        // aunque estuviera plegada.
        app.tree_filter = "sub".into();
        ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
        assert_eq!(
            app.dbg.rows.len(),
            4,
            "el filtro abre los ancestros de las coincidencias"
        );

        app.tree_filter.clear();
        ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
        assert_eq!(
            app.dbg.rows.len(),
            4,
            "al limpiar el filtro vuelve el plegado real"
        );
    }

    #[test]
    fn ui_modo_arbol_se_muestra_tras_una_comparacion_previa() {
        use super::egui;
        use crate::treeview::{SideTree, TreeRow};
        use egui::Modifiers;

        let mut app = super::App::new();
        // Hay una comparación anterior cargada (p. ej. de un sitio remoto).
        app.entries = vec![Entry {
            rel: PathBuf::from("anterior.txt"),
            is_dir: false,
            depth: 0,
            left: Some(Meta::default()),
            right: Some(Meta::default()),
            status: Status::Same,
            has_diff: false,
        }];
        // El usuario acaba de elegir "Este equipo" y se listó otra carpeta.
        app.tree_mode = true;
        let rows = vec![TreeRow {
            rel: PathBuf::from("nuevo.txt"),
            is_dir: false,
            size: 1,
            modified: None,
            depth: 0,
        }];
        app.tree_l = SideTree {
            rows: rows.clone(),
            label: "izquierda".into(),
            ..Default::default()
        };
        app.tree_r = SideTree {
            rows,
            label: "derecha".into(),
            ..Default::default()
        };

        let ctx = egui::Context::default();
        ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);

        // Debe mostrarse el árbol recién listado (una fila por lado), no la
        // única fila de la comparación anterior.
        assert_eq!(
            app.dbg.rows.len(),
            2,
            "el modo árbol debe mostrarse aunque exista una comparación previa"
        );
    }

    #[test]
    fn ui_enlace_entre_paneles_del_arbol() {
        use super::egui;
        use crate::treeview::{SideTree, TreeRow};
        use egui::Modifiers;

        let rows = vec![
            TreeRow {
                rel: PathBuf::from("a.txt"),
                is_dir: false,
                size: 1,
                modified: None,
                depth: 0,
            },
            TreeRow {
                rel: PathBuf::from("b.txt"),
                is_dir: false,
                size: 1,
                modified: None,
                depth: 0,
            },
        ];
        let mut app = super::App::new();
        app.tree_mode = true;
        app.tree_l = SideTree {
            rows: rows.clone(),
            label: "izquierda".into(),
            ..Default::default()
        };
        app.tree_r = SideTree {
            rows,
            label: "derecha".into(),
            ..Default::default()
        };

        let ctx = egui::Context::default();
        ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
        assert_eq!(app.dbg.rows.len(), 4);
        assert!(app.tree_r.scroll_to.is_none());

        // Clic simple en la primera fila de la izquierda: el panel derecho
        // debe desplazarse hasta la misma ruta.
        let rect = app.dbg.rows[0];
        ui_click(&mut app, &ctx, rect.center(), false, false, false);
        assert_eq!(
            app.tree_r.scroll_to,
            Some(PathBuf::from("a.txt")),
            "el clic en un lado debe enlazar y desplazar el contraparte"
        );
        assert!(app.tree_selected.contains(&PathBuf::from("a.txt")));
    }

    #[test]
    fn ui_ventana_de_ayuda() {
        use super::egui;
        let mut app = super::App::new();
        app.show_help = true;
        let ctx = egui::Context::default();
        super::install_fonts(&ctx);
        let base = || super::egui::RawInput {
            screen_rect: Some(super::egui::Rect::from_min_size(
                super::egui::pos2(0.0, 0.0),
                super::egui::vec2(1200.0, 900.0),
            )),
            ..Default::default()
        };
        // Primer frame: la ventana se dibuja y permanece abierta.
        let _ = ctx.run(base(), |ctx| app.help_window(ctx));
        assert!(app.show_help, "sin Escape ni Cerrar la ayuda sigue abierta");

        // Segundo frame con Escape: se cierra.
        let mut input = base();
        input.events.push(super::egui::Event::Key {
            key: super::egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: super::egui::Modifiers::default(),
        });
        let _ = ctx.run(input, |ctx| app.help_window(ctx));
        assert!(!app.show_help, "Escape cierra la ventana de ayuda");
    }

    #[test]
    fn ui_vista_comparar_base_de_datos() {
        use super::egui;
        let mut app = super::App::new();
        app.db_compare_open = true;
        let ctx = egui::Context::default();
        super::install_fonts(&ctx);
        let base = || super::egui::RawInput {
            screen_rect: Some(super::egui::Rect::from_min_size(
                super::egui::pos2(0.0, 0.0),
                super::egui::vec2(1200.0, 900.0),
            )),
            ..Default::default()
        };
        // Primer frame: la vista de base de datos ocupa el panel central.
        let _ = ctx.run(base(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.db_compare_view(ui));
            app.db_compare_child_windows(ctx);
        });
        assert!(
            app.db_compare_open,
            "la vista de base de datos ocupa el panel central"
        );

        // Escape ya no cambia de vista: el cambio se hace desde el menú.
        let mut input = base();
        input.events.push(super::egui::Event::Key {
            key: super::egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: super::egui::Modifiers::default(),
        });
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.db_compare_view(ui));
            app.db_compare_child_windows(ctx);
        });
        assert!(
            app.db_compare_open,
            "Escape no cambia de vista; se cambia desde Archivo > Nueva comparación"
        );
    }

    #[test]
    fn ui_carpetas_y_base_de_datos_se_reemplazan() {
        use super::egui;
        let mut app = super::App::new();
        assert!(!app.db_compare_open, "la app abre en la vista de carpetas");
        assert_eq!(app.active, 0);

        let ctx = egui::Context::default();
        super::install_fonts(&ctx);
        let base = || super::egui::RawInput {
            screen_rect: Some(super::egui::Rect::from_min_size(
                super::egui::pos2(0.0, 0.0),
                super::egui::vec2(1200.0, 900.0),
            )),
            ..Default::default()
        };
        for _ in 0..3 {
            let _ = ctx.run(base(), |ctx| {
                egui::TopBottomPanel::top("top_cycle_test").show(ctx, |ui| app.top_bar(ui));
            });
        }
        assert!(
            app.dbg.compare_button.is_some(),
            "la vista de carpetas muestra el botón Comparar"
        );

        app.db_compare_open = true;
        let _ = ctx.run(base(), |ctx| {
            egui::TopBottomPanel::top("top_cycle_test").show(ctx, |ui| app.top_bar(ui));
        });
        assert!(
            app.dbg.compare_button.is_none(),
            "la vista de BD reemplaza los paneles de carpetas"
        );

        app.db_compare_open = false;
        app.active = 0;
        let _ = ctx.run(base(), |ctx| {
            egui::TopBottomPanel::top("top_cycle_test").show(ctx, |ui| app.top_bar(ui));
        });
        assert!(
            app.dbg.compare_button.is_some(),
            "la vista de carpetas vuelve con su botón Comparar"
        );
    }

    #[test]
    fn ui_administrar_sitios() {
        use super::egui;
        use crate::profiles::Profile;
        let mut app = super::App::new();
        app.sites = vec![Profile {
            name: "producción".into(),
            kind: "sftp".into(),
            host: "servidor.com".into(),
            port: "22".into(),
            user: "ivan".into(),
            auth: "password".into(),
            remote_path: "/srv/proyecto".into(),
            last_used: Some("2026-12-05 12:42".into()),
            ..Default::default()
        }];
        app.site_manager = true;
        let ctx = egui::Context::default();
        super::install_fonts(&ctx);
        let input = super::egui::RawInput {
            screen_rect: Some(super::egui::Rect::from_min_size(
                super::egui::pos2(0.0, 0.0),
                super::egui::vec2(1280.0, 840.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| app.site_windows(ctx));
        assert!(app.site_manager, "la ventana sigue abierta sin Escape");
    }

    #[test]
    fn ui_buscador_modal_nuevo() {
        use super::egui;
        let mut app = super::App::new();
        let mut p = super::SearchPrompt::new();
        p.query = "config".into();
        app.search_prompt = Some(p);
        let ctx = egui::Context::default();
        super::install_fonts(&ctx);
        let input = super::egui::RawInput {
            screen_rect: Some(super::egui::Rect::from_min_size(
                super::egui::pos2(0.0, 0.0),
                super::egui::vec2(1280.0, 840.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| app.search_window(ctx));
        assert!(
            app.search_prompt.is_some(),
            "el buscador sigue abierto sin Escape"
        );
    }

    #[test]
    fn preview_diff_solo_cambios() {
        let a = "uno\ndos\ntres\ncuatro\n";
        let b = "uno\ndos CAMBIADO\ntres\ncuatro\n";
        let lines = super::diff_preview(a, b);
        assert!(!lines.is_empty());
        assert!(
            lines.iter().all(|l| l.kind != 0),
            "la vista previa no debe incluir líneas iguales"
        );
        assert!(lines.iter().any(|l| l.kind == 1), "debe haber eliminadas");
        assert!(lines.iter().any(|l| l.kind == 2), "debe haber añadidas");
        // El texto igual («uno», «tres», «cuatro») no aparece.
        assert!(lines
            .iter()
            .all(|l| l.text != "uno" && l.text != "tres" && l.text != "cuatro"));
    }

    #[test]
    fn busqueda_por_expresion_regular() {
        use crate::treeview::{SideTree, TreeRow};
        let mut app = super::App::new();
        app.tree_l = SideTree {
            rows: vec![
                TreeRow {
                    rel: PathBuf::from("src/main.rs"),
                    is_dir: false,
                    size: 1,
                    modified: None,
                    depth: 0,
                },
                TreeRow {
                    rel: PathBuf::from("docs/guia.md"),
                    is_dir: false,
                    size: 1,
                    modified: None,
                    depth: 0,
                },
                TreeRow {
                    rel: PathBuf::from("src/lib.rs"),
                    is_dir: false,
                    size: 1,
                    modified: None,
                    depth: 0,
                },
            ],
            label: "izquierda".into(),
            ..Default::default()
        };
        // Patrón válido: solo los .rs de src.
        let (m, err) = app.search_matches("^src/.*\\.rs$", true, false);
        assert!(err.is_none());
        assert_eq!(m.len(), 2);
        // Patrón inválido: devuelve error y sin resultados.
        let (m2, err2) = app.search_matches("([", true, false);
        assert!(m2.is_empty());
        assert!(err2.is_some());
        // Literal sigue funcionando.
        let (m3, _) = app.search_matches("guia", false, false);
        assert_eq!(m3.len(), 1);
    }
}
