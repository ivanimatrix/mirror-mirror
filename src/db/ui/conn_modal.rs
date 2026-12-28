//! Diálogo de configuración de una conexión a base de datos.
//!
//! El formulario mantiene las credenciales en memoria y las convierte en un
//! [`DbProfile`] serializable. Las contraseñas nunca forman parte del JSON de
//! perfiles: el orquestador las guarda en el llavero del sistema.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui::{self, Align, Layout, RichText};

use crate::db::model::DbEngine;
use crate::db::profile::{DbProfile, SshAuth, SshTunnelProfile};

/// Lado de la comparación al que pertenece una conexión.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub fn label(self) -> &'static str {
        match self {
            Side::Left => crate::i18n::tr("Izquierda"),
            Side::Right => crate::i18n::tr("Derecha"),
        }
    }
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Identificador estable para un perfil nuevo.
fn new_id() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    format!("db-{millis}-{}", NEXT_ID.fetch_add(1, Ordering::Relaxed), millis = millis)
}

/// Formulario editable de una conexión.
///
/// No implementa `Debug` a propósito: contiene secretos en memoria.
#[derive(Clone)]
pub struct ConnectionForm {
    pub profile_id: String,
    pub name: String,
    pub engine: DbEngine,
    pub host: String,
    pub port: String,
    pub user: String,
    pub password: String,
    pub database: String,
    pub path: String,
    pub ssl_mode: String,
    pub charset: String,
    pub connect_timeout_secs: u64,
    pub ssh_enabled: bool,
    pub ssh_host: String,
    pub ssh_port: String,
    pub ssh_user: String,
    pub ssh_auth: SshAuth,
    pub ssh_key_path: String,
    pub ssh_db_host: String,
    pub ssh_db_port: String,
    pub ssh_password: String,
    pub ssh_passphrase: String,
    pub show_password: bool,
    pub remember: bool,
}

impl Default for ConnectionForm {
    fn default() -> Self {
        Self {
            profile_id: String::new(),
            name: String::new(),
            engine: DbEngine::Postgres,
            host: "localhost".to_string(),
            port: "5432".to_string(),
            user: String::new(),
            password: String::new(),
            database: String::new(),
            path: String::new(),
            ssl_mode: "prefer".to_string(),
            charset: String::new(),
            connect_timeout_secs: 10,
            ssh_enabled: false,
            ssh_host: String::new(),
            ssh_port: "22".to_string(),
            ssh_user: String::new(),
            ssh_auth: SshAuth::Password,
            ssh_key_path: String::new(),
            ssh_db_host: String::new(),
            ssh_db_port: String::new(),
            ssh_password: String::new(),
            ssh_passphrase: String::new(),
            show_password: false,
            remember: true,
        }
    }
}

impl ConnectionForm {
    /// Rellena el formulario con un perfil guardado.
    pub fn from_profile(profile: &DbProfile) -> Self {
        let mut form = Self {
            profile_id: profile.id.clone(),
            name: profile.name.clone(),
            engine: profile.engine,
            host: profile.host.clone(),
            port: profile.port.to_string(),
            user: profile.user.clone(),
            password: profile.password.clone().unwrap_or_default(),
            database: profile.database.clone(),
            path: profile.path.clone().unwrap_or_default(),
            ssl_mode: profile
                .ssl_mode
                .clone()
                .unwrap_or_else(|| "prefer".to_string()),
            charset: profile.params.get("charset").cloned().unwrap_or_default(),
            connect_timeout_secs: profile.connect_timeout_secs,
            ssh_enabled: profile.ssh_tunnel.is_some(),
            ssh_host: String::new(),
            ssh_port: "22".to_string(),
            ssh_user: String::new(),
            ssh_auth: SshAuth::Password,
            ssh_key_path: String::new(),
            ssh_db_host: String::new(),
            ssh_db_port: String::new(),
            ssh_password: profile.ssh_password.clone().unwrap_or_default(),
            ssh_passphrase: profile.ssh_passphrase.clone().unwrap_or_default(),
            show_password: false,
            remember: true,
        };
        if let Some(ssh) = profile.ssh_tunnel.as_ref() {
            form.ssh_host = ssh.host.clone();
            form.ssh_port = ssh.port.to_string();
            form.ssh_user = ssh.user.clone();
            form.ssh_auth = ssh.auth;
            form.ssh_key_path = ssh.key_path.clone().unwrap_or_default();
            form.ssh_db_host = ssh.db_host.clone();
            form.ssh_db_port = if ssh.db_port == 0 {
                String::new()
            } else {
                ssh.db_port.to_string()
            };
        }
        form
    }

