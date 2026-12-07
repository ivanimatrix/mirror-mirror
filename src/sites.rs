//! Menú principal y administrador de sitios remotos (como el gestor de sitios de FileZilla).
//!
//! Los sitios se guardan en `sites.json` sin contraseña; si el usuario lo pide, la contraseña
//! va al llavero del sistema.

use crate::profiles::{self, Profile, Session};
use crate::remote::Auth;
use crate::{branch_of, warn_color, App, SourceCfg, SrcKind};
use eframe::egui::{
    self, vec2, Align, Align2, Color32, Frame, Layout, Margin, RichText, Stroke, Ui,
};

/// Formulario para agregar o editar un sitio.
pub struct SiteEditor {
    /// Índice del sitio que se edita; `None` si es uno nuevo.
    pub index: Option<usize>,
    pub name: String,
    pub cfg: SourceCfg,
    pub error: Option<String>,
    /// Mostrar la contraseña en claro.
    pub show_password: bool,
    /// Mostrar la frase de la clave en claro.
    pub show_passphrase: bool,
}

/// Formulario para agregar o editar una sesión.
pub struct SessionEditor {
    /// Índice de la sesión que se edita; `None` si es una nueva.
    pub index: Option<usize>,
    pub name: String,
    pub error: Option<String>,
}

enum MenuAct {
    NewFolder,
    NewFiles,
    NewDatabase,
    Quit,
    AddSite,
    Manage,
    ManageDatabases,
    NewDatabaseConnection,
    ShowGeneralInfo,
    CheckUpdates,
    Load(usize, bool),
    // Sesiones
    SaveSession,
    SaveSessionAs,
    ManageSessions,
}

enum ManagerAct {
    Add,
    Edit(usize),
    Delete(usize),
    Load(usize, bool),
}

impl App {
    // ───────────── Menú principal ─────────────

