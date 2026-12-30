use super::*;
use crate::{ensure_path_rows, path_matches, show_path_suggestions, PathEdit};
#[cfg(test)]
use crate::{list_local_dir, path_query};
// ───────────────────────────── Piezas de la interfaz ─────────────────────────────

pub(super) struct Keys {
    pub(crate) undo: bool,
    pub(crate) redo: bool,
    pub(crate) next_diff: bool,
    pub(crate) prev_diff: bool,
    pub(crate) find: bool,
    pub(crate) goto: bool,
    pub(crate) next_match: bool,
    pub(crate) prev_match: bool,
    pub(crate) save: bool,
}

/// Lo que se pidió en el panel de un lado.
#[derive(Default)]
pub(super) struct SideOut {
    pub(crate) save: bool,
    pub(crate) change: Option<FileChange>,
    pub(crate) meta: Option<MetaAct>,
}

/// Panel de un archivo (izquierdo o derecho): todo lo que es de ese lado.
#[allow(clippy::too_many_arguments)]
pub(super) fn side_panel(
    ui: &mut Ui,
    left: bool,
    tab_id: u64,
    d: &mut DiffView,
    f: &FileRef,
    can: bool,
    busy: bool,
    out: &mut SideOut,
    remote_profiles: &[Profile],
) {
    let title = if left { crate::i18n::tr("Izquierda") } else { crate::i18n::tr("Derecha") };
    let syntax = if left {
        d.syntax_l.clone()
    } else {
        d.syntax_r.clone()
    };
    // El panel de columnas usa espaciado 0 para alinearse; aquí lo restauramos
    // para que el nombre, el lenguaje y el botón no queden pegados.
    ui.spacing_mut().item_spacing.x = 6.0;
    let dirty = d.dirty(left);
    let info = d.info(left);
    let eol = d
        .eol_now(left)
        .or_else(|| info.map(|i| i.eol))
        .map(|e| e.label())
        .unwrap_or_else(|| "—".to_string());
    if let Some(ch) = pane_header(
        ui,
        title,
        tab_id,
        left,
        f,
        syntax.as_deref(),
        remote_profiles,
        dirty,
        info,
        &eol,
    ) {
        out.change = Some(ch);
    }

    let has_text = d.note.is_none();
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(d.dirty(left) && !busy && can && d.editable_now(), egui::Button::new(crate::i18n::tr("Guardar cambios")))
            .on_hover_text(crate::i18n::tr("Guarda los cambios de este archivo (Ctrl+S). Se activa solo si hay cambios pendientes."))
            .clicked()
        {
            out.save = true;
        }
        if ui
            .add_enabled(has_text, egui::Button::new(crate::i18n::tr("Buscar")))
            .on_hover_text(crate::i18n::tr("Buscar texto en este archivo (Ctrl+F)"))
            .clicked()
        {
            let s = d.search_mut(left);
            s.open = !s.open;
            s.focus = s.open;
        }
        if ui
            .add_enabled(has_text, egui::Button::new(crate::i18n::tr("Ir a línea")))
            .on_hover_text(crate::i18n::tr("Ir a una línea de este archivo (Ctrl+G)"))
            .clicked()
        {
            let s = d.search_mut(left);
            s.goto_open = !s.goto_open;
            s.goto_focus = s.goto_open;
        }
    });

    if d.search(left).open {
        search_bar(ui, d, left);
    }
    if d.search(left).goto_open {
        goto_bar(ui, d, left);
    }
}

