//! Administrador de conexiones guardadas.

use eframe::egui::{
    self, pos2, vec2, Align, Color32, CursorIcon, FontId, Layout, Margin, Response, RichText,
    Rounding, Sense, Stroke, Ui, UiBuilder,
};
use tokio_util::sync::CancellationToken;

use crate::db::model::DbEngine;
use crate::db::profile::{self, DbProfile};
use crate::icons::{paint_icon, Icon};
use crate::ui::ThemePalette;

use super::conn_modal::{ConnAction, ConnModal, ConnTarget, ConnectionForm, Side};
use super::schema::test_connection;
use super::state::{DbTab, UiMsg};
use super::DbUiState;

const MANAGER_LEFT_WIDTH: f32 = 300.0;
const MANAGER_FOOTER_HEIGHT: f32 = 50.0;

impl DbUiState {
    /// Ventana de administración de conexiones.
    pub fn show_manager(&mut self, ctx: &egui::Context) {
        if !self.manager_open {
            return;
        }

        let palette = crate::ui::palette_for(ctx);
        let mut open = self.manager_open;
        let mut close = false;

        crate::ui::show_ide_modal(
            ctx,
            &palette,
            "db-manager",
            crate::i18n::tr("Administrar conexiones"),
            egui::vec2(960.0, 620.0),
            &mut open,
            |ui| {
                self.manager_ui(ui, &mut close, &palette);
            },
        );

        self.manager_open = open;
        if close || !open {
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

    fn manager_ui(&mut self, ui: &mut Ui, close: &mut bool, palette: &ThemePalette) {
        let ctx = ui.ctx().clone();

        if self.manager_selected.is_none() && !self.profiles.is_empty() {
            self.manager_selected = Some(0);
        }

        let full = ui.available_rect_before_wrap();
        let body_height = (full.height() - MANAGER_FOOTER_HEIGHT).max(160.0);
        let body_rect = egui::Rect::from_min_size(full.min, vec2(full.width(), body_height));
        let footer_rect = egui::Rect::from_min_max(pos2(full.left(), body_rect.bottom()), full.max);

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
        let mut new_request = false;
        let mut test_request = None;
        let mut edit_request = None;
        let mut delete_request = None;
        let mut delete_now = None;
        let mut use_side = None;

        // Fondo sutil del panel izquierdo.
        ui.painter().rect_filled(
            egui::Rect::from_min_max(
                body_rect.min,
                pos2(body_rect.left() + MANAGER_LEFT_WIDTH, body_rect.bottom()),
            ),
            Rounding::ZERO,
            palette.bg_chrome,
        );

        ui.scope_builder(
            UiBuilder::new()
                .max_rect(body_rect)
                .layout(Layout::top_down(Align::LEFT)),
            |ui| {
                ui.horizontal_top(|ui| {
                    // ── Panel izquierdo: buscador y lista ──
                    ui.allocate_ui_with_layout(
                        vec2(MANAGER_LEFT_WIDTH, body_height),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.set_width(MANAGER_LEFT_WIDTH);
                            ui.set_height(body_height);
                            egui::Frame::none()
                                .inner_margin(Margin {
                                    left: 14.0,
                                    right: 12.0,
                                    top: 12.0,
                                    bottom: 10.0,
                                })
                                .show(ui, |ui| {
                                    ui.set_width((MANAGER_LEFT_WIDTH - 26.0).max(120.0));
                                    ui.set_min_height((body_height - 22.0).max(80.0));

                                    search_box(
                                        ui,
                                        palette,
                                        &mut self.manager_search,
                                        crate::i18n::tr("Buscar conexiones..."),
                                    );
                                    ui.add_space(10.0);

                                    egui::ScrollArea::vertical()
                                        .id_salt("db-manager-list")
                                        .auto_shrink([false, false])
                                        .max_height(ui.available_height().max(60.0))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            if self.profiles.is_empty() {
                                                ui.add_space(6.0);
                                                ui.label(
                                                    RichText::new(
                                                        crate::i18n::tr("Todavía no hay conexiones.\nUsa «Nueva conexión…»."),
                                                    )
                                                    .weak()
                                                    .size(11.5),
                                                );
                                            } else if rows.is_empty() {
                                                ui.add_space(6.0);
                                                ui.label(
                                                    RichText::new(
                                                        crate::i18n::tr("Ninguna coincide con la búsqueda."),
                                                    )
                                                    .weak()
                                                    .size(11.5),
                                                );
                                            }
                                            for (index, profile) in &rows {
                                                let is_selected = selected == Some(*index);
                                                if connection_row(
                                                    ui,
                                                    palette,
                                                    profile,
                                                    is_selected,
                                                ) {
                                                    selected = Some(*index);
                                                    self.manager_test_result = None;
                                                    self.manager_test_profile = None;
                                                    self.manager_delete = None;
                                                }
                                                ui.add_space(2.0);
                                            }
                                        });
                                });
                        },
                    );

                    // Divisor vertical.
                    let (sep_rect, _) =
                        ui.allocate_exact_size(vec2(1.0, body_height), Sense::hover());
                    ui.painter()
                        .rect_filled(sep_rect, Rounding::ZERO, palette.border_subtle);

                    // ── Panel derecho: detalle y acciones ──
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), body_height),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.set_width(ui.available_width());
                            ui.set_height(body_height);
                            egui::ScrollArea::vertical()
                                .id_salt("db-manager-detail-scroll")
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    egui::Frame::none()
                                        .inner_margin(Margin {
                                            left: 18.0,
                                            right: 16.0,
                                            top: 14.0,
                                            bottom: 14.0,
                                        })
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            let Some(index) = selected else {
                                                ui.add_space(60.0);
                                                ui.vertical_centered(|ui| {
                                                    ui.label(
                                                        RichText::new(
                                                            crate::i18n::tr("Selecciona una conexión para ver su información."),
                                                        )
                                                        .weak()
                                                        .size(12.0),
                                                    );
                                                });
                                                return;
                                            };
                                            let Some(profile) =
                                                self.profiles.get(index).cloned()
                                            else {
                                                return;
                                            };
                                            let known_version = self
                                                .profile_versions
                                                .get(&profile.id)
                                                .cloned();

                                            // Cabecera: nombre y etiqueta del motor.
                                            ui.horizontal(|ui| {
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        engine_badge(
                                                            ui,
                                                            palette,
                                                            profile.engine,
                                                        );
                                                        ui.with_layout(
                                                            Layout::left_to_right(Align::Center),
                                                            |ui| {
                                                                ui.add(
                                                                    egui::Label::new(
                                                                        RichText::new(&profile.name)
                                                                            .strong()
                                                                            .size(17.0)
                                                                            .color(
                                                                                palette.text_primary,
                                                                            ),
                                                                    )
                                                                    .truncate(),
                                                                );
                                                            },
                                                        );
                                                    },
                                                );
                                            });
                                            ui.add_space(12.0);

