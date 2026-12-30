#![allow(unused_imports)]
use crate::vault::{ConnectionAuth, ConnectionProfile, ProfileMeta};
use crate::workspace::{
    with_extension, DatabaseWorkspace, FileWorkspace, FolderWorkspace, ViewOptions,
    WorkspaceEndpoint, WorkspaceFile, WORKSPACE_EXTENSION,
};
use crate::*;
use eframe::egui;
use std::path::{Path, PathBuf};

impl App {
    // ───────────── Captura del workspace actual ─────────────

    /// Construye un workspace con el estado actual: carpeta base, pestañas de
    /// archivos, comparador de bases de datos y opciones de vista.
    pub(crate) fn capture_workspace(&self, name: String) -> WorkspaceFile {
        let folder = match (self.folder_spec(true), self.folder_spec(false)) {
            (Some(left), Some(right)) => Some(FolderWorkspace {
                left: WorkspaceEndpoint::new(self.connection_for_spec(&left)),
                right: WorkspaceEndpoint::new(self.connection_for_spec(&right)),
            }),
            _ => None,
        };
        let files = self
            .tabs
            .iter()
            .map(|tab| FileWorkspace {
                left: self.endpoint_for_file(&tab.left),
                right: self.endpoint_for_file(&tab.right),
            })
            .collect();
        WorkspaceFile {
            version: 1,
            name,
            saved_at: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
            folder,
            files,
            database: self
                .db_compare_open
                .then(|| self.db_ui.workspace_snapshot()),
            active_tab: self.active,
            view: ViewOptions {
                only_diff: self.only_diff,
                content_only: self.content_only,
                deep: self.deep,
                meta_check: self.meta_check,
                text_exclusions_l: self.text_exclusions_l.clone(),
                text_exclusions_r: self.text_exclusions_r.clone(),
                diff_exclusions_l: self.diff_exclusions_l.clone(),
                diff_exclusions_r: self.diff_exclusions_r.clone(),
                excluded_paths: self.excluded_paths.iter().cloned().collect(),
                hide_gitignore_l: self.tree_l.hide_gitignored,
                hide_gitignore_r: self.tree_r.hide_gitignored,
                tree_only_diff: self.tree_only_diff,
                tree_filter: self.tree_filter.clone(),
                diff_show_all: self.diff_show_all,
                diff_context: self.diff_context,
                diff_highlight: self.diff_highlight,
                diff_wrap: self.diff_wrap,
                diff_semantic: self.diff_semantic,
            },
        }
    }

    fn folder_spec(&self, left: bool) -> Option<Spec> {
        let cached = if left { &self.spec_l } else { &self.spec_r };
        cached.clone().or_else(|| {
            let cfg = if left { &self.cfg_l } else { &self.cfg_r };
            cfg.to_spec().ok()
        })
    }

    fn endpoint_for_file(&self, file: &FileRef) -> WorkspaceEndpoint {
        WorkspaceEndpoint::file(
            self.connection_for_spec(&file.spec),
            file.rel.display().to_string(),
            file.exists,
        )
    }

    fn connection_for_spec(&self, spec: &Spec) -> ConnectionProfile {
        match spec {
            Spec::Local(path) => ConnectionProfile::LocalPath {
                meta: ProfileMeta::named(path.display().to_string()),
                path: path.display().to_string(),
            },
            Spec::Git { dir, branch } => ConnectionProfile::GitRepo {
                meta: ProfileMeta::named(dir.display().to_string()),
                path: dir.display().to_string(),
                branch: Some(branch.clone()),
            },
            Spec::Sftp(info) => self.remote_connection(info, "sftp"),
            Spec::Ftp(info) => self.remote_connection(info, "ftp"),
        }
    }

