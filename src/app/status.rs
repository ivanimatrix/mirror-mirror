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
pub(crate) fn side_tag(ui: &mut Ui, text: &str, col: Color32) {
    Frame::none()
        .fill(col.gamma_multiply(0.20))
        .rounding(6.0)
        .inner_margin(Margin::symmetric(5.0, 1.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).strong().size(8.5).color(col));
        });
}
/// Texto corto del estado de comparación.
pub(crate) fn status_label(status: Status, has_diff: bool) -> &'static str {
    match (status, has_diff) {
        (Status::Same, true) => crate::i18n::tr("distinto"),
        (Status::Same, false) => crate::i18n::tr("igual"),
        (Status::Different, _) => crate::i18n::tr("distinto"),
        (Status::MetaOnly, _) => crate::i18n::tr("metadatos"),
        (Status::EolOnly, _) => crate::i18n::tr("saltos"),
        (Status::LeftOnly, _) => crate::i18n::tr("solo izq."),
        (Status::RightOnly, _) => crate::i18n::tr("solo der."),
    }
}
/// Chip de estado con los colores ya definidos por la aplicación.
pub(crate) fn status_badge(ui: &mut Ui, status: Status, has_diff: bool, dark: bool) {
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
/// Insignia de estado compacta (18x16 px) pintada con `Painter`:
/// `[M!]` diferencia de texto, `[M]` binario/metadatos/saltos/sin verificar,
/// `[+]` solo a la derecha, `[-]` solo a la izquierda, `[≠]` carpeta con
/// diferencias dentro y `[=]` idéntico (opcional).
/// Si `pending=true`, muestra "…" atenuado.
#[allow(clippy::too_many_arguments)]
pub(crate) fn status_letter_badge(
    p: &Painter,
    rect: Rect,
    status: Status,
    text_diff: bool,
    has_diff: bool,
    palette: &crate::ui::ThemePalette,
    show_equal: bool,
    pending: bool,
) {
    let Some(letter) = status_badge_text(status, text_diff, has_diff, show_equal, pending) else {
        return;
    };
    let (bg, fg) = if pending {
        (Color32::TRANSPARENT, palette.text_muted)
    } else {
        match status {
            Status::Different | Status::MetaOnly | Status::EolOnly => {
                (palette.diff_mod_bg, palette.diff_mod_fg)
            }
            Status::RightOnly => (palette.diff_add_bg, palette.diff_add_fg),
            Status::LeftOnly => (palette.diff_del_bg, palette.diff_del_fg),
            Status::Same if has_diff => (Color32::TRANSPARENT, palette.diff_del_fg),
            Status::Same => (Color32::TRANSPARENT, palette.text_muted),
        }
    };
    p.rect(rect, Rounding::same(3.0), bg, Stroke::NONE);
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        letter,
        FontId::proportional(10.0),
        fg,
    );
}
/// Texto de la insignia compacta según estado. Vacío (`None`) = no se pinta.
/// `M!` se reserva para diferencias de texto verificadas; un binario, metadatos,
/// saltos de línea o una diferencia remota sin verificar se muestran como `M`.
/// Si `pending=true`, muestra "…" atenuado.
pub(crate) fn status_badge_text(
    status: Status,
    text_diff: bool,
    has_diff: bool,
    show_equal: bool,
    pending: bool,
) -> Option<&'static str> {
    if pending {
        return Some("…");
    }
    match status {
        Status::Different if text_diff => Some("M!"),
        Status::Different | Status::MetaOnly | Status::EolOnly => Some("M"),
        Status::RightOnly => Some("+"),
        Status::LeftOnly => Some("-"),
        Status::Same if has_diff => Some("≠"),
        Status::Same if show_equal => Some("="),
        Status::Same => None,
    }
}