                                            // Sección CONEXIÓN.
                                            section_header(ui, palette, crate::i18n::tr("CONEXIÓN"));
                                            ui.add_space(8.0);
                                            connection_details(ui, palette, &profile);
                                            ui.add_space(12.0);

                                            // Sección ESTADO.
                                            section_header(ui, palette, crate::i18n::tr("ESTADO"));
                                            ui.add_space(8.0);
                                            let status = if self.manager_testing {
                                                StatusVisual::Testing
                                            } else {
                                                match &self.manager_test_result {
                                                    Some(Ok(text)) => {
                                                        let detail = text
                                                            .strip_prefix(crate::i18n::tr("Conexión correcta · "))
                                                            .map(|rest| {
                                                                format!("{} · {}", profile.engine.name(), rest)
                                                            })
                                                            .unwrap_or_else(|| text.clone());
                                                        StatusVisual::Verified(detail)
                                                    }
                                                    Some(Err(error)) => StatusVisual::Error(
                                                        crate::trf!("No se pudo conectar: {error}", error = error),
                                                    ),
                                                    None => StatusVisual::Unverified(
                                                        known_version.as_deref().map(|version| {
                                                            crate::trf!("{} {} · Pulsa «Probar conexión» para comprobar el acceso.", _0 = profile.engine.name(), _1 = version)
                                                        }),
                                                    ),
                                                }
                                            };
                                            connection_status(ui, palette, &status);
                                            ui.add_space(12.0);

