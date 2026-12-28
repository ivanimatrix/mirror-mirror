//! Pestaña de esquema: conexiones, introspección y DDL por tabla.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eframe::egui::{self, Align, Layout, RichText, Ui};
use tokio_util::sync::CancellationToken;

use crate::db::diff::{diff_schemas, SchemaDiffResult, SyncDirection, TableChange};
use crate::db::introspect::{DbIntrospector, SchemaIntrospector};
use crate::db::model::{DbEngine, SchemaMeta, TableKind};
use crate::db::profile::DbProfile;
use crate::db::DbError;
use crate::icons::paint_icon;

use super::conn_modal::{ConnModal, ConnTarget, ConnectionForm, Side};
use super::schema_view::SchemaViewState;
use super::state::{
    ConnectionProbe, DbTab, Introspection, SideAction, TableRow, TableStatus, UiMsg,
};
use super::DbUiState;

impl DbUiState {
    // ─────────────────────────── Conexiones ───────────────────────────

    pub(super) fn connections_tab(&mut self, ui: &mut Ui) {
        ui.label(
            RichText::new(
                crate::i18n::tr("Configura un perfil por lado. Las contraseñas viajan al llavero del sistema, no al archivo de perfiles."),
            )
            .weak()
            .size(11.0),
        );
        ui.add_space(6.0);
        ui.columns(2, |columns| {
            self.side_panel(&mut columns[0], Side::Left);
            self.side_panel(&mut columns[1], Side::Right);
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let ready = !self.running && self.left.form.is_ready() && self.right.form.is_ready();
            if ui
                .add_enabled(ready, egui::Button::new(crate::i18n::tr("Conectar y comparar esquema")))
                .on_hover_text(crate::i18n::tr("Abre las dos conexiones en paralelo e introspecciona el esquema."))
                .clicked()
            {
                self.start_introspection(ui.ctx());
            }
            if ui
                .add_enabled(!self.running, egui::Button::new(crate::i18n::tr("Cambiar lados")))
                .clicked()
            {
                self.cancel_all();
                std::mem::swap(&mut self.left, &mut self.right);
                self.schema = None;
                self.grid.clear(None);
                self.selected_table = None;
                self.status = crate::i18n::tr("Lados intercambiados. Vuelve a comparar los esquemas.").to_string();
            }
        });
    }