    pub fn menu_bar(&mut self, ui: &mut Ui) {
        let mut act: Option<MenuAct> = None;
        egui::menu::bar(ui, |ui| {
            ui.menu_button("Archivo", |ui| {
                ui.menu_button("Nueva comparación", |ui| {
                    if ui.button("Comparar carpetas").clicked() {
                        act = Some(MenuAct::NewFolder);
                        ui.close_menu();
                    }
                    if ui.button("Comparar archivos").clicked() {
                        act = Some(MenuAct::NewFiles);
                        ui.close_menu();
                    }
                    if ui.button("Comparar base de datos").clicked() {
                        act = Some(MenuAct::NewDatabase);
                        ui.close_menu();
                    }
                });
                ui.separator();
                // Sesiones
                let has_session = Self::is_filled(&self.cfg_l) && Self::is_filled(&self.cfg_r);
                if ui
                    .add_enabled(has_session, egui::Button::new("Guardar sesión"))
                    .clicked()
                {
                    act = Some(MenuAct::SaveSession);
                    ui.close_menu();
                }
                if ui
                    .add_enabled(has_session, egui::Button::new("Guardar sesión como…"))
                    .clicked()
                {
                    act = Some(MenuAct::SaveSessionAs);
                    ui.close_menu();
                }
                if ui.button("Administrar sesiones…").clicked() {
                    act = Some(MenuAct::ManageSessions);
                    ui.close_menu();
                }
                ui.separator();
                if ui.button("Salir").clicked() {
                    act = Some(MenuAct::Quit);
                    ui.close_menu();
                }
            });
            ui.menu_button("Editar", |ui| {
                if ui.button("Intercambiar lados").clicked() {
                    std::mem::swap(&mut self.cfg_l, &mut self.cfg_r);
                    ui.close_menu();
                }
            });
            ui.menu_button("Administrar sitios", |ui| {
                if ui.button("Agregar sitio…").clicked() {
                    act = Some(MenuAct::AddSite);
                    ui.close_menu();
                }
                if ui.button("Administrar sitios…").clicked() {
                    act = Some(MenuAct::Manage);
                    ui.close_menu();
                }
                ui.separator();
                if self.sites.is_empty() {
                    ui.label(RichText::new("(no hay sitios guardados)").weak());
                } else {
                    ui.label(RichText::new("Cargar un sitio en:").weak().size(12.0));
                    for (i, s) in self.sites.iter().enumerate() {
                        ui.menu_button(&s.name, |ui| {
                            if ui.button("El lado izquierdo").clicked() {
                                act = Some(MenuAct::Load(i, true));
                                ui.close_menu();
                            }
                            if ui.button("El lado derecho").clicked() {
                                act = Some(MenuAct::Load(i, false));
                                ui.close_menu();
                            }
                        });
                    }
                }
            });
            ui.menu_button("Administrar base de datos", |ui| {
                if ui.button("Nueva conexión…").clicked() {
                    act = Some(MenuAct::NewDatabaseConnection);
                    ui.close_menu();
                }
                if ui.button("Administrar conexiones…").clicked() {
                    act = Some(MenuAct::ManageDatabases);
                    ui.close_menu();
                }
            });
            ui.menu_button("Ayuda", |ui| {
                if ui.button("Información General").clicked() {
                    act = Some(MenuAct::ShowGeneralInfo);
                    ui.close_menu();
                }
                if ui.button("Revisar actualizaciones…").clicked() {
                    act = Some(MenuAct::CheckUpdates);
                    ui.close_menu();
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if self.dark {
                    "Tema claro"
                } else {
                    "Tema oscuro"
                };
                if ui.button(label).clicked() {
                    self.dark = !self.dark;
                    crate::apply_style(ui.ctx(), self.dark);
                }
            });
        });

        let ctx = ui.ctx().clone();
        match act {
            Some(MenuAct::NewFolder) => {
                self.db_compare_open = false;
                self.db_ui.leave();
                self.cfg_l = SourceCfg::new();
                self.cfg_r = SourceCfg::new();
                self.spec_l = None;
                self.spec_r = None;
                self.entries.clear();
                self.git_l = None;
                self.git_r = None;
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
                self.msg = "Nueva comparación: elige una carpeta a cada lado".into();
            }
            Some(MenuAct::NewFiles) => {
                self.db_compare_open = false;
                self.db_ui.leave();
                self.pick_two_files(&ctx);
            }
            Some(MenuAct::NewDatabase) => {
                self.db_compare_open = true;
                self.msg = "Comparación de bases de datos".into();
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
            Some(MenuAct::Load(i, left)) => {
                self.db_compare_open = false;
                self.db_ui.leave();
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
            None => {}
        }
    }

    // ───────────── Cargar un sitio en un lado ─────────────

    /// Rellena un lado con un sitio guardado y, si no falta la contraseña, lista su contenido.
    pub fn apply_site(&mut self, left: bool, idx: usize, ctx: &egui::Context) {
        self.db_compare_open = false;
        self.db_ui.leave();
        let Some(site) = self.sites.get(idx).cloned() else {
            return;
        };
        let mut p = site.clone();
        p.name = format!("sitio:{}", site.name);
        let cfg = if left {
            &mut self.cfg_l
        } else {
            &mut self.cfg_r
        };
        let note = cfg.apply_profile(&p);
        cfg.site_just_loaded = true; // simplifica el panel al cargar sitio
        cfg.site_name = site.name.clone(); // guarda el nombre para mostrarlo
        let needs_pw = cfg.secret().is_some_and(|s| s.is_empty());
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
        if let Some(s) = self.sites.get_mut(idx) {
            s.last_used = Some(now);
            let _ = profiles::save_sites(&self.sites);
        }
        self.active = 0;
        if let Some(n) = note {
            self.msg = n;
        }
        if needs_pw {
            self.msg = format!(
                "Sitio «{}» cargado: escribe la contraseña y pulsa «Listar»",
                site.name
            );
            return;
        }
        if self.maybe_autocompare(ctx) {
            return;
        }
        self.list_side(left, ctx);
    }

    // ───────────── Agregar y editar ─────────────

    pub fn open_site_editor(&mut self, index: Option<usize>) {
        let mut cfg = SourceCfg::new();
        cfg.kind = SrcKind::Sftp;
        let mut name = String::new();
        if let Some(s) = index.and_then(|i| self.sites.get(i)) {
            let mut p = s.clone();
            p.name = format!("sitio:{}", s.name);
            let _ = cfg.apply_profile(&p); // también rellena la contraseña guardada
            name = s.name.clone();
        }
        self.site_editor = Some(SiteEditor {
            index,
            name,
            cfg,
            error: None,
            show_password: false,
            show_passphrase: false,
        });
    }

    fn save_site_editor(&mut self) {
        let Some(ed) = self.site_editor.as_mut() else {
            return;
        };
        let name = ed.name.trim().to_string();
        if name.is_empty() {
            ed.error = Some("Escribe un nombre para el sitio".into());
            return;
        }
        if ed.cfg.host.trim().is_empty() {
            ed.error = Some("Falta el host".into());
            return;
        }
        if ed.cfg.port.trim().parse::<u16>().is_err() {
            ed.error = Some("El puerto no es válido".into());
            return;
        }
        if self
            .sites
            .iter()
            .enumerate()
            .any(|(i, s)| s.name == name && Some(i) != ed.index)
        {
            ed.error = Some("Ya existe un sitio con ese nombre".into());
            return;
        }

        let key = format!("sitio:{name}");
        let old_name = ed
            .index
            .and_then(|i| self.sites.get(i))
            .map(|s| s.name.clone());
        let mut warnings: Vec<String> = Vec::new();
        let mut p: Profile = ed.cfg.to_profile(&name);
        p.last_used = ed
            .index
            .and_then(|i| self.sites.get(i))
            .and_then(|s| s.last_used.clone());
        let mut remember = ed.cfg.remember_pw && ed.cfg.secret().is_some();
        if remember {
            match ed.cfg.secret() {
                Some(sec) if !sec.is_empty() => {
                    if let Err(e) = profiles::store_secret(&key, sec) {
                        remember = false;
                        warnings.push(format!(
                            "la contraseña no se guardó en {} ({e})",
                            profiles::keyring_backend()
                        ));
                    }
                }
                _ => {
                    // Campo vacío: se conserva la contraseña que ya hubiera (también al renombrar).
                    let existing = profiles::load_secret(&key).ok().flatten().or_else(|| {
                        old_name.as_ref().filter(|o| **o != name).and_then(|o| {
                            profiles::load_secret(&format!("sitio:{o}")).ok().flatten()
                        })
                    });
                    match existing {
                        Some(sec) => {
                            let _ = profiles::store_secret(&key, &sec);
                        }
                        None => {
                            remember = false;
                            warnings.push("escribe la contraseña para poder guardarla".into());
                        }
                    }
                }
            }
        } else {
            let _ = profiles::delete_secret(&key);
        }
        if let Some(o) = &old_name {
            if *o != name {
                let _ = profiles::delete_secret(&format!("sitio:{o}"));
            }
        }
        p.remember_pw = remember;

        match ed.index {
            Some(i) if i < self.sites.len() => self.sites[i] = p,
            _ => self.sites.push(p),
        }
        self.sites.sort_by_key(|s| s.name.to_lowercase());
        self.site_editor = None;
        self.msg = match profiles::save_sites(&self.sites) {
            Ok(()) if warnings.is_empty() => format!("Sitio «{name}» guardado"),
            Ok(()) => format!("Sitio «{name}» guardado. Aviso: {}", warnings.join("; ")),
            Err(e) => format!("No se pudo guardar el sitio: {e}"),
        };
    }

    fn delete_site(&mut self, i: usize) {
        if i >= self.sites.len() {
            return;
        }
        let name = self.sites[i].name.clone();
        let _ = profiles::delete_secret(&format!("sitio:{name}"));
        self.sites.remove(i);
        self.msg = match profiles::save_sites(&self.sites) {
            Ok(()) => format!("Sitio «{name}» borrado"),
            Err(e) => format!("No se pudo actualizar los sitios: {e}"),
        };
    }

    fn open_session_editor(&mut self, index: Option<usize>) {
        let mut name = String::new();
        if let Some(s) = index.and_then(|i| self.sessions.get(i)) {
            name = s.name.clone();
        }
        self.session_editor = Some(SessionEditor {
            index,
            name,
            error: None,
        });
    }

    fn save_session_editor(&mut self) {
        let Some(ed) = self.session_editor.as_mut() else {
            return;
        };
        let name = ed.name.trim().to_string();
        if name.is_empty() {
            ed.error = Some("Escribe un nombre para la sesión".into());
            return;
        }
        if self
            .sessions
            .iter()
            .enumerate()
            .any(|(i, s)| s.name == name && Some(i) != ed.index)
        {
            ed.error = Some("Ya existe una sesión con ese nombre".into());
            return;
        }
        if !Self::is_filled(&self.cfg_l) || !Self::is_filled(&self.cfg_r) {
            ed.error = Some("Completa los dos lados antes de guardar la sesión".into());
            return;
        }

        let mut warnings: Vec<String> = Vec::new();
        let left = Self::persist_side(&self.cfg_l, &name, "izq", "Izquierda", &mut warnings);
        let right = Self::persist_side(&self.cfg_r, &name, "der", "Derecha", &mut warnings);
        let session = Session {
            name: name.clone(),
            left,
            right,
            left_branch: branch_of(&self.cfg_l, &self.spec_l),
            right_branch: branch_of(&self.cfg_r, &self.spec_r),
            only_diff: self.only_diff,
            content_only: self.content_only,
            deep: self.deep,
            meta_check: self.meta_check,
            hide_gitignore_l: self.tree_l.hide_gitignored,
            hide_gitignore_r: self.tree_r.hide_gitignored,
            saved_at: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
        };

        match ed.index {
            Some(i) if i < self.sessions.len() => self.sessions[i] = session,
            _ => self.sessions.push(session),
        }
        self.sessions.sort_by_key(|s| s.name.to_lowercase());
        self.session_editor = None;
        self.msg = match profiles::save_sessions(&self.sessions) {
            Ok(()) if warnings.is_empty() => format!("Sesión «{name}» guardada"),
            Ok(()) => format!("Sesión «{name}» guardada. Aviso: {}", warnings.join("; ")),
            Err(e) => format!("No se pudo guardar la sesión: {e}"),
        };
    }

    fn delete_session_at(&mut self, i: usize) {
        if i >= self.sessions.len() {
            return;
        }
        let name = self.sessions[i].name.clone();
        for tag in ["izq", "der"] {
            let _ = profiles::delete_secret(&format!("sesion:{name}:{tag}"));
        }
        self.sessions.remove(i);
        self.msg = match profiles::save_sessions(&self.sessions) {
            Ok(()) => format!("Sesión «{name}» borrada"),
            Err(e) => format!("No se pudo actualizar las sesiones: {e}"),
        };
    }

    // ───────────── Ventanas ─────────────

    /// Sonda el resultado de la prueba de conexión en segundo plano.
    pub fn poll_site_test(&mut self) {
        let Some(rx) = self.site_test_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(res) => {
                self.site_testing = false;
                self.site_test = Some(res);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.site_test_rx = Some(rx);
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.site_testing = false;
                self.site_test = Some(Err("la prueba de conexión se interrumpió".into()));
            }
        }
    }

    pub fn site_windows(&mut self, ctx: &egui::Context) {
        if !self.site_manager {
            return;
        }
        let dark = ctx.style().visuals.dark_mode;
        let card_bg = if dark {
            Color32::from_rgb(32, 35, 41)
        } else {
            Color32::from_rgb(236, 238, 242)
        };
        let border = ctx.style().visuals.widgets.noninteractive.bg_stroke.color;
        let accent = ctx.style().visuals.selection.bg_fill;

        // Tamaño similar a la ventana de Sincronización.
        let screen = ctx.screen_rect().size();
        let w = (screen.x * 0.50).clamp(620.0, 820.0);
        let h = (screen.y * 0.80).clamp(540.0, screen.y * 0.88);

        let mut open = true;
        let mut act: Option<ManagerAct> = None;
        let mut test_cfg: Option<SourceCfg> = None;
        let mut save = false;
        let mut cancel = false;

        egui::Window::new("Administrar sitios")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .fade_in(false)
            .default_size([w, h])
            .min_width(600.0)
            .min_height(500.0)
            .max_width((screen.x * 0.62).max(640.0))
            .max_height(screen.y * 0.92)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_min_size(vec2((w - 26.0).max(560.0), (h - 56.0).max(440.0)));
                ui.style_mut().animation_time = 0.0;

                // Cabecera.
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Administrar sitios").strong().size(16.0));
                    ui.label(
                        RichText::new(format!(
                            "{} sitios guardados · las contraseñas van a {}",
                            self.sites.len(),
                            profiles::keyring_backend()
                        ))
                        .weak()
                        .size(10.5),
                    );
                });
                ui.separator();

                let body_h = (ui.available_height() - 8.0).max(360.0);
                let bgap = 16.0;
                let lw = ((ui.available_width() - bgap) * 0.38).max(240.0);
                let rw = (ui.available_width() - bgap - lw).max(300.0);

                ui.horizontal_top(|ui| {
                    // ── Columna izquierda: buscador y lista ──
                    ui.allocate_ui_with_layout(vec2(lw, body_h), Layout::top_down(Align::LEFT), |ui| {
                        ui.set_min_height(body_h);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.site_search)
                                .hint_text("Buscar sitio…")
                                .desired_width(f32::INFINITY),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("SITIOS")
                                    .strong()
                                    .size(9.5)
                                    .color(ui.visuals().weak_text_color()),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new("ordenados por nombre").weak().size(9.5));
                            });
                        });

                        let list_h = (ui.available_height() - 128.0).max(120.0);
                        egui::ScrollArea::vertical()
                            .id_salt("sites_list")
                            .auto_shrink([false, false])
                            .max_height(list_h)
                            .show(ui, |ui| {
                                let q = self.site_search.trim().to_lowercase();
                                let mut idxs: Vec<usize> = self
                                    .sites
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, s)| {
                                        q.is_empty()
                                            || s.name.to_lowercase().contains(&q)
                                            || s.host.to_lowercase().contains(&q)
                                            || s.user.to_lowercase().contains(&q)
                                            || s.remote_path.to_lowercase().contains(&q)
                                    })
                                    .map(|(i, _)| i)
                                    .collect();
                                idxs.sort_by_key(|&i| self.sites[i].name.to_lowercase());
                                if idxs.is_empty() {
                                    ui.add_space(8.0);
                                    ui.label(
                                        RichText::new(if self.sites.is_empty() {
                                            "Todavía no hay sitios. Pulsa «Agregar sitio…»."
                                        } else {
                                            "Ningún sitio coincide con la búsqueda."
                                        })
                                        .weak()
                                        .size(11.0),
                                    );
                                }
                                for i in idxs {
                                    let selected = self.site_selected == Some(i);
                                    let (name, kind, host, port, remote, last_used) = {
                                        let s = &self.sites[i];
                                        (
                                            s.name.clone(),
                                            s.kind.clone(),
                                            s.host.clone(),
                                            s.port.clone(),
                                            s.remote_path.clone(),
                                            s.last_used.clone(),
                                        )
                                    };
                                    let proto_col = proto_color(&kind, dark);
                                    let fill = if selected {
                                        accent.gamma_multiply(0.22)
                                    } else {
                                        card_bg
                                    };
                                    let stroke = if selected {
                                        Stroke::new(1.5_f32, accent)
                                    } else {
                                        Stroke::new(1.0_f32, border)
                                    };
                                    let resp = Frame::none()
                                        .fill(fill)
                                        .stroke(stroke)
                                        .rounding(0.0)
                                        .inner_margin(Margin::symmetric(8.0, 6.0))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.painter().circle_filled(
                                                    ui.cursor().left_center() + vec2(4.0, 0.0),
                                                    3.0,
                                                    proto_col,
                                                );
                                                ui.add_space(10.0);
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&name).strong().size(12.0),
                                                    )
                                                    .truncate(),
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        Frame::none()
                                                            .stroke(Stroke::new(1.0_f32, proto_col))
                                                            .rounding(0.0)
                                                            .inner_margin(Margin::symmetric(5.0, 1.0))
                                                            .show(ui, |ui| {
                                                                ui.label(
                                                                    RichText::new(proto_name(&kind))
                                                                        .strong()
                                                                        .size(8.5)
                                                                        .color(proto_col),
                                                                );
                                                            });
                                                    },
                                                );
                                            });
                                            ui.label(
                                                RichText::new(format!(
                                                    "{}:{}",
                                                    if host.is_empty() { "—" } else { &host },
                                                    port
                                                ))
                                                .monospace()
                                                .size(10.0)
                                                .weak(),
                                            );
                                            ui.horizontal(|ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(if remote.is_empty() {
                                                            "/".to_string()
                                                        } else {
                                                            remote.clone()
                                                        })
                                                        .size(10.0)
                                                        .weak(),
                                                    )
                                                    .truncate(),
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        ui.label(
                                                            RichText::new(site_used_label(
                                                                &last_used,
                                                            ))
                                                            .weak()
                                                            .size(9.0),
                                                        );
                                                    },
                                                );
                                            });
                                        })
                                        .response;
                                    if resp.interact(egui::Sense::click()).clicked() {
                                        act = Some(ManagerAct::Edit(i));
                                    }
                                    ui.add_space(4.0);
                                }
                            });

                        ui.separator();
                        let sel = self.site_selected.filter(|i| *i < self.sites.len());
                        ui.label(
                            RichText::new(match sel {
                                Some(i) => format!("Sitio seleccionado: {}", self.sites[i].name),
                                None => "Ningún sitio seleccionado".to_string(),
                            })
                            .weak()
                            .size(10.5),
                        );
                        ui.add_space(4.0);
                        let bw = ((ui.available_width() - 8.0) / 2.0).max(90.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(sel.is_some(), egui::Button::new("Cargar en izquierda").min_size(vec2(bw, 26.0)))
                                .clicked()
                            {
                                if let Some(i) = sel {
                                    act = Some(ManagerAct::Load(i, true));
                                }
                            }
                            if ui
                                .add_enabled(sel.is_some(), egui::Button::new("Cargar en derecha").min_size(vec2(bw, 26.0)))
                                .clicked()
                            {
                                if let Some(i) = sel {
                                    act = Some(ManagerAct::Load(i, false));
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(sel.is_some(), egui::Button::new("Editar sitio…").min_size(vec2(bw, 26.0)))
                                .clicked()
                            {
                                if let Some(i) = sel {
                                    act = Some(ManagerAct::Edit(i));
                                }
                            }
                            let del = egui::Button::new("Borrar sitio…").min_size(vec2(bw, 26.0));
                            let del = if sel.is_some() {
                                del.fill(if dark {
                                    Color32::from_rgb(92, 46, 46)
                                } else {
                                    Color32::from_rgb(246, 224, 224)
                                })
                            } else {
                                del
                            };
                            if ui.add_enabled(sel.is_some(), del).clicked() {
                                if let Some(i) = sel {
                                    act = Some(ManagerAct::Delete(i));
                                }
                            }
                        });
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("+ Agregar sitio…")
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(accent)
                                .min_size(vec2(ui.available_width(), 28.0)),
                            )
                            .clicked()
                        {
                            act = Some(ManagerAct::Add);
                        }
                    });

                    ui.add_space(bgap);

                    // ── Columna derecha: formulario en línea ──
                    ui.allocate_ui_with_layout(vec2(rw, body_h), Layout::top_down(Align::LEFT), |ui| {
                        ui.set_min_height(body_h);
                        let Some(ed) = self.site_editor.as_mut() else {
                            ui.add_space(24.0);
                            ui.vertical_centered(|ui| {
                                ui.label(RichText::new("Selecciona un sitio de la lista").strong().size(12.5));
                                ui.label(
                                    RichText::new("o agrega uno nuevo con «+ Agregar sitio…».")
                                        .weak()
                                        .size(11.0),
                                );
                            });
                            return;
                        };
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(if ed.index.is_some() {
                                    "Editar sitio"
                                } else {
                                    "Agregar sitio"
                                })
                                .strong()
                                .size(14.0),
                            );
                            if !ed.name.trim().is_empty() {
                                Frame::none()
                                    .fill(accent)
                                    .rounding(0.0)
                                    .inner_margin(Margin::symmetric(6.0, 1.0))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(ed.name.trim())
                                                .size(9.5)
                                                .color(Color32::WHITE),
                                        );
                                    });
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new("Los cambios se guardan en sites.json")
                                        .weak()
                                        .size(9.5),
                                );
                            });
                        });
                        ui.add_space(4.0);

                        let prev_kind = ed.cfg.kind;
                        let prev_auth = ed.cfg.auth;
                        egui::Grid::new("site_form")
                            .num_columns(2)
                            .spacing([12.0, 6.0])
                            .show(ui, |ui| {
                                // Nombre | Protocolo
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("Nombre").size(10.5).weak());
                                    ui.add(
                                        egui::TextEdit::singleline(&mut ed.name)
                                            .desired_width(230.0)
                                            .hint_text("Mi servidor"),
                                    );
                                });
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("Protocolo").size(10.5).weak());
                                    ui.horizontal(|ui| {
                                        ui.selectable_value(&mut ed.cfg.kind, SrcKind::Sftp, "SFTP");
                                        ui.selectable_value(&mut ed.cfg.kind, SrcKind::Ftp, "FTP");
                                    });
                                });
                                ui.end_row();
                                // Host | Puerto
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("Host").size(10.5).weak());
                                    ui.add(
                                        egui::TextEdit::singleline(&mut ed.cfg.host)
                                            .desired_width(230.0)
                                            .hint_text("servidor.com"),
                                    );
                                });
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("Puerto").size(10.5).weak());
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::TextEdit::singleline(&mut ed.cfg.port)
                                                .desired_width(60.0),
                                        );
                                        let (txt, col) = if ed.cfg.kind == SrcKind::Sftp {
                                            ("Cifrado", Color32::from_rgb(70, 150, 95))
                                        } else {
                                            ("Sin cifrar", warn_color(dark))
                                        };
                                        ui.label(RichText::new(txt).size(9.5).color(col));
                                    });
                                });
                                ui.end_row();
                                // Usuario | Carpeta remota
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("Usuario").size(10.5).weak());
                                    ui.add(
                                        egui::TextEdit::singleline(&mut ed.cfg.user)
                                            .desired_width(200.0),
                                    );
                                });
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("Carpeta remota").size(10.5).weak());
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::TextEdit::singleline(&mut ed.cfg.remote_path)
                                                .desired_width(220.0)
                                                .hint_text("/srv/proyecto"),
                                        );
                                        ui.label(RichText::new("vacío = inicio").weak().size(9.0));
                                    });
                                });
                                ui.end_row();
                                // Autenticación (SFTP) | (vacío)
                                if ed.cfg.kind == SrcKind::Sftp {
                                    ui.vertical(|ui| {
                                        ui.label(RichText::new("Autenticación").size(10.5).weak());
                                        ui.horizontal(|ui| {
                                            ui.selectable_value(&mut ed.cfg.auth, Auth::Password, "Contraseña");
                                            ui.selectable_value(&mut ed.cfg.auth, Auth::Key, "Clave privada");
                                            ui.selectable_value(&mut ed.cfg.auth, Auth::Agent, "Agente SSH");
                                        });
                                    });
                                    ui.label("");
                                    ui.end_row();
                                }
                                if ed.cfg.kind == SrcKind::Sftp && ed.cfg.auth == Auth::Key {
                                    ui.vertical(|ui| {
                                        ui.label(RichText::new("Clave privada").size(10.5).weak());
                                        ui.horizontal(|ui| {
                                            ui.add(
                                                egui::TextEdit::singleline(&mut ed.cfg.key_path)
                                                    .desired_width(200.0)
                                                    .hint_text("~/.ssh/id_ed25519"),
                                            );
                                            if ui.button("Elegir…").clicked() {
                                                if let Some(p) = rfd::FileDialog::new().pick_file() {
                                                    ed.cfg.key_path = p.display().to_string();
                                                }
                                            }
                                            if !ed.cfg.key_path.trim().is_empty() {
                                                let (txt, col) = if key_file_exists(&ed.cfg.key_path) {
                                                    ("existe", Color32::from_rgb(70, 150, 95))
                                                } else {
                                                    ("no existe", warn_color(dark))
                                                };
                                                ui.label(RichText::new(txt).size(9.5).color(col));
                                            }
                                        });
                                    });
                                    ui.vertical(|ui| {
                                        ui.label(RichText::new("Frase de la clave").size(10.5).weak());
                                        ui.horizontal(|ui| {
                                            ui.add(
                                                egui::TextEdit::singleline(&mut ed.cfg.passphrase)
                                                    .password(!ed.show_passphrase)
                                                    .desired_width(200.0),
                                            );
                                            if ui
                                                .small_button(if ed.show_passphrase {
                                                    "Ocultar"
                                                } else {
                                                    "Ver"
                                                })
                                                .on_hover_text("Mostrar u ocultar la frase de la clave")
                                                .clicked()
                                            {
                                                ed.show_passphrase = !ed.show_passphrase;
                                            }
                                        });
                                    });
                                    ui.end_row();
                                } else if ed.cfg.kind == SrcKind::Ftp || ed.cfg.auth == Auth::Password {
                                    ui.vertical(|ui| {
                                        ui.label(RichText::new("Contraseña").size(10.5).weak());
                                        ui.horizontal(|ui| {
                                            ui.add(
                                                egui::TextEdit::singleline(&mut ed.cfg.password)
                                                    .password(!ed.show_password)
                                                    .desired_width(200.0),
                                            );
                                            if ui
                                                .small_button(if ed.show_password {
                                                    "Ocultar"
                                                } else {
                                                    "Ver"
                                                })
                                                .on_hover_text("Mostrar u ocultar la contraseña")
                                                .clicked()
                                            {
                                                ed.show_password = !ed.show_password;
                                            }
                                        });
                                    });
                                    ui.label("");
                                    ui.end_row();
                                }
                            });
                        if ed.cfg.kind != SrcKind::Ftp && ed.cfg.auth == Auth::Agent {
                            // Sin secreto que guardar.
                        } else {
                            ui.checkbox(
                                &mut ed.cfg.remember_pw,
                                format!(
                                    "Guardar la contraseña en {}",
                                    profiles::keyring_backend()
                                ),
                            )
                            .on_hover_text(
                                "Se guarda cifrada en el almacén de secretos del sistema, nunca en sites.json.",
                            );
                        }
                        // Aviso de seguridad.
                        Frame::none()
                            .fill(card_bg)
                            .stroke(Stroke::new(1.0_f32, border))
                            .rounding(0.0)
                            .inner_margin(Margin::symmetric(8.0, 6.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new(format!(
                                        "La contraseña se guarda cifrada en {}, nunca en sites.json. Si eliges clave privada o agente SSH no hace falta escribir la contraseña.",
                                        profiles::keyring_backend()
                                    ))
                                    .weak()
                                    .size(10.0),
                                );
                            });
                        if ed.cfg.kind == SrcKind::Ftp {
                            ui.label(
                                RichText::new(
                                    "FTP no cifra la conexión (la contraseña viaja en claro). Usa SFTP si el servidor lo permite.",
                                )
                                .size(10.0)
                                .color(warn_color(dark)),
                            );
                        }
                        if let Some(e) = &ed.error {
                            ui.label(RichText::new(e).color(warn_color(dark)).size(11.0));
                        }

                        // Resultado de la prueba de conexión.
                        if let Some(res) = self.site_test.clone() {
                            match res {
                                Ok(desc) => {
                                    Frame::none()
                                        .fill(Color32::from_rgba_unmultiplied(70, 150, 95, 40))
                                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(70, 150, 95)))
                                        .rounding(0.0)
                                        .inner_margin(Margin::symmetric(8.0, 5.0))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(format!("Conexión correcta · {desc}"))
                                                        .size(10.5)
                                                        .color(Color32::from_rgb(90, 180, 120)),
                                                );
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    ui.label(
                                                        RichText::new("probado hace un momento")
                                                            .weak()
                                                            .size(9.0),
                                                    );
                                                });
                                            });
                                        });
                                }
                                Err(e) => {
                                    if let Some((host, port, message)) =
                                        crate::remote::parse_host_key_mismatch(&e)
                                    {
                                        ui.label(
                                            RichText::new(message)
                                                .color(warn_color(dark))
                                                .size(10.5),
                                        );
                                        if ui
                                            .button(format!(
                                                "Actualizar clave de «{host}»"
                                            ))
                                            .clicked()
                                        {
                                            self.site_test = Some(
                                                match crate::remote::forget_host_key(&host, port)
                                                {
                                                    Ok(()) => Err(format!(
                                                        "Clave de «{host}» olvidada. Pulsa «Probar conexión» para guardar la nueva."
                                                    )),
                                                    Err(error) => Err(error),
                                                },
                                            );
                                        }
                                    } else {
                                        ui.label(
                                            RichText::new(format!(
                                                "No se pudo conectar: {e}"
                                            ))
                                            .color(warn_color(dark))
                                            .size(10.5),
                                        );
                                    }
                                }
                            }
                        }

                        // El pie del formulario se ancla abajo.
                        let rest = ui.available_height() - 46.0;
                        if rest > 0.0 {
                            ui.add_space(rest);
                        }
                        ui.horizontal(|ui| {
                            let testing = self.site_testing;
                            let test = ui.add_enabled(
                                !testing,
                                egui::Button::new(if testing { "Probando…" } else { "Probar conexión" }),
                            );
                            if test.clicked() {
                                test_cfg = Some(ed.cfg.clone());
                            }
                            if let Some(last) = ed
                                .index
                                .and_then(|i| self.sites.get(i))
                                .and_then(|s| s.last_used.clone())
                            {
                                ui.label(
                                    RichText::new(format!(
                                        "Última conexión: {}",
                                        site_used_label(&Some(last))
                                    ))
                                    .weak()
                                    .size(9.5),
                                );
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Guardar sitio").strong().color(Color32::WHITE),
                                        )
                                        .fill(accent)
                                        .min_size(vec2(120.0, 26.0)),
                                    )
                                    .clicked()
                                {
                                    save = true;
                                }
                                if ui.button("Cancelar").clicked() {
                                    cancel = true;
                                }
                            });
                        });

                        if ed.cfg.kind != prev_kind {
                            ed.cfg.port = if ed.cfg.kind == SrcKind::Ftp {
                                "21".into()
                            } else {
                                "22".into()
                            };
                            self.site_test = None;
                        }
                        if ed.cfg.auth != prev_auth {
                            self.site_test = None;
                        }
                    });
                });
            });

        if !open {
            self.site_manager = false;
        }
        match act {
            Some(ManagerAct::Add) => {
                self.site_selected = None;
                self.site_test = None;
                self.open_site_editor(None);
            }
            Some(ManagerAct::Edit(i)) => {
                self.site_selected = Some(i);
                self.site_test = None;
                self.open_site_editor(Some(i));
            }
            Some(ManagerAct::Delete(i)) => {
                self.delete_site(i);
                self.site_selected = None;
                self.site_editor = None;
            }
            Some(ManagerAct::Load(i, left)) => {
                self.site_manager = false;
                self.apply_site(left, i, ctx);
            }
            None => {}
        }
        if cancel {
            self.site_editor = None;
            self.site_selected = None;
            self.site_test = None;
        }
        if save {
            self.save_site_editor();
            self.site_selected = None;
        }
        if let Some(cfg) = test_cfg {
            match cfg.to_spec() {
                Ok(spec) => {
                    let (tx, rx) = std::sync::mpsc::channel();
                    self.site_test_rx = Some(rx);
                    self.site_testing = true;
                    self.site_test = None;
                    std::thread::spawn(move || {
                        let res = crate::remote::connect(&spec).map(|_| spec.describe());
                        let _ = tx.send(res);
                    });
                }
                Err(e) => {
                    self.site_testing = false;
                    self.site_test = Some(Err(e));
                }
            }
        }
    }

    // ───────────── Administrador de sesiones ─────────────

    pub fn session_windows(&mut self, ctx: &egui::Context) {
        if !self.session_manager {
            return;
        }
        let dark = ctx.style().visuals.dark_mode;
        let card_bg = if dark {
            Color32::from_rgb(32, 35, 41)
        } else {
            Color32::from_rgb(236, 238, 242)
        };
        let border = ctx.style().visuals.widgets.noninteractive.bg_stroke.color;
        let accent = ctx.style().visuals.selection.bg_fill;

        // Tamaño similar a la ventana de Sincronización.
        let screen = ctx.screen_rect().size();
        let w = (screen.x * 0.50).clamp(620.0, 820.0);
        let h = (screen.y * 0.80).clamp(540.0, screen.y * 0.88);

        let mut open = true;
        let mut act: Option<SessionManagerAct> = None;
        let mut save = false;
        let mut cancel = false;

        egui::Window::new("Administrar sesiones")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .fade_in(false)
            .default_size([w, h])
            .min_width(600.0)
            .min_height(500.0)
            .max_width((screen.x * 0.62).max(640.0))
            .max_height(screen.y * 0.92)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_min_size(vec2((w - 26.0).max(560.0), (h - 56.0).max(440.0)));
                ui.style_mut().animation_time = 0.0;

                // Cabecera.
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Administrar sesiones").strong().size(16.0));
                    ui.label(
                        RichText::new(format!(
                            "{} sesiones guardadas · las contraseñas van a {}",
                            self.sessions.len(),
                            profiles::keyring_backend()
                        ))
                        .weak()
                        .size(10.5),
                    );
                });
                ui.separator();

                let body_h = (ui.available_height() - 8.0).max(360.0);
                let bgap = 16.0;
                let lw = ((ui.available_width() - bgap) * 0.38).max(240.0);
                let rw = (ui.available_width() - bgap - lw).max(300.0);

                ui.horizontal_top(|ui| {
                    // ── Columna izquierda: buscador y lista ──
                    ui.allocate_ui_with_layout(vec2(lw, body_h), Layout::top_down(Align::LEFT), |ui| {
                        ui.set_min_height(body_h);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.session_search)
                                .hint_text("Buscar sesión…")
                                .desired_width(f32::INFINITY),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("SESIONES")
                                    .strong()
                                    .size(9.5)
                                    .color(ui.visuals().weak_text_color()),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new("ordenadas por nombre").weak().size(9.5));
                            });
                        });

                        let list_h = (ui.available_height() - 128.0).max(120.0);
                        egui::ScrollArea::vertical()
                            .id_salt("sessions_list")
                            .auto_shrink([false, false])
                            .max_height(list_h)
                            .show(ui, |ui| {
                                let q = self.session_search.trim().to_lowercase();
                                let mut idxs: Vec<usize> = self
                                    .sessions
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, s)| {
                                        q.is_empty()
                                            || s.name.to_lowercase().contains(&q)
                                            || s.left.path.to_lowercase().contains(&q)
                                            || s.right.path.to_lowercase().contains(&q)
                                    })
                                    .map(|(i, _)| i)
                                    .collect();
                                idxs.sort_by_key(|&i| self.sessions[i].name.to_lowercase());
                                if idxs.is_empty() {
                                    ui.add_space(8.0);
                                    ui.label(
                                        RichText::new(if self.sessions.is_empty() {
                                            "Todavía no hay sesiones. Pulsa «Guardar sesión» desde el menú Archivo."
                                        } else {
                                            "Ninguna sesión coincide con la búsqueda."
                                        })
                                        .weak()
                                        .size(11.0),
                                    );
                                }
                                for i in idxs {
                                    let selected = self.session_selected == Some(i);
                                    let (name, left_path, right_path, saved_at) = {
                                        let s = &self.sessions[i];
                                        (
                                            s.name.clone(),
                                            s.left.path.clone(),
                                            s.right.path.clone(),
                                            s.saved_at.clone(),
                                        )
                                    };
                                    let fill = if selected {
                                        accent.gamma_multiply(0.22)
                                    } else {
                                        card_bg
                                    };
                                    let stroke = if selected {
                                        Stroke::new(1.5_f32, accent)
                                    } else {
                                        Stroke::new(1.0_f32, border)
                                    };
                                    let resp = Frame::none()
                                        .fill(fill)
                                        .stroke(stroke)
                                        .rounding(0.0)
                                        .inner_margin(Margin::symmetric(8.0, 6.0))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&name).strong().size(12.0),
                                                    )
                                                    .truncate(),
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        ui.label(
                                                            RichText::new(&saved_at)
                                                                .monospace()
                                                                .size(9.5)
                                                                .weak(),
                                                        );
                                                    },
                                                );
                                            });
                                            ui.horizontal(|ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(format!("← {}", left_path))
                                                            .size(10.0)
                                                            .weak(),
                                                    )
                                                    .truncate(),
                                                );
                                            });
                                            ui.horizontal(|ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(format!("→ {}", right_path))
                                                            .size(10.0)
                                                            .weak(),
                                                    )
                                                    .truncate(),
                                                );
                                            });
                                        })
                                        .response
                                        .interact(egui::Sense::click());
                                    if resp.clicked() {
                                        self.session_selected = Some(i);
                                    }
                                    if resp.double_clicked() {
                                        act = Some(SessionManagerAct::Load(i));
                                    }
                                    ui.add_space(4.0);
                                }
                            });

                        ui.separator();
                        let sel = self.session_selected.filter(|i| *i < self.sessions.len());
                        ui.label(
                            RichText::new(match sel {
                                Some(i) => format!("Sesión seleccionada: {}", self.sessions[i].name),
                                None => "Ninguna sesión seleccionada".to_string(),
                            })
                            .weak()
                            .size(10.5),
                        );
                        ui.add_space(4.0);
                        // Primera fila: Cargar / Editar nombre
                        let bw = ((ui.available_width() - 8.0) / 2.0).max(90.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(sel.is_some(), egui::Button::new("Cargar sesión").min_size(vec2(bw, 26.0)))
                                .clicked()
                            {
                                if let Some(i) = sel {
                                    act = Some(SessionManagerAct::Load(i));
                                }
                            }
                            if ui
                                .add_enabled(sel.is_some(), egui::Button::new("Editar nombre…").min_size(vec2(bw, 26.0)))
                                .clicked()
                            {
                                if let Some(i) = sel {
                                    act = Some(SessionManagerAct::Edit(i));
                                }
                            }
                        });
                        // Segunda fila: Borrar / Guardar actual
                        ui.horizontal(|ui| {
                            let del = egui::Button::new("Borrar sesión…").min_size(vec2(bw, 26.0));
                            let del = if sel.is_some() {
                                del.fill(if dark {
                                    Color32::from_rgb(92, 46, 46)
                                } else {
                                    Color32::from_rgb(246, 224, 224)
                                })
                            } else {
                                del
                            };
                            if ui.add_enabled(sel.is_some(), del).clicked() {
                                if let Some(i) = sel {
                                    // Pide confirmación guardando el índice pendiente
                                    self.session_delete_confirm = Some(i);
                                }
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("+ Guardar sesión actual…")
                                            .strong()
                                            .color(Color32::WHITE),
                                    )
                                    .fill(accent)
                                    .min_size(vec2(bw, 26.0)),
                                )
                                .clicked()
                            {
                                // Guarda la sesión actual con un nuevo nombre
                                self.session_name.clear();
                                self.save_session();
                                self.session_search.clear();
                            }
                        });
                    });

                    ui.add_space(bgap);

                    // ── Columna derecha: formulario en línea ──
                    ui.allocate_ui_with_layout(vec2(rw, body_h), Layout::top_down(Align::LEFT), |ui| {
                        ui.set_min_height(body_h);
                        let Some(ed) = self.session_editor.as_mut() else {
                            ui.add_space(24.0);
                            ui.vertical_centered(|ui| {
                                ui.label(RichText::new("Selecciona una sesión de la lista").strong().size(12.5));
                                ui.label(
                                    RichText::new("o edita su nombre con «Editar nombre…».")
                                        .weak()
                                        .size(11.0),
                                );
                            });
                            return;
                        };
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(if ed.index.is_some() {
                                    "Editar sesión"
                                } else {
                                    "Nueva sesión"
                                })
                                .strong()
                                .size(14.0),
                            );
                            if !ed.name.trim().is_empty() {
                                Frame::none()
                                    .fill(accent)
                                    .rounding(0.0)
                                    .inner_margin(Margin::symmetric(6.0, 1.0))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(ed.name.trim())
                                                .size(9.5)
                                                .color(Color32::WHITE),
                                        );
                                    });
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new("Los cambios se guardan en sessions.json")
                                        .weak()
                                        .size(9.5),
                                );
                            });
                        });
                        ui.add_space(4.0);

                        // Nombre de la sesión
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Nombre").size(10.5).weak());
                            ui.add(
                                egui::TextEdit::singleline(&mut ed.name)
                                    .desired_width(f32::INFINITY)
                                    .hint_text("Mi proyecto"),
                            );
                        });
                        ui.add_space(8.0);

                        // Detalles de la sesión (solo lectura)
                        if let Some(idx) = ed.index {
                            if let Some(s) = self.sessions.get(idx) {
                                Frame::none()
                                    .fill(card_bg)
                                    .stroke(Stroke::new(1.0_f32, border))
                                    .rounding(0.0)
                                    .inner_margin(Margin::symmetric(8.0, 6.0))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.label(RichText::new("Detalles de la sesión").strong().size(11.0));
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("Izquierda:").weak().size(10.0));
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(format!("{} ({})", s.left.path, s.left.kind))
                                                        .monospace()
                                                        .size(10.0),
                                                )
                                                .truncate(),
                                            );
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("Derecha:").weak().size(10.0));
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(format!("{} ({})", s.right.path, s.right.kind))
                                                        .monospace()
                                                        .size(10.0),
                                                )
                                                .truncate(),
                                            );
                                        });
                                        if let Some(b) = &s.left_branch {
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new("Rama izquierda:").weak().size(10.0));
                                                ui.label(
                                                    RichText::new(b).monospace().size(10.0).color(accent),
                                                );
                                            });
                                        }
                                        if let Some(b) = &s.right_branch {
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new("Rama derecha:").weak().size(10.0));
                                                ui.label(
                                                    RichText::new(b).monospace().size(10.0).color(accent),
                                                );
                                            });
                                        }
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("Guardada:").weak().size(10.0));
                                            ui.label(RichText::new(&s.saved_at).monospace().size(10.0));
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("Opciones:").weak().size(10.0));
                                            let mut opts = Vec::new();
                                            if s.only_diff { opts.push("Solo diferencias"); }
                                            if s.content_only { opts.push("Solo contenido"); }
                                            if s.deep { opts.push("Profundo"); }
                                            if s.meta_check { opts.push("Metadatos"); }
                                            if s.hide_gitignore_l { opts.push("Ignora .gitignore (izq)"); }
                                            if s.hide_gitignore_r { opts.push("Ignora .gitignore (der)"); }
                                            if opts.is_empty() {
                                                opts.push("(ninguna)");
                                            }
                                            ui.label(RichText::new(opts.join(", ")).weak().size(10.0));
                                        });
                                    });
                            }
                        }

                        if let Some(e) = &ed.error {
                            ui.label(RichText::new(e).color(warn_color(dark)).size(11.0));
                        }

                        // El pie del formulario se ancla abajo.
                        let rest = ui.available_height() - 46.0;
                        if rest > 0.0 {
                            ui.add_space(rest);
                        }
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Guardar").strong().color(Color32::WHITE),
                                        )
                                        .fill(accent)
                                        .min_size(vec2(120.0, 26.0)),
                                    )
                                    .clicked()
                                {
                                    save = true;
                                }
                                if ui.button("Cancelar").clicked() {
                                    cancel = true;
                                }
                            });
                        });
                    });
                });
            });

        if !open {
            self.session_manager = false;
        }

        // Diálogo de confirmación de borrado
        if let Some(idx) = self.session_delete_confirm {
            if idx < self.sessions.len() {
                let name = self.sessions[idx].name.clone();
                egui::Window::new("Borrar sesión")
                    .collapsible(false)
                    .resizable(false)
                    .fade_in(false)
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        ui.set_max_width(380.0);
                        ui.label(format!("¿Borrar la sesión «{name}»?"));
                        ui.label(
                            RichText::new("Esta acción no se puede deshacer.")
                                .weak()
                                .size(10.5),
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let del = egui::Button::new(
                                    RichText::new("Borrar").strong().color(Color32::WHITE),
                                )
                                .fill(if dark {
                                    Color32::from_rgb(180, 70, 70)
                                } else {
                                    Color32::from_rgb(200, 50, 50)
                                });
                                if ui.add(del).clicked() {
                                    self.delete_session_at(idx);
                                    self.session_delete_confirm = None;
                                    self.session_selected = None;
                                    self.session_editor = None;
                                }
                                if ui.button("Cancelar").clicked() {
                                    self.session_delete_confirm = None;
                                }
                            });
                        });
                    });
            } else {
                self.session_delete_confirm = None;
            }
        }

        match act {
            Some(SessionManagerAct::Add) => {
                self.session_selected = None;
                self.open_session_editor(None);
            }
            Some(SessionManagerAct::Edit(i)) => {
                self.session_selected = Some(i);
                self.open_session_editor(Some(i));
            }
            Some(SessionManagerAct::Delete(i)) => {
                self.delete_session_at(i);
                self.session_selected = None;
                self.session_editor = None;
            }
            Some(SessionManagerAct::Load(i)) => {
                self.session_manager = false;
                self.load_session(i, ctx);
            }
            None => {}
        }
        if cancel {
            self.session_editor = None;
            self.session_selected = None;
        }
        if save {
            self.save_session_editor();
            self.session_selected = None;
        }
    }
}

