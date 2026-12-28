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
    /// Ventana única de sincronización: opciones a la izquierda y plan a la
    /// derecha, con simulación previa obligatoria antes de escribir.
    pub(crate) fn sync_window_main(&mut self, p: &mut SyncPrompt, ctx: &egui::Context) {
        let (Some(spec_l), Some(spec_r)) = (&self.spec_l, &self.spec_r) else {
            p.error = Some(crate::i18n::tr("No hay comparación cargada").into());
            p.step = 2;
            return;
        };
        let can_l = spec_l.accepts_changes();
        let can_r = spec_r.accepts_changes();
        let dark = ctx.style().visuals.dark_mode;
        let palette = crate::ui::palette_for(ctx);
        let card_bg = palette.bg_chrome;
        let border = palette.border_subtle;

        // Descripciones de origen y destino según el modo.
        let left_desc = spec_l.describe();
        let right_desc = spec_r.describe();
        let (src_side, dst_side, src_fallback, dst_fallback) = match p.options.mode {
            SyncMode::LeftToRight => (crate::i18n::tr("Izquierda"), crate::i18n::tr("Derecha"), &left_desc, &right_desc),
            SyncMode::RightToLeft => (crate::i18n::tr("Derecha"), crate::i18n::tr("Izquierda"), &right_desc, &left_desc),
            SyncMode::Bidirectional => (crate::i18n::tr("Ambos lados"), crate::i18n::tr("Ambos lados"), &left_desc, &right_desc),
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
        let any_action = p.options.copy_new
            || p.options.update_modified
            || p.options.delete_orphans
            || p.options.rename_moves;
        let dst_branches: Vec<&str> = match p.options.mode {
            SyncMode::LeftToRight => match spec_r {
                Spec::Git { branch, .. } => vec![branch.as_str()],
                _ => Vec::new(),
            },
            SyncMode::RightToLeft => match spec_l {
                Spec::Git { branch, .. } => vec![branch.as_str()],
                _ => Vec::new(),
            },
            SyncMode::Bidirectional => [spec_l, spec_r]
                .into_iter()
                .filter_map(|s| match s {
                    Spec::Git { branch, .. } => Some(branch.as_str()),
                    _ => None,
                })
                .collect(),
        };
        if !dst_branches.is_empty() && p.commit_message.trim().is_empty() {
            p.commit_message = crate::trf!("Sincronizar cambios desde {src_desc} en {}", src_desc = src_desc, _0 = dst_branches
                    .iter()
                    .map(|b| format!("«{b}»"))
                    .collect::<Vec<_>>()
                    .join(", "));
        }

        let mut close = false;
        let mut run_dry = false;
        let mut execute = false;
        let mut open = true;

        let screen = ctx.screen_rect().size();
        // Mitad del ancho de la ventana principal y 15 % menos de alto.
        let w = (screen.x * 0.50).clamp(600.0, 760.0);
        let h = (screen.y * 0.80).clamp(500.0, screen.y * 0.86);
        crate::app::show_ide_modal(
            ctx,
            &palette,
            "sync-window",
            crate::i18n::tr("Sincronización"),
            vec2(w, h),
            &mut open,
            |ui| {
                // El contenido fija el tamaño: evita que la ventana se encoja o
                // crezca cuadro a cuadro (la "animación" al abrir).
                ui.set_min_size(vec2((w - 26.0).max(540.0), (h - 56.0).max(440.0)));
                ui.style_mut().animation_time = 0.0;
                // Cabecera con pasos.
                ui.horizontal(|ui| {
                    ui.label(RichText::new(crate::i18n::tr("Sincronización")).strong().size(17.0));
                    ui.add_space(8.0);
                    let step = if p.plan.is_some() { 2 } else { 1 };
                    for (n, name) in [(1, crate::i18n::tr("Opciones")), (2, crate::i18n::tr("Plan")), (3, crate::i18n::tr("Ejecutar"))] {
                        let active = n <= step;
                        let col = if active {
                            ui.visuals().selection.bg_fill
                        } else {
                            ui.visuals().weak_text_color()
                        };
                        ui.label(RichText::new(format!("{n}", n = n)).strong().size(10.5).color(col));
                        ui.label(RichText::new(name).size(11.5).color(col));
                        if n < 3 {
                            ui.label(RichText::new("-").weak().size(10.5));
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(if p.plan.is_some() {
                                crate::i18n::tr("revisa el plan antes de ejecutar")
                            } else {
                                crate::i18n::tr("nada se escribe hasta confirmar")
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
                let card_w = ((ui.available_width() - gap - 2.0 * spacing) / 2.0).max(220.0);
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
                                        RichText::new(proto_label(desc))
                                            .strong()
                                            .size(10.0)
                                            .color(dot),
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
                            side_card(ui, crate::i18n::tr("Origen"), src_side, &src_desc, true);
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
                            side_card(ui, crate::i18n::tr("Destino"), dst_side, &dst_desc, false);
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
                        section_label(ui, crate::i18n::tr("MODO DE SINCRONIZACIÓN"));
                        let r = ui.radio_value(
                            &mut p.options.mode,
                            SyncMode::LeftToRight,
                            crate::i18n::tr("Izquierda -> Derecha"),
                        );
                        let r2 = ui.radio_value(
                            &mut p.options.mode,
                            SyncMode::RightToLeft,
                            crate::i18n::tr("Derecha -> Izquierda"),
                        );
                        let r3 = ui.radio_value(
                            &mut p.options.mode,
                            SyncMode::Bidirectional,
                            crate::i18n::tr("Bidireccional"),
                        );
                        if r.changed() || r2.changed() || r3.changed() {
                            p.plan = None;
                            p.commit_message.clear();
                        }
                        if p.options.mode == SyncMode::Bidirectional {
                            ui.label(RichText::new(crate::i18n::tr("los conflictos se omiten")).weak().size(10.0));
                        }
                        if !mode_ok {
                            ui.label(
                                RichText::new(crate::i18n::tr("El destino no puede recibir cambios"))
                                    .color(warn_color(dark))
                                    .size(11.0),
                            );
                        }

                        ui.add_space(6.0);
                        section_label(ui, crate::i18n::tr("OPCIONES"));
                        let c1 = ui.checkbox(
                            &mut p.options.copy_new,
                            crate::i18n::tr("Copiar archivos nuevos"),
                        );
                        let c2 = ui.checkbox(
                            &mut p.options.update_modified,
                            crate::i18n::tr("Actualizar archivos modificados"),
                        );
                        let c3 = ui.checkbox(
                            &mut p.options.delete_orphans,
                            crate::i18n::tr("Eliminar archivos inexistentes en el origen"),
                        );
                        let c4 = ui.checkbox(
                            &mut p.options.rename_moves,
                            crate::i18n::tr("Renombrar/mover cuando el contenido idéntico ya está en el destino"),
                        );
                        if c1.changed() || c2.changed() || c3.changed() || c4.changed() {
                            p.plan = None;
                        }
                        if !dst_branches.is_empty() {
                            ui.add_space(6.0);
                            section_label(ui, crate::i18n::tr("COMMIT EN LA RAMA"));
                            ui.label(
                                RichText::new(
                                    crate::i18n::tr("Los cambios en la rama de destino se guardarán en un commit."),
                                )
                                .weak()
                                .size(10.5),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut p.commit_message)
                                    .desired_width(f32::INFINITY)
                                    .hint_text(crate::i18n::tr("Mensaje del commit")),
                            );
                        }
                        if !any_action {
                            ui.label(
                                RichText::new(
                                    crate::i18n::tr("Selecciona al menos una opción (copiar, actualizar o eliminar)."),
                                )
                                .color(warn_color(dark))
                                .size(11.0),
                            );
                        }

                        ui.add_space(6.0);
                        section_label(ui, crate::i18n::tr("EXCLUSIONES"));
                        let ex = ui.add(
                            egui::TextEdit::multiline(&mut p.options.exclusions)
                                .desired_width(f32::INFINITY)
                                .desired_rows(7)
                                .hint_text("*.tmp\nnode_modules/\n.git/\n*.log"),
                        );
                        if ex.changed() {
                            p.plan = None;
                        }
                        ui.label(RichText::new(crate::i18n::tr("Patrones glob, uno por línea.")).weak().size(10.0));

                        ui.add_space(8.0);
                        if p.loading {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new(crate::i18n::tr("Calculando simulación…")).weak().size(11.0));
                            });
                        } else {
                            let label = if p.plan.is_some() {
                                crate::i18n::tr("Volver a simular")
                            } else {
                                crate::i18n::tr("Simular (dry-run)")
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
                                RichText::new(crate::i18n::tr("El dry-run no escribe nada."))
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
                        section_label(ui, crate::i18n::tr("RESUMEN DEL PLAN"));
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
                                        .rounding(4.0)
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
                            stat(ui, format!("{}", stats.copy_new), crate::i18n::tr("nuevos"), status_text(Status::RightOnly, dark));
                            ui.add_space(6.0);
                            stat(ui, format!("{}", stats.update), crate::i18n::tr("actualizados"), status_text(Status::LeftOnly, dark));
                            ui.add_space(6.0);
                            stat(ui, format!("{}", stats.delete), crate::i18n::tr("eliminados"), status_text(Status::Different, dark));
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            stat(ui, format!("{}", stats.conflict), crate::i18n::tr("conflictos"), warn_color(dark));
                            ui.add_space(6.0);
                            stat(ui, format!("{}", stats.skip), crate::i18n::tr("omitidos"), ui.visuals().weak_text_color());
                            ui.add_space(6.0);
                            stat(ui, format_bytes(stats.bytes), crate::i18n::tr("espacio est."), ui.visuals().text_color());
                        });
                        if has_plan && stats.rename > 0 {
                            ui.label(
                                RichText::new(crate::trf!("{} renombrado(s)/movimiento(s) dentro del destino", _0 = stats.rename))
                                .size(10.5)
                                .weak(),
                            );
                        }

                        if has_plan && stats.delete > 0 {
                            ui.add_space(6.0);
                            Frame::none()
                                .fill(status_color(Status::Different, dark))
                                .stroke(Stroke::new(1.0_f32, status_text(Status::Different, dark)))
                                .rounding(0.0)
                                .inner_margin(Margin::symmetric(8.0, 5.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(crate::trf!("Se eliminarán {} archivos en el destino. Esta acción no se puede deshacer.", _0 = stats.delete))
                                        .color(warn_color(dark))
                                        .size(11.0),
                                    );
                                });
                        }
                        if has_plan && stats.conflict > 0 {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    crate::i18n::tr("Hay conflictos (modificados en ambos lados); se omitirán en modo bidireccional."),
                                )
                                .color(warn_color(dark))
                                .size(10.5),
                            );
                        }

                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(crate::i18n::tr("PLAN DE ACCIONES")).strong().size(9.5).color(ui.visuals().weak_text_color()));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if let Some(plan) = &p.plan {
                                    if plan.remote {
                                        ui.label(RichText::new(crate::i18n::tr("remoto")).weak().size(10.0));
                                    }
                                    ui.label(
                                        RichText::new(crate::trf!("{} acciones · ordenadas por ruta", _0 = plan.items.len()))
                                        .weak()
                                        .size(10.0),
                                    );
                                }
                            });
                        });
                        if p.plan.is_none() {
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(crate::i18n::tr("Pulsa «Simular» para calcular el plan."))
                                    .weak()
                                    .size(11.5),
                            );
                            ui.label(
                                RichText::new(crate::i18n::tr("Verás cada acción y su tamaño antes de escribir nada."))
                                    .weak()
                                    .size(10.5),
                            );
                        } else if let Some(plan) = &mut p.plan {
                            let items = &plan.items;
                            let selected = &mut plan.selected;
                            let inset = 6.0;
                            let gap = 12.0;
                            let check_w = 22.0;
                            let action_w = 96.0;
                            let size_w = 62.0;
                            let route_w = (rw - inset - check_w - action_w - size_w - 3.0 * gap)
                                .max(80.0);
                            ui.horizontal(|ui| {
                                if ui.small_button(crate::i18n::tr("Todas")).clicked() {
                                    selected.clear();
                                    selected.extend(0..items.len());
                                }
                                if ui.small_button(crate::i18n::tr("Ninguna")).clicked() {
                                    selected.clear();
                                }
                                ui.label(
                                    RichText::new(crate::trf!("{} de {} acciones seleccionadas", _0 = selected.len(), _1 = items.len()))
                                    .weak()
                                    .size(10.0),
                                );
                            });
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
                                cell(ui, check_w, RichText::new(crate::i18n::tr("Sel.")).strong().size(10.5), false);
                                ui.add_space(gap);
                                cell(ui, action_w, RichText::new(crate::i18n::tr("Acción")).strong().size(10.5), false);
                                ui.add_space(gap);
                                cell(ui, route_w, RichText::new(crate::i18n::tr("Ruta")).strong().size(10.5), false);
                                ui.add_space(gap);
                                cell(ui, size_w, RichText::new(crate::i18n::tr("Tamaño")).strong().size(10.5), true);
                            });
                            ui.separator();
                            // La rejilla ocupa el alto restante de su columna.
                            let plan_h = ui.available_height().clamp(200.0, 640.0);
                            egui::ScrollArea::vertical()
                                .id_salt("sync_plan_table")
                                .auto_shrink([false, false])
                                .max_height(plan_h)
                                .show_rows(ui, row_h, items.len(), |ui, range| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    for i in range {
                                        let item = &items[i];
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
                                            SyncAction::CopyNew => (crate::i18n::tr("Copiar (nuevo)"), status_text(Status::RightOnly, dark)),
                                            SyncAction::Update => (crate::i18n::tr("Actualizar"), status_text(Status::LeftOnly, dark)),
                                            SyncAction::Delete => (crate::i18n::tr("Eliminar"), status_text(Status::Different, dark)),
                                            SyncAction::Rename => (crate::i18n::tr("Renombrar/mover"), status_text(Status::MetaOnly, dark)),
                                            SyncAction::Skip => (crate::i18n::tr("Omitir"), ui.visuals().weak_text_color()),
                                            SyncAction::Conflict => (crate::i18n::tr("Conflicto"), warn_color(dark)),
                                        };
                                        ui.scope_builder(
                                            egui::UiBuilder::new()
                                                .max_rect(rect)
                                                .layout(Layout::left_to_right(Align::Center)),
                                            |ui| {
                                                ui.add_space(inset);
                                                let mut checked = selected.contains(&i);
                                                if ui.checkbox(&mut checked, "").changed() {
                                                    if checked {
                                                        selected.insert(i);
                                                    } else {
                                                        selected.remove(&i);
                                                    }
                                                }
                                                ui.add_space(gap);
                                                cell(
                                                    ui,
                                                    action_w,
                                                    RichText::new(action_text)
                                                        .size(11.0)
                                                        .color(action_color),
                                                    false,
                                                );
                                                ui.add_space(gap);
                                                let route = match &item.rename_from {
                                                    Some(from) => format!("{}  →  {}", from.display(), item.rel.display()),
                                                    None => item.rel.to_string_lossy().to_string(),
                                                };
                                                cell(
                                                    ui,
                                                    route_w,
                                                    RichText::new(route).monospace().size(11.0),
                                                    false,
                                                );
                                                ui.add_space(gap);
                                                cell(
                                                    ui,
                                                    size_w,
                                                    RichText::new(if item.is_dir {
                                                        crate::i18n::tr("(carpeta)").to_string()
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
                        RichText::new(crate::trf!("Paso {step} de 3 · {}", step = step, _0 = if step == 1 {
                                crate::i18n::tr("ajusta opciones y simula")
                            } else {
                                crate::i18n::tr("revisa el plan antes de ejecutar")
                            }))
                        .weak()
                        .size(10.5),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let can_exec = p.plan.as_ref().is_some_and(|pl| {
                            pl.selected.iter().any(|index| {
                                pl.items.get(*index).is_some_and(|item| {
                                    !matches!(item.action, SyncAction::Skip | SyncAction::Conflict)
                                })
                            })
                        });
                        let primary = if p.plan.is_some() {
                            ui.add_enabled(
                                can_exec,
                                egui::Button::new(crate::i18n::tr("Confirmar y ejecutar"))
                                    .fill(ui.visuals().selection.bg_fill),
                            )
                        } else {
                            ui.add_enabled(
                                mode_ok && any_action && !p.loading,
                                egui::Button::new(crate::i18n::tr("Simular (dry-run)"))
                                    .fill(ui.visuals().selection.bg_fill),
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
                        if ui.button(crate::i18n::tr("Cancelar")).clicked() {
                            close = true;
                        }
                    });
                });
            },
        );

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
}
