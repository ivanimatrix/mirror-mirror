use super::*;
impl App {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn site_editor_form(
        &mut self,
        ui: &mut Ui,
        rw: f32,
        body_h: f32,
        dark: bool,
        card_bg: Color32,
        border: Color32,
        accent: Color32,
    ) -> (bool, bool, Option<SourceCfg>) {
        let mut save = false;
        let mut cancel = false;
        let mut test_cfg: Option<SourceCfg> = None;
        ui.allocate_ui_with_layout(vec2(rw, body_h), Layout::top_down(Align::LEFT), |ui| {
                        ui.set_min_height(body_h);
                        let Some(ed) = self.site_editor.as_mut() else {
                            ui.add_space(24.0);
                            ui.vertical_centered(|ui| {
                                ui.label(RichText::new("Selecciona un sitio de la lista").strong().size(12.5));
                                ui.label(
                                    RichText::new("o agrega uno nuevo con «+ Agregar sitio…».")
                                        .weak()
                                        .size(11.0),
                                );
                            });
                            return;
                        };
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(if ed.index.is_some() {
                                    "Editar sitio"
                                } else {
                                    "Agregar sitio"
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
                                    RichText::new("Los cambios se guardan en sites.json")
                                        .weak()
                                        .size(9.5),
                                );
                            });
                        });
                        ui.add_space(4.0);