    fn remote_connection(&self, info: &remote::ConnInfo, kind: &str) -> ConnectionProfile {
        // Reutiliza un sitio guardado si coincide: su nombre es la cuenta del
        // llavero y permite recuperar la contraseña al restaurar.
        if let Some(site) = self.sites.iter().find(|site| {
            site.kind == kind
                && site.host == info.host
                && site.user == info.user
                && site.remote_path == info.remote_path
                && site.port.parse::<u16>().ok() == Some(info.port)
                && (kind != "ftp" || site.secure == info.secure)
        }) {
            return ConnectionProfile::from_site(site);
        }
        let name = if info.user.trim().is_empty() {
            info.host.clone()
        } else {
            format!("{}@{}", info.user, info.host)
        };
        let meta = ProfileMeta::named(name);
        let auth = match info.auth {
            remote::Auth::Password => ConnectionAuth::Password,
            remote::Auth::Key => ConnectionAuth::Key,
            remote::Auth::Agent => ConnectionAuth::Agent,
        };
        if kind == "sftp" {
            ConnectionProfile::Sftp(vault::SshProfile {
                meta,
                host: info.host.clone(),
                port: info.port,
                user: info.user.clone(),
                auth,
                key_path: (!info.key_path.is_empty()).then(|| info.key_path.clone()),
                remote_path: info.remote_path.clone(),
                remember_secret: false,
            })
        } else {
            ConnectionProfile::Ftp(vault::FtpProfile {
                meta,
                host: info.host.clone(),
                port: info.port,
                user: info.user.clone(),
                remote_path: info.remote_path.clone(),
                secure: info.secure,
                remember_secret: false,
            })
        }
    }

    // ───────────── Restauración ─────────────

    /// Aplica un workspace: reinicia la sesión actual y reabre carpeta, archivos
    /// y conexiones de bases de datos. Devuelve avisos no fatales.
    pub(crate) fn restore_workspace(
        &mut self,
        workspace: &WorkspaceFile,
        ctx: &egui::Context,
    ) -> Vec<String> {
        self.reset_for_workspace();
        let ViewOptions {
            only_diff,
            content_only,
            deep,
            meta_check,
            text_exclusions_l,
            text_exclusions_r,
            diff_exclusions_l,
            diff_exclusions_r,
            excluded_paths,
            hide_gitignore_l,
            hide_gitignore_r,
            tree_only_diff,
            tree_filter,
            diff_show_all,
            diff_context,
            diff_highlight,
            diff_wrap,
            diff_semantic,
        } = workspace.view.clone();
        self.only_diff = only_diff;
        self.content_only = content_only;
        self.deep = deep;
        self.meta_check = meta_check;
        self.text_exclusions_l = text_exclusions_l;
        self.text_exclusions_r = text_exclusions_r;
        self.diff_exclusions_l = diff_exclusions_l;
        self.diff_exclusions_r = diff_exclusions_r;
        self.excluded_paths = excluded_paths
            .into_iter()
            .filter(|p| !p.as_os_str().is_empty())
            .collect();
        self.tree_l.hide_gitignored = hide_gitignore_l;
        self.tree_r.hide_gitignored = hide_gitignore_r;
        self.tree_only_diff = tree_only_diff;
        self.tree_filter = tree_filter;
        self.diff_show_all = diff_show_all;
        self.diff_context = diff_context;
        self.diff_highlight = diff_highlight;
        self.diff_wrap = diff_wrap;
        self.diff_semantic = diff_semantic;

        let mut warnings = Vec::new();
        if let Some(folder) = &workspace.folder {
            let left = self.restore_folder_side(true, &folder.left, &mut warnings);
            let right = self.restore_folder_side(false, &folder.right, &mut warnings);
            if let (Some(left), Some(right)) = (left, right) {
                self.collapse_next = true;
                self.run_scan(left, right, ctx);
            }
        }
        for file in &workspace.files {
            self.restore_file_tab(file, ctx, &mut warnings);
        }
        if let Some(database) = &workspace.database {
            self.db_compare_open = true;
            warnings.extend(self.db_ui.restore_workspace_sides(database));
        }
        self.active = workspace.active_tab.min(self.tabs.len());
        warnings
    }

    fn reset_for_workspace(&mut self) {
        self.db_compare_open = false;
        self.db_ui.leave();
        self.tabs.clear();
        self.active = 0;
        self.spec_l = None;
        self.spec_r = None;
        self.git_l = None;
        self.git_r = None;
        self.entries.clear();
        self.excluded_paths.clear();
        self.excluded_entries_cache.clear();
        self.selected.clear();
        self.last_clicked = None;
        self.collapsed.clear();
        self.content_cache = None;
        self.stale = false;
        self.session_name.clear();
        self.tab_confirm = None;
        self.path_prompt = None;
        self.ext_prompt = None;
        self.copy_prompt = None;
        self.manage_prompt = None;
        self.remote_browse = None;
        self.branch_prompt = None;
        self.branch_compare_prompt = None;
        for tree in [&mut self.tree_l, &mut self.tree_r] {
            tree.rows.clear();
            tree.expanded.clear();
            tree.error = None;
            tree.label.clear();
        }
    }