/// Barra de búsqueda de un lado.
pub(super) fn search_bar(ui: &mut Ui, d: &mut DiffView, left: bool) {
    let (mut changed, mut step, mut close) = (false, None::<bool>, false);
    {
        let s = d.search_mut(left);
        ui.horizontal(|ui| {
            ui.label(crate::i18n::tr("Buscar:"));
            let resp = ui.add(
                egui::TextEdit::singleline(&mut s.query)
                    .desired_width(150.0)
                    .hint_text(crate::i18n::tr("texto…")),
            );
            if s.focus {
                resp.request_focus();
                s.focus = false;
            }
            if resp.changed() {
                changed = true;
            }
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                step = Some(!ui.input(|i| i.modifiers.shift));
                resp.request_focus();
            }
            if ui
                .checkbox(&mut s.case, "Aa")
                .on_hover_text(crate::i18n::tr("Distinguir mayúsculas y minúsculas"))
                .changed()
            {
                changed = true;
            }
            if icon_only(ui, Icon::ArrowU, crate::i18n::tr("Coincidencia anterior")).clicked() {
                step = Some(false);
            }
            if icon_only(ui, Icon::ArrowD, crate::i18n::tr("Coincidencia siguiente")).clicked() {
                step = Some(true);
            }
            let label = if s.query.is_empty() {
                String::new()
            } else if s.matches.is_empty() {
                crate::i18n::tr("Sin resultados").to_string()
            } else {
                crate::trf!("{} de {}", _0 = s.cur.map_or(0, |c| c + 1), _1 = s.matches.len())
            };
            ui.label(RichText::new(label).weak().size(12.0));
            if icon_only(ui, Icon::Close, crate::i18n::tr("Cerrar la búsqueda")).clicked() {
                close = true;
            }
        });
    }
    if changed {
        d.run_search(left, false);
        d.search_jump(left);
    }
    if let Some(next) = step {
        d.search_step(left, next);
    }
    if close {
        d.search_mut(left).open = false;
    }
}

/// Barra «Ir a línea» de un lado.
pub(super) fn goto_bar(ui: &mut Ui, d: &mut DiffView, left: bool) {
    let total = d.total_lines(left);
    let (mut go, mut close) = (false, false);
    {
        let s = d.search_mut(left);
        ui.horizontal(|ui| {
            ui.label(crate::i18n::tr("Ir a línea:"));
            let resp = ui.add(
                egui::TextEdit::singleline(&mut s.goto_text)
                    .desired_width(80.0)
                    .hint_text(crate::trf!("1 a {total}", total = total)),
            );
            if s.goto_focus {
                resp.request_focus();
                s.goto_focus = false;
            }
            if resp.changed() {
                s.goto_text.retain(|c| c.is_ascii_digit());
            }
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = true;
            }
            if ui.button(crate::i18n::tr("Ir")).clicked() {
                go = true;
            }
            if icon_only(ui, Icon::Close, crate::i18n::tr("Cerrar")).clicked() {
                close = true;
            }
        });
    }
    if go {
        let result = match d.search(left).goto_text.trim().parse::<usize>() {
            Ok(n) => d.goto_line(left, n),
            Err(_) => Err(crate::i18n::tr("Escribe un número de línea").to_string()),
        };
        d.search_mut(left).goto_err = result.err();
    }
    if let Some(e) = d.search(left).goto_err.clone() {
        ui.label(
            RichText::new(e)
                .color(warn_color(ui.visuals().dark_mode))
                .size(12.0),
        );
    }
    if close {
        let s = d.search_mut(left);
        s.goto_open = false;
        s.goto_err = None;
    }
}

