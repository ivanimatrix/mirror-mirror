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
pub(crate) struct SiteEditor {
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
pub(crate) struct SessionEditor {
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
    Preferences,
    Load(usize, bool),
    // Sesiones
    SaveSession,
    SaveSessionAs,
    ManageSessions,
    ManageConnections,
    // Workspaces
    SaveWorkspace,
    SaveWorkspaceAs,
    OpenWorkspace,
    OpenWorkspaceRecent(usize),
}

enum ManagerAct {
    Add,
    Edit(usize),
    Delete(usize),
    Load(usize, bool),
}
mod helpers;
mod impl_apply;
mod impl_editor;
mod impl_menu;
mod impl_poll;
mod impl_session_window;
mod impl_site_window;
pub(crate) use helpers::*;
