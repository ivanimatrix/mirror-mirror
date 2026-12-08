use super::*;

/// Rutas (archivos y carpetas) que tienen diferencias, según la última comparación.
/// `Entry::has_diff` ya marca tanto los archivos distintos como las carpetas que los contienen.
pub(crate) fn paths_with_diffs(entries: &[Entry]) -> HashSet<PathBuf> {
    entries
        .iter()
        .filter(|e| e.has_diff)
        .map(|e| e.rel.clone())
        .collect()
}

/// Un lado del listado: cabecera, filtro local y filas del árbol.
#[allow(clippy::too_many_arguments)]
pub(crate) fn tree_side(
    ui: &mut Ui,
    id: &str,
    title: &str,
    t: &mut SideTree,
    diffs: &HashSet<PathBuf>,
    statuses: &HashMap<PathBuf, Status>,
    entries: &[Entry],
    left: bool,
    can_l: bool,
    can_r: bool,
    info: &TreePaneInfo,
    filter: &str,
    selected: &mut HashSet<PathBuf>,
    anchor: &mut Option<(bool, PathBuf)>,
    want_delete: &mut Option<Option<bool>>,
    actions: &mut TreeActions,
    only_diff: bool,
    link: &mut Option<PathBuf>,
    font: &FontId,
    row_h: f32,
    #[cfg(test)]
    dbg_rows: &mut Vec<egui::Rect>,
) {
    let dark = ui.visuals().dark_mode;
    // Búsqueda por ruta de la entrada comparada, sin recorrer `entries` por fila.
    let by_rel: HashMap<&Path, &Entry> =
        entries.iter().map(|e| (e.rel.as_path(), e)).collect();
    let query = filter.trim().to_lowercase();
    let text_filter = !query.is_empty();
    let filtering = text_filter || only_diff;

    // Coincidencias y ancestros que hay que mantener visibles al filtrar.
    let mut matches: HashSet<PathBuf> = HashSet::new();
    let mut ancestors: HashSet<PathBuf> = HashSet::new();
    if filtering {
        for r in &t.rows {
            let name = r
                .rel
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let full = r.rel.to_string_lossy().to_lowercase();
            let text_ok = !text_filter || name.contains(&query) || full.contains(&query);
            let diff_ok = !only_diff
                || diffs.contains(&r.rel)
                || statuses.get(&r.rel).is_some_and(|s| *s != Status::Same);
            if text_ok && diff_ok {
                matches.insert(r.rel.clone());
                let mut parent = r.rel.parent();
                while let Some(p) = parent {
                    if p.as_os_str().is_empty() {
                        break;
                    }
                    ancestors.insert(p.to_path_buf());
                    parent = p.parent();
                }
            }
        }
    }

    // Filas visibles: se ocultan las de una carpeta contraída; al filtrar,
    // los ancestros de una coincidencia se abren sin cambiar el estado real.
    let visible: Vec<usize> = {
        let mut v = Vec::new();
        let mut hide_below: Option<usize> = None;
        for (i, r) in t.rows.iter().enumerate() {
            if let Some(d) = hide_below {
                if r.depth > d {
                    continue;
                }
                hide_below = None;
            }
            if filtering && !matches.contains(&r.rel) && !ancestors.contains(&r.rel) {
                continue;
            }
            v.push(i);
            let open = t.expanded.contains(&r.rel) || ancestors.contains(&r.rel);
            if r.is_dir && !open {
                hide_below = Some(r.depth);
            }
        }
        v
    };

    // Cabecera compacta del panel: lado, protocolo, ruta, rama y recuento.
    let tag_col = match info.protocol {
        "LOCAL" => status_text(Status::RightOnly, dark),
        "SFTP" => status_text(Status::LeftOnly, dark),
        "GIT" => status_text(Status::MetaOnly, dark),
        _ => status_text(Status::Different, dark),
    };
    Frame::none()
        .fill(ui.visuals().widgets.noninteractive.bg_fill)
        .stroke(Stroke::new(
            1.0_f32,
            ui.visuals().widgets.noninteractive.bg_stroke.color,
        ))
        .rounding(4.0)
        .inner_margin(Margin::symmetric(10.0, 7.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(title)
                        .strong()
                        .size(9.5)
                        .color(ui.visuals().weak_text_color()),
                );
                Frame::none()
                    .stroke(Stroke::new(1.0_f32, tag_col))
                    .rounding(3.0)
                    .inner_margin(Margin::symmetric(5.0, 1.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(info.protocol)
                                .strong()
                                .size(9.0)
                                .color(tag_col),
                        );
                    });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if t.loading {
                        ui.spinner();
                    } else {
                        ui.label(
                            RichText::new(format!("{} elementos", t.rows.len()))
                                .weak()
                                .size(10.0),
                        );
                    }
                    if filtering {
                        ui.label(
                            RichText::new(format!("{} coincidencias", matches.len()))
                                .color(tag_col)
                                .size(10.0),
                        );
                    }
                    if info.dirty > 0 {
                        ui.label(
                            RichText::new(format!("{} cambios", info.dirty))
                                .color(warn_color(ui.visuals().dark_mode))
                                .size(10.0),
                        );
                    }
                    if let Some(branch) = &info.branch {
                        ui.label(
                            RichText::new(format!("rama {branch}"))
                                .weak()
                                .size(10.0),
                        );
                    }
                    if t.gitignore.is_some() {
                        ui.checkbox(
                            &mut t.hide_gitignored,
                            RichText::new(".gitignore").size(10.0),
                        )
                        .on_hover_text(
                            "Oculta las rutas de este lado que figuran en su .gitignore",
                        );
                    }
                });
            });
            let path = if info.path.is_empty() {
                t.label.as_str()
            } else {
                info.path.as_str()
            };
            ui.add(
                egui::Label::new(
                    RichText::new(path)
                        .monospace()
                        .size(10.0)
                        .color(ui.visuals().weak_text_color()),
                )
                .truncate(),
            );
            if let Some(e) = &t.error {
                ui.label(RichText::new(e).color(warn_color(ui.visuals().dark_mode)).size(11.0));
            }
        });

    let mut toggle: Option<PathBuf> = None;
    let scroll_offset = t.scroll_to.as_ref().and_then(|rel| {
        visible
            .iter()
            .position(|&i| t.rows[i].rel == *rel)
            .map(|row| (row as f32 * row_h - ui.available_height() / 2.0).max(0.0))
    });
    if scroll_offset.is_some() {
        // Solo se consuma cuando la fila ya está cargada y visible.
        t.scroll_to = None;
    }

    ui.add_space(2.0);
    if visible.is_empty() {
        if t.error.is_none() {
            ui.add_space(8.0);
            let text = if filtering {
                "Sin coincidencias en lo listado."
            } else if t.loading {
                "Listando…"
            } else {
                "Elige una carpeta para ver su contenido."
            };
            ui.label(RichText::new(text).weak().size(11.5));
        }
        return;
    }

    ui.push_id(id, |ui| {
        let fg = ui.visuals().text_color();
        let dim = ui.visuals().weak_text_color();
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut area = egui::ScrollArea::vertical()
                .id_salt(id)
                .auto_shrink([false, false]);
            if let Some(off) = scroll_offset {
                area = area.vertical_scroll_offset(off);
            }
            area.show_rows(ui, row_h, visible.len(), |ui, range| {
                for &i in &visible[range] {
                    let r = &t.rows[i];
                    let (rect, resp) = ui.allocate_exact_size(
                        vec2(ui.available_width(), row_h),
                        Sense::click_and_drag(),
                    );
                    #[cfg(test)]
                    dbg_rows.push(rect);
                    let resp = resp.on_hover_text(r.rel.display().to_string());
                    let p = ui.painter().clone();
                    let name = r
                        .rel
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let has_diff = diffs.contains(&r.rel);
                    let st = statuses.get(&r.rel).copied();
                    // Sin tinte de fila: el color del estado va en el nombre y en el glifo.
                    if resp.hovered() {
                        p.rect_filled(
                            rect,
                            0.0,
                            egui::Color32::from_rgba_unmultiplied(128, 128, 128, if dark { 22 } else { 30 }),
                        );
                    }
                    if selected.contains(&r.rel) {
                        let sel = ui.visuals().selection;
                        p.rect_filled(rect, 0.0, sel.bg_fill.gamma_multiply(0.38));
                        p.rect_filled(
                            egui::Rect::from_min_size(rect.min, vec2(2.0, rect.height())),
                            0.0,
                            sel.stroke.color,
                        );
                    }
                    let meta = Meta {
                        size: r.size,
                        modified: r.modified,
                        mode: None,
                    };
                    let open = t.expanded.contains(&r.rel) || ancestors.contains(&r.rel);
                    let name_col = match st {
                        Some(s) if s != Status::Same => status_text(s, dark),
                        _ if has_diff => status_text(Status::Different, dark),
                        _ => fg,
                    };
                    let meta_left = paint_side(
                        &p, rect, &name, r.depth, r.is_dir, open, &meta, false, has_diff, fg, dim,
                        font, name_col, true,
                    );
                    // Galón de despliegue para las carpetas (el icono de carpeta
                    // también alterna, de modo que no se pierde el clic habitual).
                    if r.is_dir {
                        let x = rect.left() + 7.0 + r.depth as f32 * TREE_INDENT;
                        let y = rect.center().y;
                        let st = Stroke::new(
                            1.4_f32,
                            if has_diff {
                                status_text(Status::Different, dark)
                            } else {
                                dim
                            },
                        );
                        if open {
                            p.line_segment(
                                [egui::pos2(x - 3.5, y - 1.5), egui::pos2(x, y + 2.0)],
                                st,
                            );
                            p.line_segment(
                                [egui::pos2(x, y + 2.0), egui::pos2(x + 3.5, y - 1.5)],
                                st,
                            );
                        } else {
                            p.line_segment(
                                [egui::pos2(x - 1.5, y - 3.5), egui::pos2(x + 2.0, y)],
                                st,
                            );
                            p.line_segment(
                                [egui::pos2(x + 2.0, y), egui::pos2(x - 1.5, y + 3.5)],
                                st,
                            );
                        }
                    }
                    // Las carpetas sin diferencias no llevan glifo: el mockup deja
                    // el hueco limpio y reserva los estados para lo que cambia.
                    if let Some(st) = st.filter(|s| !r.is_dir || *s != Status::Same || has_diff) {
                        let glyph = match st {
                            Status::Same if has_diff => Icon::Neq,
                            Status::Same => Icon::Eq,
                            Status::Different => Icon::Neq,
                            Status::MetaOnly => Icon::Approx,
                            Status::EolOnly => Icon::Return,
                            Status::LeftOnly => Icon::TriL,
                            Status::RightOnly => Icon::TriR,
                        };
                        let col = name_col;
                        let icon_rect = egui::Rect::from_center_size(
                            egui::pos2(meta_left - 16.0, rect.center().y),
                            vec2(12.0, 12.0),
                        );
                        paint_icon(&p, icon_rect, glyph, col);
                    }

                    // ¿El clic fue sobre el galón o el icono de la carpeta?
                    let on_tri = |side: egui::Rect| -> bool {
                        let x0 = side.left() + 2.0 + r.depth as f32 * TREE_INDENT;
                        let x1 = side.left() + 28.0 + r.depth as f32 * TREE_INDENT;
                        ui.input(|inp| inp.pointer.interact_pos()).is_some_and(|pp| {
                            egui::Rect::from_min_max(
                                egui::pos2(x0, side.top()),
                                egui::pos2(x1, side.bottom()),
                            )
                            .contains(pp)
                        })
                    };
                    if resp.clicked() {
                        let cmd = ui.input(|i| i.modifiers.command);
                        let shift = ui.input(|i| i.modifiers.shift);
                        if r.is_dir && on_tri(rect) {
                            toggle = Some(r.rel.clone());
                        } else if shift {
                            let ai = anchor
                                .as_ref()
                                .filter(|(l, _)| *l == left)
                                .and_then(|(_, arel)| {
                                    visible.iter().position(|&vi| &t.rows[vi].rel == arel)
                                });
                            match ai.and_then(|ai| {
                                visible.iter().position(|&vi| vi == i).map(|ci| (ai, ci))
                            }) {
                                Some((ai, ci)) => {
                                    let (lo, hi) = (ai.min(ci), ai.max(ci));
                                    selected.clear();
                                    for &vi in &visible[lo..=hi] {
                                        selected.insert(t.rows[vi].rel.clone());
                                    }
                                    *anchor = Some((left, r.rel.clone()));
                                }
                                None => {
                                    selected.clear();
                                    selected.insert(r.rel.clone());
                                    *anchor = Some((left, r.rel.clone()));
                                }
                            }
                        } else if cmd {
                            if !selected.remove(&r.rel) {
                                selected.insert(r.rel.clone());
                            }
                            *anchor = Some((left, r.rel.clone()));
                        } else {
                            selected.clear();
                            selected.insert(r.rel.clone());
                            *anchor = Some((left, r.rel.clone()));
                            // Enlace: el otro panel debe mostrar esta misma ruta.
                            *link = Some(r.rel.clone());
                        }
                    }
                    if r.is_dir && resp.double_clicked() && !on_tri(rect) {
                        toggle = Some(r.rel.clone());
                    }

                    // Clic derecho: menú contextual del lado pulsado.
                    let entry = by_rel.get(r.rel.as_path()).copied();
                    let in_this = if left {
                        entry.and_then(|e| e.left.as_ref()).is_some()
                    } else {
                        entry.and_then(|e| e.right.as_ref()).is_some()
                    };
                    let both = entry
                        .map(|e| e.left.is_some() && e.right.is_some())
                        .unwrap_or(false);
                    let can_this = if left { can_l } else { can_r };
                    let can_other = if left { can_r } else { can_l };
                    // Doble clic en un archivo presente en ambos lados: ver diferencias.
                    if !r.is_dir && resp.double_clicked() && both {
                        actions.diff = Some(r.rel.clone());
                    }
                    resp.context_menu(|ui| {
                        // El menú actúa sobre la fila pulsada si no estaba seleccionada.
                        if !selected.contains(&r.rel) {
                            selected.clear();
                            selected.insert(r.rel.clone());
                            *anchor = Some((left, r.rel.clone()));
                        }
                        ui.label(
                            RichText::new(if left {
                                "LADO IZQUIERDO"
                            } else {
                                "LADO DERECHO"
                            })
                            .strong()
                            .size(9.0)
                            .color(ui.visuals().weak_text_color()),
                        );
                        ui.separator();
                        let copy_label = if left {
                            "Copiar a la derecha"
                        } else {
                            "Copiar a la izquierda"
                        };
                        if ui
                            .add_enabled(
                                can_other && in_this,
                                egui::Button::new(copy_label),
                            )
                            .clicked()
                        {
                            actions.copy = Some(left);
                            ui.close_menu();
                        }
                        if !r.is_dir
                            && ui
                                .add_enabled(both, egui::Button::new("Ver diferencias"))
                                .clicked()
                        {
                            actions.diff = Some(r.rel.clone());
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(can_this, egui::Button::new("Nueva carpeta…"))
                            .clicked()
                        {
                            let parent = if r.is_dir {
                                r.rel.clone()
                            } else {
                                r.rel.parent().map(|p| p.to_path_buf()).unwrap_or_default()
                            };
                            actions.manage = Some(ManagePrompt {
                                left,
                                act: ManageAct::NewDir,
                                rel: parent,
                                name: String::new(),
                                is_dir: true,
                                error: None,
                                focus: true,
                            });
                            ui.close_menu();
                        }
                        if ui
                            .add_enabled(can_this, egui::Button::new("Nuevo archivo…"))
                            .clicked()
                        {
                            let parent = if r.is_dir {
                                r.rel.clone()
                            } else {
                                r.rel.parent().map(|p| p.to_path_buf()).unwrap_or_default()
                            };
                            actions.manage = Some(ManagePrompt {
                                left,
                                act: ManageAct::NewFile,
                                rel: parent,
                                name: String::new(),
                                is_dir: false,
                                error: None,
                                focus: true,
                            });
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(
                                can_this,
                                egui::Button::new("Renombrar…"),
                            )
                            .clicked()
                        {
                            let name = r
                                .rel
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_default();
                            actions.manage = Some(ManagePrompt {
                                left,
                                act: ManageAct::Rename,
                                rel: r.rel.clone(),
                                name,
                                is_dir: r.is_dir,
                                error: None,
                                focus: true,
                            });
                            ui.close_menu();
                        }
                        if selected.len() > 1 {
                            if ui
                                .add_enabled(
                                    can_this,
                                    egui::Button::new(format!(
                                        "Borrar selección… ({} elementos)",
                                        selected.len()
                                    )),
                                )
                                .clicked()
                            {
                                *want_delete = Some(Some(left));
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(
                                    can_this,
                                    egui::Button::new("Borrar solo este…"),
                                )
                                .clicked()
                            {
                                actions.manage = Some(ManagePrompt {
                                    left,
                                    act: ManageAct::Delete,
                                    rel: r.rel.clone(),
                                    name: String::new(),
                                    is_dir: r.is_dir,
                                    error: None,
                                    focus: true,
                                });
                                ui.close_menu();
                            }
                        } else if ui
                            .add_enabled(
                                can_this,
                                egui::Button::new("Borrar…"),
                            )
                            .clicked()
                        {
                            actions.manage = Some(ManagePrompt {
                                left,
                                act: ManageAct::Delete,
                                rel: r.rel.clone(),
                                name: String::new(),
                                is_dir: r.is_dir,
                                error: None,
                                focus: true,
                            });
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(entry.is_some(), egui::Button::new("Propiedades…"))
                            .clicked()
                        {
                            actions.properties = Some((left, r.rel.clone()));
                            ui.close_menu();
                        }
                        if ui
                            .add_enabled(
                                !entries.is_empty(),
                                egui::Button::new("Sincronización…"),
                            )
                            .clicked()
                        {
                            actions.sync = true;
                            ui.close_menu();
                        }
                    });
                }
            });
        });
    });

    if let Some(rel) = toggle {
        if !t.expanded.remove(&rel) {
            t.expanded.insert(rel);
        } else {
            // Al contraer manualmente se abandona «Expandir todo».
            t.expand_all = false;
        }
    }
}
