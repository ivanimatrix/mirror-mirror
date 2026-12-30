//! Workspaces: auditorías completas guardadas en un archivo `.mmws`.
//!
//! Un workspace describe las pestañas abiertas (comparación de carpetas,
//! comparaciones de archivos y la comparación de bases de datos), sus orígenes
//! mediante [`ConnectionProfile`] (nunca con secretos) y las opciones activas.
//! El formato principal es JSON legible; al abrir también se acepta TOML.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use crate::vault::ConnectionProfile;

/// Extensión de los archivos de workspace.
pub const WORKSPACE_EXTENSION: &str = "mmws";

fn format_version() -> u32 {
    1
}

fn default_true() -> bool {
    true
}

fn default_context() -> usize {
    3
}

/// Un lado de una comparación: perfil de conexión y ruta relativa opcional.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceEndpoint {
    /// Perfil unificado de la conexión (local, SFTP, FTP, git o base de datos).
    pub connection: ConnectionProfile,
    /// Ruta del archivo dentro del origen; vacía para carpetas completas.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// El archivo existía en ese lado cuando se guardó el workspace.
    #[serde(default = "default_true")]
    pub exists: bool,
}

impl WorkspaceEndpoint {
    pub fn new(connection: ConnectionProfile) -> Self {
        Self {
            connection,
            path: String::new(),
            exists: true,
        }
    }

    pub fn file(connection: ConnectionProfile, path: impl Into<String>, exists: bool) -> Self {
        Self {
            connection,
            path: path.into(),
            exists,
        }
    }
}

/// Comparación de carpetas (la pestaña base).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderWorkspace {
    pub left: WorkspaceEndpoint,
    pub right: WorkspaceEndpoint,
}

/// Pestaña de comparación de dos archivos.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileWorkspace {
    pub left: WorkspaceEndpoint,
    pub right: WorkspaceEndpoint,
}

/// Un lado configurado del comparador de bases de datos.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseSide {
    /// Perfil de base de datos (su `id` estable vive dentro del perfil).
    pub connection: ConnectionProfile,
    /// Esquema seleccionado, si se conocía al guardar.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub schema: String,
}

/// Filtro guardado de un lado.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseFilter {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub column: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub operator: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
}

/// Reglas guardadas por tabla.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseTableRule {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub manual_key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub blob_mode: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub keyless_mode: String,
    #[serde(default)]
    pub trim_trailing_spaces: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded_columns: Vec<String>,
    #[serde(default)]
    pub filter_left: DatabaseFilter,
    #[serde(default)]
    pub filter_right: DatabaseFilter,
    #[serde(default)]
    pub custom_queries_enabled: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub left_query: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub right_query: String,
}

/// Resumen de una comparación reciente (nunca incluye filas).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseRecent {
    pub table: String,
    pub at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mode: String,
    #[serde(default)]
    pub identical_rows: u64,
    #[serde(default)]
    pub left_only: u64,
    #[serde(default)]
    pub right_only: u64,
    #[serde(default)]
    pub modified: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum_equal: Option<bool>,
}

/// Estado de sesión del comparador de bases de datos.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseSession {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub direction: String,
    #[serde(default)]
    pub table_rules: std::collections::BTreeMap<String, DatabaseTableRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent: Vec<DatabaseRecent>,
}