    /// Nombre razonable cuando el usuario no escribe uno.
    fn default_name(&self) -> String {
        if self.engine == DbEngine::Sqlite {
            return std::path::Path::new(&self.path)
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_string)
                .unwrap_or_else(|| "SQLite".to_string());
        }
        if !self.database.trim().is_empty() {
            return self.database.trim().to_string();
        }
        if !self.host.trim().is_empty() {
            return self.host.trim().to_string();
        }
        self.engine.name().to_string()
    }

    /// `true` si los campos imprescindibles están presentes (sin validar el
    /// formato del puerto, que se comprueba al conectar).
    pub fn is_ready(&self) -> bool {
        if self.engine == DbEngine::Sqlite {
            !self.path.trim().is_empty()
        } else {
            !self.host.trim().is_empty()
                && !self.port.trim().is_empty()
                && !self.database.trim().is_empty()
        }
    }

    /// Texto corto para la cabecera del panel.
    pub fn summary(&self) -> String {
        match self.engine {
            DbEngine::Sqlite => {
                if self.path.trim().is_empty() {
                    crate::i18n::tr("SQLite - sin archivo").to_string()
                } else {
                    crate::trf!("SQLite - {}", _0 = self.path.trim())
                }
            }
            DbEngine::Postgres | DbEngine::MySql => {
                let user = if self.user.trim().is_empty() {
                    crate::i18n::tr("(sin usuario)")
                } else {
                    self.user.trim()
                };
                format!("{} - {}@{}:{}/{}", self.engine.name(), user, self.host.trim(), self.port.trim(), self.database.trim())
            }
        }
    }

    /// Ajusta los valores por defecto al cambiar de motor.
    pub fn apply_engine_defaults(&mut self) {
        match self.engine {
            DbEngine::Sqlite => {
                self.port.clear();
                self.ssl_mode.clear();
            }
            DbEngine::Postgres => {
                if matches!(self.port.trim(), "" | "0" | "3306") {
                    self.port = "5432".to_string();
                }
                if self.ssl_mode.trim().is_empty() {
                    self.ssl_mode = "prefer".to_string();
                }
            }
            DbEngine::MySql => {
                if matches!(self.port.trim(), "" | "0" | "5432") {
                    self.port = "3306".to_string();
                }
                if self.ssl_mode.trim().is_empty() {
                    self.ssl_mode = "prefer".to_string();
                }
            }
        }
    }

    /// Convierte el formulario en un perfil listo para conectar.
    ///
    /// Los secretos se conservan en memoria; el llamador decide si los guarda
    /// en el llavero.
    pub fn to_profile(&self) -> Result<DbProfile, String> {
        let id = if self.profile_id.trim().is_empty() {
            new_id()
        } else {
            self.profile_id.trim().to_string()
        };
        let name = if self.name.trim().is_empty() {
            self.default_name()
        } else {
            self.name.trim().to_string()
        };
        let mut profile = DbProfile::new(id, name, self.engine);

        match self.engine {
            DbEngine::Sqlite => {
                if self.path.trim().is_empty() {
                    return Err(crate::i18n::tr("Indica el archivo de la base SQLite.").to_string());
                }
                profile.path = Some(self.path.trim().to_string());
                profile.host.clear();
                profile.port = 0;
            }
            DbEngine::Postgres | DbEngine::MySql => {
                if self.host.trim().is_empty() {
                    return Err(crate::i18n::tr("Indica el host de la base de datos.").to_string());
                }
                let port = self
                    .port
                    .trim()
                    .parse::<u16>()
                    .map_err(|_| crate::i18n::tr("El puerto no es un número válido.").to_string())?;
                if port == 0 {
                    return Err(crate::i18n::tr("El puerto debe ser mayor que cero.").to_string());
                }
                if self.database.trim().is_empty() {
                    return Err(crate::i18n::tr("Indica el nombre de la base de datos.").to_string());
                }
                profile.host = self.host.trim().to_string();
                profile.port = port;
                profile.user = self.user.trim().to_string();
                profile.database = self.database.trim().to_string();
                profile.ssl_mode = if self.ssl_mode.trim().is_empty() {
                    None
                } else {
                    Some(self.ssl_mode.trim().to_string())
                };
                if !self.charset.trim().is_empty() {
                    profile
                        .params
                        .insert("charset".to_string(), self.charset.trim().to_string());
                }
            }
        }

        profile.connect_timeout_secs = self.connect_timeout_secs.clamp(1, 300);
        if !self.password.is_empty() {
            profile.password = Some(self.password.clone());
        }

        if self.ssh_enabled && self.engine != DbEngine::Sqlite {
            if self.ssh_host.trim().is_empty() {
                return Err(crate::i18n::tr("Indica el host del servidor SSH.").to_string());
            }
            if self.ssh_user.trim().is_empty() {
                return Err(crate::i18n::tr("Indica el usuario SSH.").to_string());
            }
            let ssh_port = self
                .ssh_port
                .trim()
                .parse::<u16>()
                .map_err(|_| crate::i18n::tr("El puerto SSH no es un número válido.").to_string())?;
            if ssh_port == 0 {
                return Err(crate::i18n::tr("El puerto SSH debe ser mayor que cero.").to_string());
            }
            if self.ssh_auth == SshAuth::Key && self.ssh_key_path.trim().is_empty() {
                return Err(crate::i18n::tr("Indica la clave privada del túnel SSH.").to_string());
            }
            let mut ssh = SshTunnelProfile::new(self.ssh_host.trim(), self.ssh_user.trim());
            ssh.port = ssh_port;
            ssh.auth = self.ssh_auth;
            if self.ssh_auth == SshAuth::Key {
                ssh.key_path = Some(self.ssh_key_path.trim().to_string());
            }
            ssh.db_host = if self.ssh_db_host.trim().is_empty() {
                self.host.trim().to_string()
            } else {
                self.ssh_db_host.trim().to_string()
            };
            ssh.db_port = if self.ssh_db_port.trim().is_empty() {
                profile.port
            } else {
                let port = self
                    .ssh_db_port
                    .trim()
                    .parse::<u16>()
                    .map_err(|_| crate::i18n::tr("El puerto interno de la base no es válido.").to_string())?;
                if port == 0 {
                    return Err(crate::i18n::tr("El puerto interno de la base debe ser mayor que cero.").to_string());
                }
                port
            };
            profile.ssh_tunnel = Some(ssh);
            if !self.ssh_password.is_empty() {
                profile.ssh_password = Some(self.ssh_password.clone());
            }
            if !self.ssh_passphrase.is_empty() {
                profile.ssh_passphrase = Some(self.ssh_passphrase.clone());
            }
        }

        Ok(profile)
    }
}