/// Campo editable con la ruta del archivo. Se muestra como texto (con la parte
/// final visible) y pasa a caja de edición al hacer clic. Mientras se escribe
/// ofrece sugerencias del directorio; Enter o perder el foco aplica el cambio
/// y Esc lo cancela y restaura la ruta actual.
fn path_field(
    ui: &mut Ui,
    path_id: egui::Id,
    f: &FileRef,
    palette: &crate::ui::ThemePalette,
    width: f32,
) -> Option<FileChange> {
    let key = f.key();
    let stored: Option<PathEdit> = ui.data(|d| d.get_temp(path_id));
    // Si el archivo del lado cambió (p. ej. desde «Cambiar archivo»), el texto
    // guardado queda obsoleto y se reinicia con la ruta nueva.
    let mut edit = match stored {
        Some(e) if e.source == key => e,
        _ => PathEdit::new(key.clone()),
    };
    if !edit.editing {
        let resp = ui
            .add(
                egui::Label::new(
                    RichText::new(elide(&key, 48))
                        .monospace()
                        .size(11.5)
                        .color(palette.text_primary),
                )
                .truncate()
                .sense(egui::Sense::click()),
            )
            .on_hover_text(crate::trf!("{key}\nHaz clic para editar la ruta y ver sugerencias del directorio.", key = key));
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
        if resp.clicked() {
            edit.editing = true;
            edit.text = key.clone();
            edit.focus_pending = true;
            edit.clear_suggestions();
            ui.ctx().request_repaint();
        }
        ui.data_mut(|d| d.insert_temp(path_id, edit));
        return None;
    }

    let ctx = ui.ctx().clone();
    let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));

    // Sugerencias antes de dibujar el campo para poder aceptar con teclado.
    let query_pre = ensure_path_rows(&mut edit, &f.spec, &ctx);
    let matches_pre = query_pre
        .as_ref()
        .map(|q| path_matches(&edit, q))
        .unwrap_or_default();
    let mut accepted: Option<String> = None;
    if !matches_pre.is_empty() {
        if edit.sel.is_some_and(|i| i >= matches_pre.len()) {
            edit.sel = None;
        }
        let down = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown));
        let up = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp));
        if down {
            edit.sel = Some(match edit.sel {
                None => 0,
                Some(i) => (i + 1) % matches_pre.len(),
            });
        }
        if up {
            edit.sel = Some(match edit.sel {
                None => matches_pre.len() - 1,
                Some(0) => matches_pre.len() - 1,
                Some(i) => i - 1,
            });
        }
        let tab = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab));
        let enter_selected = edit.sel.is_some()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        if tab || enter_selected {
            let idx = edit.sel.unwrap_or(0).min(matches_pre.len() - 1);
            accepted = matches_pre.get(idx).map(|s| s.full.clone());
        }
    }
    if let Some(text) = accepted {
        edit.text = text;
        edit.sel = None;
    }

    let resp = ui.add(
        egui::TextEdit::singleline(&mut edit.text)
            .id(path_id.with("edit"))
            .font(egui::FontId::monospace(11.5))
            .text_color(palette.text_primary)
            .desired_width(width)
            .frame(false)
            .margin(egui::Margin::symmetric(2.0, 0.0)),
    );
    if edit.focus_pending {
        resp.request_focus();
        edit.focus_pending = false;
    }
    if resp.changed() {
        edit.sel = None;
    }

    // Si el texto cambió (tecleo o sugerencia aceptada) refrescar sugerencias.
    let query = ensure_path_rows(&mut edit, &f.spec, &ctx);
    let matches = query
        .as_ref()
        .map(|q| path_matches(&edit, q))
        .unwrap_or_default();

    let mut picked = None;
    if !matches.is_empty() {
        let pop_w = width.clamp(260.0, 480.0);
        let mut pos = resp.rect.left_bottom() + vec2(0.0, 2.0);
        let screen = ctx.screen_rect();
        pos.x = pos.x.min((screen.right() - pop_w - 4.0).max(4.0));
        picked = show_path_suggestions(
            &ctx,
            path_id.with("sugerencias"),
            pos,
            pop_w,
            &matches,
            edit.sel,
            palette,
        );
    }

    let mut change = None;
    if let Some(sug) = picked {
        edit.text = sug;
        edit.sel = None;
        resp.request_focus();
        ctx.request_repaint();
    } else if esc {
        edit.editing = false;
        edit.text = key.clone();
        edit.clear_suggestions();
        resp.surrender_focus();
    } else if resp.lost_focus() {
        edit.editing = false;
        let typed = edit.text.trim().to_string();
        if !typed.is_empty() && typed != key {
            change = Some(FileChange::Path(typed));
        }
        // Se vuelve a mostrar la ruta real; si el cambio se aplica, el
        // siguiente fotograma traerá la nueva clave.
        edit.text = key.clone();
        edit.clear_suggestions();
    }
    ui.data_mut(|d| d.insert_temp(path_id, edit));
    change
}