    fn side_panel(&mut self, ui: &mut Ui, side: Side) {
        let profiles = self.profiles.clone();
        let ctx = ui.ctx().clone();
        let mut action = None;
        let mut pending_form = None;
        let mut connection_changed = false;
        {
            let state = self.side_mut(side);
            ui.group(|ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(side.label()).strong());
                    if state.busy {
                        ui.spinner();
                    }
                });
                let selected_text = if state.form.name.trim().is_empty() {
                    crate::i18n::tr("Personalizado").to_string()
                } else {
                    state.form.name.clone()
                };
                egui::ComboBox::from_id_salt(format!("db-profile-{side:?}"))
                    .selected_text(selected_text)
                    .width((ui.available_width() - 8.0).max(120.0))
                    .show_ui(ui, |ui| {
                        for (index, profile) in profiles.iter().enumerate() {
                            let label = format!("{} - {}", profile.name, profile.engine.name());
                            if ui
                                .selectable_label(state.profile_index == Some(index), label)
                                .clicked()
                            {
                                pending_form = Some(ConnectionForm::from_profile(profile));
                                state.profile_index = Some(index);
                            }
                        }
                        if ui
                            .selectable_label(state.profile_index.is_none(), crate::i18n::tr("Personalizado"))
                            .clicked()
                        {
                            state.profile_index = None;
                        }
                    });
                if let Some(form) = pending_form.take() {
                    state.reset_connection();
                    state.form = form;
                    state.schema =
                        default_schema(state.form.engine, &state.schemas, &state.form.database);
                    connection_changed = true;
                }
                ui.label(RichText::new(state.form.summary()).size(11.0).weak());
                if let Some(version) = &state.version {
                    ui.label(
                        RichText::new(crate::trf!("Versión: {version}", version = version))
                            .size(10.5)
                            .weak(),
                    );
                }
                if !state.schemas.is_empty() {
                    let previous_schema = state.schema.clone();
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(crate::i18n::tr("Esquema")).size(11.0));
                        egui::ComboBox::from_id_salt(format!("db-schema-{side:?}"))
                            .selected_text(if state.schema.is_empty() {
                                crate::i18n::tr("(automático)")
                            } else {
                                state.schema.as_str()
                            })
                            .show_ui(ui, |ui| {
                                for schema in &state.schemas {
                                    ui.selectable_value(&mut state.schema, schema.clone(), schema);
                                }
                            });
                    });
                    if state.schema != previous_schema {
                        state.meta = None;
                        state.tables.clear();
                        connection_changed = true;
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button(crate::i18n::tr("Editar…")).clicked() {
                        action = Some(SideAction::Edit);
                    }
                    if ui
                        .add_enabled(
                            !state.busy && state.form.is_ready(),
                            egui::Button::new(crate::i18n::tr("Probar")),
                        )
                        .clicked()
                    {
                        action = Some(SideAction::Test);
                    }
                    if ui
                        .add_enabled(
                            !state.busy && state.form.is_ready(),
                            egui::Button::new(crate::i18n::tr("Guardar")),
                        )
                        .clicked()
                    {
                        action = Some(SideAction::Save);
                    }
                });
                if let Some(error) = &state.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                if !state.status.is_empty() {
                    ui.label(RichText::new(&state.status).weak().size(10.5));
                }
            });
        }

        if connection_changed {
            self.cancel_all();
            self.schema = None;
            self.selected_table = None;
            self.grid.clear(None);
            self.status = crate::i18n::tr("Perfil cambiado. Vuelve a conectar.").to_string();
        }

        match action {
            Some(SideAction::Edit) => {
                let form = self.side_ref(side).form.clone();
                self.modal = Some(ConnModal::new(side, form));
            }
            Some(SideAction::Test) => {
                let form = self.side_ref(side).form.clone();
                match form.to_profile() {
                    Ok(profile) => self.start_test(side, profile, &ctx),
                    Err(error) => self.side_mut(side).error = Some(error),
                }
            }
            Some(SideAction::Save) => {
                let form = self.side_ref(side).form.clone();
                match form.to_profile() {
                    Ok(profile) => {
                        let index = self.save_profile(profile.clone(), true, &ctx);
                        let state = self.side_mut(side);
                        state.profile_index = Some(index);
                        state.form = ConnectionForm::from_profile(&profile);
                        state.status = crate::i18n::tr("Perfil guardado.").to_string();
                        state.error = None;
                    }
                    Err(error) => self.side_mut(side).error = Some(error),
                }
            }
            None => {}
        }
    }

    pub(super) fn start_test(&mut self, side: Side, profile: DbProfile, ctx: &egui::Context) {
        if let Some(modal) = self.modal.as_mut() {
            if modal.target == ConnTarget::Side(side) {
                modal.testing = true;
                modal.test_result = None;
            }
        }
        let cancel = CancellationToken::new();
        let task = self.next_task();
        {
            let state = self.side_mut(side);
            if let Some(previous) = state.cancel.replace(cancel.clone()) {
                previous.cancel();
            }
            state.test_task = task;
            state.busy = true;
            state.error = None;
            state.test_profile = Some(profile.clone());
            state.status = crate::i18n::tr("Probando la conexión…").to_string();
        }
        self.status = crate::trf!("{}: probando la conexión…", _0 = side.label());
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let Some(runtime) = self.ensure_runtime() else {
            self.side_mut(side).busy = false;
            return;
        };
        runtime.spawn(async move {
            let result = test_connection(profile, cancel)
                .await
                .map_err(|error| error.to_string());
            let _ = tx.send(UiMsg::Tested { side, task, result });
            ctx.request_repaint();
        });
    }

    pub(super) fn start_introspection(&mut self, ctx: &egui::Context) {
        let left_profile = match self.left.form.to_profile() {
            Ok(profile) => profile,
            Err(error) => {
                self.left.error = Some(error);
                self.tab = DbTab::Connections;
                return;
            }
        };
        let right_profile = match self.right.form.to_profile() {
            Ok(profile) => profile,
            Err(error) => {
                self.right.error = Some(error);
                self.tab = DbTab::Connections;
                return;
            }
        };
        self.cancel_all();
        let left_introspector = self.left.introspector.clone();
        let right_introspector = self.right.introspector.clone();
        let reusing = left_introspector.is_some() && right_introspector.is_some();
        self.left.meta = None;
        self.right.meta = None;
        self.left.tables.clear();
        self.right.tables.clear();
        self.schema = None;
        self.grid.clear(None);
        self.selected_table = None;
        self.running = true;
        self.left.busy = true;
        self.right.busy = true;
        self.error = None;
        self.status = if reusing {
            crate::i18n::tr("Comparando esquemas con las conexiones existentes…").to_string()
        } else {
            crate::i18n::tr("Conectando con las dos bases de datos…").to_string()
        };
        let cancel = CancellationToken::new();
        let task = self.next_task();
        self.introspection_task = Some(task);
        self.cancel = Some(cancel.clone());
        let left_schema = self.left.schema.clone();
        let right_schema = self.right.schema.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let Some(runtime) = self.ensure_runtime() else {
            self.running = false;
            self.left.busy = false;
            self.right.busy = false;
            return;
        };
        runtime.spawn(async move {
            let result = introspect_both(
                left_profile,
                right_profile,
                left_introspector,
                right_introspector,
                left_schema,
                right_schema,
                cancel,
            )
            .await
            .map_err(|error| error.to_string());
            let _ = tx.send(UiMsg::Introspected {
                task,
                result: Box::new(result),
            });
            ctx.request_repaint();
        });
    }

    // ─────────────────────────── Esquema ───────────────────────────

    pub(super) fn schema_tab(&mut self, ui: &mut Ui) {
        if self.schema.is_none() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label(crate::i18n::tr("Conecta ambos lados para comparar sus esquemas."));
            });
            return;
        }
        let height = (ui.available_height() - 8.0).max(160.0);
        let palette = crate::ui::ThemePalette::from_mode(if ui.visuals().dark_mode {
            crate::ui::ThemeMode::Dark
        } else {
            crate::ui::ThemeMode::Light
        });
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(270.0, height),
                Layout::top_down(Align::LEFT),
                |ui| self.tables_panel(ui),
            );
            ui.separator();
            ui.vertical(|ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(crate::i18n::tr("Aplicar cambios:")).strong());
                    let can_lr =
                        !self.running && self.selected_can_apply() && self.right.form.is_ready();
                    let can_rl =
                        !self.running && self.selected_can_apply() && self.left.form.is_ready();
                    if ui
                        .add_enabled(can_lr, egui::Button::new(crate::i18n::tr("Izquierda -> Derecha")))
                        .on_hover_text(
                            crate::i18n::tr("Aplica los cambios estructurales de la izquierda en la derecha."),
                        )
                        .clicked()
                    {
                        self.prepare_apply(SyncDirection::LeftToRight);
                    }
                    if ui
                        .add_enabled(can_rl, egui::Button::new(crate::i18n::tr("Derecha -> Izquierda")))
                        .on_hover_text(
                            crate::i18n::tr("Aplica los cambios estructurales de la derecha en la izquierda."),
                        )
                        .clicked()
                    {
                        self.prepare_apply(SyncDirection::RightToLeft);
                    }
                });
                if let Some(name) = self.selected_table.as_deref() {
                    ui.label(
                        RichText::new(crate::trf!("Schema DDL Diff · {name}", name = name))
                            .strong()
                            .size(12.0)
                            .color(palette.text_primary),
                    );
                    ui.add_space(2.0);
                }
                let left_label = self.side_definition_label(Side::Left);
                let right_label = self.side_definition_label(Side::Right);
                egui::Frame::none()
                    .fill(palette.bg_chrome)
                    .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle))
                    .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                    .show(ui, |ui| {
                        ui.columns(2, |columns| {
                            columns[0].vertical(|ui| {
                                ui.label(
                                    RichText::new(crate::i18n::tr("IZQUIERDA"))
                                        .strong()
                                        .size(10.0)
                                        .color(palette.text_muted),
                                );
                                ui.label(
                                    RichText::new(&left_label)
                                        .size(11.5)
                                        .color(palette.text_secondary),
                                );
                            });
                            columns[1].vertical(|ui| {
                                ui.label(
                                    RichText::new(crate::i18n::tr("DERECHA"))
                                        .strong()
                                        .size(10.0)
                                        .color(palette.text_muted),
                                );
                                ui.label(
                                    RichText::new(&right_label)
                                        .size(11.5)
                                        .color(palette.text_secondary),
                                );
                            });
                        });
                    });
                ui.add_space(4.0);
                if let Some(schema) = self.schema.as_mut() {
                    schema.show(ui);
                    self.schema_mode = schema.mode();
                }
            });
        });
    }

    pub(super) fn tables_panel(&mut self, ui: &mut Ui) {
        let palette = crate::ui::ThemePalette::from_mode(if ui.visuals().dark_mode {
            crate::ui::ThemeMode::Dark
        } else {
            crate::ui::ThemeMode::Light
        });
        ui.add(
            egui::TextEdit::singleline(&mut self.table_search)
                .desired_width(230.0)
                .hint_text(crate::i18n::tr("Buscar objeto…")),
        );
        ui.horizontal_wrapped(|ui| {
            if ui
                .add(
                    egui::Button::new(
                        RichText::new(crate::i18n::tr("Generar DDL completo"))
                            .size(10.5)
                            .color(palette.text_secondary),
                    )
                    .fill(palette.bg_elevated)
                    .rounding(3.0)
                    .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle)),
                )
                .clicked()
            {
                self.generate_script(ui.ctx(), false);
            }
            if ui
                .add_enabled(
                    !self.running,
                    egui::Button::new(
                        RichText::new(crate::i18n::tr("Recargar"))
                            .size(10.5)
                            .color(palette.text_secondary),
                    )
                    .fill(palette.bg_elevated)
                    .rounding(3.0)
                    .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle)),
                )
                .on_hover_text(
                    crate::i18n::tr("Vuelve a introspeccionar ambos esquemas con la configuración actual."),
                )
                .clicked()
            {
                self.start_introspection(ui.ctx());
            }
        });
        ui.add_space(2.0);
        let needle = self.table_search.trim().to_lowercase();
        let mut selected = self.selected_table.clone();
        #[cfg(test)]
        let mut row_rects = Vec::new();
        {
            enum Node<'a> {
                /// Cabecera de categoría con su número de objetos.
                Header(&'static str, usize),
                Row(&'a TableRow),
            }
            let visible_rows = self
                .left
                .tables
                .iter()
                .filter(|row| needle.is_empty() || row.name.to_lowercase().contains(&needle))
                .collect::<Vec<_>>();
            let mut nodes = Vec::new();
            for (title, kind) in [(crate::i18n::tr("TABLES"), TableKind::Table), (crate::i18n::tr("VIEWS"), TableKind::View)] {
                let group = visible_rows
                    .iter()
                    .filter(|row| row.kind == kind)
                    .collect::<Vec<_>>();
                if group.is_empty() {
                    continue;
                }
                nodes.push(Node::Header(title, group.len()));
                for row in group {
                    nodes.push(Node::Row(row));
                }
            }
            egui::ScrollArea::vertical()
                .id_salt("db-table-list")
                .auto_shrink([false, false])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                .max_height((ui.available_height() - 8.0).max(80.0))
                .show_rows(ui, 22.0, nodes.len(), |ui, range| {
                    for index in range {
                        let Some(node) = nodes.get(index) else {
                            continue;
                        };
                        match node {
                            Node::Header(title, count) => {
                                let width = (ui.available_width() - 2.0).max(80.0);
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(width, 22.0),
                                    egui::Sense::hover(),
                                );
                                if ui.is_rect_visible(rect) {
                                    ui.painter().rect_filled(rect, 0.0, palette.bg_chrome);
                                    ui.painter().text(
                                        rect.left_center() + egui::vec2(8.0, 0.0),
                                        egui::Align2::LEFT_CENTER,
                                        format!("{title}  ({count})"),
                                        egui::FontId::proportional(9.5),
                                        palette.text_muted,
                                    );
                                }
                            }
                            Node::Row(row) => {
                                let selected_row = selected.as_deref() == Some(row.name.as_str());
                                let width = (ui.available_width() - 2.0).max(80.0);
                                let (rect, response) = ui.allocate_exact_size(
                                    egui::vec2(width, 22.0),
                                    egui::Sense::click(),
                                );
                                #[cfg(test)]
                                row_rects.push((row.name.clone(), rect));
                                if ui.is_rect_visible(rect) {
                                    if selected_row {
                                        ui.painter().rect_filled(
                                            rect,
                                            3.0,
                                            palette.accent.linear_multiply(0.18),
                                        );
                                    } else if response.hovered() || response.has_focus() {
                                        ui.painter().rect_filled(rect, 3.0, palette.bg_elevated);
                                    }
                                    let color = table_status_color(&palette, row.status);
                                    let icon_rect = egui::Rect::from_center_size(
                                        rect.left_center() + egui::vec2(13.0, 0.0),
                                        egui::vec2(13.0, 13.0),
                                    );
                                    paint_icon(ui.painter(), icon_rect, row.status.icon(), color);
                                    let name_start = rect.left_center() + egui::vec2(18.0, -9.0);
                                    let name_end = rect.right_center() - egui::vec2(7.0, -9.0);
                                    let name_rect = egui::Rect::from_min_max(name_start, name_end);
                                    ui.painter().with_clip_rect(name_rect).text(
                                        name_rect.left_center(),
                                        egui::Align2::LEFT_CENTER,
                                        &row.name,
                                        egui::FontId::proportional(12.0),
                                        if selected_row {
                                            palette.text_primary
                                        } else {
                                            palette.text_secondary
                                        },
                                    );
                                    ui.painter().text(
                                        rect.right_center() - egui::vec2(7.0, 0.0),
                                        egui::Align2::RIGHT_CENTER,
                                        table_status_badge(row.status),
                                        egui::FontId::monospace(9.5),
                                        color,
                                    );
                                }
                                let response = response
                                    .on_hover_text(crate::trf!("{} | {} | {} columnas | {}", _0 = row.name, _1 = row.kind_label(), _2 = row.columns, _3 = table_status_full(row.status)))
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                let pointer_pressed = response.hovered()
                                    && ui.input(|input| input.pointer.primary_pressed());
                                let keyboard_activated = response.has_focus()
                                    && ui.input(|input| {
                                        input.key_pressed(egui::Key::Enter)
                                            || input.key_pressed(egui::Key::Space)
                                    });
                                if response.clicked()
                                    || response.double_clicked()
                                    || pointer_pressed
                                    || keyboard_activated
                                {
                                    selected = Some(row.name.clone());
                                }
                            }
                        }
                    }
                });
        }
        #[cfg(test)]
        {
            self.row_rects = row_rects;
        }
        if self.selected_table != selected {
            self.save_current_table_rule();
            self.cancel_data();
            self.grid.clear(None);
            self.selected_table = selected;
            let selected_rule_table = self.selected_table.clone();
            self.load_table_rule(selected_rule_table.as_deref());
            self.load_schema_view();
        } else {
            self.selected_table = selected;
        }
    }

    /// Carga en el visor únicamente el DDL de la tabla seleccionada.
    pub(super) fn load_schema_view(&mut self) {
        let Some(name) = self.selected_table.clone() else {
            self.schema = None;
            return;
        };
        let (Some(left), Some(right)) = (self.left.meta.as_ref(), self.right.meta.as_ref()) else {
            self.schema = None;
            return;
        };
        let left_table = left.tables.get(&name);
        let right_table = right.tables.get(&name);
        if left_table.is_none() && right_table.is_none() {
            self.schema = None;
            return;
        }
        let left_ddl = left_table
            .map(|table| table.canonical_ddl())
            .unwrap_or_else(|| crate::trf!("-- La tabla '{name}' no existe en el lado izquierdo.", name = name));
        let right_ddl = right_table
            .map(|table| table.canonical_ddl())
            .unwrap_or_else(|| crate::trf!("-- La tabla '{name}' no existe en el lado derecho.", name = name));
        let changes = match (left_table, right_table) {
            (Some(_), Some(_)) => {
                if left_ddl == right_ddl {
                    Vec::new()
                } else {
                    vec![TableChange::Modified {
                        table: name.clone(),
                        left_ddl: left_ddl.clone(),
                        right_ddl: right_ddl.clone(),
                    }]
                }
            }
            (Some(_), None) => vec![TableChange::OnlyLeft {
                table: name.clone(),
                ddl: left_ddl.clone(),
            }],
            (None, Some(_)) => vec![TableChange::OnlyRight {
                table: name.clone(),
                ddl: right_ddl.clone(),
            }],
            (None, None) => Vec::new(),
        };
        let result = SchemaDiffResult {
            left_ddl,
            right_ddl,
            changes,
        };
        self.schema = Some(SchemaViewState::new(&result, self.schema_mode));
    }

    fn selected_can_apply(&self) -> bool {
        let Some(name) = self.selected_table.as_deref() else {
            return false;
        };
        let Some(row) = self.left.tables.iter().find(|row| row.name == name) else {
            return false;
        };
        row.kind == TableKind::Table
            && row.status != TableStatus::Same
            && self.left.meta.is_some()
            && self.right.meta.is_some()
    }
}