    fn restore_folder_side(
        &mut self,
        left: bool,
        endpoint: &WorkspaceEndpoint,
        warnings: &mut Vec<String>,
    ) -> Option<Spec> {
        let label = if left { crate::i18n::tr("Izquierda") } else { crate::i18n::tr("Derecha") };
        match &endpoint.connection {
            ConnectionProfile::LocalPath { path, .. } => {
                if left {
                    self.cfg_l = source_local(path);
                } else {
                    self.cfg_r = source_local(path);
                }
                Some(Spec::Local(PathBuf::from(path)))
            }
            ConnectionProfile::GitRepo { path, branch, .. } => {
                if left {
                    self.cfg_l = source_local(path);
                } else {
                    self.cfg_r = source_local(path);
                }
                Some(match branch {
                    Some(branch) => Spec::Git {
                        dir: PathBuf::from(path),
                        branch: branch.clone(),
                    },
                    None => Spec::Local(PathBuf::from(path)),
                })
            }
            ConnectionProfile::Sftp(_) | ConnectionProfile::Ftp(_) => {
                let Some(site) = endpoint.connection.to_site() else {
                    warnings.push(crate::trf!("{label}: perfil remoto no reconstruible", label = label));
                    return None;
                };
                let cfg = if left {
                    &mut self.cfg_l
                } else {
                    &mut self.cfg_r
                };
                if let Some(warning) = cfg.apply_profile(&site) {
                    warnings.push(format!("{label}: {warning}", label = label, warning = warning));
                }
                cfg.site_just_loaded = true;
                cfg.site_name = site.name.clone();
                if cfg.secret().is_some_and(|secret| secret.is_empty()) {
                    warnings.push(crate::trf!("{label}: la contraseña de «{}» no está en el llavero", label = label, _0 = site.name));
                }
                match cfg.to_spec() {
                    Ok(spec) => Some(spec),
                    Err(error) => {
                        warnings.push(format!("{label}: {error}", label = label, error = error));
                        None
                    }
                }
            }
            ConnectionProfile::Database(_) => {
                warnings.push(crate::trf!("{label}: una base de datos no puede ser una carpeta", label = label));
                None
            }
        }
    }

    fn restore_file_tab(
        &mut self,
        file: &FileWorkspace,
        ctx: &egui::Context,
        warnings: &mut Vec<String>,
    ) {
        let left = self.spec_for_endpoint(&file.left, crate::i18n::tr("Izquierda (archivo)"), warnings);
        let right = self.spec_for_endpoint(&file.right, crate::i18n::tr("Derecha (archivo)"), warnings);
        let (Some(left), Some(right)) = (left, right) else {
            return;
        };
        if file.left.path.is_empty() || file.right.path.is_empty() {
            warnings.push(crate::i18n::tr("Una pestaña de archivos no tenía ruta y se omitió").into());
            return;
        }
        self.open_tab(
            FileRef {
                spec: left,
                rel: PathBuf::from(&file.left.path),
                exists: file.left.exists,
            },
            FileRef {
                spec: right,
                rel: PathBuf::from(&file.right.path),
                exists: file.right.exists,
            },
            ctx,
        );
    }

    fn spec_for_endpoint(
        &self,
        endpoint: &WorkspaceEndpoint,
        label: &str,
        warnings: &mut Vec<String>,
    ) -> Option<Spec> {
        match &endpoint.connection {
            ConnectionProfile::LocalPath { path, .. } => Some(Spec::Local(PathBuf::from(path))),
            ConnectionProfile::GitRepo { path, branch, .. } => Some(match branch {
                Some(branch) => Spec::Git {
                    dir: PathBuf::from(path),
                    branch: branch.clone(),
                },
                None => Spec::Local(PathBuf::from(path)),
            }),
            ConnectionProfile::Sftp(_) | ConnectionProfile::Ftp(_) => {
                let Some(site) = endpoint.connection.to_site() else {
                    warnings.push(crate::trf!("{label}: perfil remoto no reconstruible", label = label));
                    return None;
                };
                let mut cfg = SourceCfg::new();
                if let Some(warning) = cfg.apply_profile(&site) {
                    warnings.push(format!("{label}: {warning}", label = label, warning = warning));
                }
                if cfg.secret().is_some_and(|secret| secret.is_empty()) {
                    warnings.push(crate::trf!("{label}: la contraseña de «{}» no está en el llavero", label = label, _0 = site.name));
                }
                match cfg.to_spec() {
                    Ok(spec) => Some(spec),
                    Err(error) => {
                        warnings.push(format!("{label}: {error}", label = label, error = error));
                        None
                    }
                }
            }
            ConnectionProfile::Database(_) => {
                warnings.push(crate::trf!("{label}: una base de datos no puede ser un archivo", label = label));
                None
            }
        }
    }