/// Acción elegida en el diálogo de conexión.
pub enum ConnAction {
    None,
    Cancel,
    Test(DbProfile),
    Save(DbProfile, bool),
    Accept(DbProfile, bool),
}

/// Contexto desde el que se abre el diálogo de conexión.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnTarget {
    Side(Side),
    Manager,
}

/// Ventana modal de configuración de una conexión.
pub struct ConnModal {
    pub target: ConnTarget,
    pub form: ConnectionForm,
    pub testing: bool,
    pub test_result: Option<Result<String, String>>,
    error: Option<String>,
}

impl ConnModal {
    pub fn new(side: Side, form: ConnectionForm) -> Self {
        Self {
            target: ConnTarget::Side(side),
            form,
            testing: false,
            test_result: None,
            error: None,
        }
    }

    pub fn manager(form: ConnectionForm) -> Self {
        Self {
            target: ConnTarget::Manager,
            form,
            testing: false,
            test_result: None,
            error: None,
        }
    }

    fn title(&self) -> String {
        match self.target {
            ConnTarget::Side(side) => crate::trf!("Conexión - {}", _0 = side.label()),
            ConnTarget::Manager => crate::i18n::tr("Conexión - Administrador").to_string(),
        }
    }

    /// Muestra el diálogo y devuelve la acción del usuario.
    pub fn show(&mut self, ctx: &egui::Context) -> ConnAction {
        let mut open = true;
        let mut action = ConnAction::None;
        let title = self.title();
        let palette = crate::ui::palette_for(ctx);
        crate::ui::show_ide_modal(
            ctx,
            &palette,
            "db-conn-modal",
            &title,
            egui::vec2(620.0, 620.0),
            &mut open,
            |ui| {
                egui::ScrollArea::vertical()
                    .max_height(620.0)
                    .show(ui, |ui| {
                        self.form_fields(ui);
                        ui.add_space(8.0);
                        if self.testing {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(crate::i18n::tr("Probando la conexión…"));
                            });
                        }
                        if let Some(result) = &self.test_result {
                            match result {
                                Ok(text) => {
                                    ui.colored_label(
                                        egui::Color32::from_rgb(70, 190, 120),
                                        crate::trf!("Conexión correcta. {text}", text = text),
                                    );
                                }
                                Err(error) => {
                                    ui.colored_label(
                                        ui.visuals().error_fg_color,
                                        crate::trf!("No se pudo conectar: {error}", error = error),
                                    );
                                }
                            }
                        }
                        if let Some(error) = &self.error {
                            ui.colored_label(ui.visuals().error_fg_color, error);
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    !self.testing && self.form.is_ready(),
                                    egui::Button::new(crate::i18n::tr("Probar conexión")),
                                )
                                .clicked()
                            {
                                action = self.action_for(ConnActionKind::Test);
                            }
                            if ui
                                .add_enabled(
                                    !self.testing && self.form.is_ready(),
                                    egui::Button::new(crate::i18n::tr("Guardar perfil")),
                                )
                                .clicked()
                            {
                                action = self.action_for(ConnActionKind::Save);
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.button(crate::i18n::tr("Cancelar")).clicked() {
                                    action = ConnAction::Cancel;
                                }
                                if ui
                                    .add_enabled(
                                        !self.testing && self.form.is_ready(),
                                        egui::Button::new(crate::i18n::tr("Aceptar")),
                                    )
                                    .clicked()
                                {
                                    action = self.action_for(ConnActionKind::Accept);
                                }
                            });
                        });
                    });
            },
        );

        if !open || ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            return ConnAction::Cancel;
        }
        action
    }

    fn action_for(&mut self, kind: ConnActionKind) -> ConnAction {
        match self.form.to_profile() {
            Ok(profile) => {
                self.error = None;
                match kind {
                    ConnActionKind::Test => ConnAction::Test(profile),
                    ConnActionKind::Save => ConnAction::Save(profile, self.form.remember),
                    ConnActionKind::Accept => ConnAction::Accept(profile, self.form.remember),
                }
            }
            Err(error) => {
                self.error = Some(error);
                ConnAction::None
            }
        }
    }

    fn form_fields(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("db-conn-form")
            .num_columns(2)
            .spacing([10.0, 6.0])
            .show(ui, |ui| {
                ui.label(crate::i18n::tr("Nombre"));
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.form.name)
                            .desired_width(240.0)
                            .hint_text(crate::i18n::tr("Producción, réplica…")),
                    );
                    ui.checkbox(&mut self.form.remember, crate::i18n::tr("Recordar perfil y contraseña"))
                        .on_hover_text(
                            crate::i18n::tr("Guarda el perfil sin secretos y las contraseñas en el llavero del sistema."),
                        );
                });
                ui.end_row();

                ui.label(crate::i18n::tr("Motor"));
                egui::ComboBox::from_id_salt("db-engine")
                    .selected_text(self.form.engine.name())
                    .show_ui(ui, |ui| {
                        for engine in [DbEngine::Postgres, DbEngine::MySql, DbEngine::Sqlite] {
                            if ui
                                .selectable_value(&mut self.form.engine, engine, engine.name())
                                .clicked()
                            {
                                self.form.apply_engine_defaults();
                            }
                        }
                    });
                ui.end_row();

                if self.form.engine == DbEngine::Sqlite {
                    ui.label(crate::i18n::tr("Archivo"));
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.form.path)
                                .desired_width(360.0)
                                .hint_text("/ruta/a/base.sqlite"),
                        );
                        if ui.button(crate::i18n::tr("Examinar…")).clicked() {
                            if let Some(path) = rfd::FileDialog::new()
                                .add_filter("SQLite", &["db", "sqlite", "sqlite3"])
                                .pick_file()
                            {
                                self.form.path = path.display().to_string();
                                if self.form.name.trim().is_empty() {
                                    self.form.name = self.form.default_name();
                                }
                            }
                        }
                    });
                    ui.end_row();
                } else {
                    ui.label(crate::i18n::tr("Host"));
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.form.host)
                                .desired_width(240.0)
                                .hint_text("localhost"),
                        );
                        ui.label(crate::i18n::tr("Puerto"));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.form.port)
                                .desired_width(72.0)
                                .char_limit(5),
                        );
                    });
                    ui.end_row();

                    ui.label(crate::i18n::tr("Usuario"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.form.user)
                            .desired_width(240.0)
                            .hint_text(crate::i18n::tr("usuario")),
                    );
                    ui.end_row();

                    ui.label(crate::i18n::tr("Contraseña"));
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.form.password)
                                .desired_width(240.0)
                                .password(!self.form.show_password)
                                .hint_text(crate::i18n::tr("(se usará la guardada en el llavero)")),
                        );
                        ui.checkbox(&mut self.form.show_password, crate::i18n::tr("Mostrar"));
                    });
                    ui.end_row();

                    ui.label(crate::i18n::tr("Base de datos"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.form.database)
                            .desired_width(240.0)
                            .hint_text("base_de_datos"),
                    );
                    ui.end_row();

                    ui.label(crate::i18n::tr("SSL/TLS"));
                    egui::ComboBox::from_id_salt("db-ssl")
                        .selected_text(if self.form.ssl_mode.is_empty() {
                            crate::i18n::tr("(predeterminado)")
                        } else {
                            self.form.ssl_mode.as_str()
                        })
                        .show_ui(ui, |ui| {
                            for mode in [
                                "", "disable", "prefer", "require", "verify-ca", "verify-full",
                            ] {
                                let label = if mode.is_empty() {
                                    crate::i18n::tr("(predeterminado)")
                                } else {
                                    mode
                                };
                                ui.selectable_value(&mut self.form.ssl_mode, mode.to_string(), label);
                            }
                        });
                    ui.end_row();

                    if self.form.engine == DbEngine::MySql {
                        ui.label(crate::i18n::tr("Charset"));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.form.charset)
                                .desired_width(160.0)
                                .hint_text("utf8mb4"),
                        );
                        ui.end_row();
                    }
                }

                ui.label(crate::i18n::tr("Tiempo máximo"));
                ui.horizontal(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut self.form.connect_timeout_secs)
                            .range(1..=300)
                            .suffix(crate::i18n::tr(" s")),
                    );
                    ui.label(RichText::new(crate::i18n::tr("de conexión (1–300 s)")).weak());
                });
                ui.end_row();
            });

        if self.form.engine != DbEngine::Sqlite {
            ui.add_space(6.0);
            ui.checkbox(&mut self.form.ssh_enabled, crate::i18n::tr("Usar túnel SSH"))
                .on_hover_text(
                    crate::i18n::tr("El tráfico de la base de datos viaja por un reenvío local a través de SSH."),
                );
        }
        if self.form.ssh_enabled && self.form.engine != DbEngine::Sqlite {
            ui.indent("db-ssh-fields", |ui| {
                egui::Grid::new("db-ssh-form")
                    .num_columns(2)
                    .spacing([10.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(crate::i18n::tr("Host SSH"));
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.form.ssh_host)
                                    .desired_width(240.0)
                                    .hint_text("servidor.ejemplo.com"),
                            );
                            ui.label(crate::i18n::tr("Puerto"));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.form.ssh_port)
                                    .desired_width(72.0)
                                    .char_limit(5),
                            );
                        });
                        ui.end_row();

                        ui.label(crate::i18n::tr("Usuario SSH"));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.form.ssh_user)
                                .desired_width(240.0)
                                .hint_text(crate::i18n::tr("usuario")),
                        );
                        ui.end_row();

                        ui.label(crate::i18n::tr("Host interno"));
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.form.ssh_db_host)
                                    .desired_width(240.0)
                                    .hint_text(crate::i18n::tr("(el mismo host si se deja vacío)")),
                            );
                            ui.label(crate::i18n::tr("Puerto"));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.form.ssh_db_port)
                                    .desired_width(72.0)
                                    .char_limit(5)
                                    .hint_text(crate::i18n::tr("mismo")),
                            );
                        });
                        ui.end_row();

                        ui.label(crate::i18n::tr("Autenticación"));
                        egui::ComboBox::from_id_salt("db-ssh-auth")
                            .selected_text(match self.form.ssh_auth {
                                SshAuth::Password => crate::i18n::tr("Contraseña"),
                                SshAuth::Key => crate::i18n::tr("Clave privada"),
                                SshAuth::Agent => crate::i18n::tr("Agente SSH"),
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut self.form.ssh_auth,
                                    SshAuth::Password,
                                    crate::i18n::tr("Contraseña"),
                                );
                                ui.selectable_value(
                                    &mut self.form.ssh_auth,
                                    SshAuth::Key,
                                    crate::i18n::tr("Clave privada"),
                                );
                                ui.selectable_value(
                                    &mut self.form.ssh_auth,
                                    SshAuth::Agent,
                                    crate::i18n::tr("Agente SSH"),
                                );
                            });
                        ui.end_row();

                        match self.form.ssh_auth {
                            SshAuth::Password => {
                                ui.label(crate::i18n::tr("Contraseña SSH"));
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.form.ssh_password)
                                        .desired_width(240.0)
                                        .password(!self.form.show_password)
                                        .hint_text(crate::i18n::tr("(guardada en el llavero)")),
                                );
                                ui.end_row();
                            }
                            SshAuth::Key => {
                                ui.label(crate::i18n::tr("Clave privada"));
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.form.ssh_key_path)
                                            .desired_width(300.0)
                                            .hint_text("~/.ssh/id_ed25519"),
                                    );
                                    if ui.button(crate::i18n::tr("Examinar…")).clicked() {
                                        if let Some(path) = rfd::FileDialog::new().pick_file() {
                                            self.form.ssh_key_path = path.display().to_string();
                                        }
                                    }
                                });
                                ui.end_row();

                                ui.label(crate::i18n::tr("Frase de paso"));
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.form.ssh_passphrase)
                                        .desired_width(240.0)
                                        .password(!self.form.show_password)
                                        .hint_text(crate::i18n::tr("(opcional)")),
                                );
                                ui.end_row();
                            }
                            SshAuth::Agent => {
                                ui.label(crate::i18n::tr("Agente SSH"));
                                ui.label(RichText::new(crate::i18n::tr("Se usará el agente del sistema.")).weak());
                                ui.end_row();
                            }
                        }
                    });
            });
        }
    }
}

