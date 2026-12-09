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
        let mut retry = false;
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

        egui::Window::new("Actualizaciones")
            .open(&mut open)
            .collapsible(false)
            .fixed_size([570.0, 440.0])
            .vscroll(true)
            .fade_in(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                let dark = ui.visuals().dark_mode;
                let accent = if dark {
                    Color32::from_rgb(110, 168, 232)
                } else {
                    Color32::from_rgb(40, 102, 180)
                };

                ui.horizontal(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(30.0, 30.0), egui::Sense::hover());
                    ui.painter()
                        .rect_filled(rect, 4.0, ui.visuals().selection.bg_fill);
                    ui.painter().text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        "M",
                        egui::FontId::proportional(16.0),
                        Color32::WHITE,
                    );
                    ui.vertical(|ui| {
                        let title = if release.is_some() {
                            "Actualización disponible"
                        } else if restart_path.is_some() {
                            "Actualización instalada"
                        } else if checking {
                            "Buscando actualizaciones"
                        } else {
                            "Actualizaciones"
                        };
                        ui.label(RichText::new(title).strong().size(16.0));
                        ui.label(
                            RichText::new(format!("Versión actual: v{APP_VERSION}"))
                                .weak()
                                .size(10.5),
                        );
                    });
                });
                ui.add_space(8.0);

                if checking {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Consultando los releases de GitHub…");
                    });
                }

                if downloading {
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
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "No cierres la aplicación mientras se descarga. Al terminar se instalará sola.",
                        )
                        .weak()
                        .size(10.5),
                    );
                }

                if let Some(release) = release.as_ref() {
                    ui.label(
                        RichText::new(format!(
                            "Nueva versión disponible: v{}",
                            release.version
                        ))
                        .strong()
                        .size(13.0)
                        .color(accent),
                    );
                    ui.add_space(3.0);
                    if !release.notes.trim().is_empty() {
                        ui.label(RichText::new("Novedades").strong().size(11.0));
                        ui.add_space(2.0);
                        ScrollArea::vertical()
                            .id_salt("update-notes")
                            .max_height(190.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(release.notes.trim()).size(11.0),
                                );
                            });
                    }
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "Se descargará la versión para este sistema y se instalará automáticamente cuando sea posible. Si el programa está instalado en una carpeta protegida, se te indicará cómo completar la instalación.",
                        )
                        .weak()
                        .size(10.5),
                    );
                }

                if let Some(message) = message.as_ref() {
                    ui.add_space(6.0);
                    egui::Frame::none()
                        .fill(ui.visuals().extreme_bg_color)
                        .stroke(Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color))
                        .rounding(4.0)
                        .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                        .show(ui, |ui| {
                            ui.label(RichText::new(message).size(11.0));
                        });
                }

                if let Some(error) = error.as_ref() {
                    ui.add_space(6.0);
                    ui.colored_label(
                        ui.visuals().error_fg_color,
                        RichText::new(error).size(11.0),
                    );
                }

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    if release.is_some() && !downloading {
                        if ui
                            .add(egui::Button::new(
                                RichText::new("Actualizar ahora").strong(),
                            ))
                            .clicked()
                        {
                            install = true;
                        }
                        if ui.button("Más tarde").clicked() {
                            later = true;
                        }
                    }
                    if restart_path.is_some() {
                        if ui
                            .add(egui::Button::new(
                                RichText::new("Reiniciar ahora").strong(),
                            ))
                            .clicked()
                        {
                            restart = true;
                        }
                        if ui.button("Cerrar").clicked() {
                            later = true;
                        }
                    }
                    if error.is_some()
                        && !downloading
                        && !checking
                        && ui.button("Reintentar").clicked()
                    {
                        retry = true;
                    }
                    if ui.button("Ver en GitHub").clicked() {
                        open_release = true;
                    }
                    if release.is_none()
                        && restart_path.is_none()
                        && error.is_none()
                        && ui.button("Cerrar").clicked()
                    {
                        later = true;
                    }
                });
            });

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
