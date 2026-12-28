#![allow(unused_imports)]
//! Gestor unificado de conexiones y credenciales.
//!
//! Una sola ventana lista los sitios SSH/FTP y los perfiles de base de datos,
//! permite editarlos con sus formularios habituales y borrar tanto el perfil
//! como sus secretos del llavero. Los secretos nunca se muestran.

use crate::*;
use eframe::egui::{
    self, Align, Color32, FontId, Frame, Layout, Margin, RichText, ScrollArea, Stroke, Ui,
};
use vault::{ConnectionProfile, CredentialRef, VaultTarget};

/// Fila visible del gestor.
struct VaultRow {
    target: VaultTarget,
    name: String,
    protocol: String,
    detail: String,
    last_used: Option<String>,
    credentials: Vec<CredentialRef>,
}

impl VaultRow {
    fn matches(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        self.name.to_lowercase().contains(query)
            || self.protocol.to_lowercase().contains(query)
            || self.detail.to_lowercase().contains(query)
    }
}

impl App {
    pub(crate) fn vault_window(&mut self, ctx: &egui::Context) {
        if !self.vault_open {
            return;
        }

        // Se construye una vista propia para no retener préstamos de `self`
        // mientras se dibujan los botones.
        let mut rows: Vec<VaultRow> = Vec::new();
        for (index, site) in self.sites.iter().enumerate() {
            let profile = ConnectionProfile::from_site(site);
            let credentials = if site.remember_pw {
                profile.credentials()
            } else {
                Vec::new()
            };
            rows.push(VaultRow {
                target: VaultTarget::Site(index),
                name: profile.meta().name.clone(),
                protocol: profile.protocol_label().to_string(),
                detail: profile.detail(),
                last_used: profile.meta().last_used.clone(),
                credentials,
            });
        }
        for database in self.db_ui.profiles() {
            let profile = ConnectionProfile::from_database(database);
            rows.push(VaultRow {
                target: VaultTarget::Database(database.id.clone()),
                name: profile.meta().name.clone(),
                protocol: profile.protocol_label().to_string(),
                detail: profile.detail(),
                last_used: profile.meta().last_used.clone(),
                credentials: profile.credentials(),
            });
        }

        let query = self.vault_search.trim().to_lowercase();
        let selected = self.vault_selected.clone();
        let confirming = self.vault_confirm_delete.clone();
        let mut open = true;
        let mut close = false;
        let mut select: Option<VaultTarget> = None;
        let mut edit: Option<VaultTarget> = None;
        let mut forget: Option<(VaultTarget, Vec<CredentialRef>)> = None;
        let mut delete: Option<VaultTarget> = None;
        let mut ask_delete: Option<VaultTarget> = None;
        let mut clear_confirm = false;
        let mut new_site = false;
        let mut new_database = false;

        let palette = crate::ui::palette_for(ctx);
        crate::app::show_ide_modal(
            ctx,
            &palette,
            "vault-window",
            crate::i18n::tr("Conexiones y credenciales"),
            egui::vec2(880.0, 560.0),
            &mut open,
            |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(crate::i18n::tr("Conexiones guardadas")).strong().size(15.0));
                    ui.label(
                        RichText::new(crate::trf!("· {} en total", _0 = rows.len()))
                            .weak()
                            .size(11.0),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(crate::i18n::tr("Cerrar")).clicked() {
                            close = true;
                        }
                        if ui.button(crate::i18n::tr("Nueva base de datos…")).clicked() {
                            new_database = true;
                        }
                        if ui.button(crate::i18n::tr("Nuevo sitio SSH/FTP…")).clicked() {
                            new_site = true;
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new(crate::i18n::tr("Buscar")).weak().size(11.0));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.vault_search)
                            .desired_width(320.0)
                            .hint_text(crate::i18n::tr("Nombre, protocolo, host o ruta…")),
                    );
                    ui.label(
                        RichText::new(
                            crate::i18n::tr("Los secretos viven en el llavero del sistema; aquí solo se administran."),
                        )
                        .weak()
                        .size(10.0),
                    );
                });
                if let Some(message) = &self.vault_msg {
                    ui.add_space(2.0);
                    ui.label(RichText::new(message).size(10.5));
                }
                ui.separator();

                let visible: Vec<&VaultRow> =
                    rows.iter().filter(|row| row.matches(&query)).collect();
                if visible.is_empty() {
                    ui.add_space(12.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(if rows.is_empty() {
                                crate::i18n::tr("Todavía no hay conexiones guardadas.")
                            } else {
                                crate::i18n::tr("Ninguna conexión coincide con la búsqueda.")
                            })
                            .weak()
                            .size(11.0),
                        );
                    });
                }

                ScrollArea::vertical()
                    .id_salt("vault_rows")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for row in visible {
                            let is_selected = selected.as_ref() == Some(&row.target);
                            let is_confirming = confirming.as_ref() == Some(&row.target);
                            let dark = ui.visuals().dark_mode;
                            let border = ui.visuals().widgets.noninteractive.bg_stroke.color;
                            Frame::none()
                                .fill(ui.visuals().faint_bg_color)
                                .stroke(Stroke::new(1.0_f32, border))
                                .rounding(0.0)
                                .inner_margin(Margin::symmetric(8.0, 6.0))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        let response = ui.selectable_label(
                                            is_selected,
                                            RichText::new(&row.name).strong().size(12.5),
                                        );
                                        if response.clicked() {
                                            select = Some(row.target.clone());
                                        }
                                        Frame::none()
                                            .fill(ui.visuals().widgets.inactive.bg_fill)
                                            .rounding(0.0)
                                            .inner_margin(Margin::symmetric(5.0, 1.0))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(&row.protocol)
                                                        .size(9.5)
                                                        .weak(),
                                                );
                                            });
                                        ui.label(
                                            RichText::new(&row.detail).weak().size(10.0),
                                        );
                                        if let Some(last) = &row.last_used {
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(crate::trf!("último uso: {last}", last = last))
                                                        .weak()
                                                        .size(9.5),
                                                    );
                                                },
                                            );
                                        }
                                    });
                                    ui.add_space(3.0);
                                    ui.horizontal(|ui| {
                                        if is_confirming {
                                            ui.label(
                                                RichText::new(crate::trf!("¿Eliminar «{}» y sus credenciales?", _0 = row.name))
                                                .color(warn_color(dark))
                                                .size(10.5),
                                            );
                                            if ui.button(crate::i18n::tr("Sí, eliminar")).clicked() {
                                                delete = Some(row.target.clone());
                                                clear_confirm = true;
                                            }
                                            if ui.button(crate::i18n::tr("Cancelar")).clicked() {
                                                clear_confirm = true;
                                            }
                                        } else {
                                            if ui.button(crate::i18n::tr("Editar")).clicked() {
                                                edit = Some(row.target.clone());
                                            }
                                            if !row.credentials.is_empty()
                                                && ui
                                                    .button(crate::i18n::tr("Olvidar secreto"))
                                                    .on_hover_text(
                                                        crate::i18n::tr("Borra la contraseña o frase de paso guardada; el perfil se conserva."),
                                                    )
                                                    .clicked()
                                            {
                                                forget =
                                                    Some((row.target.clone(), row.credentials.clone()));
                                            }
                                            if ui
                                                .button(crate::i18n::tr("Eliminar"))
                                                .on_hover_text(
                                                    crate::i18n::tr("Borra el perfil y todas sus credenciales."),
                                                )
                                                .clicked()
                                            {
                                                ask_delete = Some(row.target.clone());
                                            }
                                        }
                                    });
                                });
                            ui.add_space(4.0);
                        }
                    });
            },
        );

        if close || !open {
            self.vault_open = false;
        }
        if let Some(target) = select {
            self.vault_selected = Some(target);
        }
        if let Some(target) = ask_delete {
            self.vault_confirm_delete = Some(target);
        }
        if clear_confirm {
            self.vault_confirm_delete = None;
        }
        if new_site {
            self.site_manager = true;
            self.vault_open = false;
            self.open_site_editor(None);
        }
        if new_database {
            self.vault_open = false;
            self.db_ui.open_new_connection();
        }
        if let Some(target) = edit {
            self.edit_vault_target(&target, ctx);
        }
        if let Some((target, credentials)) = forget {
            let mut errors = Vec::new();
            for credential in &credentials {
                if let Err(error) = credential.forget() {
                    errors.push(format!("{}: {error}", credential.label, error = error));
                }
            }
            if let VaultTarget::Site(index) = target {
                if let Some(site) = self.sites.get_mut(index) {
                    site.remember_pw = false;
                }
                let _ = profiles::save_sites(&self.sites);
            }
            self.vault_msg = Some(if errors.is_empty() {
                crate::i18n::tr("Credenciales olvidadas.").to_string()
            } else {
                crate::trf!("No se pudieron borrar todas las credenciales: {}", _0 = errors.join("; "))
            });
        }
        if let Some(target) = delete {
            match target {
                VaultTarget::Site(index) => {
                    if index < self.sites.len() {
                        let name = self.sites[index].name.clone();
                        self.delete_site(index);
                        self.vault_msg = Some(crate::trf!("Sitio «{name}» eliminado junto con sus credenciales.", name = name));
                    }
                }
                VaultTarget::Database(id) => {
                    self.db_ui.delete_profile_by_id(&id, ctx);
                    self.vault_msg = Some(crate::i18n::tr("Conexión de base de datos eliminada.").to_string());
                }
            }
            self.vault_selected = None;
            self.vault_confirm_delete = None;
        }
    }

    fn edit_vault_target(&mut self, target: &VaultTarget, ctx: &egui::Context) {
        match target {
            VaultTarget::Site(index) => {
                if *index < self.sites.len() {
                    self.site_manager = true;
                    self.site_selected = Some(*index);
                    self.open_site_editor(Some(*index));
                }
            }
            VaultTarget::Database(id) => {
                self.db_ui.open_manager_for(id);
            }
        }
        let _ = ctx;
    }
}
