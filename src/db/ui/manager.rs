//! Administrador de conexiones guardadas.

use eframe::egui::{self, RichText, Ui};
use tokio_util::sync::CancellationToken;

use crate::db::model::DbEngine;
use crate::db::profile::{self, DbProfile, SshAuth};

use super::conn_modal::{ConnAction, ConnModal, ConnTarget, ConnectionForm, Side};
use super::schema::test_connection;
use super::state::{DbTab, UiMsg};
use super::DbUiState;

impl DbUiState {
    /// Ventana de administración de conexiones.
    pub fn show_manager(&mut self, ctx: &egui::Context) {
        if !self.manager_open {
            return;
        }
        let mut open = true;
        let mut close = false;
        egui::Window::new("Administrar conexiones")
            .open(&mut open)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .collapsible(false)
            .fixed_size([920.0, 600.0])
            .fade_in(false)
            .show(ctx, |ui| self.manager_ui(ui, &mut close));
        if !open || close {
            self.manager_open = false;
            self.manager_delete = None;
            if self.manager_test_task.is_some() {
                self.cancel_all();
            }
            if self
                .modal
                .as_ref()
                .is_some_and(|modal| modal.target == ConnTarget::Manager)
            {
                self.modal = None;
            }
        }
        if self.manager_open {
            self.modal_window_for(ctx, true);
        }
    }