                                            // Acciones de la conexión.
                                            ui.horizontal_wrapped(|ui| {
                                                ui.spacing_mut().item_spacing.x = 8.0;
                                                if vector_button(
                                                    ui,
                                                    Icon::Sync,
                                                    crate::i18n::tr("Probar conexión"),
                                                    !self.manager_testing,
                                                )
                                                .clicked()
                                                {
                                                    test_request = Some(index);
                                                }
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new(crate::i18n::tr("Editar…")).size(12.5),
                                                        )
                                                        .min_size(vec2(84.0, 30.0)),
                                                    )
                                                    .clicked()
                                                {
                                                    edit_request = Some(index);
                                                }
                                                if danger_outline_button(ui, palette, crate::i18n::tr("Eliminar"))
                                                    .clicked()
                                                {
                                                    delete_request = Some(index);
                                                }
                                            });

                                            if self.manager_delete == Some(index) {
                                                ui.add_space(8.0);
                                                let danger = palette.diff_del_fg;
                                                egui::Frame::none()
                                                    .fill(Color32::from_rgba_unmultiplied(
                                                        danger.r(),
                                                        danger.g(),
                                                        danger.b(),
                                                        24,
                                                    ))
                                                    .stroke(Stroke::new(
                                                        1.0_f32,
                                                        Color32::from_rgba_unmultiplied(
                                                            danger.r(),
                                                            danger.g(),
                                                            danger.b(),
                                                            120,
                                                        ),
                                                    ))
                                                    .rounding(Rounding::same(4.0))
                                                    .inner_margin(Margin::symmetric(10.0, 8.0))
                                                    .show(ui, |ui| {
                                                        ui.set_width(ui.available_width());
                                                        ui.label(
                                                            RichText::new(crate::trf!("¿Eliminar la conexión «{}»?", _0 = profile.name))
                                                            .size(11.5)
                                                            .color(palette.text_primary),
                                                        );
                                                        ui.add_space(4.0);
                                                        ui.horizontal(|ui| {
                                                            if danger_outline_button(
                                                                ui,
                                                                palette,
                                                                crate::i18n::tr("Sí, eliminar"),
                                                            )
                                                            .clicked()
                                                            {
                                                                delete_now = Some(index);
                                                            }
                                                            if ui
                                                                .add(
                                                                    egui::Button::new(
                                                                        RichText::new(crate::i18n::tr("Cancelar"))
                                                                            .size(12.5),
                                                                    )
                                                                    .min_size(vec2(84.0, 30.0)),
                                                                )
                                                                .clicked()
                                                            {
                                                                self.manager_delete = None;
                                                            }
                                                        });
                                                    });
                                            }

                                            ui.add_space(10.0);
                                            section_rule(ui, palette);
                                            ui.add_space(12.0);

                                            // Usar en la comparación.
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 8.0;
                                                ui.label(
                                                    RichText::new(crate::i18n::tr("Usar en:"))
                                                        .size(12.0)
                                                        .color(palette.text_secondary),
                                                );
                                                ui.add_space(2.0);
                                                if vector_button(
                                                    ui,
                                                    Icon::ArrowL,
                                                    crate::i18n::tr("Izquierda"),
                                                    true,
                                                )
                                                .clicked()
                                                {
                                                    use_side = Some(Side::Left);
                                                }
                                                if vector_button(
                                                    ui,
                                                    Icon::ArrowR,
                                                    crate::i18n::tr("Derecha"),
                                                    true,
                                                )
                                                .clicked()
                                                {
                                                    use_side = Some(Side::Right);
                                                }
                                            });
                                            ui.add_space(14.0);

                                            info_note(
                                                ui,
                                                palette,
                                                crate::i18n::tr("Al usarla en un lado, se comparará el esquema y los datos de esta conexión contra la conexión del otro lado."),
                                            );
                                        });
                                });
                        },
                    );
                });
            },
        );

        // ── Pie: contador, nueva conexión y cerrar ──
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(footer_rect)
                .layout(Layout::top_down(Align::LEFT)),
            |ui| {
                let painter = ui.painter();
                painter.rect_filled(
                    footer_rect,
                    Rounding {
                        nw: 0.0,
                        ne: 0.0,
                        sw: 6.0,
                        se: 6.0,
                    },
                    palette.bg_chrome,
                );
                painter.hline(
                    footer_rect.x_range(),
                    footer_rect.top(),
                    Stroke::new(1.0_f32, palette.border_subtle),
                );

                egui::Frame::none()
                    .inner_margin(Margin::symmetric(14.0, 0.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_height(footer_rect.height());
                        ui.horizontal_centered(|ui| {
                            let count_label = match self.profiles.len() {
                                0 => crate::i18n::tr("0 conexiones").to_string(),
                                1 => crate::i18n::tr("1 conexión").to_string(),
                                n => crate::trf!("{n} conexiones", n = n),
                            };
                            egui::Frame::none()
                                .fill(palette.bg_elevated)
                                .rounding(Rounding::same(6.0))
                                .inner_margin(Margin::symmetric(9.0, 3.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(count_label)
                                            .size(11.0)
                                            .color(palette.text_secondary),
                                    );
                                });
                            ui.add_space(10.0);
                            if primary_button(ui, palette, crate::i18n::tr("Nueva conexión…")).clicked() {
                                new_request = true;
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new(crate::i18n::tr("Cerrar")).size(12.5))
                                            .min_size(vec2(78.0, 28.0)),
                                    )
                                    .clicked()
                                {
                                    *close = true;
                                }
                            });
                        });
                    });
            },
        );

        if selected != self.manager_selected {
            self.manager_selected = selected;
            self.manager_test_result = None;
            self.manager_test_profile = None;
            self.manager_delete = None;
        }
        if new_request {
            self.modal = Some(ConnModal::manager(ConnectionForm::default()));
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
                    self.status = crate::i18n::tr("Perfil actualizado. Vuelve a conectar.").to_string();
                    if let Some(modal) = self.modal.as_mut() {
                        modal.form = ConnectionForm::from_profile(&profile);
                        modal.test_result = Some(Ok(if remember {
                            crate::i18n::tr("Perfil guardado.").to_string()
                        } else {
                            crate::i18n::tr("Perfil aplicado solo en memoria.").to_string()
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
                        crate::i18n::tr("Perfil aplicado. Pulsa «Conectar y comparar esquema».").to_string();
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
            crate::i18n::tr("Perfil guardado.").to_string()
        } else {
            crate::i18n::tr("Perfil actualizado solo en memoria.").to_string()
        };
        if close_modal {
            self.modal = None;
        } else if let Some(modal) = self.modal.as_mut() {
            modal.form = ConnectionForm::from_profile(&profile);
            modal.test_result = Some(Ok(if remember {
                crate::i18n::tr("Perfil guardado.").to_string()
            } else {
                crate::i18n::tr("Perfil aplicado solo en memoria.").to_string()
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
        self.status = crate::trf!("Probando conexión '{}'…", _0 = profile.name);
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
        state.status = crate::i18n::tr("Perfil cargado desde el administrador.").to_string();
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
        self.status = crate::trf!("Perfil '{}' cargado en {}.", _0 = profile.name, _1 = side.label());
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
        self.status = crate::trf!("Perfil '{}' eliminado.", _0 = profile.name);
    }
}

// ─────────────────────────── Componentes ───────────────────────────

fn search_box(ui: &mut Ui, palette: &ThemePalette, text: &mut String, hint: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    ui.painter().rect(
        rect,
        Rounding::same(4.0),
        palette.bg_modal,
        Stroke::new(1.0_f32, palette.border_subtle),
    );
    let edit = ui
        .scope_builder(
            UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.add(
                    egui::TextEdit::singleline(text)
                        .frame(false)
                        .margin(Margin {
                            left: 28.0,
                            right: 8.0,
                            top: 6.0,
                            bottom: 6.0,
                        })
                        .hint_text(hint)
                        .desired_width((rect.width() - 2.0).max(40.0)),
                )
            },
        )
        .inner;
    if edit.has_focus() {
        ui.painter().rect_stroke(
            rect,
            Rounding::same(4.0),
            Stroke::new(1.0_f32, palette.accent),
        );
    }
    let p = ui.painter();
    let c = pos2(rect.left() + 14.0, rect.center().y);
    let stroke = Stroke::new(1.3_f32, palette.text_muted);
    p.circle_stroke(c, 4.0, stroke);
    p.line_segment(
        [pos2(c.x + 3.0, c.y + 3.0), pos2(c.x + 5.5, c.y + 5.5)],
        stroke,
    );
}

fn connection_row(
    ui: &mut Ui,
    palette: &ThemePalette,
    profile: &DbProfile,
    selected: bool,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    if ui.is_rect_visible(rect) {
        let accent = palette.accent;
        let fill = if selected {
            Color32::from_rgba_unmultiplied(
                accent.r(),
                accent.g(),
                accent.b(),
                if ui.visuals().dark_mode { 44 } else { 24 },
            )
        } else if response.hovered() {
            palette.bg_elevated
        } else {
            Color32::TRANSPARENT
        };
        let stroke = if selected {
            Stroke::new(
                1.0_f32,
                Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 140),
            )
        } else {
            Stroke::NONE
        };
        ui.painter().rect(rect, Rounding::same(4.0), fill, stroke);
        if selected {
            let bar = egui::Rect::from_min_max(rect.min, pos2(rect.left() + 3.0, rect.bottom()));
            ui.painter().rect_filled(
                bar,
                Rounding {
                    nw: 2.0,
                    sw: 2.0,
                    ne: 0.0,
                    se: 0.0,
                },
                accent,
            );
        }
    }

    let content = rect.shrink2(vec2(12.0, 6.0));
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(content)
            .layout(Layout::top_down(Align::LEFT)),
        |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.add(
                egui::Label::new(
                    RichText::new(&profile.name)
                        .strong()
                        .size(13.0)
                        .color(palette.text_primary),
                )
                .truncate(),
            );
            ui.add(
                egui::Label::new(
                    RichText::new(profile.summary_subtitle())
                        .size(10.5)
                        .color(palette.text_muted),
                )
                .truncate(),
            );
        },
    );

    response.clicked()
}

fn engine_badge(ui: &mut Ui, palette: &ThemePalette, engine: DbEngine) {
    let accent = palette.accent;
    let fill = Color32::from_rgba_unmultiplied(
        accent.r(),
        accent.g(),
        accent.b(),
        if ui.visuals().dark_mode { 46 } else { 26 },
    );
    egui::Frame::none()
        .fill(fill)
        .rounding(Rounding::same(4.0))
        .inner_margin(Margin::symmetric(8.0, 3.0))
        .show(ui, |ui| {
            ui.label(
                RichText::new(engine.name())
                    .strong()
                    .size(10.0)
                    .color(palette.accent),
            );
        });
}

fn section_header(ui: &mut Ui, palette: &ThemePalette, title: &str) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title)
                .strong()
                .size(9.5)
                .color(palette.text_muted),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width().max(1.0), 1.0), Sense::hover());
            ui.painter().hline(
                rect.x_range(),
                rect.center().y,
                Stroke::new(1.0_f32, palette.border_subtle),
            );
        });
    });
}

