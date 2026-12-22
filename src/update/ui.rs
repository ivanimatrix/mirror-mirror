use super::*;
impl UpdateUi {
    pub fn new() -> Self {
        let (tx, rx) = channel();
        Self {
            tx,
            rx,
            open: false,
            checking: false,
            downloading: false,
            available: None,
            progress: (0, 0),
            message: None,
            error: None,
            restart: None,
            release_url: format!("{REPO_URL}/releases/latest"),
            startup_checked: false,
            close_now: false,
        }
    }

    /// Indica si la ventana de actualizaciones está visible.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Comprueba si hay una versión nueva al abrir el programa, sin molestar
    /// si no hay red o GitHub no responde.
    pub fn startup_check(&mut self, ctx: &egui::Context) {
        if self.startup_checked {
            return;
        }
        self.startup_checked = true;
        if cfg!(test) {
            return;
        }
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // Deja que la ventana principal termine de abrirse.
            std::thread::sleep(Duration::from_secs(2));
            let result = check_latest();
            let _ = tx.send(UpdateEvent::Checked {
                result,
                manual: false,
            });
            ctx.request_repaint();
        });
    }

    /// Lanza una comprobación manual (o la inicial).
    pub fn check(&mut self, ctx: &egui::Context, manual: bool) {
        if self.checking || self.downloading {
            return;
        }
        self.checking = true;
        self.error = None;
        if manual {
            self.available = None;
            self.message = Some("Buscando la última versión publicada…".into());
            self.open = true;
        }
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = check_latest();
            let _ = tx.send(UpdateEvent::Checked { result, manual });
            ctx.request_repaint();
        });
    }

    /// Procesa los eventos de los hilos de comprobación y descarga.
    pub fn poll(&mut self) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                UpdateEvent::Checked { result, manual } => {
                    self.checking = false;
                    match result {
                        Ok(Some(release)) => {
                            self.release_url = release.html_url.clone();
                            self.available = Some(release);
                            self.error = None;
                            self.message = None;
                            self.open = true;
                        }
                        Ok(None) => {
                            self.available = None;
                            if manual {
                                self.message = Some(format!(
                                    "No hay una versión más nueva que la actual (v{APP_VERSION})."
                                ));
                                self.open = true;
                            } else {
                                self.message = None;
                            }
                        }
                        Err(error) => {
                            if manual {
                                self.available = None;
                                self.error = Some(error);
                                self.open = true;
                            }
                        }
                    }
                }
                UpdateEvent::Progress { done, total } => {
                    self.downloading = true;
                    self.progress = (done, total);
                }
                UpdateEvent::Installed(result) => {
                    self.downloading = false;
                    match result {
                        Ok(InstallOutcome::Replaced { restart, message }) => {
                            self.available = None;
                            self.error = None;
                            self.message = Some(message);
                            self.restart = Some(restart);
                            self.open = true;
                        }
                        Ok(InstallOutcome::Restarting { message }) => {
                            self.available = None;
                            self.error = None;
                            self.message = Some(message);
                            self.close_now = true;
                            self.open = true;
                        }
                        Ok(InstallOutcome::Manual { url, message }) => {
                            self.available = None;
                            self.error = None;
                            self.message = Some(message);
                            self.release_url = url;
                            self.open = true;
                        }
                        Err(error) => {
                            self.error = Some(error);
                            self.open = true;
                        }
                    }
                }
            }
        }
    }

    fn start_install(&mut self, ctx: &egui::Context) {
        let Some(release) = self.available.clone() else {
            return;
        };
        if self.downloading {
            return;
        }
        self.downloading = true;
        self.error = None;
        self.message = None;
        self.progress = (0, 0);
        self.open = true;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let progress_tx = tx.clone();
            let progress_ctx = ctx.clone();
            let result = download_and_install(&release, |done, total| {
                let _ = progress_tx.send(UpdateEvent::Progress { done, total });
                progress_ctx.request_repaint();
            });
            let _ = tx.send(UpdateEvent::Installed(result));
            ctx.request_repaint();
        });
    }

    /// Dibuja la ventana de actualizaciones y ejecuta las acciones elegidas.
    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        let mut open = true;
        let mut install = false;
        let retry = false;
        let mut later = false;
        let mut open_release = false;
        let mut restart = false;

        let release = self.available.clone();
        let checking = self.checking;
        let downloading = self.downloading;
        let progress = self.progress;
        let message = self.message.clone();
        let error = self.error.clone();
        let restart_path = self.restart.clone();

        let palette = crate::ui::palette_for(ctx);
        crate::app::show_ide_modal(
            ctx,
            &palette,
            "update-window",
            "Actualizaciones",
            egui::vec2(570.0, 440.0),
            &mut open,
            |ui| {
                // --- Rediseño UI para Modal Actualizaciones ---
                ui.set_min_height(350.0);

                // Icono superior centrado
                ui.vertical_centered(|ui| {
                    ui.add_space(20.0);
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(48.0, 48.0), egui::Sense::hover());
                    ui.painter().circle_filled(
                        rect.center(),
                        24.0,
                        palette.accent.linear_multiply(0.1),
                    );
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "↓",
                        egui::FontId::proportional(24.0),
                        palette.accent,
                    );

                    ui.add_space(16.0);
                    ui.label(
                        RichText::new("Actualización disponible")
                            .strong()
                            .size(20.0)
                            .color(palette.text_primary),
                    );

                        if let Some(release) = release.as_ref() {
                            ui.label(
                                RichText::new(format!("v{}", release.version))
                                    .strong()
                                    .size(14.0)
                                    .color(palette.accent),
                            );
                            ui.add_space(8.0);
                            let date_str = if release.published_at.len() >= 10 {
                                &release.published_at[..10]
                            } else {
                                "recientemente"
                            };
                            ui.label(
                                RichText::new(format!(
                                    "Tienes la versión v{} · Publicada el {}",
                                    APP_VERSION, date_str
                                ))
                                .weak()
                                .size(12.0),
                            );
                        }
                });

                ui.add_space(24.0);

                // Contenido central (Checking, Downloading o Release Notes)
                if checking {
                    ui.vertical_centered(|ui| {
                        ui.spinner();
                        ui.label("Buscando actualizaciones…");
                    });
                } else if downloading {
                    let (done, total) = progress;
                    ui.label(RichText::new("Descargando la actualización…").strong());
                    if total > 0 {
                        let fraction = (done as f32 / total as f32).clamp(0.0, 1.0);
                        ui.add(
                            ProgressBar::new(fraction)
                                .show_percentage()
                                .desired_width(ui.available_width()),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{} de {}",
                                format_size(done),
                                format_size(total)
                            ))
                            .weak()
                            .size(10.0),
                        );
                    } else {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(format!("{} descargados", format_size(done)));
                        });
                    }
                } else if let Some(release) = release.as_ref() {
                    ui.label(
                        RichText::new("NOVEDADES")
                            .strong()
                            .size(11.0)
                            .color(palette.text_muted),
                    );
                    ui.add_space(8.0);

                    egui::Frame::none()
                        .fill(palette.bg_base)
                        .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle))
                        .rounding(4.0)
                        .inner_margin(12.0)
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(150.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.label(RichText::new(release.notes.trim()).size(12.0));
                                });
                        });

                    ui.add_space(16.0);
                    ui.label(
                        RichText::new(
                            "La actualización se descarga e instala automáticamente.\nReinicia la aplicación para aplicar los cambios.",
                        )
                        .size(12.0)
                        .color(palette.text_secondary),
                    );
                }

                if let Some(message) = message.as_ref() {
                    ui.add_space(6.0);
                    ui.label(RichText::new(message).size(11.0).color(palette.accent));
                }

                if let Some(error) = error.as_ref() {
                    ui.add_space(6.0);
                    ui.colored_label(ui.visuals().error_fg_color, RichText::new(error).size(11.0));
                }

                ui.add_space(20.0);

                // Footer con botones estilizados (usando el layout del mockup)
                ui.horizontal(|ui| {
                    if release.is_some() && !downloading {
                        let btn_rect = ui
                            .add(
                                egui::Button::new(RichText::new("Actualizar ahora").strong())
                                    .fill(palette.accent)
                                    .stroke(egui::Stroke::NONE),
                            )
                            .clicked();
                        if btn_rect {
                            install = true;
                        }

                        if ui.button("Más tarde").clicked() {
                            later = true;
                        }
                    }

                    if restart_path.is_some() {
                        if ui
                            .add(egui::Button::new(RichText::new("Reiniciar ahora").strong()))
                            .clicked()
                        {
                            restart = true;
                        }
                        if ui.button("Cerrar").clicked() {
                            later = true;
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button(RichText::new(" Ver en GitHub").color(palette.text_secondary))
                            .clicked()
                        {
                            open_release = true;
                        }
                    });
                });
            },
        );

        if install {
            self.start_install(ctx);
        }
        if retry {
            self.check(ctx, true);
        }
        if open_release {
            open_url(&self.release_url);
        }
        if restart {
            if let Some(path) = restart_path {
                restart_app(&path);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        if later {
            self.open = false;
        }
        if !open {
            self.open = false;
        }
        if self.close_now {
            self.close_now = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}
