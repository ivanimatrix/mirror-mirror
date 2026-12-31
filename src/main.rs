#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod analysis;
mod app;
mod dbcompare;
mod diffview;
mod help;
mod hex_diff;
mod image_diff;
pub use mirror_mirror::highlight;
pub use mirror_mirror::i18n;
pub use mirror_mirror::icons;
pub use mirror_mirror::trf;
pub use mirror_mirror::ui;
pub use mirror_mirror::vault;
pub use mirror_mirror::workspace;
pub use mirror_mirror::{fsio, ssh};
mod preferences;
pub use mirror_mirror::{gitinfo, profiles, ssh::HostKeyInfo};
mod csv_table;
mod remote;
mod scan;
pub mod sites;
mod structured_diff;
mod structured_extra;
mod structured_tree;
mod tabs;
mod treeview;
mod update;

use crate::gitinfo::GitInfo;
use icons::{icon_button, menu_icon_item, paint_icon, Icon};
use profiles::{Profile, Session};
use remote::{Auth, ConnInfo, Fs, Spec, CANCELLED};
use scan::{Entry, Meta, ScanMsg, Status};
use sites::{SessionEditor, SiteEditor};
use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;
use tabs::{ExtChange, FileRef, FileTab, PathPrompt, PendingSave, TabConfirm, ViewSwitch};
use treeview::{SideTree, TreeMsg};

pub(crate) use app::*;

