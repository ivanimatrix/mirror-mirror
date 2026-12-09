//! Ciclo de vida de la vista: sondeo de eventos, mensajes y perfiles.

use std::time::Duration;

use eframe::egui;
use tokio::sync::mpsc::error::TryRecvError as TokioTryRecvError;

use crate::db::diff::DataDiffEvent;
use crate::db::profile::{self, DbProfile, SecretKind};
use crate::db::DbError;

use super::conn_modal::ConnTarget;
use super::schema::{build_tables, default_schema, preferred_table};
use super::state::{DbTab, TableStatus, UiMsg};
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
        if !was_running {
            self.status = "Listo para comparar.".to_string();
        }
    }

    /// Procesa los eventos pendientes de las tareas de fondo.
    pub fn poll(&mut self, ctx: &egui::Context) {
        // Primero se vacían los lotes de datos: el mensaje final puede llegar
        // antes que el último `Finished` y no debe dejar filas sin consumir.
        let mut disconnected = false;
        let mut processed = 0usize;
        if let Some(receiver) = self.data_rx.as_mut() {
            while processed < 64 {
                match receiver.try_recv() {
                    Ok(DataDiffEvent::Chunk(rows)) => {
                        self.grid.push_rows(rows);
                        processed += 1;
                    }
                    Ok(DataDiffEvent::Checksum(stats)) => {
                        self.grid.checksum = Some(stats);
                    }
                    Ok(DataDiffEvent::Finished(stats)) => {
                        self.grid.finish(stats);
                    }
                    Err(TokioTryRecvError::Empty) => break,
                    Err(TokioTryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if disconnected {
            self.data_rx = None;
            self.running = false;
        }

        while let Ok(message) = self.rx.try_recv() {
            self.handle_message(message);
        }

        if self.refresh_after_apply {
            self.refresh_after_apply = false;
            self.start_introspection(ctx);
            self.status = "Cambios aplicados. Actualizando el esquema…".to_string();
        }

        if self.data_rx.is_some() {
            // Hay más lotes pendientes: no se espera a la siguiente entrada.
            ctx.request_repaint_after(Duration::from_millis(10));
        } else if self.running || self.left.busy || self.right.busy {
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
                                let version = probe
                                    .version
                                    .as_deref()
                                    .unwrap_or("versión desconocida");
                                Ok(format!(
                                    "Conexión correcta · {version} · {} esquema(s).",
                                    probe.schemas.len()
                                ))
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
                        let version = state
                            .version
                            .as_deref()
                            .unwrap_or("versión desconocida");
                        state.status = format!(
                            "Conexión correcta - {version} - {} esquema(s)",
                            state.schemas.len()
                        );
                        self.status = format!("{}: conexión correcta.", side.label());
                        self.error = None;
                    }
                    Err(error) => {
                        let state = self.side_mut(side);
                        state.status.clear();
                        state.error = Some(error.clone());
                        self.status = format!("{}: {error}", side.label());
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
                        self.selected_table = preferred_table(
                            &self.left.tables,
                            &introspection.left_meta,
                            &introspection.right_meta,
                        );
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
                            "Esquema comparado. No hay diferencias.".to_string()
                        } else {
                            format!("Esquema comparado. {differences} tabla(s) con diferencias.")
                        };
                        self.error = None;
                        self.left.status = "Esquema introspeccionado.".to_string();
                        self.right.status = "Esquema introspeccionado.".to_string();
                    }
                    Err(error) => {
                        self.left.introspector = None;
                        self.right.introspector = None;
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
                        self.error = None;
                        self.status = format!(
                            "Comparación de datos completada: {} diferencia(s).",
                            self.grid.total()
                        );
                    }
                    Err(error) => {
                        self.grid.finished = true;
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
                    Ok(()) => {
                        self.error = None;
                        self.status = "Cambios aplicados. Actualizando el esquema…".to_string();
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
                        let version = probe.version.as_deref().unwrap_or("versión desconocida");
                        Ok(format!(
                            "Conexión correcta · {version} · {} esquema(s).",
                            probe.schemas.len()
                        ))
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
                            format!("Conexión correcta · {} esquema(s).", probe.schemas.len())
                        });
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
                        script.saved = Some(format!("Guardado en {}", path.display()));
                    }
                    self.status = format!("Script guardado en {}.", path.display());
                }
                Err(error) => {
                    self.error = Some(error.clone());
                    self.status = error;
                }
            },
            UiMsg::ProfilesSaved(result) => match result {
                Ok(()) => self.status = "Perfiles guardados.".to_string(),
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