fn section_rule(ui: &mut Ui, palette: &ThemePalette) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        Stroke::new(1.0_f32, palette.border_subtle),
    );
}

fn connection_details(ui: &mut Ui, palette: &ThemePalette, profile: &DbProfile) {
    let mut pairs: Vec<(&'static str, String)> = Vec::new();
    let mut spans: Vec<(&'static str, String)> = Vec::new();

    match profile.engine {
        DbEngine::Sqlite => {
            spans.push((
                crate::i18n::tr("Archivo"),
                profile
                    .path
                    .clone()
                    .filter(|path| !path.trim().is_empty())
                    .unwrap_or_else(|| "—".to_string()),
            ));
            pairs.push((
                crate::i18n::tr("Tiempo de espera"),
                format!("{} s", profile.connect_timeout_secs),
            ));
        }
        DbEngine::Postgres | DbEngine::MySql => {
            pairs.push((
                crate::i18n::tr("Host"),
                if profile.host.trim().is_empty() {
                    "—".to_string()
                } else {
                    profile.host.clone()
                },
            ));
            pairs.push((crate::i18n::tr("Puerto"), profile.port.to_string()));
            pairs.push((
                crate::i18n::tr("Base de datos"),
                if profile.database.trim().is_empty() {
                    "—".to_string()
                } else {
                    profile.database.clone()
                },
            ));
            pairs.push((
                crate::i18n::tr("Usuario"),
                if profile.user.trim().is_empty() {
                    "—".to_string()
                } else {
                    profile.user.clone()
                },
            ));
            pairs.push(("SSL", ssl_label(profile.ssl_mode.as_deref())));
            pairs.push((
                crate::i18n::tr("Tiempo de espera"),
                format!("{} s", profile.connect_timeout_secs),
            ));
            if let Some(charset) = profile.params.get("charset") {
                if !charset.trim().is_empty() {
                    pairs.push((crate::i18n::tr("Charset"), charset.clone()));
                }
            }
            if let Some(ssh) = profile.ssh_tunnel.as_ref() {
                spans.push((
                    crate::i18n::tr("Túnel SSH"),
                    crate::trf!("Activo · {}:{} · usuario {}", _0 = ssh.host, _1 = ssh.port, _2 = ssh.user),
                ));
            }
        }
    }

    for chunk in pairs.chunks(2) {
        let left = (chunk[0].0, chunk[0].1.as_str());
        let right = chunk.get(1).map(|(label, value)| (*label, value.as_str()));
        detail_pair_row(ui, palette, left, right);
    }
    for (label, value) in &spans {
        detail_span_row(ui, palette, label, value);
    }
}

fn detail_pair_row(
    ui: &mut Ui,
    palette: &ThemePalette,
    left: (&str, &str),
    right: Option<(&str, &str)>,
) {
    let width = ui.available_width();
    let col_gap = 14.0;
    let label_w = 108.0_f32.min((width * 0.25).max(70.0));
    let value_w = ((width - label_w * 2.0 - col_gap * 3.0) / 2.0).max(60.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        detail_label(ui, label_w, left.0, palette);
        ui.add_space(col_gap);
        detail_value(ui, value_w, left.1, palette);
        if let Some((label, value)) = right {
            ui.add_space(col_gap);
            detail_label(ui, label_w, label, palette);
            ui.add_space(col_gap);
            detail_value(ui, value_w, value, palette);
        }
    });
}

fn detail_span_row(ui: &mut Ui, palette: &ThemePalette, label: &str, value: &str) {
    let width = ui.available_width();
    let col_gap = 14.0;
    let label_w = 108.0_f32.min((width * 0.25).max(70.0));
    let value_w = (width - label_w - col_gap).max(60.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        detail_label(ui, label_w, label, palette);
        ui.add_space(col_gap);
        detail_value(ui, value_w, value, palette);
    });
}