struct App {
    cfg_l: SourceCfg,
    cfg_r: SourceCfg,
    sessions: Vec<Session>,
    session_name: String,
    /// Orígenes de la última comparación terminada (los usa «Refrescar»).
    spec_l: Option<Spec>,
    spec_r: Option<Spec>,
    /// Rectángulos de widgets para las pruebas de interacción (solo `cfg(test)`).
    #[cfg(test)]
    dbg: DbgRects,
    /// Orígenes de la comparación en curso.
    pending: Option<(Spec, Spec)>,
    cancel: Arc<AtomicBool>,
    /// Prioridades dinámicas del escaneo en curso (carpetas desplegadas).
    scan_priority: Arc<scan::ScanPriority>,
    entries: Vec<Entry>,
    /// Índice ruta→fila para aplicar mensajes `Verified` en O(1) aunque una
    /// exclusión haya desplazado posiciones durante el escaneo. Se construye
    /// de forma perezosa solo si el índice enviado deja de coincidir.
    scan_index: Option<std::collections::HashMap<PathBuf, usize>>,
    /// Sube cada vez que cambian las filas comparadas (invalida cachés de vista).
    entries_version: u64,
    /// Caché del filtro «Solo contenido»: rutas con diferencia real y sus carpetas.
    content_cache: Option<(u64, HashSet<PathBuf>)>,
    git_l: Option<GitInfo>,
    git_r: Option<GitInfo>,
    only_diff: bool,
    /// Con «Solo diferencias», oculta además las que solo difieren en saltos de
    /// línea o metadatos (muestra únicamente diferencias de contenido).
    content_only: bool,
    deep: bool,
    scanning: bool,
    rx: Option<Receiver<ScanMsg>>,
    selected: BTreeSet<usize>,
    /// Última fila pulsada en la tabla, para seleccionar rangos con Mayús.
    last_clicked: Option<usize>,
    /// Selección múltiple del modo árbol (rutas relativas).
    tree_selected: HashSet<PathBuf>,
    /// Última fila pulsada en el árbol `(lado, ruta)`, para rangos con Mayús.
    tree_anchor: Option<(bool, PathBuf)>,
    branch_prompt: Option<BranchPrompt>,
    branch_mismatch_prompt: Option<BranchMismatchPrompt>,
    branch_compare_prompt: Option<BranchComparePrompt>,
    session_save_prompt: Option<SessionSavePrompt>,
    save_prompt: Option<SavePrompt>,
    copy_prompt: Option<CopyPlan>,
    manage_prompt: Option<ManagePrompt>,
    /// Diálogo de borrado por lotes de la selección.
    delete_prompt: Option<DeletePrompt>,
    remote_browse: Option<RemoteBrowser>,
    /// Diálogo de propiedades (información del archivo/carpeta).
    properties: Option<PropertiesDialog>,
    /// Diálogo de sincronización (dry-run + confirmación).
    sync_prompt: Option<SyncPrompt>,
    /// Buscador de carpetas y archivos en la vista de comparación.
    search_prompt: Option<SearchPrompt>,
    /// Fila de la tabla a la que hay que desplazarse tras una búsqueda.
    scroll_to_entry: Option<usize>,
    op_rx: Option<Receiver<Result<OpOutcome, String>>>,
    journal: Vec<SaveRecord>,
    pending_save: Option<PendingSave>,
    pending_undo: Option<usize>,
    op_kind: OpKind,
    /// Hay una copia o un guardado en curso.
    copying: bool,
    progress: Arc<AtomicUsize>,
    total: usize,
    /// La lista de carpetas necesita un refresco completo (p. ej. al deshacer
    /// un guardado). Guardar un archivo actualiza solo su fila.
    stale: bool,
    /// Archivos guardados durante una comparación de carpetas: su fila se
    /// recalcula en cuanto el escaneo termine.
    pending_entry_refreshes: Vec<FileRef>,
    carry_msg: String,
    /// Vista de archivo: todo el código (true) o solo diferencias (false).
    diff_show_all: bool,
    diff_context: usize,
    /// Resaltado de sintaxis en la vista de archivos.
    diff_highlight: bool,
    /// Ajuste de líneas largas (word wrap) en la comparación de archivos.
    diff_wrap: bool,
    /// Diff semántico de archivos estructurados (JSON, YAML, TOML, CSV/TSV).
    diff_semantic: bool,
    /// Detectar archivos que solo difieren en metadatos o saltos de línea.
    meta_check: bool,
    /// Rutas relativas excluidas manualmente de la comparación actual desde el
    /// menú contextual. Una carpeta excluye también todo su contenido.
    excluded_paths: BTreeSet<PathBuf>,
    /// Copia de las filas eliminadas de la vista por `excluded_paths`, para
    /// poder volver a incluirlas en la misma comparación sin recomparar.
    excluded_entries_cache: Vec<Entry>,
    /// Textos literales (uno por línea) cuya única diferencia se oculta en la
    /// comparación de carpetas, independientes para cada panel.
    text_exclusions_l: String,
    text_exclusions_r: String,
    /// Exclusiones basadas en diferencias detectadas, con patrón y tipo (literal/regex), por panel.
    diff_exclusions_l: Vec<crate::workspace::DiffExclusion>,
    diff_exclusions_r: Vec<crate::workspace::DiffExclusion>,
    /// Ventana de edición de las exclusiones de texto y diferencias.
    text_exclusions_open: bool,
    /// Carpetas contraídas en la tabla de comparación.
    collapsed: HashSet<PathBuf>,
    /// Al terminar la próxima comparación, plegar todas las carpetas.
    collapse_next: bool,
    /// Último lado elegido en «Seleccionar diferencias».
    diff_side: DiffSide,
    /// Sitios remotos guardados y sus ventanas.
    sites: Vec<Profile>,
    site_editor: Option<SiteEditor>,
    site_manager: bool,
    /// Sesiones de comparación guardadas y su administrador.
    session_manager: bool,
    session_search: String,
    session_selected: Option<usize>,
    session_editor: Option<SessionEditor>,
    /// Confirmación de borrado de sesión (índice pendiente).
    session_delete_confirm: Option<usize>,
    /// Archivo `.mmws` del workspace actual y lista de recientes.
    workspace_path: Option<PathBuf>,
    recent_workspaces: Vec<crate::workspace::RecentWorkspace>,
    /// Pestañas de archivos abiertas; la pestaña 0 (comparación de carpetas) siempre existe.
    tabs: Vec<FileTab>,
    active: usize,
    next_tab_id: u64,
    /// Desplazamiento horizontal de la tira de pestañas de archivos.
    tab_scroll_x: f32,
    /// Número de flechas de desplazamiento visibles (0 o 2).
    tab_scroll_count: usize,
    tab_confirm: Option<TabConfirm>,
    /// Cambio de vista pendiente de confirmar por pestañas con cambios sin guardar.
    view_switch: Option<ViewSwitch>,
    path_prompt: Option<PathPrompt>,
    /// Archivo abierto que cambió en disco y espera respuesta del usuario.
    ext_prompt: Option<ExtChange>,
    /// Última revisión de cambios externos (se revisa una vez por segundo).
    last_watch: Option<Instant>,
    /// Herramientas auxiliares: visor hexadecimal e imágenes.
    tools: ToolsState,
    /// Listado inmediato de cada carpeta (antes de comparar).
    tree_l: SideTree,
    tree_r: SideTree,
    tree_gen_l: u64,
    tree_gen_r: u64,
    tree_mode: bool,
    /// Filtro local de las filas ya listadas en el árbol.
    tree_filter: String,
    /// True si el árbol muestra un listado manual (no el resultado de comparar).
    tree_from_listing: bool,
    /// Mostrar en el árbol solo las filas con diferencias.
    tree_only_diff: bool,
    /// Mostrar el árbol de trabajo lateral en la comparación de carpetas.
    work_tree_open: bool,
    tree_tx: Sender<TreeMsg>,
    tree_rx: Receiver<TreeMsg>,
    /// Actualizaciones puntuales de filas tras guardar un archivo.
    entry_tx: Sender<EntryMsg>,
    entry_rx: Receiver<EntryMsg>,
    /// Host cuya clave SSH cambió y el usuario puede actualizar.
    host_key_prompt: Option<(String, u16)>,
    /// Clave de host desconocida pendiente de confirmación explícita.
    host_key_approval: Option<crate::ssh::HostKeyInfo>,
    msg: String,
    dark: bool,
    /// Tema semántico activo del sistema de diseño (`ui::theme`).
    theme_mode: ui::ThemeMode,
    /// Densidad de la interfaz: alturas de fila, fuentes y espaciados.
    density_mode: ui::DensityMode,
    /// Idioma activo de la interfaz.
    language: crate::i18n::Language,
    autostart: bool,
    show_shortcuts: bool,
    show_about: bool,
    /// Ventana unificada de ayuda (atajos y acerca de).
    show_help: bool,
    /// Ventana de comparación de bases de datos.
    db_compare_open: bool,
    /// Estado de la interfaz de comparación de bases de datos.
    db_ui: mirror_mirror::db::ui::DbUiState,
    /// Pestaña activa de la ayuda: 0 = atajos, 1 = acerca de.
    help_tab: usize,
    /// Comprobación y descarga de actualizaciones.
    updates: update::UpdateUi,
    /// Ventana de preferencias y sección seleccionada.
    show_preferences: bool,
    preferences_section: usize,
    preferences_error: Option<String>,
    /// Fuente elegida para el árbol de carpetas.
    tree_font_path: Option<String>,
    tree_font_name: Option<String>,
    tree_font_index: u32,
    tree_font_size: f32,
    tree_font_loaded: bool,
    /// Fuente elegida para la comparación de archivos.
    file_font_path: Option<String>,
    file_font_name: Option<String>,
    file_font_index: u32,
    file_font_size: f32,
    file_font_loaded: bool,
    /// Fuentes detectadas en el sistema (se cargan al abrir la sección).
    font_choices: Option<Vec<preferences::SystemFont>>,
    font_scan_rx: Option<Receiver<Vec<preferences::SystemFont>>>,
    font_scanning: bool,
    /// Hay fuentes nuevas esperando a que egui las aplique en el próximo fotograma.
    fonts_pending: bool,
    /// Filtro de la lista de sitios.
    site_search: String,
    /// Sitio seleccionado en el administrador.
    site_selected: Option<usize>,
    /// Prueba de conexión en curso y su resultado.
    site_testing: bool,
    site_test: Option<Result<String, String>>,
    site_test_rx: Option<Receiver<Result<String, String>>>,
    /// Gestor unificado de conexiones y credenciales.
    pub(crate) vault_open: bool,
    pub(crate) vault_search: String,
    pub(crate) vault_selected: Option<vault::VaultTarget>,
    pub(crate) vault_confirm_delete: Option<vault::VaultTarget>,
    pub(crate) vault_msg: Option<String>,
}

fn main() -> eframe::Result<()> {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if mirror_mirror::cli::has_cli_args(&args) {
        std::process::exit(mirror_mirror::cli::run(args));
    }
    // El ejecutable pudo actualizarse desde una versión anterior; reinstala
    // los iconos de escritorio de esta versión en segundo plano.
    std::thread::spawn(update::refresh_installed_icons);
    app::run()
}