/// Diff compacto: solo bloques con cambios (sin líneas de contexto).
pub(crate) fn diff_preview(a: &str, b: &str) -> Vec<PreviewLine> {
    use std::time::{Duration, Instant};

    use similar::{ChangeTag, TextDiff};
    // Normaliza saltos de línea para no marcar todo el archivo como cambiado.
    let norm = |t: &str| t.replace("\r\n", "\n").replace('\r', "\n");
    let (a, b) = (norm(a), norm(b));
    // Deadline para que un par de archivos patológicos no congele la interfaz.
    let diff = TextDiff::configure()
        .deadline(Instant::now() + Duration::from_millis(300))
        .diff_lines(&a, &b);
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
pub(crate) fn single_preview(a: &str) -> Vec<PreviewLine> {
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
pub(crate) fn size_line(is_dir: bool, left: Option<u64>, right: Option<u64>) -> String {
    let fmt = |s: Option<u64>| s.map(format_bytes).unwrap_or_else(|| "—".to_string());
    if is_dir {
        crate::i18n::tr("carpeta").to_string()
    } else {
        format!("{} — {}", fmt(left), fmt(right))
    }
}
/// Al intercambiar los lados, un elemento que estaba solo a la izquierda pasa a
/// estar solo a la derecha y viceversa. Los demás estados no cambian.
pub(crate) fn swapped_status(s: Status) -> Status {
    match s {
        Status::LeftOnly => Status::RightOnly,
        Status::RightOnly => Status::LeftOnly,
        other => other,
    }
}
/// Ícono central de comparación. Una carpeta con el mismo nombre pero que
/// contiene diferencias se marca como «≠» (no como «=»), aunque ella misma
/// exista igual en ambos lados.
///
/// La tabla y el árbol usan ahora insignias de letra ([`status_letter_badge`]);
/// este glifo se conserva como utilidad semántica y para las pruebas.
#[allow(dead_code)]
pub(crate) fn status_glyph(status: Status, folder_diff: bool) -> Icon {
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
/// Una línea del diff de la vista previa.
#[derive(Clone)]
pub(crate) struct PreviewLine {
    pub(crate) old: Option<usize>,
    pub(crate) new: Option<usize>,
    /// 0 = igual, 1 = eliminada, 2 = añadida, 3 = separador de bloque.
    pub(crate) kind: u8,
    pub(crate) text: String,
}

impl App {
    /// Barra de estado inferior del IDE: operación y contadores a la izquierda;
    /// conexión, codificación, saltos de línea, lenguaje y tema a la derecha.
    pub(crate) fn status_bar(&mut self, ui: &mut Ui) {
        let palette = crate::ui::ThemePalette::from_mode(self.theme_mode);
        // Borde superior de la barra (1 px).
        let rect = ui.max_rect();
        ui.painter().hline(
            rect.x_range(),
            rect.top() + 0.5,
            Stroke::new(1.0_f32, palette.border_subtle),
        );

        let text = if self.copying {
            let verb = match self.op_kind {
                OpKind::Save => crate::i18n::tr("Guardando"),
                OpKind::Undo => crate::i18n::tr("Restaurando"),
                OpKind::Copy => crate::i18n::tr("Copiando"),
                OpKind::Manage => crate::i18n::tr("Modificando"),
            };
            format!("{verb} {}/{}…", self.progress.load(Ordering::Relaxed), self.total, verb = verb)
        } else {
            self.msg.clone()
        };
        let prompt = self.host_key_prompt.clone();
        let approval = self.host_key_approval.clone();
        let mut update_key = false;
        let mut approve_key = false;
        let mut discard = false;
        let small = egui::TextStyle::Small.resolve(ui.style()).size;
        let sep = |ui: &mut Ui| {
            ui.label(RichText::new("|").size(small).color(palette.border_strong));
        };
        ui.horizontal(|ui| {
            // Izquierda: estado de la operación y contadores de diferencias.
            ui.add(
                egui::Label::new(
                    RichText::new(text)
                        .size(small)
                        .color(palette.text_secondary),
                )
                .truncate(),
            );
            if !self.db_compare_open && self.active == 0 && !self.entries.is_empty() {
                let (mut add, mut del, mut changed) = (0usize, 0usize, 0usize);
                for e in &self.entries {
                    match e.status {
                        Status::RightOnly => add += 1,
                        Status::LeftOnly => del += 1,
                        Status::Same if !e.has_diff => {}
                        _ => changed += 1,
                    }
                }
                sep(ui);
                ui.label(
                    RichText::new(format!("+{add}", add = add))
                        .size(small)
                        .color(palette.diff_add_fg),
                );
                ui.label(
                    RichText::new(format!("-{del}", del = del))
                        .size(small)
                        .color(palette.diff_del_fg),
                );
                ui.label(
                    RichText::new(format!("≠{changed}", changed = changed))
                        .size(small)
                        .color(palette.diff_mod_fg),
                );
            }
            // Derecha: avisos de clave SSH o información de contexto.
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(info) = &approval {
                    if ui.small_button(crate::i18n::tr("Cancelar")).clicked() {
                        discard = true;
                    }
                    if ui
                        .small_button(crate::trf!("Confiar en «{}» y conectar", _0 = info.host))
                        .clicked()
                    {
                        approve_key = true;
                    }
                } else if let Some((host, _port)) = &prompt {
                    if ui.small_button(crate::i18n::tr("Descartar")).clicked() {
                        discard = true;
                    }
                    if ui
                        .small_button(crate::trf!("Actualizar clave de «{host}» y reintentar", host = host))
                        .clicked()
                    {
                        update_key = true;
                    }
                } else {
                    // Tema y densidad actuales (extremo derecho).
                    let theme_label = match self.theme_mode {
                        crate::ui::ThemeMode::Dark => crate::i18n::tr("Oscuro"),
                        crate::ui::ThemeMode::Light => crate::i18n::tr("Claro"),
                    };
                    let density_label = match self.density_mode {
                        crate::ui::DensityMode::Compact => crate::i18n::tr("Compacta"),
                        crate::ui::DensityMode::Balanced => crate::i18n::tr("Equilibrada"),
                        crate::ui::DensityMode::Comfortable => crate::i18n::tr("Cómoda"),
                    };
                    ui.label(
                        RichText::new(format!("{theme_label} · {density_label}", theme_label = theme_label, density_label = density_label))
                            .size(small)
                            .color(palette.text_muted),
                    );
                    // Lenguaje, saltos de línea y codificación del archivo activo.
                    if !self.db_compare_open && self.active > 0 {
                        if let Some(d) =
                            self.tabs.get(self.active - 1).and_then(|t| t.diff.as_ref())
                        {
                            if d.note.is_none() && d.editable {
                                sep(ui);
                                ui.label(
                                    RichText::new(crate::i18n::tr("Engine: imara-diff (Histogram)"))
                                        .size(small)
                                        .color(palette.text_muted),
                                );
                                let moved = d.moved_block_count();
                                if moved > 0 {
                                    sep(ui);
                                    ui.label(
                                        RichText::new(crate::trf!("⇄ {moved} movidos", moved = moved))
                                            .size(small)
                                            .color(palette.diff_moved_stroke),
                                    );
                                }
                            }
                            if let Some(syntax) = d.syntax_l.as_deref().or(d.syntax_r.as_deref()) {
                                sep(ui);
                                ui.label(
                                    RichText::new(syntax)
                                        .size(small)
                                        .color(palette.text_secondary),
                                );
                            }
                            if let Some(info) = d.info(true).or_else(|| d.info(false)) {
                                let eol = d.eol_now(true).unwrap_or(info.eol).label();
                                sep(ui);
                                ui.label(
                                    RichText::new(eol).size(small).color(palette.text_secondary),
                                );
                                let enc = if !info.utf8 {
                                    crate::i18n::tr("No UTF-8")
                                } else if info.bom {
                                    crate::i18n::tr("UTF-8 BOM")
                                } else {
                                    "UTF-8"
                                };
                                sep(ui);
                                ui.label(
                                    RichText::new(enc).size(small).color(palette.text_secondary),
                                );
                            }
                        }
                    }
                    // Estado de conexión (extremo izquierdo del bloque derecho).
                    if self.db_compare_open {
                        sep(ui);
                        ui.label(
                            RichText::new("DB")
                                .size(small)
                                .color(palette.text_secondary),
                        );
                    } else {
                        let conn = [&self.cfg_l, &self.cfg_r]
                            .iter()
                            .find_map(|c| match c.kind {
                                SrcKind::Sftp => Some(crate::trf!("SSH: {}", _0 = c.host)),
                                SrcKind::Ftp => Some(crate::trf!("FTP: {}", _0 = c.host)),
                                SrcKind::Local => None,
                            });
                        if let Some(conn) = conn {
                            sep(ui);
                            ui.label(
                                RichText::new(conn)
                                    .size(small)
                                    .color(palette.text_secondary),
                            );
                            let (dot, _) = ui.allocate_exact_size(vec2(6.0, 6.0), Sense::hover());
                            ui.painter()
                                .circle_filled(dot.center(), 2.5, palette.diff_add_fg);
                        }
                    }
                }
            });
        });
        if discard {
            self.host_key_prompt = None;
            self.host_key_approval = None;
            self.pending = None;
        }
        if approve_key {
            if let Some(info) = approval {
                crate::ssh::approve(&info);
                self.host_key_approval = None;
                self.msg = crate::i18n::tr("Clave del host aprobada. Reintentando…").into();
                self.retry_pending(ui.ctx());
            }
        }
        if update_key {
            if let Some((host, port)) = prompt {
                match remote::forget_host_key(&host, port) {
                    Ok(()) => {
                        self.host_key_prompt = None;
                        self.msg = crate::i18n::tr("Clave del host actualizada. Reintentando…").into();
                        self.retry_pending(ui.ctx());
                    }
                    Err(error) => {
                        self.host_key_prompt = None;
                        self.msg = crate::trf!("No se pudo actualizar la clave del host: {error}", error = error);
                    }
                }
            }
        }
    }
}