#[derive(Clone, Copy)]
enum ConnActionKind {
    Test,
    Save,
    Accept,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formulario_de_postgres_a_perfil_y_vuelta() {
        let form = ConnectionForm {
            name: "Ventas".to_string(),
            host: "db.example.com".to_string(),
            port: "5433".to_string(),
            user: "app".to_string(),
            password: "secreto".to_string(),
            database: "ventas".to_string(),
            ..ConnectionForm::default()
        };

        let profile = form.to_profile().expect("perfil válido");
        assert_eq!(profile.engine, DbEngine::Postgres);
        assert_eq!(profile.host, "db.example.com");
        assert_eq!(profile.port, 5433);
        assert_eq!(profile.database, "ventas");
        assert_eq!(profile.password.as_deref(), Some("secreto"));

        let roundtrip = ConnectionForm::from_profile(&profile);
        assert_eq!(roundtrip.profile_id, profile.id);
        assert_eq!(roundtrip.name, "Ventas");
        assert_eq!(roundtrip.port, "5433");
        assert_eq!(roundtrip.password, "secreto");
    }

    #[test]
    fn sqlite_exige_archivo_y_limpia_host() {
        let form = ConnectionForm {
            engine: DbEngine::Sqlite,
            ..ConnectionForm::default()
        };
        assert!(form.to_profile().is_err());

        let form = ConnectionForm {
            engine: DbEngine::Sqlite,
            path: "/tmp/demo.sqlite".to_string(),
            host: "ignorado".to_string(),
            port: "9999".to_string(),
            ..ConnectionForm::default()
        };
        let profile = form.to_profile().expect("perfil SQLite");
        assert_eq!(profile.engine, DbEngine::Sqlite);
        assert_eq!(profile.port, 0);
        assert!(profile.host.is_empty());
        assert_eq!(profile.path.as_deref(), Some("/tmp/demo.sqlite"));
    }