/// Cabecera de panel dual (26 px): ruta editable + badges [Modified] y [Read/Write]
/// a la izquierda; UTF-8 | LF | lenguaje a la derecha; menú «Cambiar archivo».
#[allow(clippy::too_many_arguments)]
pub(super) fn pane_header(
    ui: &mut Ui,
    label: &str,
    tab_id: u64,
    left: bool,
    f: &FileRef,
    syntax: Option<&str>,
    sites: &[Profile],
    dirty: bool,
    info: Option<&crate::analysis::FileInfo>,
    eol: &str,
) -> Option<FileChange> {
    let mut out = None;
    let palette = crate::ui::ThemePalette::from_mode(if ui.visuals().dark_mode {
        crate::ui::ThemeMode::Dark
    } else {
        crate::ui::ThemeMode::Light
    });
    let path_id = egui::Id::new(("tab_file_path", tab_id, left));
    let header_rect = egui::Frame::none()
        .fill(palette.bg_chrome)
        .inner_margin(egui::Margin::symmetric(6.0, 3.0))
        .show(ui, |ui| {
            ui.set_min_height(20.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(label)
                        .strong()
                        .size(9.5)
                        .color(palette.text_muted),
                );
                let reserve =
                    390.0 + if dirty { 58.0 } else { 0.0 } + if !f.exists { 66.0 } else { 0.0 };
                let path_w = (ui.available_width() - reserve).clamp(80.0, 520.0);
                if let Some(ch) = path_field(ui, path_id, f, &palette, path_w) {
                    out = Some(ch);
                }
                if dirty {
                    egui::Frame::none()
                        .fill(palette.diff_mod_bg)
                        .rounding(3.0)
                        .inner_margin(egui::Margin::symmetric(4.0, 1.0))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(crate::i18n::tr("Modified"))
                                    .size(9.5)
                                    .color(palette.diff_mod_fg),
                            );
                        });
                }
                let rw = f.spec.writable();
                egui::Frame::none()
                    .fill(palette.bg_elevated)
                    .rounding(3.0)
                    .inner_margin(egui::Margin::symmetric(4.0, 1.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(if rw { crate::i18n::tr("Read/Write") } else { crate::i18n::tr("Read-Only") })
                                .size(9.5)
                                .color(palette.text_secondary),
                        );
                    });
                if !f.exists {
                    ui.label(
                        RichText::new(crate::i18n::tr("(no existe)"))
                            .color(warn_color(ui.visuals().dark_mode))
                            .size(10.5),
                    );
                }
                ui.menu_button(crate::i18n::tr("Cambiar archivo"), |ui| {
                    if ui.button(crate::i18n::tr("Elegir archivo local…")).clicked() {
                        if let Some(p) = rfd::FileDialog::new().pick_file() {
                            out = Some(FileChange::Local(p));
                        }
                        ui.close_menu();
                    }
                    if f.spec.is_remote() && ui.button(crate::i18n::tr("Ruta en el servidor…")).clicked() {
                        out = Some(FileChange::Server);
                        ui.close_menu();
                    }
                    if !sites.is_empty() {
                        ui.separator();
                        ui.menu_button(crate::i18n::tr("Desde un sitio guardado"), |ui| {
                            for (i, site) in sites.iter().enumerate() {
                                let kind = match site.kind.as_str() {
                                    "sftp" => "SFTP",
                                    "ftp" => "FTP",
                                    _ => "local",
                                };
                                if ui
                            .button(format!("{} ({kind})", site.name, kind = kind))
                            .on_hover_text(
                                crate::i18n::tr("Pide la ruta del archivo en este sitio y lo carga en este lado"),
                            )
                            .clicked()
                        {
                            out = Some(FileChange::Site(i));
                            ui.close_menu();
                        }
                            }
                        });
                    }
                });
                // Derecha de la cabecera: codificación | saltos | lenguaje.
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(s) = syntax {
                        ui.label(RichText::new(s).size(10.5).color(palette.text_secondary));
                        ui.label(RichText::new("|").size(10.5).color(palette.border_strong));
                    }
                    ui.label(RichText::new(eol).size(10.5).color(palette.text_secondary));
                    ui.label(RichText::new("|").size(10.5).color(palette.border_strong));
                    let enc = info.map(|i| i.encoding.label()).unwrap_or("—");
                    ui.label(RichText::new(enc).size(10.5).color(palette.text_secondary));
                });
            });
        })
        .response
        .rect;
    // Borde inferior de la cabecera (1 px).
    ui.painter().hline(
        header_rect.x_range(),
        header_rect.bottom() - 0.5,
        egui::Stroke::new(1.0_f32, palette.border_subtle),
    );
    out
}

pub(super) const META_LABELS: [&str; 7] = [
    "Tamaño",
    "Modificado",
    "Permisos",
    "Saltos de línea",
    "Fin de archivo",
    "Codificación",
    "Líneas",
];

