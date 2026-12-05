//! Menú principal y administrador de sitios remotos (como el gestor de sitios de FileZilla).
//!
//! Los sitios se guardan en `sites.json` sin contraseña; si el usuario lo pide, la contraseña
//! va al llavero del sistema.

use crate::profiles::{self, Profile};
use crate::remote::Auth;
use crate::{auth_name, describe_profile, warn_color, App, SourceCfg, SrcKind};
use eframe::egui::{self, Align, Align2, Layout, RichText, Ui};

/// Formulario para agregar o editar un sitio.
pub struct SiteEditor {
    /// Índice del sitio que se edita; `None` si es uno nuevo.
    pub index: Option<usize>,
    pub name: String,
    pub cfg: SourceCfg,
    pub error: Option<String>,
}

enum MenuAct {
    New,
    PickFiles,
    Quit,
    AddSite,
    Manage,
    Load(usize, bool),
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
                if ui.button("Nueva comparación").clicked() {
                    act = Some(MenuAct::New);
                    ui.close_menu();
                }
                if ui.button("Comparar archivos…").clicked() {
                    act = Some(MenuAct::PickFiles);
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
            ui.menu_button("Ayuda", |ui| {
                if ui.button("Atajos de teclado").clicked() {
                    self.show_shortcuts = true;
                    ui.close_menu();
                }
                if ui.button("Acerca de Mirror Mirror").clicked() {
                    self.show_about = true;
                    ui.close_menu();
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if self.dark { "Tema claro" } else { "Tema oscuro" };
                if ui.button(label).clicked() {
                    self.dark = !self.dark;
                    crate::apply_style(ui.ctx(), self.dark);
                }
            });
        });

        let ctx = ui.ctx().clone();
        match act {
            Some(MenuAct::New) => {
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
            Some(MenuAct::PickFiles) => self.pick_two_files(&ctx),
            Some(MenuAct::Quit) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Some(MenuAct::AddSite) => self.open_site_editor(None),
            Some(MenuAct::Manage) => self.site_manager = true,
            Some(MenuAct::Load(i, left)) => self.apply_site(left, i, &ctx),
            None => {}
        }
    }

    // ───────────── Cargar un sitio en un lado ─────────────

