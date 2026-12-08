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

impl App {
    /// Cierra el buscador y centra los paneles en el elemento elegido.
    pub(crate) fn search_window(&mut self, ctx: &egui::Context) {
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
}
