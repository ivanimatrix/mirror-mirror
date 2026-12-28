use super::*;

/// Colores y medidas compartidas por la ventana de sesiones.
#[derive(Clone, Copy)]
struct SessionUiStyle {
    dark: bool,
    card_bg: Color32,
    border: Color32,
    accent: Color32,
}

impl SessionUiStyle {
    fn from_ctx(ctx: &egui::Context) -> Self {
        let dark = ctx.style().visuals.dark_mode;
        Self {
            dark,
            card_bg: if dark {
                Color32::from_rgb(32, 35, 41)
            } else {
                Color32::from_rgb(236, 238, 242)
            },
            border: ctx.style().visuals.widgets.noninteractive.bg_stroke.color,
            accent: ctx.style().visuals.selection.bg_fill,
        }
    }

    fn card_frame(&self) -> Frame {
        Frame::none()
            .fill(self.card_bg)
            .stroke(Stroke::new(1.0_f32, self.border))
            .rounding(0.0)
            .inner_margin(Margin::symmetric(8.0, 6.0))
    }
}

impl App {
    pub fn session_windows(&mut self, ctx: &egui::Context) {
        if !self.session_manager {
            return;
        }
        let style = SessionUiStyle::from_ctx(ctx);

        // Tamaño similar a la ventana de Sincronización.
        let screen = ctx.screen_rect().size();
        let w = (screen.x * 0.50).clamp(620.0, 820.0);
        let h = (screen.y * 0.80).clamp(540.0, screen.y * 0.88);

        let mut open = true;
        let mut act: Option<SessionManagerAct> = None;
        let mut save = false;
        let mut cancel = false;

        let palette = crate::ui::palette_for(ctx);
        crate::app::show_ide_modal(
            ctx,
            &palette,
            "sessions-window",
            crate::i18n::tr("Administrar sesiones"),
            egui::vec2(w, h),
            &mut open,
            |ui| {
                ui.set_min_size(vec2((w - 26.0).max(560.0), (h - 56.0).max(440.0)));
                ui.style_mut().animation_time = 0.0;

                // Cabecera.
                ui.horizontal(|ui| {
                    ui.label(RichText::new(crate::i18n::tr("Administrar sesiones")).strong().size(16.0));
                    ui.label(
                        RichText::new(crate::trf!("{} sesiones guardadas · las contraseñas van a {}", _0 = self.sessions.len(), _1 = profiles::keyring_backend()))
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
                    act = self.session_list_panel(ui, lw, body_h, &style);
                    ui.add_space(bgap);
                    let (save_form, cancel_form) = self.session_right_panel(ui, rw, body_h, &style);
                    save |= save_form;
                    cancel |= cancel_form;
                });
            },
        );

        if !open {
            self.session_manager = false;
        }

        // Diálogo de confirmación de borrado.
        if let Some(idx) = self.session_delete_confirm {
            if idx < self.sessions.len() {
                let name = self.sessions[idx].name.clone();
                egui::Window::new(crate::i18n::tr("Borrar sesión"))
                    .collapsible(false)
                    .fixed_size([400.0, 190.0])
                    .vscroll(true)
                    .fade_in(false)
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        ui.set_max_width(380.0);
                        ui.label(crate::trf!("¿Borrar la sesión «{name}»?", name = name));
                        ui.label(
                            RichText::new(crate::i18n::tr("Esta acción no se puede deshacer."))
                                .weak()
                                .size(10.5),
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let del = egui::Button::new(
                                    RichText::new(crate::i18n::tr("Borrar")).strong().color(Color32::WHITE),
                                )
                                .fill(if style.dark {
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
                                if ui.button(crate::i18n::tr("Cancelar")).clicked() {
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
            Some(SessionManagerAct::Edit(i)) => {
                self.session_selected = Some(i);
                self.open_session_editor(Some(i));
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

    /// Columna izquierda: buscador, lista de sesiones y acciones.
    fn session_list_panel(
        &mut self,
        ui: &mut Ui,
        lw: f32,
        body_h: f32,
        style: &SessionUiStyle,
    ) -> Option<SessionManagerAct> {
        let mut act = None;
        ui.allocate_ui_with_layout(
            vec2(lw, body_h),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.set_min_height(body_h);
                ui.add(
                    egui::TextEdit::singleline(&mut self.session_search)
                        .hint_text(crate::i18n::tr("Buscar sesión…"))
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(crate::i18n::tr("SESIONES"))
                            .strong()
                            .size(9.5)
                            .color(ui.visuals().weak_text_color()),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(crate::i18n::tr("ordenadas por nombre")).weak().size(9.5));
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
                            .filter(|(_, s)| session_matches_query(s, &q))
                            .map(|(i, _)| i)
                            .collect();
                        idxs.sort_by_cached_key(|&i| self.sessions[i].name.to_lowercase());
                        if idxs.is_empty() {
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(if self.sessions.is_empty() {
                                    crate::i18n::tr("Todavía no hay sesiones. Pulsa «Guardar sesión» desde el menú Archivo.")
                                } else {
                                    crate::i18n::tr("Ninguna sesión coincide con la búsqueda.")
                                })
                                .weak()
                                .size(11.0),
                            );
                        }
                        for i in idxs {
                            let selected = self.session_selected == Some(i);
                            let resp =
                                session_list_entry(ui, &self.sessions[i], selected, style);
                            if resp.clicked() {
                                self.session_selected = Some(i);
                                self.session_editor = None;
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
                        Some(i) => crate::trf!("Sesión seleccionada: {}", _0 = self.sessions[i].name),
                        None => crate::i18n::tr("Ninguna sesión seleccionada").to_string(),
                    })
                    .weak()
                    .size(10.5),
                );
                ui.add_space(4.0);
                // Primera fila: Cargar / Editar nombre
                let bw = ((ui.available_width() - 8.0) / 2.0).max(90.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            sel.is_some(),
                            egui::Button::new(crate::i18n::tr("Cargar sesión")).min_size(vec2(bw, 26.0)),
                        )
                        .clicked()
                    {
                        if let Some(i) = sel {
                            act = Some(SessionManagerAct::Load(i));
                        }
                    }
                    if ui
                        .add_enabled(
                            sel.is_some(),
                            egui::Button::new(crate::i18n::tr("Editar nombre…")).min_size(vec2(bw, 26.0)),
                        )
                        .clicked()
                    {
                        if let Some(i) = sel {
                            act = Some(SessionManagerAct::Edit(i));
                        }
                    }
                });
                // Segunda fila: Borrar / Guardar actual
                ui.horizontal(|ui| {
                    let del = egui::Button::new(crate::i18n::tr("Borrar sesión…")).min_size(vec2(bw, 26.0));
                    let del = if sel.is_some() {
                        del.fill(if style.dark {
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
                                RichText::new(crate::i18n::tr("+ Guardar sesión actual…"))
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(style.accent)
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
            },
        );
        act
    }

    /// Columna derecha: detalles de la selección o formulario de edición.
    fn session_right_panel(
        &mut self,
        ui: &mut Ui,
        rw: f32,
        body_h: f32,
        style: &SessionUiStyle,
    ) -> (bool, bool) {
        let mut save = false;
        let mut cancel = false;
        ui.allocate_ui_with_layout(vec2(rw, body_h), Layout::top_down(Align::LEFT), |ui| {
            ui.set_min_height(body_h);
            if self.session_editor.is_some() {
                self.session_editor_panel(ui, style, &mut save, &mut cancel);
            } else if let Some(idx) = self.session_selected.filter(|i| *i < self.sessions.len()) {
                self.session_details_view(ui, idx, style);
            } else {
                session_empty_state(ui);
            }
        });
        (save, cancel)
    }

    fn session_details_view(&self, ui: &mut Ui, idx: usize, style: &SessionUiStyle) {
        let s = &self.sessions[idx];
        ui.horizontal(|ui| {
            ui.label(RichText::new(&s.name).strong().size(14.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(crate::i18n::tr("Detalles de la sesión")).weak().size(9.5));
            });
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt("session_details")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                session_info_content(ui, s, style);
                ui.add_space(6.0);
                ui.label(
                    RichText::new(crate::i18n::tr("Doble clic en la lista o «Cargar sesión» para abrirla."))
                        .weak()
                        .size(9.5),
                );
            });
    }

    fn session_editor_panel(
        &mut self,
        ui: &mut Ui,
        style: &SessionUiStyle,
        save: &mut bool,
        cancel: &mut bool,
    ) {
        let Some(ed) = self.session_editor.as_mut() else {
            return;
        };
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(if ed.index.is_some() {
                    crate::i18n::tr("Editar sesión")
                } else {
                    crate::i18n::tr("Nueva sesión")
                })
                .strong()
                .size(14.0),
            );
            if !ed.name.trim().is_empty() {
                Frame::none()
                    .fill(style.accent)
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
                    RichText::new(crate::i18n::tr("Los cambios se guardan en sessions.json"))
                        .weak()
                        .size(9.5),
                );
            });
        });
        ui.add_space(4.0);

        // Nombre de la sesión.
        ui.vertical(|ui| {
            ui.label(RichText::new(crate::i18n::tr("Nombre")).size(10.5).weak());
            ui.add(
                egui::TextEdit::singleline(&mut ed.name)
                    .desired_width(f32::INFINITY)
                    .hint_text(crate::i18n::tr("Mi proyecto")),
            );
        });
        ui.add_space(8.0);

        // Detalles de la sesión (solo lectura).
        if let Some(idx) = ed.index {
            if let Some(s) = self.sessions.get(idx) {
                session_info_content(ui, s, style);
            }
        }

        if let Some(e) = &ed.error {
            ui.label(RichText::new(e).color(warn_color(style.dark)).size(11.0));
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
                        egui::Button::new(RichText::new(crate::i18n::tr("Guardar")).strong().color(Color32::WHITE))
                            .fill(style.accent)
                            .min_size(vec2(120.0, 26.0)),
                    )
                    .clicked()
                {
                    *save = true;
                }
                if ui.button(crate::i18n::tr("Cancelar")).clicked() {
                    *cancel = true;
                }
            });
        });
    }
}