    /// Rellena un lado con un sitio guardado y, si no falta la contraseña, lista su contenido.
    pub fn apply_site(&mut self, left: bool, idx: usize, ctx: &egui::Context) {
        let Some(site) = self.sites.get(idx).cloned() else {
            return;
        };
        let mut p = site.clone();
        p.name = format!("sitio:{}", site.name);
        let cfg = if left { &mut self.cfg_l } else { &mut self.cfg_r };
        let note = cfg.apply_profile(&p);
        let needs_pw = cfg.secret().is_some_and(|s| s.is_empty());
        self.active = 0;
        if let Some(n) = note {
            self.msg = n;
        }
        if needs_pw {
            self.msg = format!("Sitio «{}» cargado: escribe la contraseña y pulsa «Listar»", site.name);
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
        self.site_editor = Some(SiteEditor { index, name, cfg, error: None });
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
        if self.sites.iter().enumerate().any(|(i, s)| s.name == name && Some(i) != ed.index) {
            ed.error = Some("Ya existe un sitio con ese nombre".into());
            return;
        }

        let key = format!("sitio:{name}");
        let old_name = ed.index.and_then(|i| self.sites.get(i)).map(|s| s.name.clone());
        let mut warnings: Vec<String> = Vec::new();
        let mut p: Profile = ed.cfg.to_profile(&name);
        let mut remember = ed.cfg.remember_pw && ed.cfg.secret().is_some();
        if remember {
            match ed.cfg.secret() {
                Some(sec) if !sec.is_empty() => {
                    if let Err(e) = profiles::store_secret(&key, sec) {
                        remember = false;
                        warnings.push(format!("la contraseña no se guardó en el llavero ({e})"));
                    }
                }
                _ => {
                    // Campo vacío: se conserva la contraseña que ya hubiera (también al renombrar).
                    let existing = profiles::load_secret(&key).ok().flatten().or_else(|| {
                        old_name
                            .as_ref()
                            .filter(|o| **o != name)
                            .and_then(|o| profiles::load_secret(&format!("sitio:{o}")).ok().flatten())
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

    // ───────────── Ventanas ─────────────

    pub fn site_windows(&mut self, ctx: &egui::Context) {
        // Administrador de sitios
        if self.site_manager {
            let mut open = true;
            let mut act: Option<ManagerAct> = None;
            egui::Window::new("Administrar sitios")
                .open(&mut open)
                .collapsible(false)
                .default_width(560.0)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    if self.sites.is_empty() {
                        ui.label(RichText::new("Todavía no hay sitios. Pulsa «Agregar sitio…» para guardar uno.").weak());
                    }
                    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                        for (i, s) in self.sites.iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(&s.name).strong());
                                    ui.label(RichText::new(describe_profile(s, &None)).weak().size(11.5));
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.button("Borrar").clicked() {
                                        act = Some(ManagerAct::Delete(i));
                                    }
                                    if ui.button("Editar").clicked() {
                                        act = Some(ManagerAct::Edit(i));
                                    }
                                    if ui.button("Derecha").on_hover_text("Cargar en el lado derecho").clicked() {
                                        act = Some(ManagerAct::Load(i, false));
                                    }
                                    if ui.button("Izquierda").on_hover_text("Cargar en el lado izquierdo").clicked() {
                                        act = Some(ManagerAct::Load(i, true));
                                    }
                                });
                            });
                            ui.separator();
                        }
                    });
                    if ui.button("Agregar sitio…").clicked() {
                        act = Some(ManagerAct::Add);
                    }
                });
            if !open {
                self.site_manager = false;
            }
            match act {
                Some(ManagerAct::Add) => self.open_site_editor(None),
                Some(ManagerAct::Edit(i)) => self.open_site_editor(Some(i)),
                Some(ManagerAct::Delete(i)) => self.delete_site(i),
                Some(ManagerAct::Load(i, left)) => {
                    self.site_manager = false;
                    self.apply_site(left, i, ctx);
                }
                None => {}
            }
        }

        // Formulario de un sitio
        if let Some(ed) = self.site_editor.as_mut() {
            let title = if ed.index.is_some() { "Editar sitio" } else { "Agregar sitio" };
            let (mut save, mut cancel) = (false, false);
            egui::Window::new(title)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    egui::Grid::new("site_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                        ui.label("Nombre");
                        ui.add(egui::TextEdit::singleline(&mut ed.name).desired_width(280.0).hint_text("Mi servidor"));
                        ui.end_row();

                        ui.label("Protocolo");
                        let prev = ed.cfg.kind;
                        egui::ComboBox::new("site_kind", "")
                            .width(150.0)
                            .selected_text(ed.cfg.kind.name())
                            .show_ui(ui, |ui| {
                                for k in [SrcKind::Sftp, SrcKind::Ftp] {
                                    ui.selectable_value(&mut ed.cfg.kind, k, k.name());
                                }
                            });
                        if ed.cfg.kind != prev {
                            ed.cfg.port = if ed.cfg.kind == SrcKind::Ftp { "21".into() } else { "22".into() };
                        }
                        ui.end_row();

                        ui.label("Host");
                        ui.add(egui::TextEdit::singleline(&mut ed.cfg.host).desired_width(280.0).hint_text("servidor.com"));
                        ui.end_row();

                        ui.label("Puerto");
                        ui.add(egui::TextEdit::singleline(&mut ed.cfg.port).desired_width(70.0));
                        ui.end_row();

                        ui.label("Usuario");
                        ui.add(egui::TextEdit::singleline(&mut ed.cfg.user).desired_width(200.0));
                        ui.end_row();

                        if ed.cfg.kind == SrcKind::Sftp {
                            ui.label("Autenticación");
                            egui::ComboBox::new("site_auth", "")
                                .width(150.0)
                                .selected_text(auth_name(ed.cfg.auth))
                                .show_ui(ui, |ui| {
                                    for a in [Auth::Password, Auth::Key, Auth::Agent] {
                                        ui.selectable_value(&mut ed.cfg.auth, a, auth_name(a));
                                    }
                                });
                            ui.end_row();
                        }
                        if ed.cfg.kind == SrcKind::Ftp || ed.cfg.auth == Auth::Password {
                            ui.label("Contraseña");
                            ui.add(egui::TextEdit::singleline(&mut ed.cfg.password).password(true).desired_width(200.0));
                            ui.end_row();
                        }
                        if ed.cfg.kind == SrcKind::Sftp && ed.cfg.auth == Auth::Key {
                            ui.label("Clave privada");
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(&mut ed.cfg.key_path).desired_width(200.0));
                                if ui.button("Elegir…").clicked() {
                                    if let Some(p) = rfd::FileDialog::new().pick_file() {
                                        ed.cfg.key_path = p.display().to_string();
                                    }
                                }
                            });
                            ui.end_row();
                            ui.label("Frase de la clave");
                            ui.add(egui::TextEdit::singleline(&mut ed.cfg.passphrase).password(true).desired_width(200.0));
                            ui.end_row();
                        }
                        ui.label("Carpeta remota");
                        ui.add(
                            egui::TextEdit::singleline(&mut ed.cfg.remote_path)
                                .desired_width(280.0)
                                .hint_text("/var/www  (vacío = carpeta de inicio)"),
                        );
                        ui.end_row();
                    });
                    if ed.cfg.kind == SrcKind::Ftp || ed.cfg.auth != Auth::Agent {
                        ui.checkbox(&mut ed.cfg.remember_pw, "Guardar la contraseña en el llavero del sistema")
                            .on_hover_text("Se guarda cifrada en el llavero del sistema, nunca en el archivo de sitios.");
                    }
                    if ed.cfg.kind == SrcKind::Ftp {
                        ui.label(
                            RichText::new("FTP no cifra la conexión (la contraseña viaja en claro). Usa SFTP si el servidor lo permite.")
                                .size(11.0)
                                .color(warn_color(ui.visuals().dark_mode)),
                        );
                    }
                    if let Some(e) = &ed.error {
                        ui.label(RichText::new(e).color(warn_color(ui.visuals().dark_mode)));
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.button("Guardar").clicked() {
                            save = true;
                        }
                        if ui.button("Cancelar").clicked() {
                            cancel = true;
                        }
                    });
                });
            if cancel {
                self.site_editor = None;
            } else if save {
                self.save_site_editor();
            }
        }
    }
}
