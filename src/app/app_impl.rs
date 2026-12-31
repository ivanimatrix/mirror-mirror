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

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.activate_pending_fonts();
        self.poll(ctx);
        self.db_ui.poll(ctx);
        self.poll_trees();
        self.poll_tabs(ctx);
        self.poll_external_changes(ctx);
        self.updates.poll();
        if ctx.input(|i| i.key_pressed(egui::Key::F5)) {
            self.refresh(ctx);
        }
        egui::TopBottomPanel::top("menu").show(ctx, |ui| self.menu_bar(ui));
        let palette = crate::ui::ThemePalette::from_mode(self.theme_mode);
        let density = crate::ui::DensityMetrics::from_mode(self.density_mode);
        // Fila fija de controles globales (tema, densidad, preferencias y ayuda),
        // siempre por encima de las pestañas para que no se desplace con ellas.
        egui::TopBottomPanel::top("ide_tab_controls")
            .exact_height(density.tab_bar_height)
            .frame(
                egui::Frame::none()
                    .fill(palette.bg_chrome)
                    .inner_margin(Margin::symmetric(6.0, 0.0)),
            )
            .show(ctx, |ui| self.tab_controls_bar(ui));
        // Barra de pestañas del IDE.
        egui::TopBottomPanel::top("ide_tab_bar")
            .exact_height(density.tab_bar_height)
            .frame(
                egui::Frame::none()
                    .fill(palette.bg_chrome)
                    .inner_margin(Margin::symmetric(6.0, 0.0)),
            )
            .show(ctx, |ui| self.tab_bar(ui));
        egui::TopBottomPanel::top("top").show(ctx, |ui| self.top_bar(ui));
        // Barra de herramientas contextual: en el modo árbol (sin comparación
        // cargada) va bajo los campos de ruta; en la tabla se dibuja dentro de
        // la vista, debajo de las rutas cargadas.
        if !self.db_compare_open && self.active == 0 && (self.entries.is_empty() || self.tree_mode)
        {
            egui::TopBottomPanel::top("ide_toolbar")
                .exact_height(density.toolbar_height)
                .frame(
                    egui::Frame::none()
                        .fill(palette.bg_base)
                        .inner_margin(Margin::symmetric(6.0, 0.0)),
                )
                .show(ctx, |ui| self.ide_toolbar(ui));
        }
        // Barra de estado inferior del IDE.
        egui::TopBottomPanel::bottom("ide_status_bar")
            .exact_height(density.status_bar_height)
            .frame(
                egui::Frame::none()
                    .fill(palette.bg_chrome)
                    .inner_margin(Margin::symmetric(6.0, 0.0)),
            )
            .show(ctx, |ui| self.status_bar(ui));
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.db_compare_open {
                self.db_compare_view(ui);
            } else if self.active == 0 {
                self.folders_view(ui);
            } else if self.active <= self.tabs.len() {
                let idx = self.active;
                self.file_view(ui, idx);
            } else {
                self.active = 0;
            }
        });
        self.branch_window(ctx);
        self.save_window(ctx);
        self.branch_mismatch_window(ctx);
        self.branch_compare_window(ctx);
        self.session_save_window(ctx);
        self.copy_window(ctx);
        self.manage_window(ctx);
        self.delete_window(ctx);
        self.remote_browse_window(ctx);
        self.properties_window(ctx);
        self.text_exclusions_window(ctx);
        self.sync_window(ctx);
        self.search_window(ctx);
        self.poll_sync_dryrun();
        self.poll_site_test();
        self.tab_windows(ctx);
        self.help_window(ctx);
        self.preferences_window(ctx);
        self.updates.startup_check(ctx);
        self.db_compare_child_windows(ctx);
        self.db_ui.show_manager(ctx);
        if self.db_ui.take_open_request() {
            self.request_view_switch(crate::tabs::ViewTarget::Database, ctx);
        }
        self.site_windows(ctx);
        self.vault_window(ctx);
        self.session_windows(ctx);
        self.tools_windows(ctx);
        self.updates.show(ctx);
    }
}