fn detail_label(ui: &mut Ui, width: f32, text: &str, palette: &ThemePalette) {
    ui.allocate_ui_with_layout(
        vec2(width, 20.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add(
                egui::Label::new(RichText::new(text).size(11.5).color(palette.text_muted))
                    .truncate(),
            );
        },
    );
}

fn detail_value(ui: &mut Ui, width: f32, text: &str, palette: &ThemePalette) {
    ui.allocate_ui_with_layout(
        vec2(width, 20.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add(
                egui::Label::new(RichText::new(text).size(12.0).color(palette.text_primary))
                    .truncate(),
            )
            .on_hover_text(text);
        },
    );
}

fn ssl_label(mode: Option<&str>) -> String {
    match mode.map(str::trim).filter(|mode| !mode.is_empty()) {
        None => crate::i18n::tr("Predeterminado").to_string(),
        Some(mode) => match mode.to_lowercase().as_str() {
            "disable" => crate::i18n::tr("Deshabilitado").to_string(),
            "prefer" => crate::i18n::tr("Preferido").to_string(),
            "require" => crate::i18n::tr("Requerir").to_string(),
            "verify-ca" => crate::i18n::tr("Verificar CA").to_string(),
            "verify-full" => crate::i18n::tr("Verificar completo").to_string(),
            _ => mode.to_string(),
        },
    }
}