fn session_empty_state(ui: &mut Ui) {
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        ui.label(
            RichText::new(crate::i18n::tr("Selecciona una sesión de la lista"))
                .strong()
                .size(12.5),
        );
        ui.label(
            RichText::new(crate::i18n::tr("Haz clic para ver sus datos o usa «Editar nombre…» para renombrarla."))
                .weak()
                .size(11.0),
        );
    });
}

fn session_list_entry(
    ui: &mut Ui,
    s: &Session,
    selected: bool,
    style: &SessionUiStyle,
) -> egui::Response {
    let fill = if selected {
        style.accent.gamma_multiply(0.22)
    } else {
        style.card_bg
    };
    let stroke = if selected {
        Stroke::new(1.5_f32, style.accent)
    } else {
        Stroke::new(1.0_f32, style.border)
    };
    let left_path = profile_path_label(&s.left);
    let right_path = profile_path_label(&s.right);
    Frame::none()
        .fill(fill)
        .stroke(stroke)
        .rounding(0.0)
        .inner_margin(Margin::symmetric(8.0, 6.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(RichText::new(&s.name).strong().size(12.0)).truncate());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(&s.saved_at).monospace().size(9.5).weak());
                });
            });
            ui.horizontal(|ui| {
                ui.add(
                    egui::Label::new(RichText::new(format!("← {left_path}", left_path = left_path)).size(10.0).weak())
                        .truncate(),
                );
            });
            ui.horizontal(|ui| {
                ui.add(
                    egui::Label::new(RichText::new(format!("→ {right_path}", right_path = right_path)).size(10.0).weak())
                        .truncate(),
                );
            });
        })
        .response
        .interact(egui::Sense::click())
}