    // ───────────── Guardar / abrir ─────────────

    pub(crate) fn save_workspace(&mut self) {
        let Some(path) = self.workspace_path.clone() else {
            self.save_workspace_as();
            return;
        };
        self.write_workspace(&path);
    }

    pub(crate) fn save_workspace_as(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .add_filter(crate::i18n::tr("Workspace de Mirror Mirror"), &[WORKSPACE_EXTENSION])
            .set_file_name(format!("workspace.{WORKSPACE_EXTENSION}", WORKSPACE_EXTENSION = WORKSPACE_EXTENSION));
        if let Some(path) = self.workspace_path.as_ref().and_then(|p| p.parent()) {
            dialog = dialog.set_directory(path);
        }
        if let Some(path) = dialog.save_file() {
            self.write_workspace(&with_extension(path));
        }
    }

    fn write_workspace(&mut self, path: &Path) {
        let name = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_else(|| crate::i18n::tr("Workspace").to_string());
        let workspace = self.capture_workspace(name.clone());
        match workspace.save(path) {
            Ok(()) => {
                self.workspace_path = Some(path.to_path_buf());
                self.recent_workspaces = crate::workspace::remember_recent(path, &name);
                self.msg = crate::trf!("Workspace «{name}» guardado", name = name);
            }
            Err(error) => {
                self.msg = crate::trf!("No se pudo guardar el workspace: {error}", error = error);
            }
        }
    }

    pub(crate) fn open_workspace_dialog(&mut self, ctx: &egui::Context) {
        let mut dialog =
            rfd::FileDialog::new().add_filter(crate::i18n::tr("Workspace de Mirror Mirror"), &[WORKSPACE_EXTENSION]);
        if let Some(path) = self.workspace_path.as_ref().and_then(|p| p.parent()) {
            dialog = dialog.set_directory(path);
        }
        if let Some(path) = dialog.pick_file() {
            self.open_workspace_path(&path, ctx);
        }
    }

    pub(crate) fn open_workspace_path(&mut self, path: &Path, ctx: &egui::Context) {
        if self.busy() {
            self.msg =
                crate::i18n::tr("Termina o cancela la comparación en curso antes de abrir un workspace").into();
            return;
        }
        if self.tabs.iter().any(|tab| tab.dirty()) {
            self.msg =
                crate::i18n::tr("Hay archivos con cambios sin guardar: guárdalos o descártalos antes de abrir un workspace")
                    .into();
            return;
        }
        let workspace = match WorkspaceFile::load(path) {
            Ok(workspace) => workspace,
            Err(error) => {
                self.msg = crate::trf!("No se pudo abrir el workspace: {error}", error = error);
                return;
            }
        };
        let name = if workspace.name.trim().is_empty() {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
                .unwrap_or_else(|| crate::i18n::tr("Workspace").to_string())
        } else {
            workspace.name.clone()
        };
        let warnings = self.restore_workspace(&workspace, ctx);
        self.workspace_path = Some(path.to_path_buf());
        self.recent_workspaces = crate::workspace::remember_recent(path, &name);
        let summary = if warnings.is_empty() {
            crate::trf!("Workspace «{name}» abierto", name = name)
        } else {
            crate::trf!("Workspace «{name}» abierto. Avisos: {}", name = name, _0 = warnings.join("; "))
        };
        if self.scanning {
            self.carry_msg = format!("{summary}. ", summary = summary);
        } else {
            self.msg = summary;
        }
    }
}

/// Configura un origen local limpio para el formulario de carpetas.
fn source_local(path: &str) -> SourceCfg {
    let mut cfg = SourceCfg::new();
    cfg.kind = SrcKind::Local;
    cfg.path = path.to_string();
    cfg
}
