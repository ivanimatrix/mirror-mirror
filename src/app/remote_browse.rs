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
    /// Abre el explorador de carpetas del sitio remoto de un lado.
    pub(crate) fn open_remote_browse(&mut self, left: bool, ctx: &egui::Context) {
        let c = if left { &self.cfg_l } else { &self.cfg_r };
        if c.kind == SrcKind::Local {
            self.msg = crate::i18n::tr("El explorador remoto solo se usa con SFTP o FTP").into();
            return;
        }
        let path = c.remote_path.trim().to_string();
        let mut b = RemoteBrowser {
            left,
            kind: c.kind,
            host: c.host.trim().to_string(),
            port: c.port.trim().to_string(),
            user: c.user.trim().to_string(),
            password: c.password.clone(),
            auth: c.auth,
            key_path: c.key_path.clone(),
            passphrase: c.passphrase.clone(),
            secure: c.secure,
            path: path.clone(),
            path_edit: path,
            rows: Vec::new(),
            selected: None,
            loading: false,
            error: None,
            rx: None,
        };
        start_browse_list(&mut b, ctx);
        self.remote_browse = Some(b);
    }
    /// Ventana modal para recorrer las carpetas del servidor y elegir una ruta.
    pub(crate) fn remote_browse_window(&mut self, ctx: &egui::Context) {
        let Some(mut b) = self.remote_browse.take() else {
            return;
        };

        // Resultado del listado en segundo plano.
        if let Some(rx) = b.rx.take() {
            match rx.try_recv() {
                Ok(res) => {
                    b.loading = false;
                    match res {
                        Ok((abs, rows)) => {
                            b.rows = rows;
                            b.error = None;
                            // Guarda la ruta absoluta para poder subir de nivel.
                            if !abs.is_empty() {
                                b.path = abs.clone();
                                b.path_edit = abs;
                            }
                        }
                        Err(e) => {
                            b.rows.clear();
                            b.error = Some(e);
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => b.rx = Some(rx),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    b.loading = false;
                    b.error = Some(crate::i18n::tr("La conexión se cerró inesperadamente").into());
                }
            }
        }

        let title = if b.left {
            crate::i18n::tr("Explorar sitio remoto (izquierda)")
        } else {
            crate::i18n::tr("Explorar sitio remoto (derecha)")
        };
        let (mut close, mut load) = (false, false);
        let mut nav: Option<String> = None;
        let mut open = true;
        let palette = crate::ui::palette_for(ctx);

        crate::app::show_ide_modal(
            ctx,
            &palette,
            "remote-browse-window",
            title,
            egui::vec2(640.0, 540.0),
            &mut open,
            |ui| {
                ui.set_min_size(vec2(600.0, 500.0));

                let up_now = parent_remote(&b.path);
                let can_up = !b.path.is_empty() && up_now != b.path;

                ui.horizontal(|ui| {
                    ui.label(crate::i18n::tr("Ruta:"));
                    let w = (ui.available_width() - 60.0).max(120.0);
                    let resp =
                        ui.add(egui::TextEdit::singleline(&mut b.path_edit).desired_width(w));
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        nav = Some(b.path_edit.trim().to_string());
                    }
                    if ui.button(crate::i18n::tr("Ir")).clicked() {
                        nav = Some(b.path_edit.trim().to_string());
                    }
                });

                ui.horizontal(|ui| {
                    // Botón dedicado para subir un nivel de carpeta.
                    if icon_button(ui, Icon::ArrowU, crate::i18n::tr("Subir un nivel"), can_up)
                        .on_hover_text(crate::i18n::tr("Sube a la carpeta superior"))
                        .clicked()
                    {
                        nav = Some(up_now.clone());
                    }
                    if ui.button(crate::i18n::tr("Recargar")).clicked() {
                        nav = Some(b.path.clone());
                    }
                    let shown = if b.path.is_empty() {
                        crate::i18n::tr("(carpeta de inicio)").to_string()
                    } else {
                        b.path.clone()
                    };
                    ui.label(RichText::new(shown).monospace().weak());
                });

                if b.loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(crate::i18n::tr("Conectando y listando…"));
                    });
                }
                if let Some(e) = &b.error {
                    ui.label(RichText::new(e).color(warn_color(ui.visuals().dark_mode)));
                }
                ui.separator();

                let dim = ui.visuals().weak_text_color();
                egui::ScrollArea::vertical()
                    .id_salt("explorador_remoto")
                    .auto_shrink([false, false])
                    .max_height(300.0)
                    .show(ui, |ui| {
                        let rows = b.rows.clone();
                        // Fila «..» para subir un nivel, como en un explorador.
                        if can_up {
                            let resp = ui
                                .horizontal(|ui| {
                                    let (icon_rect, _) =
                                        ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                                    paint_icon(ui.painter(), icon_rect, Icon::ArrowU, dim);
                                    ui.selectable_label(false, "..")
                                })
                                .inner;
                            if resp.clicked() {
                                nav = Some(up_now.clone());
                            }
                        }
                        if rows.is_empty() && !b.loading && b.error.is_none() {
                            ui.label(RichText::new(crate::i18n::tr("(sin subcarpetas)")).weak());
                        }
                        for (name, is_dir) in rows {
                            let selected = b.selected.as_deref() == Some(name.as_str());
                            let resp = ui
                                .horizontal(|ui| {
                                    let (icon_rect, _) =
                                        ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                                    let (icon, color) = if is_dir {
                                        (Icon::FolderClosed, Color32::from_rgb(222, 174, 68))
                                    } else {
                                        (Icon::File, dim)
                                    };
                                    paint_icon(ui.painter(), icon_rect, icon, color);
                                    if is_dir {
                                        ui.selectable_label(selected, &name)
                                    } else {
                                        ui.add(egui::Label::new(RichText::new(&name).weak()))
                                    }
                                })
                                .inner;
                            if is_dir {
                                if resp.clicked() {
                                    b.selected = Some(name.clone());
                                }
                                if resp.double_clicked() {
                                    nav = Some(join_remote(&b.path, &name));
                                }
                            }
                        }
                    });

                ui.separator();
                ui.horizontal(|ui| {
                    let chosen = b
                        .selected
                        .as_ref()
                        .map(|n| join_remote(&b.path, n))
                        .unwrap_or_else(|| b.path.clone());
                    if ui
                        .add_enabled(!b.loading, egui::Button::new(crate::i18n::tr("Cargar")))
                        .on_hover_text(crate::i18n::tr("Carga esta carpeta en el panel para compararla"))
                        .clicked()
                    {
                        load = true;
                    }
                    let shown = if chosen.is_empty() {
                        crate::i18n::tr("(carpeta de inicio)").to_string()
                    } else {
                        chosen
                    };
                    ui.label(RichText::new(crate::trf!("Se cargará: {shown}", shown = shown)).weak());
                    if ui.button(crate::i18n::tr("Cancelar")).clicked() {
                        close = true;
                    }
                });
                ui.label(
                    RichText::new(
                        crate::i18n::tr("Doble clic entra en una carpeta. «Cargar» usa la carpeta seleccionada o la actual."),
                    )
                    .weak()
                    .size(11.5),
                );
            },
        );

        if let Some(p) = nav {
            b.path = p;
            b.path_edit = b.path.clone();
            start_browse_list(&mut b, ctx);
            self.remote_browse = Some(b);
            return;
        }
        if load {
            let chosen = b
                .selected
                .as_ref()
                .map(|n| join_remote(&b.path, n))
                .unwrap_or_else(|| b.path.clone());
            if b.left {
                self.cfg_l.remote_path = chosen;
            } else {
                self.cfg_r.remote_path = chosen;
            }
            self.remote_browse = None;
            if !self.maybe_autocompare(ctx) {
                self.list_side(b.left, ctx);
            }
            return;
        }
        if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.remote_browse = None;
        } else {
            self.remote_browse = Some(b);
        }
    }
    /// Ventana modal para mostrar las propiedades del archivo/carpeta.
    pub(crate) fn properties_window(&mut self, ctx: &egui::Context) {
        let Some(p) = self.properties.take() else {
            return;
        };

        let side_str = if p.left { crate::i18n::tr("Izquierda") } else { crate::i18n::tr("Derecha") };
        let type_str = if p.is_dir { crate::i18n::tr("Carpeta") } else { crate::i18n::tr("Archivo") };

        let mut close = false;
        let mut open = true;
        let palette = crate::ui::palette_for(ctx);
        let title = crate::trf!("Propiedades — {} ({})", _0 = type_str, _1 = side_str);
        crate::app::show_ide_modal(
            ctx,
            &palette,
            "remote-properties-window",
            &title,
            egui::vec2(460.0, 300.0),
            &mut open,
            |ui| {
                ui.set_min_width(420.0);
                ui.style_mut().spacing.item_spacing = vec2(8.0, 6.0);

                // Tipo y ruta relativa
                ui.horizontal(|ui| {
                    ui.label(RichText::new(crate::i18n::tr("Tipo:")).strong());
                    ui.label(type_str);
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new(crate::i18n::tr("Ruta relativa:")).strong());
                    ui.label(RichText::new(p.rel.to_string_lossy()).monospace());
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new(crate::i18n::tr("Ruta completa:")).strong());
                    ui.label(RichText::new(&p.abs_path).monospace().weak());
                });

                ui.separator();

                // Metadatos si existen
                if let Some(meta) = &p.meta {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(crate::i18n::tr("Tamaño:")).strong());
                        if p.is_dir {
                            if let Some((bytes, files)) = p.dir_size {
                                ui.label(crate::trf!("{} ({} archivos)", _0 = format_bytes(bytes), _1 = files));
                            } else {
                                ui.label(crate::i18n::tr("(carpeta)"));
                            }
                        } else {
                            ui.label(format_bytes(meta.size));
                        }
                    });
                    if let Some(r#mod) = meta.modified {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(crate::i18n::tr("Modificado:")).strong());
                            ui.label(
                                chrono::DateTime::<chrono::Local>::from(r#mod)
                                    .format("%Y-%m-%d %H:%M:%S")
                                    .to_string(),
                            );
                        });
                    }
                    if let Some(mode) = meta.mode {
                        #[cfg(unix)]
                        {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(crate::i18n::tr("Permisos:")).strong());
                                ui.label(RichText::new(format!("{:o}", mode)).monospace());
                            });
                        }
                        #[cfg(not(unix))]
                        {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(crate::i18n::tr("Permisos:")).strong());
                                ui.label(RichText::new(format!("0x{:x}", mode)).monospace());
                            });
                        }
                    }
                } else {
                    ui.label(RichText::new(crate::i18n::tr("(no existe en este lado)")).weak().italics());
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(crate::i18n::tr("Cerrar")).clicked() {
                        close = true;
                    }
                });
            },
        );

        if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            // No hacer nada, ya se cerró
        } else {
            self.properties = Some(p);
        }
    }
}