fn session_info_row(ui: &mut Ui, label: &str, value: &str, mono: bool) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(label).weak().size(10.0));
        let text = RichText::new(value).size(10.0);
        ui.label(if mono { text.monospace() } else { text });
    });
}

fn session_options_summary(s: &Session) -> String {
    let mut opts = Vec::new();
    if s.only_diff {
        opts.push(crate::i18n::tr("Solo diferencias"));
    }
    if s.content_only {
        opts.push(crate::i18n::tr("Solo contenido"));
    }
    if s.deep {
        opts.push(crate::i18n::tr("Profundo"));
    }
    if s.meta_check {
        opts.push(crate::i18n::tr("Metadatos"));
    }
    if s.hide_gitignore_l {
        opts.push(crate::i18n::tr("Ignora .gitignore (izq)"));
    }
    if s.hide_gitignore_r {
        opts.push(crate::i18n::tr("Ignora .gitignore (der)"));
    }
    if opts.is_empty() {
        return crate::i18n::tr("(ninguna)").to_string();
    }
    opts.join(", ")
}

fn session_exclusions_summary(s: &Session) -> Option<String> {
    let text_l = s
        .text_exclusions_l
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count();
    let text_r = s
        .text_exclusions_r
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count();
    let diff_l = s.diff_exclusions_l.len();
    let diff_r = s.diff_exclusions_r.len();
    (text_l + text_r + diff_l + diff_r > 0).then(|| {
        crate::trf!("texto izq {text_l} · der {text_r} · diferencias izq {diff_l} · der {diff_r}", text_l = text_l, text_r = text_r, diff_l = diff_l, diff_r = diff_r)
    })
}