fn table_status_color(palette: &crate::ui::ThemePalette, status: TableStatus) -> egui::Color32 {
    match status {
        TableStatus::Same => palette.text_muted,
        TableStatus::OnlyLeft => palette.diff_del_fg,
        TableStatus::OnlyRight => palette.diff_add_fg,
        TableStatus::Modified => palette.diff_mod_fg,
    }
}

fn table_status_badge(status: TableStatus) -> &'static str {
    match status {
        TableStatus::Same => "=",
        TableStatus::OnlyLeft => "+L",
        TableStatus::OnlyRight => "+R",
        TableStatus::Modified => "M",
    }
}

fn table_status_full(status: TableStatus) -> &'static str {
    match status {
        TableStatus::Same => crate::i18n::tr("Identical"),
        TableStatus::OnlyLeft => crate::i18n::tr("Added Left"),
        TableStatus::OnlyRight => crate::i18n::tr("Added Right"),
        TableStatus::Modified => crate::i18n::tr("Modified - Schema & Data"),
    }
}

pub(super) fn table_meta(meta: &SchemaMeta, name: &str) -> SchemaMeta {
    let mut tables = BTreeMap::new();
    if let Some(table) = meta.tables.get(name) {
        tables.insert(name.to_string(), table.clone());
    }
    SchemaMeta {
        engine: meta.engine,
        schema: meta.schema.clone(),
        tables,
    }
}