/// Acciones del administrador de sesiones.
enum SessionManagerAct {
    Add,
    Edit(usize),
    Delete(usize),
    Load(usize),
}

/// Etiqueta humana del último uso de un sitio.
fn site_used_label(last: &Option<String>) -> String {
    let Some(raw) = last.as_deref() else {
        return "Sin usar todavía".to_string();
    };
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    if raw.starts_with(&today) {
        let hm = raw.split_whitespace().nth(1).unwrap_or("");
        format!("Usado hoy, {hm}")
    } else {
        let date = raw.split_whitespace().next().unwrap_or(raw);
        let short: String = date
            .split('-')
            .rev()
            .take(2)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("/");
        if short.is_empty() {
            format!("Usado el {date}")
        } else {
            format!("Usado el {short}")
        }
    }
}

/// Nombre corto del protocolo guardado.
fn proto_name(kind: &str) -> &'static str {
    match kind {
        "ftp" => "FTP",
        "sftp" => "SFTP",
        _ => "LOCAL",
    }
}

/// Color sobrio por protocolo.
fn proto_color(kind: &str, dark: bool) -> Color32 {
    match kind {
        "ftp" => {
            if dark {
                Color32::from_rgb(206, 160, 90)
            } else {
                Color32::from_rgb(146, 96, 26)
            }
        }
        _ => {
            if dark {
                Color32::from_rgb(130, 160, 205)
            } else {
                Color32::from_rgb(47, 101, 160)
            }
        }
    }
}

/// ¿Existe el archivo de clave privada? (expande `~/`).
fn key_file_exists(p: &str) -> bool {
    let path = if let Some(rest) = p.trim().strip_prefix("~/") {
        match std::env::var_os("HOME") {
            Some(h) => std::path::PathBuf::from(h).join(rest),
            None => std::path::PathBuf::from(p.trim()),
        }
    } else {
        std::path::PathBuf::from(p.trim())
    };
    path.is_file()
}
