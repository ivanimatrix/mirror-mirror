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
        egui::TopBottomPanel::top("top").show(ctx, |ui| self.top_bar(ui));
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            let text = if self.copying {
                let verb = match self.op_kind {
                    OpKind::Save => "Guardando",
                    OpKind::Undo => "Restaurando",
                    OpKind::Copy => "Copiando",
                    OpKind::Manage => "Modificando",
                };
                format!(
                    "{verb} {}/{}…",
                    self.progress.load(Ordering::Relaxed),
                    self.total
                )
            } else {
                self.msg.clone()
            };
            let prompt = self.host_key_prompt.clone();
            let approval = self.host_key_approval.clone();
            let mut update_key = false;
            let mut approve_key = false;
            let mut discard = false;
            ui.horizontal(|ui| {
                if let Some(info) = &approval {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Cancelar").clicked() {
                            discard = true;
                        }
                        if ui
                            .button(format!("Confiar en «{}» y conectar", info.host))
                            .clicked()
                        {
                            approve_key = true;
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(text).weak().size(12.0)).truncate(),
                            );
                        });
                    });
                } else if let Some((host, _port)) = &prompt {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Descartar").clicked() {
                            discard = true;
                        }
                        if ui
                            .button(format!("Actualizar clave de «{host}» y reintentar"))
                            .clicked()
                        {
                            update_key = true;
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(text).weak().size(12.0)).truncate(),
                            );
                        });
                    });
                } else {
                    ui.add(egui::Label::new(RichText::new(text).weak().size(12.0)).truncate());
                }
            });
            if discard {
                self.host_key_prompt = None;
                self.host_key_approval = None;
                self.pending = None;
            }
            if approve_key {
                if let Some(info) = approval {
                    crate::ssh::approve(&info);
                    self.host_key_approval = None;
                    self.msg = "Clave del host aprobada. Reintentando…".into();
                    self.retry_pending(ctx);
                }
            }
            if update_key {
                if let Some((host, port)) = prompt {
                    match remote::forget_host_key(&host, port) {
                        Ok(()) => {
                            self.host_key_prompt = None;
                            self.msg = "Clave del host actualizada. Reintentando…".into();
                            self.retry_pending(ctx);
                        }
                        Err(error) => {
                            self.host_key_prompt = None;
                            self.msg = format!("No se pudo actualizar la clave del host: {error}");
                        }
                    }
                }
            }
        });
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
        self.session_save_window(ctx);
        self.copy_window(ctx);
        self.manage_window(ctx);
        self.delete_window(ctx);
        self.remote_browse_window(ctx);
        self.properties_window(ctx);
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
