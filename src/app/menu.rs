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
    /// Formulario de orígenes de la comparación de carpetas. La barra de
    /// pestañas y la toolbar contextual son paneles independientes del chrome.
    pub(crate) fn top_bar(&mut self, ui: &mut Ui) {
        // La vista de base de datos sustituye a los paneles de carpetas.
        if self.db_compare_open {
            return;
        }

        // Mostrar nombre de sesión cargada (visible en ambas vistas)
        if !self.session_name.is_empty() {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let accent = ui.ctx().style().visuals.selection.bg_fill;
                let (icon_rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                crate::icons::paint_icon(ui.painter(), icon_rect, Icon::Save, accent);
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
                ev_l = source_panel(&mut c[0], "izq", crate::i18n::tr("Izquierda"), &mut self.cfg_l, sites);
                ev_r = source_panel(&mut c[1], "der", crate::i18n::tr("Derecha  "), &mut self.cfg_r, sites);
            });
        }
        {
            // Un sitio guardado se carga y lista; «Este equipo» elige una
            // carpeta local. El campo de ruta editable y «Examinar…» están en
            // la barra dual de rutas de la vista de carpetas.
            let ctx = ui.ctx().clone();
            if let Some(i) = ev_l.site {
                self.apply_site(true, i, &ctx);
            }
            if let Some(i) = ev_r.site {
                self.apply_site(false, i, &ctx);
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
    }

    /// Barra de herramientas contextual del IDE: acciones primarias y filtros
    /// tipo *pill* de la vista de carpetas.
    pub(crate) fn ide_toolbar(&mut self, ui: &mut Ui) {
        #[cfg(test)]
        {
            self.dbg.compare_button = None;
        }
        if self.db_compare_open {
            return;
        }
        let palette = crate::ui::ThemePalette::from_mode(self.theme_mode);
        let (mut start, mut refresh, mut cancel) = (false, false, false);
        let mut pick_files = false;
        let mut branch_compare = false;
        let mut sync = false;
        let row_top = ui.cursor().top();
        ui.horizontal(|ui| {
            let busy = self.busy();
            // Un único «Comparar», activo solo cuando ambos lados tienen una
            // carpeta/origen válido.
            let both_loaded = self.cfg_l.to_spec().is_ok() && self.cfg_r.to_spec().is_ok();
            let can_compare = !busy && both_loaded;
            let response = ui_primary_button(ui, &palette, crate::i18n::tr("Comparar"), can_compare);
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
                    .add_enabled(can_refresh, egui::Button::new(crate::i18n::tr("Refrescar")))
                    .on_hover_text(crate::i18n::tr("Repite la comparación con las carpetas ya cargadas (F5)"))
                    .clicked()
                {
                    refresh = true;
                }
                if ui
                    .add_enabled(can_refresh && !busy, egui::Button::new(crate::i18n::tr("Sincronizar…")))
                    .on_hover_text(crate::i18n::tr("Simula (dry-run) y aplica cambios entre los dos lados (Ctrl+Mayús+S)"))
                    .clicked()
                {
                    sync = true;
                }
            }
            if busy {
                let stop = egui::Button::new(RichText::new(crate::i18n::tr("Cancelar")).color(palette.accent_text))
                    .fill(palette.diff_del_fg);
                if ui.add(stop).clicked() {
                    cancel = true;
                }
                ui.spinner();
                // Progreso de la verificación remota en segundo plano.
                let pending = self.entries.iter().filter(|e| e.pending).count();
                if self.scanning && pending > 0 {
                    ui.label(
                        RichText::new(crate::trf!("Verificando contenido: {pending} pendientes", pending = pending))
                            .size(11.0)
                            .color(palette.text_secondary),
                    );
                }
            }
            if ui.add_enabled(!busy, egui::Button::new(crate::i18n::tr("Intercambiar"))).clicked() {
                self.swap_sides();
            }
            if ui
                .add_enabled(!busy, egui::Button::new(crate::i18n::tr("Comparar archivos…")))
                .on_hover_text(crate::i18n::tr("Elige dos archivos cualesquiera y ábrelos en una pestaña"))
                .clicked()
            {
                pick_files = true;
            }
            if ui
                .add_enabled(!busy, egui::Button::new(crate::i18n::tr("Comparar ramas…")))
                .on_hover_text(
                    crate::i18n::tr("Compara la misma carpeta entre dos ramas de git y permite pasar \
                     diferencias de una a otra creando un commit"),
                )
                .clicked()
            {
                branch_compare = true;
            }
            if has_comparison {
                let diff_count = self
                    .entries
                    .iter()
                    .filter(|e| e.has_diff || e.status != Status::Same)
                    .count();
                if ui_filter_pill(
                    ui,
                    &palette,
                    crate::i18n::tr("Solo diferencias"),
                    Some(diff_count),
                    self.only_diff,
                )
                .on_hover_text(crate::i18n::tr("Muestra únicamente las filas con diferencias"))
                .clicked()
                {
                    self.only_diff = !self.only_diff;
                }
                ui.add_enabled_ui(self.only_diff, |ui| {
                    if ui_filter_pill(ui, &palette, crate::i18n::tr("Solo contenido"), None, self.content_only)
                        .on_hover_text(
                            crate::i18n::tr("Con «Solo diferencias», oculta además los archivos que solo cambian en\n\
                             saltos de línea o en metadatos: deja únicamente diferencias de contenido."),
                        )
                        .clicked()
                    {
                        self.content_only = !self.content_only;
                    }
                });
                if !self.only_diff {
                    self.content_only = false;
                }
            }
            // Opciones que configuran la comparación: se muestran cuando ambos
            // lados están cargados (para poder ajustarlas antes de comparar) o
            // cuando ya hay una comparación generada.
            if both_loaded || has_comparison {
                ui.checkbox(&mut self.meta_check, crate::i18n::tr("Metadatos")).on_hover_text(
                    crate::i18n::tr("Detectar diferencias de metadatos: marca con otro color y otro icono los archivos que tienen el mismo contenido pero distinta\nfecha o permisos, y los que solo difieren en saltos de línea. Aplica a la siguiente comparación."),
                );
                let excl_count_l = crate::scan::parse_text_exclusions(&self.text_exclusions_l).len() + self.diff_exclusions_l.len();
                let excl_count_r = crate::scan::parse_text_exclusions(&self.text_exclusions_r).len() + self.diff_exclusions_r.len();
                let total_excl = excl_count_l + excl_count_r + self.excluded_paths.len();
                let excluded_count = self.entries.iter().filter(|e| e.excluded).count();
                let label = if total_excl == 0 {
                    crate::i18n::tr("Exclusiones…").to_string()
                } else if excluded_count > 0 {
                    crate::trf!("Exclusiones ({total_excl}) · {excluded_count} filtrados…", total_excl = total_excl, excluded_count = excluded_count)
                } else {
                    crate::trf!("Exclusiones ({total_excl})…", total_excl = total_excl)
                };
                if ui
                    .button(label)
                    .on_hover_text(
                        crate::i18n::tr("Oculta los archivos cuya única diferencia de contenido sea uno de los textos indicados \
                         o cuyas diferencias coincidan con los criterios por diferencias. \
                         Cada panel tiene sus propias exclusiones. También puedes incluir de nuevo rutas excluidas manualmente."),
                    )
                    .clicked()
                {
                    self.text_exclusions_open = true;
                }
            }
        });
        // Borde inferior de la fila (1 px): se ancla al contenido de la barra,
        // no al panel completo (también se usa embebida en la vista).
        let row_bottom = (ui.cursor().top() - ui.spacing().item_spacing.y).max(row_top + 1.0);
        ui.painter().hline(
            ui.max_rect().x_range(),
            row_bottom,
            Stroke::new(1.0_f32, palette.border_subtle),
        );

        if pick_files {
            let ctx = ui.ctx().clone();
            self.pick_two_files(&ctx);
        }
        if branch_compare {
            self.open_branch_compare();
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