    #[test]
    fn tunel_ssh_valida_clave_y_host() {
        let form = ConnectionForm {
            host: "db.internal".to_string(),
            database: "app".to_string(),
            ssh_enabled: true,
            ..ConnectionForm::default()
        };
        assert!(form.to_profile().is_err());

        let form = ConnectionForm {
            ssh_host: "jump.example.com".to_string(),
            ssh_user: "deploy".to_string(),
            ssh_auth: SshAuth::Key,
            ..form
        };
        assert!(form.to_profile().is_err());

        let form = ConnectionForm {
            ssh_key_path: "/home/app/.ssh/id_ed25519".to_string(),
            ..form
        };
        let profile = form.to_profile().expect("perfil con túnel");
        let ssh = profile.ssh_tunnel.expect("túnel presente");
        assert_eq!(ssh.host, "jump.example.com");
        assert_eq!(ssh.user, "deploy");
        assert_eq!(ssh.auth, SshAuth::Key);
        assert_eq!(ssh.db_host, "db.internal");
    }

    #[test]
    fn puerto_invalido_se_rechaza() {
        let form = ConnectionForm {
            host: "localhost".to_string(),
            database: "demo".to_string(),
            port: "no-es-un-puerto".to_string(),
            ..ConnectionForm::default()
        };
        assert!(form.to_profile().is_err());
        let form = ConnectionForm {
            port: "0".to_string(),
            ..form
        };
        assert!(form.to_profile().is_err());
    }
}