enum StatusVisual {
    Unverified(Option<String>),
    Testing,
    Verified(String),
    Error(String),
}

#[derive(Clone, Copy)]
enum StatusKind {
    Neutral,
    Verified,
    Error,
}

fn connection_status(ui: &mut Ui, palette: &ThemePalette, status: &StatusVisual) {
    let (title, detail, kind, title_color, detail_color) = match status {
        StatusVisual::Testing => (
            crate::i18n::tr("Probando la conexión…"),
            crate::i18n::tr("Comprobando el acceso al servidor.").to_string(),
            None,
            palette.text_primary,
            palette.text_muted,
        ),
        StatusVisual::Verified(detail) => (
            crate::i18n::tr("Conexión verificada"),
            detail.clone(),
            Some(StatusKind::Verified),
            palette.text_primary,
            palette.text_muted,
        ),
        StatusVisual::Error(detail) => (
            crate::i18n::tr("Error de conexión"),
            detail.clone(),
            Some(StatusKind::Error),
            palette.diff_del_fg,
            palette.diff_del_fg,
        ),
        StatusVisual::Unverified(version) => (
            crate::i18n::tr("Sin verificar"),
            version
                .clone()
                .unwrap_or_else(|| crate::i18n::tr("Pulsa «Probar conexión» para comprobar el acceso.").to_string()),
            Some(StatusKind::Neutral),
            palette.text_secondary,
            palette.text_muted,
        ),
    };

    ui.horizontal_top(|ui| {
        if let Some(kind) = kind {
            status_circle(ui, palette, kind);
        } else {
            ui.allocate_ui_with_layout(
                vec2(18.0, 18.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.spinner();
                },
            );
        }
        ui.add_space(8.0);
        ui.vertical(|ui| {
            ui.add_space(1.0);
            ui.label(RichText::new(title).strong().size(12.5).color(title_color));
            if !detail.is_empty() {
                ui.add(
                    egui::Label::new(RichText::new(detail).size(11.0).color(detail_color)).wrap(),
                );
            }
        });
    });
}

