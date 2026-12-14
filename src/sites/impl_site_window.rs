use super::*;
impl App {
    pub fn site_windows(&mut self, ctx: &egui::Context) {
        if !self.site_manager {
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
        let mut act: Option<ManagerAct> = None;
        let mut test_cfg: Option<SourceCfg> = None;
        let mut save = false;
        let mut cancel = false;

        let palette = crate::ui::palette_for(ctx);
        crate::app::show_ide_modal(
            ctx,
            &palette,
            "sites-window",
            "Administrar sitios",
            egui::vec2(w, h),
            &mut open,
            |ui| {
                ui.set_min_size(vec2((w - 26.0).max(560.0), (h - 56.0).max(440.0)));
                ui.style_mut().animation_time = 0.0;

                // Cabecera.
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Administrar sitios").strong().size(16.0));
                    ui.label(
                        RichText::new(format!(
                            "{} sitios guardados · las contraseñas van a {}",
                            self.sites.len(),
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
                    ui.allocate_ui_with_layout(
                        vec2(lw, body_h),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.set_min_height(body_h);
                            ui.add(
                                egui::TextEdit::singleline(&mut self.site_search)
                                    .hint_text("Buscar sitio…")
                                    .desired_width(f32::INFINITY),
                            );
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("SITIOS")
                                        .strong()
                                        .size(9.5)
                                        .color(ui.visuals().weak_text_color()),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(
                                        RichText::new("ordenados por nombre").weak().size(9.5),
                                    );
                                });
                            });

                            let list_h = (ui.available_height() - 128.0).max(120.0);
                            egui::ScrollArea::vertical()
                                .id_salt("sites_list")
                                .auto_shrink([false, false])
                                .max_height(list_h)
                                .show(ui, |ui| {
                                    let q = self.site_search.trim().to_lowercase();
                                    let mut idxs: Vec<usize> = self
                                        .sites
                                        .iter()
                                        .enumerate()
                                        .filter(|(_, s)| {
                                            q.is_empty()
                                                || s.name.to_lowercase().contains(&q)
                                                || s.host.to_lowercase().contains(&q)
                                                || s.user.to_lowercase().contains(&q)
                                                || s.remote_path.to_lowercase().contains(&q)
                                        })
                                        .map(|(i, _)| i)
                                        .collect();
                                    idxs.sort_by_key(|&i| self.sites[i].name.to_lowercase());
                                    if idxs.is_empty() {
                                        ui.add_space(8.0);
                                        ui.label(
                                            RichText::new(if self.sites.is_empty() {
                                                "Todavía no hay sitios. Pulsa «Agregar sitio…»."
                                            } else {
                                                "Ningún sitio coincide con la búsqueda."
                                            })
                                            .weak()
                                            .size(11.0),
                                        );
                                    }
                                    for i in idxs {
                                        let selected = self.site_selected == Some(i);
                                        let (name, kind, host, port, remote, last_used) = {
                                            let s = &self.sites[i];
                                            (
                                                s.name.clone(),
                                                s.kind.clone(),
                                                s.host.clone(),
                                                s.port.clone(),
                                                s.remote_path.clone(),
                                                s.last_used.clone(),
                                            )
                                        };
                                        let proto_col = proto_color(&kind, dark);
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
                                                    ui.painter().circle_filled(
                                                        ui.cursor().left_center() + vec2(4.0, 0.0),
                                                        3.0,
                                                        proto_col,
                                                    );
                                                    ui.add_space(10.0);
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(&name)
                                                                .strong()
                                                                .size(12.0),
                                                        )
                                                        .truncate(),
                                                    );
                                                    ui.with_layout(
                                                        Layout::right_to_left(Align::Center),
                                                        |ui| {
                                                            Frame::none()
                                                                .stroke(Stroke::new(
                                                                    1.0_f32, proto_col,
                                                                ))
                                                                .rounding(0.0)
                                                                .inner_margin(Margin::symmetric(
                                                                    5.0, 1.0,
                                                                ))
                                                                .show(ui, |ui| {
                                                                    ui.label(
                                                                        RichText::new(proto_name(
                                                                            &kind,
                                                                        ))
                                                                        .strong()
                                                                        .size(8.5)
                                                                        .color(proto_col),
                                                                    );
                                                                });
                                                        },
                                                    );
                                                });
                                                ui.label(
                                                    RichText::new(format!(
                                                        "{}:{}",
                                                        if host.is_empty() { "—" } else { &host },
                                                        port
                                                    ))
                                                    .monospace()
                                                    .size(10.0)
                                                    .weak(),
                                                );
                                                ui.horizontal(|ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(if remote.is_empty() {
                                                                "/".to_string()
                                                            } else {
                                                                remote.clone()
                                                            })
                                                            .size(10.0)
                                                            .weak(),
                                                        )
                                                        .truncate(),
                                                    );
                                                    ui.with_layout(
                                                        Layout::right_to_left(Align::Center),
                                                        |ui| {
                                                            ui.label(
                                                                RichText::new(site_used_label(
                                                                    &last_used,
                                                                ))
                                                                .weak()
                                                                .size(9.0),
                                                            );
                                                        },
                                                    );
                                                });
                                            })
                                            .response;
                                        if resp.interact(egui::Sense::click()).clicked() {
                                            act = Some(ManagerAct::Edit(i));
                                        }
                                        ui.add_space(4.0);
                                    }
                                });

                            ui.separator();
                            let sel = self.site_selected.filter(|i| *i < self.sites.len());
                            ui.label(
                                RichText::new(match sel {
                                    Some(i) => {
                                        format!("Sitio seleccionado: {}", self.sites[i].name)
                                    }
                                    None => "Ningún sitio seleccionado".to_string(),
                                })
                                .weak()
                                .size(10.5),
                            );
                            ui.add_space(4.0);
                            let bw = ((ui.available_width() - 8.0) / 2.0).max(90.0);
                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(
                                        sel.is_some(),
                                        egui::Button::new("Cargar en izquierda")
                                            .min_size(vec2(bw, 26.0)),
                                    )
                                    .clicked()
                                {
                                    if let Some(i) = sel {
                                        act = Some(ManagerAct::Load(i, true));
                                    }
                                }
                                if ui
                                    .add_enabled(
                                        sel.is_some(),
                                        egui::Button::new("Cargar en derecha")
                                            .min_size(vec2(bw, 26.0)),
                                    )
                                    .clicked()
                                {
                                    if let Some(i) = sel {
                                        act = Some(ManagerAct::Load(i, false));
                                    }
                                }
                            });
                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(
                                        sel.is_some(),
                                        egui::Button::new("Editar sitio…").min_size(vec2(bw, 26.0)),
                                    )
                                    .clicked()
                                {
                                    if let Some(i) = sel {
                                        act = Some(ManagerAct::Edit(i));
                                    }
                                }
                                let del =
                                    egui::Button::new("Borrar sitio…").min_size(vec2(bw, 26.0));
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
                                        act = Some(ManagerAct::Delete(i));
                                    }
                                }
                            });
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("+ Agregar sitio…")
                                            .strong()
                                            .color(Color32::WHITE),
                                    )
                                    .fill(accent)
                                    .min_size(vec2(ui.available_width(), 28.0)),
                                )
                                .clicked()
                            {
                                act = Some(ManagerAct::Add);
                            }
                        },
                    );

                    ui.add_space(bgap);

                    // ── Columna derecha: formulario en línea ──
                    let (save_form, cancel_form, test_form) =
                        self.site_editor_form(ui, rw, body_h, dark, card_bg, border, accent);
                    save |= save_form;
                    cancel |= cancel_form;
                    if test_form.is_some() {
                        test_cfg = test_form;
                    }
                });
            },
        );

        if !open {
            self.site_manager = false;
        }
        match act {
            Some(ManagerAct::Add) => {
                self.site_selected = None;
                self.site_test = None;
                self.open_site_editor(None);
            }
            Some(ManagerAct::Edit(i)) => {
                self.site_selected = Some(i);
                self.site_test = None;
                self.open_site_editor(Some(i));
            }
            Some(ManagerAct::Delete(i)) => {
                self.delete_site(i);
                self.site_selected = None;
                self.site_editor = None;
            }
            Some(ManagerAct::Load(i, left)) => {
                self.site_manager = false;
                self.apply_site(left, i, ctx);
            }
            None => {}
        }
        if cancel {
            self.site_editor = None;
            self.site_selected = None;
            self.site_test = None;
        }
        if save {
            self.save_site_editor();
            self.site_selected = None;
        }
        if let Some(cfg) = test_cfg {
            match cfg.to_spec() {
                Ok(spec) => {
                    let (tx, rx) = std::sync::mpsc::channel();
                    self.site_test_rx = Some(rx);
                    self.site_testing = true;
                    self.site_test = None;
                    std::thread::spawn(move || {
                        let res = crate::remote::connect(&spec).map(|_| spec.describe());
                        let _ = tx.send(res);
                    });
                }
                Err(e) => {
                    self.site_testing = false;
                    self.site_test = Some(Err(e));
                }
            }
        }
    }
}
