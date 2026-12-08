use super::*;
impl App {
    pub fn session_windows(&mut self, ctx: &egui::Context) {
        if !self.session_manager {
            return;
        }
        let dark = ctx.style().visuals.dark_mode;
        let card_bg = if dark {
            Color32::from_rgb(32, 35, 41)
        } else {
            Color32::from_rgb(236, 238, 242)
        };
        let border = ctx.style().visuals.widgets.noninteractive.bg_stroke.color;
        let accent = ctx.style().visuals.selection.bg_fill;

        // Tamaño similar a la ventana de Sincronización.
        let screen = ctx.screen_rect().size();
        let w = (screen.x * 0.50).clamp(620.0, 820.0);
        let h = (screen.y * 0.80).clamp(540.0, screen.y * 0.88);

        let mut open = true;
        let mut act: Option<SessionManagerAct> = None;
        let mut save = false;
        let mut cancel = false;

        egui::Window::new("Administrar sesiones")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .fade_in(false)
            .default_size([w, h])
            .min_width(600.0)
            .min_height(500.0)
            .max_width((screen.x * 0.62).max(640.0))
            .max_height(screen.y * 0.92)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_min_size(vec2((w - 26.0).max(560.0), (h - 56.0).max(440.0)));
                ui.style_mut().animation_time = 0.0;

                // Cabecera.
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Administrar sesiones").strong().size(16.0));
                    ui.label(
                        RichText::new(format!(
                            "{} sesiones guardadas · las contraseñas van a {}",
                            self.sessions.len(),
                            profiles::keyring_backend()
                        ))
                        .weak()
                        .size(10.5),
                    );
                });
                ui.separator();

                let body_h = (ui.available_height() - 8.0).max(360.0);
                let bgap = 16.0;
                let lw = ((ui.available_width() - bgap) * 0.38).max(240.0);
                let rw = (ui.available_width() - bgap - lw).max(300.0);

                ui.horizontal_top(|ui| {
                    // ── Columna izquierda: buscador y lista ──
                    ui.allocate_ui_with_layout(vec2(lw, body_h), Layout::top_down(Align::LEFT), |ui| {
                        ui.set_min_height(body_h);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.session_search)
                                .hint_text("Buscar sesión…")
                                .desired_width(f32::INFINITY),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("SESIONES")
                                    .strong()
                                    .size(9.5)
                                    .color(ui.visuals().weak_text_color()),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new("ordenadas por nombre").weak().size(9.5));
                            });
                        });

                        let list_h = (ui.available_height() - 128.0).max(120.0);
                        egui::ScrollArea::vertical()
                            .id_salt("sessions_list")
                            .auto_shrink([false, false])
                            .max_height(list_h)
                            .show(ui, |ui| {
                                let q = self.session_search.trim().to_lowercase();
                                let mut idxs: Vec<usize> = self
                                    .sessions
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, s)| {
                                        q.is_empty()
                                            || s.name.to_lowercase().contains(&q)
                                            || s.left.path.to_lowercase().contains(&q)
                                            || s.right.path.to_lowercase().contains(&q)
                                    })
                                    .map(|(i, _)| i)
                                    .collect();
                                idxs.sort_by_key(|&i| self.sessions[i].name.to_lowercase());
                                if idxs.is_empty() {
                                    ui.add_space(8.0);
                                    ui.label(
                                        RichText::new(if self.sessions.is_empty() {
                                            "Todavía no hay sesiones. Pulsa «Guardar sesión» desde el menú Archivo."
                                        } else {
                                            "Ninguna sesión coincide con la búsqueda."
                                        })
                                        .weak()
                                        .size(11.0),
                                    );
                                }
                                for i in idxs {
                                    let selected = self.session_selected == Some(i);
                                    let (name, left_path, right_path, saved_at) = {
                                        let s = &self.sessions[i];
                                        (
                                            s.name.clone(),
                                            s.left.path.clone(),
                                            s.right.path.clone(),
                                            s.saved_at.clone(),
                                        )
                                    };
                                    let fill = if selected {
                                        accent.gamma_multiply(0.22)
                                    } else {
                                        card_bg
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
                                        .inner_margin(Margin::symmetric(8.0, 6.0))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&name).strong().size(12.0),
                                                    )
                                                    .truncate(),
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        ui.label(
                                                            RichText::new(&saved_at)
                                                                .monospace()
                                                                .size(9.5)
                                                                .weak(),
                                                        );
                                                    },
                                                );
                                            });
                                            ui.horizontal(|ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(format!("← {}", left_path))
                                                            .size(10.0)
                                                            .weak(),
                                                    )
                                                    .truncate(),
                                                );
                                            });
                                            ui.horizontal(|ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(format!("→ {}", right_path))
                                                            .size(10.0)
                                                            .weak(),
                                                    )
                                                    .truncate(),
                                                );
                                            });
                                        })
                                        .response
                                        .interact(egui::Sense::click());
                                    if resp.clicked() {
                                        self.session_selected = Some(i);
                                    }
                                    if resp.double_clicked() {
                                        act = Some(SessionManagerAct::Load(i));
                                    }
                                    ui.add_space(4.0);
                                }
                            });

                        ui.separator();
                        let sel = self.session_selected.filter(|i| *i < self.sessions.len());
                        ui.label(
                            RichText::new(match sel {
                                Some(i) => format!("Sesión seleccionada: {}", self.sessions[i].name),
                                None => "Ninguna sesión seleccionada".to_string(),
                            })
                            .weak()
                            .size(10.5),
                        );
                        ui.add_space(4.0);
                        // Primera fila: Cargar / Editar nombre
                        let bw = ((ui.available_width() - 8.0) / 2.0).max(90.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(sel.is_some(), egui::Button::new("Cargar sesión").min_size(vec2(bw, 26.0)))
                                .clicked()
                            {
                                if let Some(i) = sel {
                                    act = Some(SessionManagerAct::Load(i));
                                }
                            }
                            if ui
                                .add_enabled(sel.is_some(), egui::Button::new("Editar nombre…").min_size(vec2(bw, 26.0)))
                                .clicked()
                            {
                                if let Some(i) = sel {
                                    act = Some(SessionManagerAct::Edit(i));
                                }
                            }
                        });
                        // Segunda fila: Borrar / Guardar actual
                        ui.horizontal(|ui| {
                            let del = egui::Button::new("Borrar sesión…").min_size(vec2(bw, 26.0));
                            let del = if sel.is_some() {
                                del.fill(if dark {
                                    Color32::from_rgb(92, 46, 46)
                                } else {
                                    Color32::from_rgb(246, 224, 224)
                                })
                            } else {
                                del
                            };
                            if ui.add_enabled(sel.is_some(), del).clicked() {
                                if let Some(i) = sel {
                                    // Pide confirmación guardando el índice pendiente
                                    self.session_delete_confirm = Some(i);
                                }
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("+ Guardar sesión actual…")
                                            .strong()
                                            .color(Color32::WHITE),
                                    )
                                    .fill(accent)
                                    .min_size(vec2(bw, 26.0)),
                                )
                                .clicked()
                            {
                                // Guarda la sesión actual con un nuevo nombre
                                self.session_name.clear();
                                self.save_session();
                                self.session_search.clear();
                            }
                        });
                    });

                    ui.add_space(bgap);

                    // ── Columna derecha: formulario en línea ──
                    ui.allocate_ui_with_layout(vec2(rw, body_h), Layout::top_down(Align::LEFT), |ui| {
                        ui.set_min_height(body_h);
                        let Some(ed) = self.session_editor.as_mut() else {
                            ui.add_space(24.0);
                            ui.vertical_centered(|ui| {
                                ui.label(RichText::new("Selecciona una sesión de la lista").strong().size(12.5));
                                ui.label(
                                    RichText::new("o edita su nombre con «Editar nombre…».")
                                        .weak()
                                        .size(11.0),
                                );
                            });
                            return;
                        };
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(if ed.index.is_some() {
                                    "Editar sesión"
                                } else {
                                    "Nueva sesión"
                                })
                                .strong()
                                .size(14.0),
                            );
                            if !ed.name.trim().is_empty() {
                                Frame::none()
                                    .fill(accent)
                                    .rounding(0.0)
                                    .inner_margin(Margin::symmetric(6.0, 1.0))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(ed.name.trim())
                                                .size(9.5)
                                                .color(Color32::WHITE),
                                        );
                                    });
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new("Los cambios se guardan en sessions.json")
                                        .weak()
                                        .size(9.5),
                                );
                            });
                        });
                        ui.add_space(4.0);

                        // Nombre de la sesión
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Nombre").size(10.5).weak());
                            ui.add(
                                egui::TextEdit::singleline(&mut ed.name)
                                    .desired_width(f32::INFINITY)
                                    .hint_text("Mi proyecto"),
                            );
                        });
                        ui.add_space(8.0);

                        // Detalles de la sesión (solo lectura)
                        if let Some(idx) = ed.index {
                            if let Some(s) = self.sessions.get(idx) {
                                Frame::none()
                                    .fill(card_bg)
                                    .stroke(Stroke::new(1.0_f32, border))
                                    .rounding(0.0)
                                    .inner_margin(Margin::symmetric(8.0, 6.0))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.label(RichText::new("Detalles de la sesión").strong().size(11.0));
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("Izquierda:").weak().size(10.0));
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(format!("{} ({})", s.left.path, s.left.kind))
                                                        .monospace()
                                                        .size(10.0),
                                                )
                                                .truncate(),
                                            );
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("Derecha:").weak().size(10.0));
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(format!("{} ({})", s.right.path, s.right.kind))
                                                        .monospace()
                                                        .size(10.0),
                                                )
                                                .truncate(),
                                            );
                                        });
                                        if let Some(b) = &s.left_branch {
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new("Rama izquierda:").weak().size(10.0));
                                                ui.label(
                                                    RichText::new(b).monospace().size(10.0).color(accent),
                                                );
                                            });
                                        }
                                        if let Some(b) = &s.right_branch {
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new("Rama derecha:").weak().size(10.0));
                                                ui.label(
                                                    RichText::new(b).monospace().size(10.0).color(accent),
                                                );
                                            });
                                        }
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("Guardada:").weak().size(10.0));
                                            ui.label(RichText::new(&s.saved_at).monospace().size(10.0));
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("Opciones:").weak().size(10.0));
                                            let mut opts = Vec::new();
                                            if s.only_diff { opts.push("Solo diferencias"); }
                                            if s.content_only { opts.push("Solo contenido"); }
                                            if s.deep { opts.push("Profundo"); }
                                            if s.meta_check { opts.push("Metadatos"); }
                                            if s.hide_gitignore_l { opts.push("Ignora .gitignore (izq)"); }
                                            if s.hide_gitignore_r { opts.push("Ignora .gitignore (der)"); }
                                            if opts.is_empty() {
                                                opts.push("(ninguna)");
                                            }
                                            ui.label(RichText::new(opts.join(", ")).weak().size(10.0));
                                        });
                                    });
                            }
                        }

                        if let Some(e) = &ed.error {
                            ui.label(RichText::new(e).color(warn_color(dark)).size(11.0));
                        }

                        // El pie del formulario se ancla abajo.
                        let rest = ui.available_height() - 46.0;
                        if rest > 0.0 {
                            ui.add_space(rest);
                        }
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Guardar").strong().color(Color32::WHITE),
                                        )
                                        .fill(accent)
                                        .min_size(vec2(120.0, 26.0)),
                                    )
                                    .clicked()
                                {
                                    save = true;
                                }
                                if ui.button("Cancelar").clicked() {
                                    cancel = true;
                                }
                            });
                        });
                    });
                });
            });

        if !open {
            self.session_manager = false;
        }

        // Diálogo de confirmación de borrado
        if let Some(idx) = self.session_delete_confirm {
            if idx < self.sessions.len() {
                let name = self.sessions[idx].name.clone();
                egui::Window::new("Borrar sesión")
                    .collapsible(false)
                    .resizable(false)
                    .fade_in(false)
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        ui.set_max_width(380.0);
                        ui.label(format!("¿Borrar la sesión «{name}»?"));
                        ui.label(
                            RichText::new("Esta acción no se puede deshacer.")
                                .weak()
                                .size(10.5),
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let del = egui::Button::new(
                                    RichText::new("Borrar").strong().color(Color32::WHITE),
                                )
                                .fill(if dark {
                                    Color32::from_rgb(180, 70, 70)
                                } else {
                                    Color32::from_rgb(200, 50, 50)
                                });
                                if ui.add(del).clicked() {
                                    self.delete_session_at(idx);
                                    self.session_delete_confirm = None;
                                    self.session_selected = None;
                                    self.session_editor = None;
                                }
                                if ui.button("Cancelar").clicked() {
                                    self.session_delete_confirm = None;
                                }
                            });
                        });
                    });
            } else {
                self.session_delete_confirm = None;
            }
        }

        match act {
            Some(SessionManagerAct::Add) => {
                self.session_selected = None;
                self.open_session_editor(None);
            }
            Some(SessionManagerAct::Edit(i)) => {
                self.session_selected = Some(i);
                self.open_session_editor(Some(i));
            }
            Some(SessionManagerAct::Delete(i)) => {
                self.delete_session_at(i);
                self.session_selected = None;
                self.session_editor = None;
            }
            Some(SessionManagerAct::Load(i)) => {
                self.session_manager = false;
                self.load_session(i, ctx);
            }
            None => {}
        }
        if cancel {
            self.session_editor = None;
            self.session_selected = None;
        }
        if save {
            self.save_session_editor();
            self.session_selected = None;
        }
    }
}