fn status_circle(ui: &mut Ui, palette: &ThemePalette, kind: StatusKind) {
    let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    match kind {
        StatusKind::Verified => {
            let color = palette.diff_add_fg;
            p.circle_filled(
                c,
                8.0,
                Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 42),
            );
            let stroke = Stroke::new(1.8_f32, color);
            p.line_segment([c + vec2(-3.6, 0.2), c + vec2(-1.0, 2.8)], stroke);
            p.line_segment([c + vec2(-1.0, 2.8), c + vec2(3.8, -2.6)], stroke);
        }
        StatusKind::Error => {
            let color = palette.diff_del_fg;
            p.circle_filled(
                c,
                8.0,
                Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 42),
            );
            let stroke = Stroke::new(1.8_f32, color);
            p.line_segment([c + vec2(-3.0, -3.0), c + vec2(3.0, 3.0)], stroke);
            p.line_segment([c + vec2(-3.0, 3.0), c + vec2(3.0, -3.0)], stroke);
        }
        StatusKind::Neutral => {
            p.circle_stroke(c, 7.0, Stroke::new(1.3_f32, palette.border_strong));
            p.circle_filled(c, 2.0, palette.text_muted);
        }
    }
}

fn vector_button(ui: &mut Ui, icon: Icon, label: &str, enabled: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(12.5),
        Color32::PLACEHOLDER,
    );
    let icon_size = 13.0;
    let gap = 6.0;
    let pad = vec2(11.0, 6.0);
    let text_size = galley.size();
    let size = vec2(
        pad.x * 2.0 + icon_size + gap + text_size.x,
        (text_size.y.max(icon_size) + pad.y * 2.0).max(30.0),
    );
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    if ui.is_rect_visible(rect) {
        let visuals = if enabled {
            *ui.style().interact(&response)
        } else {
            ui.visuals().widgets.noninteractive
        };
        let color = if enabled {
            visuals.text_color()
        } else {
            ui.visuals().weak_text_color()
        };
        let painter = ui.painter();
        painter.rect(
            rect,
            visuals.rounding,
            visuals.weak_bg_fill,
            visuals.bg_stroke,
        );
        let inner = rect.shrink2(pad);
        let cy = inner.center().y;
        paint_icon(
            painter,
            egui::Rect::from_min_size(
                pos2(inner.left(), cy - icon_size / 2.0),
                vec2(icon_size, icon_size),
            ),
            icon,
            color,
        );
        painter.galley(
            pos2(inner.left() + icon_size + gap, cy - text_size.y / 2.0),
            galley,
            color,
        );
    }
    if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}