/// Valores de la tabla de metadatos de un lado (`None` si el archivo no existe).
pub(super) fn meta_fields(d: &DiffView, left: bool) -> Option<[String; 7]> {
    let i = d.info(left)?;
    let eol = d.eol_now(left).unwrap_or(i.eol).label();
    let eol = if d.dirty(left) {
        crate::trf!("{eol} (al guardar)", eol = eol)
    } else {
        eol
    };
    let fin = if d.final_newline_now(left).unwrap_or(i.final_newline) {
        crate::i18n::tr("Con salto de línea final")
    } else {
        crate::i18n::tr("Sin salto de línea final")
    };
    let enc_label = d.encoding(left).label();
    let enc = if d.encoding_changed(left) {
        crate::trf!("{enc_label} (al guardar)", enc_label = enc_label)
    } else {
        enc_label.to_string()
    };
    let modified = fmt_time(i.stat.modified);
    Some([
        crate::trf!("{} ({} bytes)", _0 = human(i.stat.size), _1 = i.stat.size),
        if modified.is_empty() {
            "—".into()
        } else {
            modified
        },
        i.stat.mode.map_or("—".to_string(), |m| format!("{m:04o}")),
        eol,
        fin.to_string(),
        enc.to_string(),
        i.lines.to_string(),
    ])
}

/// Sección única para los metadatos de los dos archivos. Una sola cabecera
/// despliega o colapsa las dos tablas a la vez.
pub(super) fn meta_section(
    ui: &mut Ui,
    d: &DiffView,
    can_l: bool,
    can_r: bool,
    out_l: &mut SideOut,
    out_r: &mut SideOut,
) {
    egui::CollapsingHeader::new(crate::i18n::tr("Metadatos y saltos de línea"))
        .default_open(true)
        .show(ui, |ui| {
            let total = ui.available_width();
            let gut = if d.editable_now() { 58.0 } else { 2.0 };
            let w = ((total - gut) / 2.0).max(220.0);
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(w);
                    side_meta_body(ui, d, true, can_l, out_l);
                });
                ui.add_space(gut);
                ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(w);
                    side_meta_body(ui, d, false, can_r, out_r);
                });
            });
        });
}