    fn manager_ui(&mut self, ui: &mut Ui, close: &mut bool) {
        let ctx = ui.ctx().clone();

        // Cabecera: título, contador y acciones principales.
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Conexiones de base de datos")
                    .strong()
                    .size(15.0),
            );
            ui.label(
                RichText::new(format!("· {} guardada(s)", self.profiles.len()))
                    .weak()
                    .size(11.0),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Cerrar").clicked() {
                    *close = true;
                }
                if ui.button("Nueva conexión…").clicked() {
                    self.modal = Some(ConnModal::manager(ConnectionForm::default()));
                }
            });
        });
        ui.add_space(4.0);

        // Buscador.
        ui.horizontal(|ui| {
            ui.label(RichText::new("Buscar").weak().size(11.0));
            ui.add(
                egui::TextEdit::singleline(&mut self.manager_search)
                    .desired_width(320.0)
                    .hint_text("Nombre, motor, host o archivo…"),
            );
            if !self.manager_search.is_empty() && ui.small_button("Limpiar").clicked() {
                self.manager_search.clear();
            }
        });
        ui.separator();

        let needle = self.manager_search.trim().to_lowercase();
        let rows = self
            .profiles
            .iter()
            .enumerate()
            .filter(|(_, profile)| {
                needle.is_empty()
                    || profile.name.to_lowercase().contains(&needle)
                    || profile.engine.name().to_lowercase().contains(&needle)
                    || profile.host.to_lowercase().contains(&needle)
                    || profile
                        .path
                        .as_deref()
                        .is_some_and(|path| path.to_lowercase().contains(&needle))
            })
            .map(|(index, profile)| (index, profile.clone()))
            .collect::<Vec<_>>();
        let mut selected = self.manager_selected;
        let mut test_request = None;
        let mut edit_request = None;
        let mut delete_request = None;
        let mut delete_now = None;
        let mut use_side = None;

        let manager_height = (ui.available_height() - 4.0).max(220.0);
        ui.horizontal_top(|ui| {
            // Panel izquierdo: lista de conexiones.
            ui.allocate_ui_with_layout(
                egui::vec2(310.0, manager_height),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    ui.label(RichText::new("Guardadas").strong().size(12.0));
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .id_salt("db-manager-list")
                        .auto_shrink([false, false])
                        .max_height((manager_height - 28.0).max(120.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            if self.profiles.is_empty() {
                                ui.label(
                                    RichText::new(
                                        "Todavía no hay conexiones.\nUsa «Nueva conexión…».",
                                    )
                                    .weak(),
                                );
                            } else if rows.is_empty() {
                                ui.label(RichText::new("Ninguna coincide con la búsqueda.").weak());
                            }
                            for (index, profile) in &rows {
                                let label =
                                    format!("{}  ·  {}", profile.name, profile.engine.name());
                                if ui
                                    .selectable_label(selected == Some(*index), label)
                                    .clicked()
                                {
                                    selected = Some(*index);
                                    self.manager_test_result = None;
                                    self.manager_test_profile = None;
                                    self.manager_delete = None;
                                }
                            }
                        });
                },
            );
            ui.separator();

            // Panel derecho: detalle y acciones.
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                let Some(index) = selected else {
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new("Selecciona una conexión para ver su información.").weak(),
                    );
                    return;
                };
                let Some(profile) = self.profiles.get(index).cloned() else {
                    return;
                };
                let known_version = self.profile_versions.get(&profile.id).cloned();

                ui.horizontal(|ui| {
                    ui.label(RichText::new(&profile.name).strong().size(15.0));
                    ui.label(RichText::new(profile.engine.name()).weak().size(11.0));
                });
                ui.add_space(4.0);

                let detail_height = (manager_height - 190.0).max(120.0);
                egui::Frame::group(ui.style())
                    .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("db-manager-detail-scroll")
                            .auto_shrink([false, false])
                            .max_height(detail_height)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                egui::Grid::new("db-manager-detail")
                                    .num_columns(2)
                                    .spacing([14.0, 5.0])
                                    .show(ui, |ui| {
                                        for (label, value) in DbUiState::profile_detail_rows(
                                            &profile,
                                            known_version.as_deref(),
                                        ) {
                                            ui.label(RichText::new(label).weak().size(11.0));
                                            ui.label(RichText::new(value).size(11.0));
                                            ui.end_row();
                                        }
                                    });
                            });
                    });
                ui.add_space(4.0);

                // Estado de la prueba de conexión.
                if self.manager_testing {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Probando la conexión…").weak());
                    });
                } else if let Some(result) = &self.manager_test_result {
                    egui::Frame::none()
                        .fill(ui.visuals().extreme_bg_color)
                        .rounding(3.0)
                        .inner_margin(egui::Margin::symmetric(6.0, 4.0))
                        .show(ui, |ui| match result {
                            Ok(text) => {
                                ui.colored_label(egui::Color32::from_rgb(70, 190, 120), text);
                            }
                            Err(error) => {
                                ui.colored_label(
                                    ui.visuals().error_fg_color,
                                    format!("No se pudo conectar: {error}"),
                                );
                            }
                        });
                }
                ui.add_space(4.0);

                // Acciones de la conexión.
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!self.manager_testing, egui::Button::new("Probar conexión"))
                        .clicked()
                    {
                        test_request = Some(index);
                    }
                    if ui.button("Editar…").clicked() {
                        edit_request = Some(index);
                    }
                    if ui.button("Eliminar").clicked() {
                        delete_request = Some(index);
                    }
                });
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Usar en la comparación:").weak().size(11.0));
                    if ui.button("Izquierda").clicked() {
                        use_side = Some(Side::Left);
                    }
                    if ui.button("Derecha").clicked() {
                        use_side = Some(Side::Right);
                    }
                });

                if self.manager_delete == Some(index) {
                    ui.add_space(2.0);
                    egui::Frame::none()
                        .fill(ui.visuals().extreme_bg_color)
                        .rounding(3.0)
                        .inner_margin(egui::Margin::symmetric(6.0, 4.0))
                        .show(ui, |ui| {
                            ui.colored_label(
                                ui.visuals().error_fg_color,
                                format!("¿Eliminar la conexión «{}»?", profile.name),
                            );
                            ui.horizontal(|ui| {
                                if ui.button("Sí, eliminar").clicked() {
                                    delete_now = Some(index);
                                }
                                if ui.button("Cancelar").clicked() {
                                    self.manager_delete = None;
                                }
                            });
                        });
                }
            });
        });

        if selected != self.manager_selected {
            self.manager_selected = selected;
            self.manager_test_result = None;
            self.manager_test_profile = None;
            self.manager_delete = None;
        }
        if let Some(index) = test_request {
            if let Some(profile) = self.profiles.get(index).cloned() {
                self.start_manager_test(profile, &ctx);
            }
        }
        if let Some(index) = edit_request {
            if let Some(profile) = self.profiles.get(index).cloned() {
                self.modal = Some(ConnModal::manager(ConnectionForm::from_profile(&profile)));
            }
        }
        if let Some(index) = delete_request {
            self.manager_delete = Some(index);
        }
        if let Some(index) = delete_now {
            self.delete_manager_profile(index, &ctx);
        }
        if let Some(side) = use_side {
            self.use_manager_profile(side);
        }
    }

    // ─────────────────────────── Diálogos ───────────────────────────

    pub(super) fn modal_window_for(&mut self, ctx: &egui::Context, manager: bool) {
        let target = match self.modal.as_ref() {
            Some(modal) => modal.target,
            None => return,
        };
        if (target == ConnTarget::Manager) != manager {
            return;
        }
        let action = match self.modal.as_mut() {
            Some(modal) => modal.show(ctx),
            None => return,
        };
        match action {
            ConnAction::None => {}
            ConnAction::Cancel => self.modal = None,
            ConnAction::Test(profile) => {
                if let Some(modal) = self.modal.as_mut() {
                    modal.testing = true;
                    modal.test_result = None;
                }
                match target {
                    ConnTarget::Side(side) => self.start_test(side, profile, ctx),
                    ConnTarget::Manager => self.start_manager_test(profile, ctx),
                }
            }
            ConnAction::Save(profile, remember) => match target {
                ConnTarget::Side(side) => {
                    let index = self.save_profile(profile.clone(), remember, ctx);
                    self.cancel_all();
                    self.schema = None;
                    self.selected_table = None;
                    self.grid.clear(None);
                    let state = self.side_mut(side);
                    state.cancel_test();
                    state.introspector = None;
                    state.meta = None;
                    state.tables.clear();
                    state.schemas.clear();
                    state.schema.clear();
                    state.form = ConnectionForm::from_profile(&profile);
                    state.profile_index = Some(index);
                    state.error = None;
                    self.status = "Perfil actualizado. Vuelve a conectar.".to_string();
                    if let Some(modal) = self.modal.as_mut() {
                        modal.form = ConnectionForm::from_profile(&profile);
                        modal.test_result = Some(Ok(if remember {
                            "Perfil guardado.".to_string()
                        } else {
                            "Perfil aplicado solo en memoria.".to_string()
                        }));
                    }
                }
                ConnTarget::Manager => {
                    self.save_manager_profile(profile, remember, ctx, false);
                }
            },
            ConnAction::Accept(profile, remember) => match target {
                ConnTarget::Side(side) => {
                    let index = if remember {
                        Some(self.save_profile(profile.clone(), true, ctx))
                    } else {
                        None
                    };
                    self.cancel_all();
                    self.schema = None;
                    self.selected_table = None;
                    self.grid.clear(None);
                    let state = self.side_mut(side);
                    state.cancel_test();
                    state.introspector = None;
                    state.meta = None;
                    state.tables.clear();
                    state.schemas.clear();
                    state.schema.clear();
                    state.form = ConnectionForm::from_profile(&profile);
                    state.profile_index = index;
                    state.error = None;
                    state.status =
                        "Perfil aplicado. Pulsa «Conectar y comparar esquema».".to_string();
                    self.modal = None;
                    self.tab = DbTab::Connections;
                }
                ConnTarget::Manager => {
                    self.save_manager_profile(profile, remember, ctx, true);
                }
            },
        }
    }

    fn save_manager_profile(
        &mut self,
        profile: DbProfile,
        remember: bool,
        ctx: &egui::Context,
        close_modal: bool,
    ) {
        let index = self.save_profile(profile.clone(), remember, ctx);
        self.manager_selected = Some(index);
        self.manager_test_result = None;
        self.manager_testing = false;
        self.manager_test_task = None;
        self.status = if remember {
            "Perfil guardado.".to_string()
        } else {
            "Perfil actualizado solo en memoria.".to_string()
        };
        if close_modal {
            self.modal = None;
        } else if let Some(modal) = self.modal.as_mut() {
            modal.form = ConnectionForm::from_profile(&profile);
            modal.test_result = Some(Ok(if remember {
                "Perfil guardado.".to_string()
            } else {
                "Perfil aplicado solo en memoria.".to_string()
            }));
        }
    }

    fn start_manager_test(&mut self, profile: DbProfile, ctx: &egui::Context) {
        let task = self.next_task();
        self.manager_testing = true;
        self.manager_test_result = None;
        self.manager_test_profile = Some(profile.id.clone());
        self.manager_test_task = Some(task);
        self.running = true;
        self.error = None;
        self.status = format!("Probando conexión '{}'…", profile.name);
        if let Some(modal) = self.modal.as_mut() {
            if modal.target == ConnTarget::Manager {
                modal.testing = true;
                modal.test_result = None;
            }
        }
        let cancel = CancellationToken::new();
        self.cancel = Some(cancel.clone());
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let Some(runtime) = self.ensure_runtime() else {
            self.running = false;
            self.manager_testing = false;
            self.manager_test_task = None;
            return;
        };
        runtime.spawn(async move {
            let result = test_connection(profile, cancel)
                .await
                .map_err(|error| error.to_string());
            let _ = tx.send(UiMsg::ManagerTested { task, result });
            ctx.request_repaint();
        });
    }

    pub(super) fn use_manager_profile(&mut self, side: Side) {
        let Some(index) = self.manager_selected else {
            return;
        };
        let Some(profile) = self.profiles.get(index).cloned() else {
            return;
        };
        let version = self.profile_versions.get(&profile.id).cloned();
        let state = self.side_mut(side);
        state.cancel_test();
        state.reset_connection();
        state.form = ConnectionForm::from_profile(&profile);
        state.profile_index = Some(index);
        // Si ya se probó antes, la versión se muestra desde el principio.
        state.version = version;
        state.status = "Perfil cargado desde el administrador.".to_string();
        if self
            .modal
            .as_ref()
            .is_some_and(|modal| modal.target == ConnTarget::Manager)
        {
            self.modal = None;
        }
        self.manager_open = false;
        self.open_requested = true;
        self.tab = DbTab::Connections;
        self.status = format!("Perfil '{}' cargado en {}.", profile.name, side.label());
    }

    pub(super) fn delete_manager_profile(&mut self, index: usize, ctx: &egui::Context) {
        if index >= self.profiles.len() {
            return;
        }
        let profile = self.profiles.remove(index);
        self.profile_versions.remove(&profile.id);
        self.manager_delete = None;
        self.manager_test_result = None;
        self.manager_testing = false;
        self.manager_test_task = None;
        self.manager_selected = if self.profiles.is_empty() {
            None
        } else {
            Some(index.min(self.profiles.len() - 1))
        };
        for side in [&mut self.left, &mut self.right] {
            side.profile_index = match side.profile_index {
                Some(current) if current == index => None,
                Some(current) if current > index => Some(current - 1),
                other => other,
            };
            if side.form.profile_id == profile.id {
                side.profile_index = None;
            }
        }
        if self
            .modal
            .as_ref()
            .is_some_and(|modal| modal.form.profile_id == profile.id)
        {
            self.modal = None;
        }
        let profiles = self.profiles.clone();
        let id = profile.id.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = profile::save_profiles(&profiles)
                .and_then(|_| profile::delete_all_secrets(&id))
                .map_err(|error| error.to_string());
            let _ = tx.send(UiMsg::ProfilesSaved(result));
            ctx.request_repaint();
        });
        self.status = format!("Perfil '{}' eliminado.", profile.name);
    }

    fn profile_detail_rows(
        profile: &DbProfile,
        version: Option<&str>,
    ) -> Vec<(&'static str, String)> {
        let mut rows = vec![
            ("Nombre", profile.name.clone()),
            ("Motor", profile.engine.name().to_string()),
            (
                "Versión",
                version.map_or_else(|| "— (sin comprobar)".to_string(), str::to_string),
            ),
        ];
        match profile.engine {
            DbEngine::Sqlite => {
                rows.push(("Archivo", profile.path.clone().unwrap_or_default()));
            }
            DbEngine::Postgres | DbEngine::MySql => {
                rows.push(("Host", profile.host.clone()));
                rows.push(("Puerto", profile.port.to_string()));
                rows.push(("Base de datos", profile.database.clone()));
                rows.push(("Usuario", profile.user.clone()));
                rows.push((
                    "SSL/TLS",
                    profile
                        .ssl_mode
                        .clone()
                        .unwrap_or_else(|| "predeterminado".to_string()),
                ));
            }
        }
        rows.push(("Timeout", format!("{} s", profile.connect_timeout_secs)));
        if let Some(ssh) = profile.ssh_tunnel.as_ref() {
            let auth = match ssh.auth {
                SshAuth::Password => "contraseña",
                SshAuth::Key => "clave privada",
                SshAuth::Agent => "agente",
            };
            rows.push((
                "Túnel SSH",
                format!("{}@{}:{} ({auth})", ssh.user, ssh.host, ssh.port),
            ));
        }
        rows
    }
}