fn danger_outline_button(ui: &mut Ui, palette: &ThemePalette, label: &str) -> Response {
    let danger = palette.diff_del_fg;
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        FontId::proportional(12.5),
        Color32::PLACEHOLDER,
    );
    let pad = vec2(12.0, 6.0);
    let size = vec2(
        galley.size().x + pad.x * 2.0,
        (galley.size().y + pad.y * 2.0).max(30.0),
    );
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if response.hovered() {
            Color32::from_rgba_unmultiplied(danger.r(), danger.g(), danger.b(), 26)
        } else {
            palette.bg_modal
        };
        let stroke = Stroke::new(
            1.0_f32,
            if response.hovered() {
                danger
            } else {
                danger.linear_multiply(0.8)
            },
        );
        let painter = ui.painter();
        painter.rect(rect, Rounding::same(4.0), fill, stroke);
        painter.galley(rect.center() - galley.size() / 2.0, galley, danger);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

fn primary_button(ui: &mut Ui, palette: &ThemePalette, label: &str) -> Response {
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .strong()
                .size(12.5)
                .color(palette.accent_text),
        )
        .fill(palette.accent)
        .stroke(Stroke::NONE)
        .rounding(Rounding::same(4.0))
        .min_size(vec2(0.0, 28.0)),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

fn info_note(ui: &mut Ui, palette: &ThemePalette, text: &str) {
    egui::Frame::none()
        .fill(palette.bg_chrome)
        .rounding(Rounding::same(4.0))
        .inner_margin(Margin::symmetric(12.0, 10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                paint_icon(
                    ui.painter(),
                    rect.shrink(1.0),
                    Icon::Info,
                    palette.text_muted,
                );
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(text).size(11.0).color(palette.text_secondary),
                        )
                        .wrap(),
                    );
                });
            });
        });
}