/// Comparador de bases de datos configurado.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseWorkspace {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<DatabaseSide>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<DatabaseSide>,
    #[serde(default)]
    pub session: DatabaseSession,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExclusionKind {
    Literal,
    Regex,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffExclusion {
    pub pattern: String,
    pub kind: ExclusionKind,
}

/// Opciones y filtros activos que afectan a las vistas.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewOptions {
    #[serde(default)]
    pub only_diff: bool,
    #[serde(default)]
    pub content_only: bool,
    #[serde(default)]
    pub deep: bool,
    #[serde(default = "default_true")]
    pub meta_check: bool,
    /// Textos literales (uno por línea) cuya única diferencia se oculta al comparar contenido, por panel.
    #[serde(default)]
    pub text_exclusions_l: String,
    #[serde(default)]
    pub text_exclusions_r: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diff_exclusions_l: Vec<DiffExclusion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diff_exclusions_r: Vec<DiffExclusion>,
    /// Rutas relativas excluidas manualmente de la comparación de carpetas.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded_paths: Vec<PathBuf>,
    #[serde(default)]
    pub hide_gitignore_l: bool,
    #[serde(default)]
    pub hide_gitignore_r: bool,
    #[serde(default)]
    pub tree_only_diff: bool,
    #[serde(default)]
    pub tree_filter: String,
    #[serde(default = "default_true")]
    pub diff_show_all: bool,
    #[serde(default = "default_context")]
    pub diff_context: usize,
    #[serde(default = "default_true")]
    pub diff_highlight: bool,
    #[serde(default)]
    pub diff_wrap: bool,
    #[serde(default)]
    pub diff_semantic: bool,
}

impl Default for ViewOptions {
    fn default() -> Self {
        Self {
            only_diff: false,
            content_only: false,
            deep: false,
            meta_check: true,
            text_exclusions_l: String::new(),
            text_exclusions_r: String::new(),
            diff_exclusions_l: Vec::new(),
            diff_exclusions_r: Vec::new(),
            excluded_paths: Vec::new(),
            hide_gitignore_l: false,
            hide_gitignore_r: false,
            tree_only_diff: false,
            tree_filter: String::new(),
            diff_show_all: true,
            diff_context: default_context(),
            diff_highlight: true,
            diff_wrap: false,
            diff_semantic: false,
        }
    }
}

/// Contenido completo de un archivo `.mmws`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceFile {
    #[serde(default = "format_version")]
    pub version: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub saved_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<FolderWorkspace>,
    /// Pestañas de archivos en el orden en que estaban abiertas.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FileWorkspace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<DatabaseWorkspace>,
    /// Índice de la pestaña activa: 0 = carpetas, 1.. = archivos.
    #[serde(default)]
    pub active_tab: usize,
    #[serde(default)]
    pub view: ViewOptions,
}

impl Default for WorkspaceFile {
    fn default() -> Self {
        Self {
            version: format_version(),
            name: String::new(),
            saved_at: String::new(),
            folder: None,
            files: Vec::new(),
            database: None,
            active_tab: 0,
            view: ViewOptions::default(),
        }
    }
}

impl WorkspaceFile {
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self)
            .map_err(|e| crate::trf!("No se pudo serializar el workspace: {e}", e = e))
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| crate::trf!("Workspace JSON inválido: {e}", e = e))
    }

    pub fn to_toml(&self) -> Result<String, String> {
        toml::to_string_pretty(self)
            .map_err(|e| crate::trf!("No se pudo serializar el workspace en TOML: {e}", e = e))
    }

    pub fn from_toml(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|e| crate::trf!("Workspace TOML inválido: {e}", e = e))
    }

    /// Carga un workspace aceptando tanto JSON como TOML.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
        let trimmed = text.trim_start();
        let json_err = match Self::from_json(&text) {
            Ok(workspace) => return Ok(workspace),
            Err(e) => e,
        };
        if trimmed.starts_with('{') {
            return Err(json_err);
        }
        Self::from_toml(&text)
    }

    /// Guarda el workspace en JSON con la extensión canónica.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
        }
        let text = self.to_json()?;
        crate::fsio::write_atomic(path, text.as_bytes())
    }
}

/// Añade la extensión `.mmws` si el usuario no la escribió.
pub fn with_extension(path: PathBuf) -> PathBuf {
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case(WORKSPACE_EXTENSION) => path,
        _ => path.with_extension(WORKSPACE_EXTENSION),
    }
}

/// Entrada de la lista de workspaces recientes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentWorkspace {
    pub path: String,
    pub name: String,
    #[serde(default)]
    pub opened_at: String,
}

