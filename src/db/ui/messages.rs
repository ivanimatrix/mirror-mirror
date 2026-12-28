//! Ciclo de vida de la vista: sondeo de eventos, mensajes y perfiles.

use std::time::Duration;

use eframe::egui;

use crate::db::profile::{self, DbProfile, SecretKind};
use crate::db::DbError;

use super::apply::ScriptViewer;
use super::conn_modal::ConnTarget;
use super::schema::{build_tables, default_schema, preferred_table};
use super::state::{DbTab, HostKeyRetry, TableStatus, UiMsg};
use super::DbUiState;

impl DbUiState {
    /// Libera túneles, cancela tareas y cierra los diálogos al salir de la vista.
    pub fn leave(&mut self) {
        let was_running = self.running || self.left.busy || self.right.busy;
        self.cancel_all();
        self.left.introspector = None;
        self.right.introspector = None;
        self.modal = None;
        self.script = None;
        self.apply_prompt = None;
        self.host_key_approval = None;
        if !was_running {
            self.status = crate::i18n::tr("Listo para comparar.").to_string();
        }
    }

    /// Ventana de confirmación de una clave de host SSH desconocida.
    ///
    /// Muestra la huella SHA-256 y exige una aprobación explícita antes de
    /// guardarla en `known_hosts`. Si el usuario cancela, no se conecta.
    pub(super) fn host_key_window(&mut self, ctx: &egui::Context) {
        let Some((info, _)) = self.host_key_approval.clone() else {
            return;
        };
        let mut approve = false;
        let mut cancel = false;
        let mut open = true;
        egui::Window::new(crate::i18n::tr("Clave de host SSH desconocida"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.set_max_width(520.0);
                ui.label(info.prompt_message());
                ui.add_space(8.0);
                egui::Grid::new("host-key-fingerprint")
                    .num_columns(2)
                    .spacing([12.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(crate::i18n::tr("Servidor:"));
                        ui.monospace(crate::ssh::host_entry(&info.host, info.port));
                        ui.end_row();
                        ui.label(crate::i18n::tr("Tipo de clave:"));
                        ui.monospace(&info.key_type);
                        ui.end_row();
                        ui.label(crate::i18n::tr("Huella SHA-256:"));
                        ui.monospace(&info.fingerprint);
                        ui.end_row();
                    });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(crate::i18n::tr("Cancelar")).clicked() {
                        cancel = true;
                    }
                    if ui.button(crate::i18n::tr("Confiar en esta clave y conectar")).clicked() {
                        approve = true;
                    }
                });
            });
        if cancel || !open {
            self.host_key_approval = None;
            self.error =
                Some(crate::i18n::tr("Conexión cancelada: la clave del servidor no fue aprobada.").to_string());
            return;
        }
        if approve {
            let Some((info, retry)) = self.host_key_approval.take() else {
                return;
            };
            crate::ssh::approve(&info);
            match retry {
                HostKeyRetry::Introspect => self.start_introspection(ctx),
                HostKeyRetry::Test(side, profile) => self.start_test(side, *profile, ctx),
            }
        }
    }

    /// Procesa los eventos pendientes de las tareas de fondo.
    ///
    /// Los lotes del data diff ya no llegan aquí: la tarea de fondo los inserta
    /// en el almacén temporal y notifica solo progreso y resultado final.
    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.rx.try_recv() {
            self.handle_message(message);
        }

        if self.refresh_after_apply {
            self.refresh_after_apply = false;
            self.start_introspection(ctx);
            self.status = crate::i18n::tr("Cambios aplicados. Actualizando el esquema…").to_string();
        }

        if self.running || self.left.busy || self.right.busy {
            ctx.request_repaint_after(Duration::from_millis(60));
        }
    }

    // ─────────────────────────── Mensajes ───────────────────────────

    pub(super) fn handle_message(&mut self, message: UiMsg) {
        match message {
            UiMsg::Tested { side, task, result } => {
                if self.side_ref(side).test_task != task {
                    return;
                }
                let state = self.side_mut(side);
                state.busy = false;
                state.cancel = None;
                state.test_task = 0;
                if let Some(modal) = self.modal.as_mut() {
                    if modal.target == ConnTarget::Side(side) {
                        modal.testing = false;
                        modal.test_result = Some(match &result {
                            Ok(probe) => {
                                let version =
                                    probe.version.as_deref().unwrap_or(crate::i18n::tr("versión desconocida"));
                                Ok(crate::trf!("Conexión correcta · {version} · {} esquema(s).", version = version, _0 = probe.schemas.len()))
                            }
                            Err(error) => Err(error.clone()),
                        });
                    }
                }
                match result {
                    Ok(probe) => {
                        let state = self.side_mut(side);
                        state.schemas = probe.schemas;
                        state.version = probe.version;
                        if state.schema.is_empty() {
                            state.schema = default_schema(
                                state.form.engine,
                                &state.schemas,
                                &state.form.database,
                            );
                        }
                        state.error = None;
                        let version = state.version.as_deref().unwrap_or(crate::i18n::tr("versión desconocida"));
                        state.status = crate::trf!("Conexión correcta - {version} - {} esquema(s)", version = version, _0 = state.schemas.len());
                        self.status = crate::trf!("{}: conexión correcta.", _0 = side.label());
                        self.error = None;
                    }
                    Err(error) => {
                        let state = self.side_mut(side);
                        state.status.clear();
                        state.error = Some(error.clone());
                        self.status = format!("{}: {error}", side.label(), error = error);
                        if let Some(info) = crate::ssh::parse_host_key_approval(&error) {
                            let retry = self
                                .side_ref(side)
                                .test_profile
                                .clone()
                                .map(|profile| HostKeyRetry::Test(side, Box::new(profile)));
                            if let Some(retry) = retry {
                                self.host_key_approval = Some((info, retry));
                            }
                        }
                    }
                }
            }
            UiMsg::Introspected { task, result } => {
                if self.introspection_task != Some(task) {
                    return;
                }
                self.introspection_task = None;
                self.running = false;
                self.left.busy = false;
                self.right.busy = false;
                match *result {
                    Ok(introspection) => {
                        self.left.introspector = Some(introspection.left_introspector);
                        self.right.introspector = Some(introspection.right_introspector);
                        self.left.schemas = introspection.left_schemas;
                        self.right.schemas = introspection.right_schemas;
                        self.left.version = introspection.left_version;
                        self.right.version = introspection.right_version;
                        // La versión también queda asociada al perfil guardado.
                        let versioned = [
                            (self.left.profile_index, self.left.version.clone()),
                            (self.right.profile_index, self.right.version.clone()),
                        ];
                        for (index, version) in versioned {
                            if let (Some(index), Some(version)) = (index, version) {
                                if let Some(id) = self.profiles.get(index).map(|p| p.id.clone()) {
                                    self.profile_versions.insert(id, version);
                                }
                            }
                        }
                        self.left.schema = introspection.left_schema;
                        self.right.schema = introspection.right_schema;
                        self.left.meta = Some(introspection.left_meta.clone());
                        self.right.meta = Some(introspection.right_meta.clone());
                        self.left.tables = build_tables(
                            &introspection.left_meta,
                            &introspection.right_meta,
                            &introspection.result,
                        );
                        self.right.tables = self.left.tables.clone();
                        self.save_current_table_rule();
                        let requested = self.selected_table.clone();
                        let preferred = preferred_table(
                            &self.left.tables,
                            &introspection.left_meta,
                            &introspection.right_meta,
                        );
                        self.selected_table = requested
                            .filter(|name| {
                                introspection.left_meta.tables.contains_key(name)
                                    || introspection.right_meta.tables.contains_key(name)
                            })
                            .or(preferred);
                        let selected_rule_table = self.selected_table.clone();
                        self.load_table_rule(selected_rule_table.as_deref());
                        self.load_schema_view();
                        self.grid.clear(None);
                        self.tab = DbTab::Schema;
                        let differences = self
                            .left
                            .tables
                            .iter()
                            .filter(|row| row.status != TableStatus::Same)
                            .count();
                        self.status = if differences == 0 {
                            crate::i18n::tr("Esquema comparado. No hay diferencias.").to_string()
                        } else {
                            crate::trf!("Esquema comparado. {differences} tabla(s) con diferencias.", differences = differences)
                        };
                        self.error = None;
                        self.left.status = crate::i18n::tr("Esquema introspeccionado.").to_string();
                        self.right.status = crate::i18n::tr("Esquema introspeccionado.").to_string();
                    }
                    Err(error) => {
                        self.left.introspector = None;
                        self.right.introspector = None;
                        if let Some(info) = crate::ssh::parse_host_key_approval(&error) {
                            self.host_key_approval = Some((info, HostKeyRetry::Introspect));
                        }
                        self.error = Some(error.clone());
                        self.status = error;
                    }
                }
            }
            UiMsg::DataFinished { task, result } => {
                if self.data_task != Some(task) {
                    return;
                }
                self.data_task = None;
                self.running = false;
                match result {
                    Ok(stats) => {
                        self.grid.finish(stats);
                        if let Some(table) = self.selected_table.clone() {
                            let recent = crate::workspace::DatabaseRecent {
                                table: table.clone(),
                                at: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
                                mode: match stats.mode {
                                    crate::db::diff::DiffMode::Merge => "merge",
                                    crate::db::diff::DiffMode::Exact => crate::i18n::tr("exacto"),
                                    crate::db::diff::DiffMode::Checksum => "checksum",
                                }
                                .to_string(),
                                identical_rows: stats.identical_rows,
                                left_only: stats.left_only,
                                right_only: stats.right_only,
                                modified: stats.modified,
                                checksum_equal: self.grid.checksum.map(|checksum| checksum.equal),
                            };
                            self.recent_results.retain(|item| item.table != table);
                            self.recent_results.insert(0, recent);
                            self.recent_results.truncate(20);
                        }
                        self.error = None;
                        self.status = crate::trf!("Comparación de datos completada: {} diferencia(s).", _0 = self.grid.total());
                    }
                    Err(error) => {
                        self.grid.finished = true;
                        self.error = Some(error.clone());
                        self.status = error;
                    }
                }
            }
            UiMsg::DataProgress {
                task,
                left_only,
                right_only,
                modified,
            } => {
                if self.data_task != Some(task) {
                    return;
                }
                self.grid.update_progress(left_only, right_only, modified);
                if self.status.is_empty() {
                    self.status = crate::i18n::tr("Comparando datos…").to_string();
                }
            }
            UiMsg::DataChecksum { task, stats } => {
                if self.data_task != Some(task) {
                    return;
                }
                self.grid.checksum = Some(stats);
            }
            UiMsg::ScriptReady { result } => {
                self.running = false;
                match result {
                    Ok(file) => {
                        self.script = Some(ScriptViewer::new(file));
                        self.error = None;
                        self.status = crate::i18n::tr("Script generado. Revísalo antes de ejecutarlo.").to_string();
                    }
                    Err(error) => {
                        self.error = Some(error.clone());
                        self.status = error;
                    }
                }
            }
            UiMsg::Applied { task, result } => {
                if self.apply_task != Some(task) {
                    return;
                }
                self.apply_task = None;
                self.running = false;
                match result {
                    Ok(outcome) => {
                        let summary = outcome.describe();
                        if outcome.is_success() {
                            self.error = None;
                            self.status = crate::trf!("{summary} Actualizando el esquema…", summary = summary);
                        } else {
                            self.error = Some(summary.clone());
                            self.status = summary;
                        }
                        // Incluso un fallo puede haber dejado cambios
                        // parciales: se refresca el esquema real.
                        self.refresh_after_apply = true;
                    }
                    Err(error) => {
                        self.error = Some(error.clone());
                        self.status = error;
                    }
                }
            }
            UiMsg::DryRunFinished { task, result } => {
                if let Some(prompt) = self.apply_prompt.as_mut() {
                    if prompt.dry_task == Some(task) {
                        prompt.dry_task = None;
                        prompt.dry_result = Some(result);
                    }
                }
                self.running = false;
                self.cancel = None;
            }
            UiMsg::ManagerTested { task, result } => {
                if self.manager_test_task != Some(task) {
                    return;
                }
                self.manager_test_task = None;
                self.manager_testing = false;
                self.running = false;
                self.cancel = None;
                let message = match &result {
                    Ok(probe) => {
                        let version = probe.version.as_deref().unwrap_or(crate::i18n::tr("versión desconocida"));
                        Ok(crate::trf!("Conexión correcta · {version} · {} esquema(s).", version = version, _0 = probe.schemas.len()))
                    }
                    Err(error) => Err(error.clone()),
                };
                let tested_id = self.manager_test_profile.clone();
                let selected_id = self
                    .manager_selected
                    .and_then(|index| self.profiles.get(index))
                    .map(|profile| profile.id.clone());
                if selected_id.is_some() && selected_id == tested_id {
                    self.manager_test_result = Some(message.clone());
                } else {
                    self.manager_test_result = None;
                }
                // La versión queda asociada al perfil para mostrarla en su ficha.
                if let (Ok(probe), Some(id)) = (&result, tested_id) {
                    if let Some(version) = &probe.version {
                        self.profile_versions.insert(id, version.clone());
                    }
                }
                self.manager_test_profile = None;
                if let Some(modal) = self.modal.as_mut() {
                    if modal.target == ConnTarget::Manager {
                        modal.testing = false;
                        modal.test_result = Some(message.clone());
                    }
                }
                match result {
                    Ok(probe) => {
                        self.error = None;
                        self.status = message.unwrap_or_else(|_| {
                            crate::trf!("Conexión correcta · {} esquema(s).", _0 = probe.schemas.len())
                        });
                    }
                    Err(error) => {
                        self.error = Some(error.clone());
                        self.status = error;
                    }
                }
            }
            UiMsg::ReportSaved(result) => {
                self.running = false;
                match result {
                    Ok(text) => {
                        self.error = None;
                        self.status = crate::trf!("Informe guardado: {text}", text = text);
                    }
                    Err(error) => {
                        self.error = Some(error.clone());
                        self.status = error;
                    }
                }
            }
            UiMsg::Saved(result) => match result {
                Ok(path) => {
                    if let Some(script) = self.script.as_mut() {
                        script.saved = Some(crate::trf!("Guardado en {}", _0 = path.display()));
                    }
                    self.status = crate::trf!("Script guardado en {}.", _0 = path.display());
                }
                Err(error) => {
                    self.error = Some(error.clone());
                    self.status = error;
                }
            },
            UiMsg::ProfilesSaved(result) => match result {
                Ok(()) => self.status = crate::i18n::tr("Perfiles guardados.").to_string(),
                Err(error) => {
                    self.error = Some(error.clone());
                    self.status = error;
                }
            },
        }
    }

    pub(super) fn save_profile(
        &mut self,
        profile: DbProfile,
        persist: bool,
        ctx: &egui::Context,
    ) -> usize {
        let index = match self.profiles.iter().position(|item| item.id == profile.id) {
            Some(index) => {
                self.profiles[index] = profile.clone();
                index
            }
            None => {
                self.profiles.push(profile.clone());
                self.profiles.len() - 1
            }
        };
        if persist {
            let profiles = self.profiles.clone();
            let tx = self.tx.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let result =
                    persist_profile(&profiles, &profile).map_err(|error| error.to_string());
                let _ = tx.send(UiMsg::ProfilesSaved(result));
                ctx.request_repaint();
            });
        }
        index
    }
}

fn persist_profile(profiles: &[DbProfile], profile: &DbProfile) -> Result<(), DbError> {
    profile::save_profiles(profiles)?;
    if let Some(password) = &profile.password {
        profile::store_secret(&profile.id, SecretKind::DatabasePassword, password)?;
    }
    if let Some(password) = &profile.ssh_password {
        profile::store_secret(&profile.id, SecretKind::SshPassword, password)?;
    }
    if let Some(passphrase) = &profile.ssh_passphrase {
        profile::store_secret(&profile.id, SecretKind::SshPassphrase, passphrase)?;
    }
    Ok(())
}