fn session_side_card(
    ui: &mut Ui,
    title: &str,
    p: &Profile,
    branch: Option<&String>,
    style: &SessionUiStyle,
) {
    let remote = profile_is_remote(p);
    let col = proto_color(p.kind.as_str(), style.dark);
    style.card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).strong().size(11.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                Frame::none()
                    .stroke(Stroke::new(1.0_f32, col))
                    .rounding(0.0)
                    .inner_margin(Margin::symmetric(5.0, 1.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(profile_kind_label(p))
                                .strong()
                                .size(8.5)
                                .color(col),
                        );
                    });
            });
        });
        ui.add_space(3.0);
        let path = profile_path_label(p);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(if remote {
                    crate::i18n::tr("Carpeta remota:")
                } else {
                    crate::i18n::tr("Carpeta local:")
                })
                .weak()
                .size(10.0),
            );
            ui.label(
                RichText::new(if path.trim().is_empty() { "—" } else { &path })
                    .monospace()
                    .size(10.0),
            );
        });
        if remote {
            let host = if p.host.trim().is_empty() {
                "—".to_string()
            } else if p.user.trim().is_empty() {
                p.host.trim().to_string()
            } else {
                format!("{}@{}", p.user.trim(), p.host.trim())
            };
            let default_port = if p.kind == "ftp" { "21" } else { "22" };
            let port = if p.port.trim().is_empty() {
                default_port
            } else {
                p.port.trim()
            };
            session_info_row(ui, crate::i18n::tr("Servidor:"), &format!("{host}:{port}", host = host, port = port), true);
            let mut auth = profile_auth_label(&p.auth).to_string();
            if p.remember_pw {
                auth.push_str(crate::i18n::tr(" · guardada en el llavero"));
            }
            session_info_row(ui, crate::i18n::tr("Autenticación:"), &auth, false);
        }
        if let Some(b) = branch {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(crate::i18n::tr("Rama git:")).weak().size(10.0));
                ui.label(RichText::new(b).monospace().size(10.0).color(style.accent));
            });
        }
    });
}

fn session_info_content(ui: &mut Ui, s: &Session, style: &SessionUiStyle) {
    session_side_card(ui, crate::i18n::tr("Lado izquierdo"), &s.left, s.left_branch.as_ref(), style);
    ui.add_space(6.0);
    session_side_card(ui, crate::i18n::tr("Lado derecho"), &s.right, s.right_branch.as_ref(), style);
    ui.add_space(6.0);
    style.card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(
            RichText::new(crate::i18n::tr("Información de la sesión"))
                .strong()
                .size(11.0),
        );
        ui.add_space(4.0);
        let created = s.created_at_label();
        session_info_row(
            ui,
            crate::i18n::tr("Fecha de creación:"),
            if created.trim().is_empty() {
                "—"
            } else {
                &created
            },
            true,
        );
        session_info_row(
            ui,
            crate::i18n::tr("Última modificación:"),
            if s.saved_at.trim().is_empty() {
                "—"
            } else {
                &s.saved_at
            },
            true,
        );
        let options = session_options_summary(s);
        session_info_row(ui, crate::i18n::tr("Opciones:"), &options, false);
        if let Some(exclusions) = session_exclusions_summary(s) {
            session_info_row(ui, crate::i18n::tr("Exclusiones:"), &exclusions, false);
        }
    });
}