                        let prev_kind = ed.cfg.kind;
                        let prev_auth = ed.cfg.auth;
                        egui::Grid::new("site_form")
                            .num_columns(2)
                            .spacing([12.0, 6.0])
                            .show(ui, |ui| {
                                // Nombre | Protocolo
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("Nombre").size(10.5).weak());
                                    ui.add(
                                        egui::TextEdit::singleline(&mut ed.name)
                                            .desired_width(230.0)
                                            .hint_text("Mi servidor"),
                                    );
                                });
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("Protocolo").size(10.5).weak());
                                    ui.horizontal(|ui| {
                                        ui.selectable_value(&mut ed.cfg.kind, SrcKind::Sftp, "SFTP");
                                        ui.selectable_value(&mut ed.cfg.kind, SrcKind::Ftp, "FTP");
                                    });
                                });
                                ui.end_row();
                                // Host | Puerto
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("Host").size(10.5).weak());
                                    ui.add(
                                        egui::TextEdit::singleline(&mut ed.cfg.host)
                                            .desired_width(230.0)
                                            .hint_text("servidor.com"),
                                    );
                                });
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("Puerto").size(10.5).weak());
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::TextEdit::singleline(&mut ed.cfg.port)
                                                .desired_width(60.0),
                                        );
                                        let (txt, col) = if ed.cfg.kind == SrcKind::Sftp {
                                            ("Cifrado", Color32::from_rgb(70, 150, 95))
                                        } else {
                                            ("Sin cifrar", warn_color(dark))
                                        };
                                        ui.label(RichText::new(txt).size(9.5).color(col));
                                    });
                                });
                                ui.end_row();
                                // Usuario | Carpeta remota
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("Usuario").size(10.5).weak());
                                    ui.add(
                                        egui::TextEdit::singleline(&mut ed.cfg.user)
                                            .desired_width(200.0),
                                    );
                                });
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("Carpeta remota").size(10.5).weak());
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::TextEdit::singleline(&mut ed.cfg.remote_path)
                                                .desired_width(220.0)
                                                .hint_text("/srv/proyecto"),
                                        );
                                        ui.label(RichText::new("vacío = inicio").weak().size(9.0));
                                    });
                                });
                                ui.end_row();
                                // Autenticación (SFTP) | (vacío)
                                if ed.cfg.kind == SrcKind::Sftp {
                                    ui.vertical(|ui| {
                                        ui.label(RichText::new("Autenticación").size(10.5).weak());
                                        ui.horizontal(|ui| {
                                            ui.selectable_value(&mut ed.cfg.auth, Auth::Password, "Contraseña");
                                            ui.selectable_value(&mut ed.cfg.auth, Auth::Key, "Clave privada");
                                            ui.selectable_value(&mut ed.cfg.auth, Auth::Agent, "Agente SSH");
                                        });
                                    });
                                    ui.label("");
                                    ui.end_row();
                                }
                                if ed.cfg.kind == SrcKind::Sftp && ed.cfg.auth == Auth::Key {
                                    ui.vertical(|ui| {
                                        ui.label(RichText::new("Clave privada").size(10.5).weak());
                                        ui.horizontal(|ui| {
                                            ui.add(
                                                egui::TextEdit::singleline(&mut ed.cfg.key_path)
                                                    .desired_width(200.0)
                                                    .hint_text("~/.ssh/id_ed25519"),
                                            );
                                            if ui.button("Elegir…").clicked() {
                                                if let Some(p) = rfd::FileDialog::new().pick_file() {
                                                    ed.cfg.key_path = p.display().to_string();
                                                }
                                            }
                                            if !ed.cfg.key_path.trim().is_empty() {
                                                let (txt, col) = if key_file_exists(&ed.cfg.key_path) {
                                                    ("existe", Color32::from_rgb(70, 150, 95))
                                                } else {
                                                    ("no existe", warn_color(dark))
                                                };
                                                ui.label(RichText::new(txt).size(9.5).color(col));
                                            }
                                        });
                                    });
                                    ui.vertical(|ui| {
                                        ui.label(RichText::new("Frase de la clave").size(10.5).weak());
                                        ui.horizontal(|ui| {
                                            ui.add(
                                                egui::TextEdit::singleline(&mut ed.cfg.passphrase)
                                                    .password(!ed.show_passphrase)
                                                    .desired_width(200.0),
                                            );
                                            if ui
                                                .small_button(if ed.show_passphrase {
                                                    "Ocultar"
                                                } else {
                                                    "Ver"
                                                })
                                                .on_hover_text("Mostrar u ocultar la frase de la clave")
                                                .clicked()
                                            {
                                                ed.show_passphrase = !ed.show_passphrase;
                                            }
                                        });
                                    });
                                    ui.end_row();
                                } else if ed.cfg.kind == SrcKind::Ftp || ed.cfg.auth == Auth::Password {
                                    ui.vertical(|ui| {
                                        ui.label(RichText::new("Contraseña").size(10.5).weak());
                                        ui.horizontal(|ui| {
                                            ui.add(
                                                egui::TextEdit::singleline(&mut ed.cfg.password)
                                                    .password(!ed.show_password)
                                                    .desired_width(200.0),
                                            );
                                            if ui
                                                .small_button(if ed.show_password {
                                                    "Ocultar"
                                                } else {
                                                    "Ver"
                                                })
                                                .on_hover_text("Mostrar u ocultar la contraseña")
                                                .clicked()
                                            {
                                                ed.show_password = !ed.show_password;
                                            }
                                        });
                                    });
                                    ui.label("");
                                    ui.end_row();
                                }
                            });
                        if ed.cfg.kind != SrcKind::Ftp && ed.cfg.auth == Auth::Agent {
                            // Sin secreto que guardar.
                        } else {
                            ui.checkbox(
                                &mut ed.cfg.remember_pw,
                                format!(
                                    "Guardar la contraseña en {}",
                                    profiles::keyring_backend()
                                ),
                            )
                            .on_hover_text(
                                "Se guarda cifrada en el almacén de secretos del sistema, nunca en sites.json.",
                            );
                        }
                        // Aviso de seguridad.
                        Frame::none()
                            .fill(card_bg)
                            .stroke(Stroke::new(1.0_f32, border))
                            .rounding(0.0)
                            .inner_margin(Margin::symmetric(8.0, 6.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new(format!(
                                        "La contraseña se guarda cifrada en {}, nunca en sites.json. Si eliges clave privada o agente SSH no hace falta escribir la contraseña.",
                                        profiles::keyring_backend()
                                    ))
                                    .weak()
                                    .size(10.0),
                                );
                            });
                        if ed.cfg.kind == SrcKind::Ftp {
                            ui.checkbox(&mut ed.cfg.secure, "FTPS (TLS explícito)")
                                .on_hover_text(
                                    "Cifra la conexión y las credenciales con TLS y verifica el certificado del servidor.",
                                );
                            if !ed.cfg.secure {
                                ui.label(
                                    RichText::new(
                                        "FTP no cifra la conexión (la contraseña viaja en claro). Activa FTPS o usa SFTP si el servidor lo permite.",
                                    )
                                    .size(10.0)
                                    .color(warn_color(dark)),
                                );
                            }
                        }
                        if let Some(e) = &ed.error {
                            ui.label(RichText::new(e).color(warn_color(dark)).size(11.0));
                        }

                        // Resultado de la prueba de conexión.
                        if let Some(res) = self.site_test.clone() {
                            match res {
                                Ok(desc) => {
                                    Frame::none()
                                        .fill(Color32::from_rgba_unmultiplied(70, 150, 95, 40))
                                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(70, 150, 95)))
                                        .rounding(0.0)
                                        .inner_margin(Margin::symmetric(8.0, 5.0))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(format!("Conexión correcta · {desc}"))
                                                        .size(10.5)
                                                        .color(Color32::from_rgb(90, 180, 120)),
                                                );
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    ui.label(
                                                        RichText::new("probado hace un momento")
                                                            .weak()
                                                            .size(9.0),
                                                    );
                                                });
                                            });
                                        });
                                }
                                Err(e) => {
                                    if let Some(info) = crate::ssh::parse_host_key_approval(&e) {
                                        ui.label(
                                            RichText::new(info.prompt_message())
                                                .color(warn_color(dark))
                                                .size(10.5),
                                        );
                                        if ui
                                            .button(format!(
                                                "Confiar en la clave de «{}»",
                                                info.host
                                            ))
                                            .clicked()
                                        {
                                            crate::ssh::approve(&info);
                                            self.site_test = Some(Err(format!(
                                                "Huella {} aprobada. Pulsa «Probar conexión» para guardarla.",
                                                info.fingerprint
                                            )));
                                        }
                                    } else if let Some((host, port, message)) =
                                        crate::remote::parse_host_key_mismatch(&e)
                                    {
                                        ui.label(
                                            RichText::new(message)
                                                .color(warn_color(dark))
                                                .size(10.5),
                                        );
                                        if ui
                                            .button(format!(
                                                "Actualizar clave de «{host}»"
                                            ))
                                            .clicked()
                                        {
                                            self.site_test = Some(
                                                match crate::remote::forget_host_key(&host, port)
                                                {
                                                    Ok(()) => Err(format!(
                                                        "Clave de «{host}» olvidada. Pulsa «Probar conexión» para guardar la nueva."
                                                    )),
                                                    Err(error) => Err(error),
                                                },
                                            );
                                        }
                                    } else {
                                        ui.label(
                                            RichText::new(format!(
                                                "No se pudo conectar: {e}"
                                            ))
                                            .color(warn_color(dark))
                                            .size(10.5),
                                        );
                                    }
                                }
                            }
                        }

                        // El pie del formulario se ancla abajo.
                        let rest = ui.available_height() - 46.0;
                        if rest > 0.0 {
                            ui.add_space(rest);
                        }
                        ui.horizontal(|ui| {
                            let testing = self.site_testing;
                            let test = ui.add_enabled(
                                !testing,
                                egui::Button::new(if testing { "Probando…" } else { "Probar conexión" }),
                            );
                            if test.clicked() {
                                test_cfg = Some(ed.cfg.clone());
                            }
                            if let Some(last) = ed
                                .index
                                .and_then(|i| self.sites.get(i))
                                .and_then(|s| s.last_used.clone())
                            {
                                ui.label(
                                    RichText::new(format!(
                                        "Última conexión: {}",
                                        site_used_label(&Some(last))
                                    ))
                                    .weak()
                                    .size(9.5),
                                );
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Guardar sitio").strong().color(Color32::WHITE),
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

                        if ed.cfg.kind != prev_kind {
                            ed.cfg.port = if ed.cfg.kind == SrcKind::Ftp {
                                "21".into()
                            } else {
                                "22".into()
                            };
                            self.site_test = None;
                        }
                        if ed.cfg.auth != prev_auth {
                            self.site_test = None;
                        }
                    });
        (save, cancel, test_cfg)
    }
}
