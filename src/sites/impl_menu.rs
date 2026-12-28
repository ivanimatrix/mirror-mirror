use super::*;
impl App {
    pub fn menu_bar(&mut self, ui: &mut Ui) {
        let mut act: Option<MenuAct> = None;
        egui::menu::bar(ui, |ui| {
            ui.menu_button(crate::i18n::tr("Archivo"), |ui| {
                ui.menu_button(crate::i18n::tr("Nueva comparación"), |ui| {
                    if ui.button(crate::i18n::tr("Comparar carpetas")).clicked() {
                        act = Some(MenuAct::NewFolder);
                        ui.close_menu();
                    }
                    if ui.button(crate::i18n::tr("Comparar archivos")).clicked() {
                        act = Some(MenuAct::NewFiles);
                        ui.close_menu();
                    }
                    if ui.button(crate::i18n::tr("Comparar ramas de git")).clicked() {
                        act = Some(MenuAct::NewBranches);
                        ui.close_menu();
                    }
                    if ui.button(crate::i18n::tr("Comparar base de datos")).clicked() {
                        act = Some(MenuAct::NewDatabase);
                        ui.close_menu();
                    }
                });
                ui.separator();
                // Sesiones
                let has_session = Self::is_filled(&self.cfg_l) && Self::is_filled(&self.cfg_r);
                if ui
                    .add_enabled(has_session, egui::Button::new(crate::i18n::tr("Guardar sesión")))
                    .clicked()
                {
                    act = Some(MenuAct::SaveSession);
                    ui.close_menu();
                }
                if ui
                    .add_enabled(has_session, egui::Button::new(crate::i18n::tr("Guardar sesión como…")))
                    .clicked()
                {
                    act = Some(MenuAct::SaveSessionAs);
                    ui.close_menu();
                }
                if ui.button(crate::i18n::tr("Administrar sesiones…")).clicked() {
                    act = Some(MenuAct::ManageSessions);
                    ui.close_menu();
                }
                ui.separator();
                if ui.button(crate::i18n::tr("Guardar workspace…")).clicked() {
                    act = Some(MenuAct::SaveWorkspace);
                    ui.close_menu();
                }
                if ui.button(crate::i18n::tr("Guardar workspace como…")).clicked() {
                    act = Some(MenuAct::SaveWorkspaceAs);
                    ui.close_menu();
                }
                if ui.button(crate::i18n::tr("Abrir workspace…")).clicked() {
                    act = Some(MenuAct::OpenWorkspace);
                    ui.close_menu();
                }
                ui.menu_button(crate::i18n::tr("Workspaces recientes"), |ui| {
                    if self.recent_workspaces.is_empty() {
                        ui.label(RichText::new(crate::i18n::tr("(no hay workspaces recientes)")).weak());
                    } else {
                        for (index, recent) in self.recent_workspaces.iter().enumerate() {
                            let button = ui.button(&recent.name);
                            if button.on_hover_text(&recent.path).clicked() {
                                act = Some(MenuAct::OpenWorkspaceRecent(index));
                                ui.close_menu();
                            }
                        }
                    }
                });
                ui.separator();
                if ui.button(crate::i18n::tr("Preferencias")).clicked() {
                    act = Some(MenuAct::Preferences);
                    ui.close_menu();
                }
                ui.separator();
                if ui.button(crate::i18n::tr("Salir")).clicked() {
                    act = Some(MenuAct::Quit);
                    ui.close_menu();
                }
            });
            ui.menu_button(crate::i18n::tr("Editar"), |ui| {
                if ui.button(crate::i18n::tr("Intercambiar lados")).clicked() {
                    std::mem::swap(&mut self.cfg_l, &mut self.cfg_r);
                    ui.close_menu();
                }
            });
            ui.menu_button(crate::i18n::tr("Administrar sitios"), |ui| {
                if ui.button(crate::i18n::tr("Agregar sitio…")).clicked() {
                    act = Some(MenuAct::AddSite);
                    ui.close_menu();
                }
                if ui.button(crate::i18n::tr("Administrar sitios…")).clicked() {
                    act = Some(MenuAct::Manage);
                    ui.close_menu();
                }
                ui.separator();
                if self.sites.is_empty() {
                    ui.label(RichText::new(crate::i18n::tr("(no hay sitios guardados)")).weak());
                } else {
                    ui.label(RichText::new(crate::i18n::tr("Cargar un sitio en:")).weak().size(12.0));
                    for (i, s) in self.sites.iter().enumerate() {
                        ui.menu_button(&s.name, |ui| {
                            if ui.button(crate::i18n::tr("El lado izquierdo")).clicked() {
                                act = Some(MenuAct::Load(i, true));
                                ui.close_menu();
                            }
                            if ui.button(crate::i18n::tr("El lado derecho")).clicked() {
                                act = Some(MenuAct::Load(i, false));
                                ui.close_menu();
                            }
                        });
                    }
                }
            });
            ui.menu_button(crate::i18n::tr("Administrar base de datos"), |ui| {
                if ui.button(crate::i18n::tr("Nueva conexión…")).clicked() {
                    act = Some(MenuAct::NewDatabaseConnection);
                    ui.close_menu();
                }
                if ui.button(crate::i18n::tr("Administrar conexiones…")).clicked() {
                    act = Some(MenuAct::ManageDatabases);
                    ui.close_menu();
                }
            });
            ui.menu_button(crate::i18n::tr("Herramientas"), |ui| {
                if ui.button(crate::i18n::tr("Comparar binarios (hexadecimal)…")).clicked() {
                    self.tools.hex_open = true;
                    ui.close_menu();
                }
                if ui.button(crate::i18n::tr("Comparar imágenes…")).clicked() {
                    self.tools.image_open = true;
                    ui.close_menu();
                }
            });
            ui.menu_button(crate::i18n::tr("Ayuda"), |ui| {
                if ui.button(crate::i18n::tr("Información General")).clicked() {
                    act = Some(MenuAct::ShowGeneralInfo);
                    ui.close_menu();
                }
                if ui.button(crate::i18n::tr("Revisar actualizaciones…")).clicked() {
                    act = Some(MenuAct::CheckUpdates);
                    ui.close_menu();
                }
            });
        });

        let ctx = ui.ctx().clone();
        match act {
            Some(MenuAct::NewFolder) => {
                if self.db_compare_open {
                    self.request_view_switch(crate::tabs::ViewTarget::Folders, &ctx);
                }
                self.db_compare_open = false;
                self.db_ui.leave();
                self.cfg_l = SourceCfg::new();
                self.cfg_r = SourceCfg::new();
                self.spec_l = None;
                self.spec_r = None;
                self.entries.clear();
                self.git_l = None;
                self.git_r = None;
                self.branch_compare_prompt = None;
                self.selected.clear();
                self.collapsed.clear();
                self.session_name.clear();
                for t in [&mut self.tree_l, &mut self.tree_r] {
                    t.rows.clear();
                    t.expanded.clear();
                    t.error = None;
                    t.label.clear();
                }
                self.active = 0;
                self.msg = crate::i18n::tr("Nueva comparación: elige una carpeta a cada lado").into();
            }
            Some(MenuAct::NewFiles) => {
                if self.db_compare_open {
                    self.request_view_switch(crate::tabs::ViewTarget::Folders, &ctx);
                }
                self.pick_two_files(&ctx);
            }
            Some(MenuAct::NewBranches) => {
                if self.db_compare_open {
                    self.request_view_switch(crate::tabs::ViewTarget::Folders, &ctx);
                }
                self.open_branch_compare();
            }
            Some(MenuAct::NewDatabase) => {
                self.request_view_switch(crate::tabs::ViewTarget::Database, &ctx);
            }
            Some(MenuAct::Quit) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Some(MenuAct::AddSite) => {
                self.site_manager = true;
                self.open_site_editor(None);
            }
            Some(MenuAct::Manage) => self.site_manager = true,
            Some(MenuAct::ManageDatabases) => self.db_ui.open_manager(),
            Some(MenuAct::NewDatabaseConnection) => self.db_ui.open_new_connection(),
            Some(MenuAct::ShowGeneralInfo) => self.show_help = true,
            Some(MenuAct::CheckUpdates) => self.updates.check(&ctx, true),
            Some(MenuAct::Preferences) => {
                self.show_preferences = true;
                self.preferences_error = None;
            }
            Some(MenuAct::Load(i, left)) => {
                if self.db_compare_open {
                    self.request_view_switch(crate::tabs::ViewTarget::Folders, &ctx);
                }
                self.apply_site(left, i, &ctx);
            }
            // Sesiones
            Some(MenuAct::SaveSession) => {
                if self.session_name.trim().is_empty() {
                    // Nueva sesión: abrir diálogo para elegir nombre
                    self.session_save_prompt = Some(crate::SessionSavePrompt {
                        name: String::new(),
                        save_as: false,
                        error: None,
                    });
                } else if self
                    .sessions
                    .iter()
                    .any(|s| s.name == self.session_name.trim())
                {
                    // Sesión existente: actualizar directamente
                    self.save_session();
                } else {
                    // Nombre escrito pero no guardado aún: abrir diálogo para confirmar
                    self.session_save_prompt = Some(crate::SessionSavePrompt {
                        name: self.session_name.trim().to_string(),
                        save_as: false,
                        error: None,
                    });
                }
            }
            Some(MenuAct::SaveSessionAs) => {
                // Guardar como: abrir diálogo con nombre actual como sugerencia
                self.session_save_prompt = Some(crate::SessionSavePrompt {
                    name: self.session_name.trim().to_string(),
                    save_as: true,
                    error: None,
                });
            }
            Some(MenuAct::ManageSessions) => {
                self.session_manager = true;
                self.session_search.clear();
                self.session_selected = None;
                self.session_editor = None;
            }
            Some(MenuAct::SaveWorkspace) => self.save_workspace(),
            Some(MenuAct::SaveWorkspaceAs) => self.save_workspace_as(),
            Some(MenuAct::OpenWorkspace) => self.open_workspace_dialog(&ctx),
            Some(MenuAct::OpenWorkspaceRecent(index)) => {
                if let Some(recent) = self.recent_workspaces.get(index).cloned() {
                    self.open_workspace_path(std::path::Path::new(&recent.path), &ctx);
                }
            }
            None => {}
        }
    }
}
