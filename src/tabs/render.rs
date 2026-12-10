use super::*;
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
    /// Pasar las líneas seleccionadas hacia este lado.
    pub(crate) sel: bool,
    /// Reemplazar este archivo por el del otro lado.
    pub(crate) copy: bool,
    pub(crate) change: Option<FileChange>,
    pub(crate) meta: Option<MetaAct>,
}

/// Panel de un archivo (izquierdo o derecho): todo lo que es de ese lado.
#[allow(clippy::too_many_arguments)]
pub(super) fn side_panel(
    ui: &mut Ui,
    left: bool,
    d: &mut DiffView,
    f: &FileRef,
    can: bool,
    busy: bool,
    out: &mut SideOut,
    remote_profiles: &[Profile],
) {
    let title = if left { "Izquierda" } else { "Derecha" };
    let other = if left { "la derecha" } else { "la izquierda" };
    let syntax = if left {
        d.syntax_l.clone()
    } else {
        d.syntax_r.clone()
    };
    // El panel de columnas usa espaciado 0 para alinearse; aquí lo restauramos
    // para que el nombre, el lenguaje y el botón no queden pegados.
    ui.spacing_mut().item_spacing.x = 6.0;
    if let Some(ch) = pane_header(ui, title, f, syntax.as_deref(), remote_profiles) {
        out.change = Some(ch);
    }

    let dirty_any = d.dirty_l || d.dirty_r;
    let has_text = d.note.is_none();
    let has_sel = d.editable_now() && d.selection_has_changes();
    let toward = if left { Icon::ArrowL } else { Icon::ArrowR };
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(d.dirty(left) && !busy && can && d.editable_now(), egui::Button::new("Guardar cambios"))
            .on_hover_text("Guarda los cambios de este archivo (Ctrl+S). Se activa solo si hay cambios pendientes.")
            .clicked()
        {
            out.save = true;
        }
        if ui
            .add_enabled(has_text, egui::Button::new("Buscar"))
            .on_hover_text("Buscar texto en este archivo (Ctrl+F)")
            .clicked()
        {
            let s = d.search_mut(left);
            s.open = !s.open;
            s.focus = s.open;
        }
        if ui
            .add_enabled(has_text, egui::Button::new("Ir a línea"))
            .on_hover_text("Ir a una línea de este archivo (Ctrl+G)")
            .clicked()
        {
            let s = d.search_mut(left);
            s.goto_open = !s.goto_open;
            s.goto_focus = s.goto_open;
        }
        ui.separator();
        if icon_button(ui, toward, "Pasar selección", has_sel && can)
            .on_hover_text(format!("Pasa las líneas seleccionadas de {other} a este archivo"))
            .clicked()
        {
            out.sel = true;
        }
        if icon_button(ui, toward, "Copiar archivo completo", !dirty_any && !busy && can && d.editable_now())
            .on_hover_text(format!("Reemplaza este archivo por el de {other}"))
            .clicked()
        {
            out.copy = true;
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
            ui.label("Buscar:");
            let resp = ui.add(
                egui::TextEdit::singleline(&mut s.query)
                    .desired_width(150.0)
                    .hint_text("texto…"),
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
                .on_hover_text("Distinguir mayúsculas y minúsculas")
                .changed()
            {
                changed = true;
            }
            if icon_only(ui, Icon::ArrowU, "Coincidencia anterior").clicked() {
                step = Some(false);
            }
            if icon_only(ui, Icon::ArrowD, "Coincidencia siguiente").clicked() {
                step = Some(true);
            }
            let label = if s.query.is_empty() {
                String::new()
            } else if s.matches.is_empty() {
                "Sin resultados".to_string()
            } else {
                format!("{} de {}", s.cur.map_or(0, |c| c + 1), s.matches.len())
            };
            ui.label(RichText::new(label).weak().size(12.0));
            if icon_only(ui, Icon::Close, "Cerrar la búsqueda").clicked() {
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
            ui.label("Ir a línea:");
            let resp = ui.add(
                egui::TextEdit::singleline(&mut s.goto_text)
                    .desired_width(80.0)
                    .hint_text(format!("1 a {total}")),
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
            if ui.button("Ir").clicked() {
                go = true;
            }
            if icon_only(ui, Icon::Close, "Cerrar").clicked() {
                close = true;
            }
        });
    }
    if go {
        let result = match d.search(left).goto_text.trim().parse::<usize>() {
            Ok(n) => d.goto_line(left, n),
            Err(_) => Err("Escribe un número de línea".to_string()),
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

/// Cabecera de un lado: nombre, ruta, lenguaje y menú «Cambiar archivo».
pub(super) fn pane_header(
    ui: &mut Ui,
    label: &str,
    f: &FileRef,
    syntax: Option<&str>,
    sites: &[Profile],
) -> Option<FileChange> {
    let mut out = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(label).strong());
        ui.add(egui::Label::new(RichText::new(f.name()).strong()).truncate())
            .on_hover_text(f.key());
        if !f.exists {
            ui.label(
                RichText::new("(no existe: se creará al guardar)")
                    .color(warn_color(ui.visuals().dark_mode))
                    .size(12.0),
            );
        }
        if let Some(s) = syntax {
            ui.label(RichText::new(s).weak().size(12.0));
        }
        ui.menu_button("Cambiar archivo", |ui| {
            if ui.button("Elegir archivo local…").clicked() {
                if let Some(p) = rfd::FileDialog::new().pick_file() {
                    out = Some(FileChange::Local(p));
                }
                ui.close_menu();
            }
            if f.spec.is_remote() && ui.button("Ruta en el servidor…").clicked() {
                out = Some(FileChange::Server);
                ui.close_menu();
            }
            if !sites.is_empty() {
                ui.separator();
                ui.menu_button("Desde un sitio guardado", |ui| {
                    for (i, site) in sites.iter().enumerate() {
                        let kind = match site.kind.as_str() {
                            "sftp" => "SFTP",
                            "ftp" => "FTP",
                            _ => "local",
                        };
                        if ui
                            .button(format!("{} ({kind})", site.name))
                            .on_hover_text(
                                "Pide la ruta del archivo en este sitio y lo carga en este lado",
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
    });
    ui.add(egui::Label::new(RichText::new(elide(&f.key(), 70)).weak().size(11.0)).truncate())
        .on_hover_text(f.key());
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
        format!("{eol} (al guardar)")
    } else {
        eol
    };
    let fin = if d.final_newline_now(left).unwrap_or(i.final_newline) {
        "Con salto de línea final"
    } else {
        "Sin salto de línea final"
    };
    let enc = if !i.utf8 {
        "No es UTF-8"
    } else if i.bom {
        "UTF-8 con BOM"
    } else {
        "UTF-8"
    };
    let modified = fmt_time(i.stat.modified);
    Some([
        format!("{} ({} bytes)", human(i.stat.size), i.stat.size),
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
    egui::CollapsingHeader::new("Metadatos y saltos de línea")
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
            ui.label(RichText::new("El archivo no existe todavía.").weak());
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
                        ui.label(*name);
                        ui.label(RichText::new(&vals[k]).color(color));
                        ui.end_row();
                    }
                });
        }
    }
    let ok = d.editable_now() && can && d.info(left).is_some();
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(ok, egui::Button::new("Pasar a LF"))
            .on_hover_text("Convierte los saltos de línea a LF (Unix y macOS) al guardar")
            .clicked()
        {
            out.meta = Some(MetaAct::Eol(left, "\n"));
        }
        if ui
            .add_enabled(ok, egui::Button::new("Pasar a CRLF"))
            .on_hover_text("Convierte los saltos de línea a CRLF (Windows) al guardar")
            .clicked()
        {
            out.meta = Some(MetaAct::Eol(left, "\r\n"));
        }
        let trailing = d.final_newline_now(left).unwrap_or(true);
        let text = if trailing {
            "Quitar salto final"
        } else {
            "Poner salto final"
        };
        if ui.add_enabled(ok, egui::Button::new(text)).clicked() {
            out.meta = Some(MetaAct::Trail(left, !trailing));
        }
    });
}