/// Metadatos de UN archivo (lo que difiere del otro, en naranja) y botones para
/// convertir sus saltos de línea. Se dibuja dentro de [`meta_section`], que es
/// la que controla el despliegue de ambos lados.
fn side_meta_body(ui: &mut Ui, d: &DiffView, left: bool, can: bool, out: &mut SideOut) {
    let (mine, other) = (meta_fields(d, left), meta_fields(d, !left));
    let gid = if left {
        "meta_grid_izq"
    } else {
        "meta_grid_der"
    };
    let normal = ui.visuals().text_color();
    match &mine {
        None => {
            ui.label(RichText::new(crate::i18n::tr("El archivo no existe todavía.")).weak());
        }
        Some(vals) => {
            egui::Grid::new(gid)
                .num_columns(2)
                .spacing([20.0, 3.0])
                .striped(true)
                .show(ui, |ui| {
                    for (k, name) in META_LABELS.iter().enumerate() {
                        let differs = other.as_ref().is_some_and(|o| o[k] != vals[k]) && k != 6;
                        let color = if differs {
                            warn_color(ui.visuals().dark_mode)
                        } else {
                            normal
                        };
                        ui.label(crate::i18n::tr(name));
                        ui.label(RichText::new(&vals[k]).color(color));
                        ui.end_row();
                    }
                });
        }
    }
    let ok = d.editable_now() && can && d.info(left).is_some();
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(ok, egui::Button::new(crate::i18n::tr("Pasar a LF")))
            .on_hover_text(crate::i18n::tr("Convierte los saltos de línea a LF (Unix y macOS) al guardar"))
            .clicked()
        {
            out.meta = Some(MetaAct::Eol(left, "\n"));
        }
        if ui
            .add_enabled(ok, egui::Button::new(crate::i18n::tr("Pasar a CRLF")))
            .on_hover_text(crate::i18n::tr("Convierte los saltos de línea a CRLF (Windows) al guardar"))
            .clicked()
        {
            out.meta = Some(MetaAct::Eol(left, "\r\n"));
        }
        let trailing = d.final_newline_now(left).unwrap_or(true);
        let text = if trailing {
            crate::i18n::tr("Quitar salto final")
        } else {
            crate::i18n::tr("Poner salto final")
        };
        if ui.add_enabled(ok, egui::Button::new(text)).clicked() {
            out.meta = Some(MetaAct::Trail(left, !trailing));
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(crate::i18n::tr("Codificación:"));
        let current = d.encoding(left);
        ui.add_enabled_ui(ok, |ui| {
            egui::ComboBox::from_id_salt(if left {
                "meta_encoding_izq"
            } else {
                "meta_encoding_der"
            })
            .selected_text(current.label())
            .width(150.0)
            .show_ui(ui, |ui| {
                for enc in Encoding::ALL {
                    if ui.selectable_label(enc == current, enc.label()).clicked() {
                        out.meta = Some(MetaAct::Encoding(left, enc));
                    }
                }
            })
            .response
            .on_hover_text(crate::i18n::tr(
                "Codificación con la que se guardará este archivo. Cambiarla convierte el contenido al guardar.",
            ));
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sugerencias_locales_listan_carpetas_y_archivos_con_el_prefijo() {
        let dir = std::env::temp_dir().join(format!("mirror-mirror-sug-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Proyectos")).unwrap();
        std::fs::write(dir.join("Programa.txt"), "x").unwrap();
        std::fs::write(dir.join("otro.txt"), "x").unwrap();

        let spec = Spec::Local(PathBuf::from("/base"));
        let text = format!("{}{}Pro", dir.display(), std::path::MAIN_SEPARATOR);
        let mut edit = PathEdit::new(text.clone());
        edit.text = text.clone();
        let q = path_query(&spec, &text).unwrap();
        edit.sug_rows = std::sync::Arc::new(list_local_dir(&q.dir));
        let matches = path_matches(&edit, &q);
        let names: Vec<&str> = matches.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["Proyectos", "Programa.txt"]);
        assert!(matches[0].is_dir);
        assert_eq!(
            matches[0].full,
            format!("{}{}Proyectos{}", dir.display(), std::path::MAIN_SEPARATOR, std::path::MAIN_SEPARATOR)
        );
        assert_eq!(
            matches[1].full,
            format!("{}{}Programa.txt", dir.display(), std::path::MAIN_SEPARATOR)
        );

        // Al escribir dentro de la carpeta completa se listan sus hijos.
        let inside = format!("{}{}Proyectos{}/", dir.display(), std::path::MAIN_SEPARATOR, std::path::MAIN_SEPARATOR);
        let qi = path_query(&spec, &inside).unwrap();
        assert_eq!(qi.prefix, "");
        assert_eq!(list_local_dir(&qi.dir).len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sugerencias_remotas_respetan_la_uri_y_el_prefijo() {
        let spec = Spec::Sftp(crate::remote::ConnInfo {
            host: "servidor".into(),
            port: 22,
            user: crate::i18n::tr("usuario").into(),
            password: String::new(),
            auth: crate::remote::Auth::Password,
            key_path: String::new(),
            passphrase: String::new(),
            remote_path: "/var/www/sitio".into(),
            secure: false,
        });
        let base = spec.describe();
        let base = base.trim_end_matches('/');
        let text = format!("{base}/tramites/li");
        let q = path_query(&spec, &text).unwrap();
        assert_eq!(q.dir, "tramites");
        assert_eq!(q.prefix, "li");

        let mut edit = PathEdit::new(text.clone());
        edit.text = text.clone();
        edit.sug_rows = std::sync::Arc::new(vec![
            ("listado.php".into(), false),
            ("lib".into(), true),
            ("otro.txt".into(), false),
        ]);
        let matches = path_matches(&edit, &q);
        let names: Vec<&str> = matches.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["lib", "listado.php"]);
        assert_eq!(matches[0].full, format!("{base}/tramites/lib/", base = base));
        assert_eq!(matches[1].full, format!("{base}/tramites/listado.php", base = base));

        // Una ruta relativa también sugiere y conserva la forma escrita.
        let rel = "tramites/li";
        let qr = path_query(&spec, rel).unwrap();
        assert_eq!(qr.dir, "tramites");
        let mut er = PathEdit::new(rel.into());
        er.text = rel.into();
        er.sug_rows = edit.sug_rows.clone();
        let mr = path_matches(&er, &qr);
        assert_eq!(mr[1].full, "tramites/listado.php");
    }
}