#[derive(Default, Serialize, Deserialize)]
struct RecentList {
    #[serde(default)]
    entries: Vec<RecentWorkspace>,
}

fn recent_file() -> Option<PathBuf> {
    crate::vault::config_dir().map(|dir| dir.join("workspaces_recent.json"))
}

/// Lista de workspaces abiertos recientemente (más reciente primero).
pub fn load_recent() -> Vec<RecentWorkspace> {
    recent_file()
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<RecentList>(&text).ok())
        .map(|list| list.entries)
        .unwrap_or_default()
}

/// Recuerda un workspace abierto o guardado y persiste la lista.
pub fn remember_recent(path: &Path, name: &str) -> Vec<RecentWorkspace> {
    let entry = RecentWorkspace {
        path: path.display().to_string(),
        name: if name.trim().is_empty() {
            path.file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "Workspace".to_string())
        } else {
            name.trim().to_string()
        },
        opened_at: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
    };
    let mut entries = load_recent();
    entries.retain(|item| item.path != entry.path);
    entries.insert(0, entry);
    entries.truncate(10);
    if let Some(file) = recent_file() {
        if let Some(dir) = file.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string_pretty(&RecentList {
            entries: entries.clone(),
        }) {
            // Los errores de la lista de recientes no deben interrumpir el guardado.
            let _ = crate::fsio::write_atomic_private(file.as_path(), text.as_bytes());
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::model::DbEngine;
    use crate::db::profile::DbProfile;
    use crate::vault::ProfileMeta;

    fn local(path: &str) -> WorkspaceEndpoint {
        WorkspaceEndpoint::new(ConnectionProfile::LocalPath {
            meta: ProfileMeta::named(path),
            path: path.to_string(),
        })
    }

    fn database_side() -> ConnectionProfile {
        let mut profile = DbProfile::new("db-1", "Ventas", DbEngine::Sqlite);
        profile.path = Some("/tmp/ventas.db".into());
        ConnectionProfile::from_database(&profile)
    }

    fn workspace() -> WorkspaceFile {
        WorkspaceFile {
            version: 1,
            name: "Auditoría".into(),
            saved_at: "2026-01-01 10:00".into(),
            folder: Some(FolderWorkspace {
                left: local("/tmp/izq"),
                right: local("/tmp/der"),
            }),
            files: vec![FileWorkspace {
                left: WorkspaceEndpoint::file(
                    ConnectionProfile::LocalPath {
                        meta: ProfileMeta::named("izq"),
                        path: "/tmp/izq".into(),
                    },
                    "docs/a.txt",
                    true,
                ),
                right: WorkspaceEndpoint::file(
                    ConnectionProfile::LocalPath {
                        meta: ProfileMeta::named("der"),
                        path: "/tmp/der".into(),
                    },
                    "docs/a.txt",
                    true,
                ),
            }],
            database: Some(DatabaseWorkspace {
                left: Some(DatabaseSide {
                    connection: database_side(),
                    schema: "main".into(),
                }),
                right: None,
                session: DatabaseSession::default(),
            }),
            active_tab: 1,
            view: ViewOptions {
                only_diff: true,
                diff_context: 5,
                diff_semantic: true,
                ..ViewOptions::default()
            },
        }
    }

    #[test]
    fn el_workspace_sobrevive_json() {
        let original = workspace();
        let text = original.to_json().expect("serializar workspace");
        let restored = WorkspaceFile::from_json(&text).expect("deserializar workspace");
        assert_eq!(restored, original);
        assert_eq!(restored.files[0].left.path, "docs/a.txt");
        assert!(restored.view.diff_semantic);
    }

    #[test]
    fn el_workspace_guarda_exclusiones_manuales() {
        use std::path::PathBuf;
        let workspace = WorkspaceFile {
            view: ViewOptions {
                excluded_paths: vec![PathBuf::from("docs"), PathBuf::from("a.log")],
                ..ViewOptions::default()
            },
            ..WorkspaceFile::default()
        };
        let json = workspace.to_json().expect("serializar JSON");
        let restaurado = WorkspaceFile::from_json(&json).expect("cargar JSON");
        assert_eq!(restaurado.view.excluded_paths, workspace.view.excluded_paths);
        let toml = workspace.to_toml().expect("serializar TOML");
        let restaurado = WorkspaceFile::from_toml(&toml).expect("cargar TOML");
        assert_eq!(restaurado.view.excluded_paths, workspace.view.excluded_paths);
        assert!(ViewOptions::default().excluded_paths.is_empty());
    }

    #[test]
    fn el_workspace_sobrevive_toml() {
        let original = workspace();
        let text = original.to_toml().expect("serializar workspace en TOML");
        let restored = WorkspaceFile::from_toml(&text).expect("deserializar workspace TOML");
        assert_eq!(restored, original);
    }

    #[test]
    fn la_sesion_de_base_de_datos_sobrevive_y_no_guarda_secretos() {
        use std::collections::BTreeMap;

        let workspace = WorkspaceFile {
            database: Some(DatabaseWorkspace {
                left: None,
                right: None,
                session: DatabaseSession {
                    table: Some("usuarios".to_string()),
                    direction: "right_to_left".to_string(),
                    table_rules: BTreeMap::from([(
                        "usuarios".to_string(),
                        DatabaseTableRule {
                            manual_key: "email".to_string(),
                            blob_mode: "exclude".to_string(),
                            keyless_mode: "checksum".to_string(),
                            trim_trailing_spaces: true,
                            excluded_columns: vec!["secreto".to_string()],
                            filter_left: DatabaseFilter {
                                column: "activo".to_string(),
                                operator: "=".to_string(),
                                value: "1".to_string(),
                            },
                            filter_right: DatabaseFilter::default(),
                            custom_queries_enabled: true,
                            left_query: "SELECT id, email FROM usuarios".to_string(),
                            right_query: String::new(),
                        },
                    )]),
                    recent: vec![DatabaseRecent {
                        table: "usuarios".to_string(),
                        at: "2026-01-01 10:00".to_string(),
                        mode: "exacto".to_string(),
                        identical_rows: 5,
                        left_only: 2,
                        right_only: 1,
                        modified: 3,
                        checksum_equal: None,
                    }],
                },
            }),
            ..WorkspaceFile::default()
        };
        let text = workspace.to_json().expect("serializar sesión");
        let restored = WorkspaceFile::from_json(&text).expect("deserializar sesión");
        assert_eq!(restored.database, workspace.database);
        assert!(!text.contains("\"password\""));
        assert!(text.contains("\"left_query\""));
    }

    #[test]
    fn el_workspace_no_contiene_secretos() {
        let json = workspace().to_json().expect("serializar workspace");
        assert!(!json.contains("\"password\":"));
        assert!(!json.contains("\"passphrase\":"));
        assert!(!json.contains("\"ssh_password\":"));
    }

    #[test]
    fn el_workspace_se_guarda_y_carga_desde_disco() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let path = dir.path().join("auditoria.mmws");
        let original = workspace();
        original.save(&path).expect("guardar workspace");
        let restored = WorkspaceFile::load(&path).expect("cargar workspace JSON");
        assert_eq!(restored, original);

        let toml_path = dir.path().join("auditoria_toml.mmws");
        std::fs::write(&toml_path, original.to_toml().expect("serializar TOML"))
            .expect("escribir TOML");
        let restored = WorkspaceFile::load(&toml_path).expect("cargar workspace TOML");
        assert_eq!(restored, original);
    }

    #[test]
    fn la_extension_se_normaliza() {
        assert_eq!(
            with_extension(PathBuf::from("/tmp/auditoria")),
            PathBuf::from("/tmp/auditoria.mmws")
        );
        assert_eq!(
            with_extension(PathBuf::from("/tmp/auditoria.MMWS")),
            PathBuf::from("/tmp/auditoria.MMWS")
        );
    }
}