pub(super) fn build_tables(
    left: &SchemaMeta,
    right: &SchemaMeta,
    diff: &SchemaDiffResult,
) -> Vec<TableRow> {
    let modified = diff
        .changes
        .iter()
        .filter_map(|change| match change {
            TableChange::Modified { table, .. } => Some(table.as_str()),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    let mut rows = Vec::new();
    for (name, table) in &left.tables {
        let status = if right.tables.contains_key(name) {
            if modified.contains(name.as_str()) {
                TableStatus::Modified
            } else {
                TableStatus::Same
            }
        } else {
            TableStatus::OnlyLeft
        };
        rows.push(TableRow {
            name: name.clone(),
            kind: table.kind,
            status,
            columns: table.columns.len(),
        });
    }
    for (name, table) in &right.tables {
        if !left.tables.contains_key(name) {
            rows.push(TableRow {
                name: name.clone(),
                kind: table.kind,
                status: TableStatus::OnlyRight,
                columns: table.columns.len(),
            });
        }
    }
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    rows
}

pub(super) fn preferred_table(
    rows: &[TableRow],
    left: &SchemaMeta,
    right: &SchemaMeta,
) -> Option<String> {
    rows.iter()
        .find(|row| {
            row.kind == TableKind::Table
                && left.tables.contains_key(&row.name)
                && right.tables.contains_key(&row.name)
        })
        .or_else(|| rows.iter().find(|row| row.kind == TableKind::Table))
        .map(|row| row.name.clone())
}

pub(super) fn default_schema(engine: DbEngine, schemas: &[String], database: &str) -> String {
    let preferred = match engine {
        DbEngine::Postgres => "public",
        DbEngine::MySql => database,
        DbEngine::Sqlite => "main",
    };
    if !preferred.is_empty() && schemas.iter().any(|schema| schema == preferred) {
        return preferred.to_string();
    }
    schemas.first().cloned().unwrap_or_default()
}

fn pick_schema(
    profile: &DbProfile,
    schemas: &[String],
    requested: &str,
) -> Result<String, DbError> {
    let requested = requested.trim();
    if !requested.is_empty() && schemas.iter().any(|schema| schema == requested) {
        return Ok(requested.to_string());
    }
    let fallback = default_schema(profile.engine, schemas, &profile.database);
    if fallback.is_empty() {
        Err(DbError::Connection(
            crate::i18n::tr("la base de datos no expone ningún esquema visible").to_string(),
        ))
    } else {
        Ok(fallback)
    }
}

pub(super) async fn test_connection(
    profile: DbProfile,
    cancel: CancellationToken,
) -> Result<ConnectionProbe, DbError> {
    let introspector = DbIntrospector::connect(&profile, &cancel).await?;
    let (schemas, version) =
        tokio::join!(introspector.list_schemas(), introspector.server_version());
    Ok(ConnectionProbe {
        schemas: schemas?,
        version: version.ok(),
    })
}

async fn introspect_both(
    left: DbProfile,
    right: DbProfile,
    left_introspector: Option<Arc<DbIntrospector>>,
    right_introspector: Option<Arc<DbIntrospector>>,
    left_schema: String,
    right_schema: String,
    cancel: CancellationToken,
) -> Result<Introspection, DbError> {
    let left_future = async {
        match left_introspector {
            Some(introspector) => Ok::<_, DbError>(introspector),
            None => DbIntrospector::connect(&left, &cancel).await.map(Arc::new),
        }
    };
    let right_future = async {
        match right_introspector {
            Some(introspector) => Ok::<_, DbError>(introspector),
            None => DbIntrospector::connect(&right, &cancel).await.map(Arc::new),
        }
    };
    let (left_introspector, right_introspector) = tokio::try_join!(left_future, right_future)?;
    let (left_schemas, right_schemas, left_version, right_version) = tokio::join!(
        left_introspector.list_schemas(),
        right_introspector.list_schemas(),
        left_introspector.server_version(),
        right_introspector.server_version()
    );
    let (left_schemas, right_schemas) = (left_schemas?, right_schemas?);
    let (left_version, right_version) = (left_version.ok(), right_version.ok());
    let left_schema = pick_schema(&left, &left_schemas, &left_schema)?;
    let right_schema = pick_schema(&right, &right_schemas, &right_schema)?;
    let (left_meta, right_meta) = tokio::try_join!(
        left_introspector.introspect_schema(&left_schema, &cancel),
        right_introspector.introspect_schema(&right_schema, &cancel)
    )?;
    let result = diff_schemas(&left_meta, &right_meta);
    Ok(Introspection {
        left_introspector,
        right_introspector,
        left_schemas,
        right_schemas,
        left_version,
        right_version,
        left_meta,
        right_meta,
        result,
        left_schema,
        right_schema,
    })
}
