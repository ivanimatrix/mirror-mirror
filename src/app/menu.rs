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
    pub(crate) fn top_bar(&mut self, ui: &mut Ui) {
        #[cfg(test)]
        {
            self.dbg.compare_button = None;
        }
        let (mut start, mut refresh, mut cancel) = (false, false, false);
        let mut pick_files = false;
        let mut sync = false;
        ui.horizontal(|ui| {
            ui.heading(RichText::new("Mirror Mirror").strong());
            ui.label(
                RichText::new(
                    "comparador de carpetas, archivos, servidores remotos y bases de datos",
                )
                .weak(),
            );
            ui.separator();
            ui.menu_button("Herramientas", |ui| {
                if ui.button("Comparar binarios (hexadecimal)…").clicked() {
                    self.tools.hex_open = true;
                    ui.close_menu();
                }
                if ui.button("Comparar imágenes…").clicked() {
                    self.tools.image_open = true;
                    ui.close_menu();
                }
            });
        });
        ui.add_space(2.0);

        // Pestañas: la comparación de carpetas es la pestaña base.
        self.tab_bar(ui);

        // La vista de base de datos sustituye a los paneles de carpetas.
        if self.db_compare_open {
            return;
        }

        // Mostrar nombre de sesión cargada (visible en ambas vistas)
        if !self.session_name.is_empty() {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let accent = ui.ctx().style().visuals.selection.bg_fill;
                ui.label(RichText::new("💾").size(14.0).color(accent));
                ui.label(RichText::new(&self.session_name).strong().size(12.0));
            });
        }

        ui.add_space(2.0);
        if self.active != 0 {
            return;
        }

        let (mut ev_l, mut ev_r) = (SideEvent::default(), SideEvent::default());
        {
            let sites = &self.sites;
            ui.columns(2, |c| {
                ev_l = source_panel(&mut c[0], "izq", "Izquierda", &mut self.cfg_l, sites);
                ev_r = source_panel(&mut c[1], "der", "Derecha  ", &mut self.cfg_r, sites);
            });
        }
        {
            // Un sitio guardado se carga y lista; al elegir una carpeta se lista de inmediato.
            let ctx = ui.ctx().clone();
            if let Some(i) = ev_l.site {
                self.apply_site(true, i, &ctx);
            } else if ev_l.list && !self.maybe_autocompare(&ctx) {
                self.list_side(true, &ctx);
            }
            if let Some(i) = ev_r.site {
                self.apply_site(false, i, &ctx);
            } else if ev_r.list && !self.maybe_autocompare(&ctx) {
                self.list_side(false, &ctx);
            }
            if ev_l.browse {
                self.open_remote_browse(true, &ctx);
            }
            if ev_r.browse {
                self.open_remote_browse(false, &ctx);
            }
            // Manejar "Este equipo" - abrir diálogo de carpeta local.
            // Al elegir carpeta, si ambos lados son válidos, se compara solo.
            if ev_l.local_folder {
                if let Some(p) = rfd::FileDialog::new().pick_folder() {
                    self.cfg_l.path = p.display().to_string();
                    self.cfg_l.kind = SrcKind::Local;
                    self.cfg_l.site_just_loaded = false;
                    self.cfg_l.site_name.clear();
                    if !self.maybe_autocompare(&ctx) {
                        self.list_side(true, &ctx);
                    }
                }
            }
            if ev_r.local_folder {
                if let Some(p) = rfd::FileDialog::new().pick_folder() {
                    self.cfg_r.path = p.display().to_string();
                    self.cfg_r.kind = SrcKind::Local;
                    self.cfg_r.site_just_loaded = false;
                    self.cfg_r.site_name.clear();
                    if !self.maybe_autocompare(&ctx) {
                        self.list_side(false, &ctx);
                    }
                }
            }
        }

        ui.horizontal(|ui| {
            let busy = self.busy();
            // Un único «Comparar», activo solo cuando ambos lados tienen una
            // carpeta/origen válido.
            let both_loaded = self.cfg_l.to_spec().is_ok() && self.cfg_r.to_spec().is_ok();
            let can_compare = !busy && both_loaded;
            let btn = egui::Button::new(RichText::new("Comparar").strong().color(Color32::WHITE))
                .fill(accent(self.dark));
            let response = ui.add_enabled(can_compare, btn);
            #[cfg(test)]
            {
                self.dbg.compare_button = Some(response.rect);
            }
            if response.clicked() {
                start = true;
            }
            // Las acciones que operan sobre el resultado solo tienen sentido
            // cuando ya se generó una comparación.
            let has_comparison = !self.entries.is_empty();
            if has_comparison {
                let can_refresh = !busy && self.spec_l.is_some() && self.spec_r.is_some();
                if ui
                    .add_enabled(can_refresh, egui::Button::new("Refrescar"))
                    .on_hover_text("Repite la comparación con las carpetas ya cargadas (F5)")
                    .clicked()
                {
                    refresh = true;
                }
                if ui
                    .add_enabled(can_refresh && !busy, egui::Button::new("Sincronizar…"))
                    .on_hover_text("Simula (dry-run) y aplica cambios entre los dos lados (Ctrl+Mayús+S)")
                    .clicked()
                {
                    sync = true;
                }
            }
            if busy {
                let stop = egui::Button::new(RichText::new("Cancelar").color(Color32::WHITE))
                    .fill(Color32::from_rgb(200, 70, 70));
                if ui.add(stop).clicked() {
                    cancel = true;
                }
                ui.spinner();
            }
            if ui.add_enabled(!busy, egui::Button::new("Intercambiar")).clicked() {
                self.swap_sides();
            }
            if ui
                .add_enabled(!busy, egui::Button::new("Comparar archivos…"))
                .on_hover_text("Elige dos archivos cualesquiera y ábrelos en una pestaña")
                .clicked()
            {
                pick_files = true;
            }
            if has_comparison {
                ui.checkbox(&mut self.only_diff, "Solo diferencias");
                ui.add_enabled(
                    self.only_diff,
                    egui::Checkbox::new(&mut self.content_only, "Solo contenido"),
                )
                .on_hover_text(
                    "Con «Solo diferencias», oculta además los archivos que solo cambian en\n\
                     saltos de línea o en metadatos: deja únicamente diferencias de contenido.",
                );
                if !self.only_diff {
                    self.content_only = false;
                }
            }
            // Opciones que configuran la comparación: se muestran cuando ambos
            // lados están cargados (para poder ajustarlas antes de comparar) o
            // cuando ya hay una comparación generada.
            if both_loaded || has_comparison {
                ui.checkbox(&mut self.meta_check, "Detectar diferencias de metadatos").on_hover_text(
                    "Marca con otro color y otro icono los archivos que tienen el mismo contenido pero distinta\nfecha o permisos, y los que solo difieren en saltos de línea. Aplica a la siguiente comparación.",
                );
                ui.checkbox(&mut self.deep, "Verificar contenido remoto")
                    .on_hover_text(
                        "Con servidores remotos se compara por tamaño. Activa esto para descargar \
                         los archivos de igual tamaño y comparar su contenido (más lento).",
                    );
            }
        });

        if pick_files {
            let ctx = ui.ctx().clone();
            self.pick_two_files(&ctx);
        }
        if cancel {
            self.cancel_all();
        }
        if refresh {
            self.refresh(ui.ctx());
        }
        if sync {
            self.open_sync();
        }
        if (start || self.autostart) && !self.busy() {
            self.autostart = false;
            self.start_from_form(ui.ctx());
        }
    }
}
