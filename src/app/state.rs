#![allow(unused_imports)]
use crate::*;
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, FontId, Frame, Layout, Margin, Painter, Rect,
    RichText, Rounding, Sense, Stroke, Ui, Visuals,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Instant, SystemTime};

impl App {
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::with_preferences(preferences::Preferences::default())
    }

    pub(crate) fn with_preferences(preferences: preferences::Preferences) -> Self {
        let preferences::Preferences {
            dark,
            tree_font_path,
            tree_font_name,
            tree_font_index,
            tree_font_size,
            file_font_path,
            file_font_name,
            file_font_index,
            file_font_size,
        } = preferences;
        let tree_font_name = tree_font_name.or_else(|| {
            tree_font_path.as_ref().and_then(|path| {
                Path::new(path)
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .map(str::to_string)
            })
        });
        let file_font_name = file_font_name.or_else(|| {
            file_font_path.as_ref().and_then(|path| {
                Path::new(path)
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .map(str::to_string)
            })
        });
        let tree_font_loaded = tree_font_path.is_some();
        let file_font_loaded = file_font_path.is_some();
        // Prepara el motor de resaltado mientras se abre la ventana: el primer
        // archivo con sintaxis ya no paga ese coste.
        crate::highlight::prewarm();
        // Uso: mirror-mirror <carpeta_izq> <carpeta_der>
        let args: Vec<String> = std::env::args().skip(1).collect();
        let autostart = args.len() >= 2;
        let mut cfg_l = SourceCfg::new();
        let mut cfg_r = SourceCfg::new();
        cfg_l.path = args.first().cloned().unwrap_or_default();
        cfg_r.path = args.get(1).cloned().unwrap_or_default();
        let (tree_tx, tree_rx) = channel();
        Self {
            cfg_l,
            cfg_r,
            sessions: profiles::load_sessions(),
            session_name: String::new(),
            spec_l: None,
            spec_r: None,
            #[cfg(test)]
            dbg: DbgRects::default(),
            pending: None,
            cancel: Arc::new(AtomicBool::new(false)),
            entries: vec![],
            entries_version: 0,
            content_cache: None,
            git_l: None,
            git_r: None,
            only_diff: false,
            content_only: false,
            deep: false,
            scanning: false,
            rx: None,
            selected: BTreeSet::new(),
            last_clicked: None,
            tree_selected: HashSet::new(),
            tree_anchor: None,
            branch_prompt: None,
            session_save_prompt: None,
            copy_prompt: None,
            manage_prompt: None,
            delete_prompt: None,
            remote_browse: None,
            properties: None,
            sync_prompt: None,
            search_prompt: None,
            scroll_to_entry: None,
            op_rx: None,
            journal: Vec::new(),
            pending_save: None,
            pending_undo: None,
            op_kind: OpKind::Copy,
            copying: false,
            progress: Arc::new(AtomicUsize::new(0)),
            total: 0,
            stale: false,
            carry_msg: String::new(),
            diff_show_all: true,
            diff_context: 3,
            diff_highlight: true,
            diff_wrap: false,
            diff_semantic: false,
            meta_check: true,
            collapsed: HashSet::new(),
            collapse_next: true,
            diff_side: DiffSide::default(),
            sites: profiles::load_sites(),
            site_editor: None,
            site_manager: false,
            session_manager: false,
            session_search: String::new(),
            session_selected: None,
            session_editor: None,
            session_delete_confirm: None,
            workspace_path: None,
            recent_workspaces: crate::workspace::load_recent(),
            tabs: Vec::new(),
            active: 0,
            next_tab_id: 0,
            tab_confirm: None,
            view_switch: None,
            path_prompt: None,
            ext_prompt: None,
            last_watch: None,
            tree_l: SideTree::default(),
            tree_r: SideTree::default(),
            tree_gen_l: 0,
            tree_gen_r: 0,
            tree_mode: false,
            tree_filter: String::new(),
            tree_from_listing: false,
            tree_only_diff: false,
            tree_tx,
            tree_rx,
            host_key_prompt: None,
            msg: "Listo".into(),
            dark,
            autostart,
            show_shortcuts: false,
            show_about: false,
            show_help: false,
            db_compare_open: false,
            db_ui: mirror_mirror::db::ui::DbUiState::new(),
            help_tab: 0,
            updates: update::UpdateUi::new(),
            show_preferences: false,
            preferences_section: 0,
            preferences_error: None,
            tree_font_path,
            tree_font_name,
            tree_font_index,
            tree_font_size: if tree_font_size.is_finite() {
                tree_font_size.clamp(8.0, 24.0)
            } else {
                13.0
            },
            tree_font_loaded,
            file_font_path,
            file_font_name,
            file_font_index,
            file_font_size: if file_font_size.is_finite() {
                file_font_size.clamp(8.0, 24.0)
            } else {
                13.0
            },
            file_font_loaded,
            font_choices: None,
            font_scan_rx: None,
            font_scanning: false,
            fonts_pending: false,
            site_search: String::new(),
            site_selected: None,
            site_testing: false,
            site_test: None,
            site_test_rx: None,
            vault_open: false,
            vault_search: String::new(),
            vault_selected: None,
            vault_confirm_delete: None,
            vault_msg: None,
        }
    }

    /// Activa las fuentes personalizadas cuando egui ya ha aplicado las nuevas
    /// definiciones al comenzar el fotograma.
    pub(crate) fn activate_pending_fonts(&mut self) {
        if !std::mem::take(&mut self.fonts_pending) {
            return;
        }
        self.tree_font_loaded = self.tree_font_path.is_some();
        self.file_font_loaded = self.file_font_path.is_some();
    }

    /// Fuente y tamaño configurados para las filas del árbol de carpetas.
    pub(crate) fn tree_font(&self) -> egui::FontId {
        let size = if self.tree_font_size.is_finite() {
            self.tree_font_size.clamp(8.0, 24.0)
        } else {
            13.0
        };
        if self.tree_font_loaded {
            egui::FontId::new(
                size,
                egui::FontFamily::Name(crate::TREE_FONT_FAMILY.into()),
            )
        } else {
            egui::FontId::proportional(size)
        }
    }

    /// Fuente y tamaño configurados para la comparación de archivos.
    pub(crate) fn file_font(&self) -> egui::FontId {
        let size = if self.file_font_size.is_finite() {
            self.file_font_size.clamp(8.0, 24.0)
        } else {
            13.0
        };
        if self.file_font_loaded {
            egui::FontId::new(
                size,
                egui::FontFamily::Name(crate::FILE_FONT_FAMILY.into()),
            )
        } else {
            egui::FontId::monospace(size)
        }
    }

    pub(crate) fn busy(&self) -> bool {
        self.scanning || self.copying
    }

    /// Intercambia los lados: el formulario, los orígenes cargados y el contenido
    /// ya comparado (filas, estados y listados de árbol).
    pub(crate) fn swap_sides(&mut self) {
        std::mem::swap(&mut self.cfg_l, &mut self.cfg_r);
        std::mem::swap(&mut self.spec_l, &mut self.spec_r);
        std::mem::swap(&mut self.git_l, &mut self.git_r);

        // Cambia qué lado existe en cada fila y voltea «solo izquierda/derecha»,
        // de modo que la tabla, los recuentos y las acciones queden coherentes.
        for e in &mut self.entries {
            std::mem::swap(&mut e.left, &mut e.right);
            e.status = swapped_status(e.status);
        }
        self.entries_version = self.entries_version.wrapping_add(1);
        self.content_cache = None;

        // Listados de árbol (modo previo a comparar).
        std::mem::swap(&mut self.tree_l, &mut self.tree_r);
        std::mem::swap(&mut self.tree_gen_l, &mut self.tree_gen_r);

        // Los diálogos abiertos describían la orientación anterior.
        self.copy_prompt = None;
        self.branch_prompt = None;
        self.manage_prompt = None;
        self.msg = "Lados intercambiados".into();
    }

    /// Compara los orígenes escritos en el formulario.
    pub(crate) fn start_from_form(&mut self, ctx: &egui::Context) {
        let sl = match self.cfg_l.to_spec() {
            Ok(s) => s,
            Err(e) => {
                self.msg = format!("Izquierda: {e}");
                return;
            }
        };
        let sr = match self.cfg_r.to_spec() {
            Ok(s) => s,
            Err(e) => {
                self.msg = format!("Derecha: {e}");
                return;
            }
        };
        self.collapse_next = true;
        self.run_scan(sl, sr, ctx);
    }

    /// Repite la comparación con los orígenes ya cargados.
    pub(crate) fn refresh(&mut self, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        if let (Some(l), Some(r)) = (self.spec_l.clone(), self.spec_r.clone()) {
            self.collapse_next = false;
            self.run_scan(l, r, ctx);
        }
    }

    /// Reintenta la última conexión solicitada, aunque todavía no hubiera
    /// terminado con éxito (por ejemplo, tras actualizar una clave SSH).
    pub(crate) fn retry_pending(&mut self, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        if let Some((l, r)) = self.pending.clone() {
            self.collapse_next = false;
            self.run_scan(l, r, ctx);
        } else {
            self.refresh(ctx);
        }
    }
    /// Si los dos lados tienen una carpeta válida y alguno cambió respecto a la
    /// comparación actual, lanza la comparación automáticamente.
    /// Devuelve `true` si empezó a comparar.
    pub(crate) fn maybe_autocompare(&mut self, ctx: &egui::Context) -> bool {
        if self.busy() {
            return false;
        }
        let (Ok(l), Ok(r)) = (self.cfg_l.to_spec(), self.cfg_r.to_spec()) else {
            return false;
        };
        if self.spec_l.as_ref() == Some(&l) && self.spec_r.as_ref() == Some(&r) {
            return false; // ya se comparó exactamente esto
        }
        self.collapse_next = true;
        self.run_scan(l, r, ctx);
        true
    }

    pub(crate) fn cancel_all(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        let was_copying = self.copying;
        self.rx = None;
        self.op_rx = None;
        self.pending_save = None;
        self.pending_undo = None;
        self.pending = None;
        self.scanning = false;
        self.copying = false;
        self.msg = if was_copying {
            "Operación cancelada: puede haber archivos ya copiados. Pulsa Refrescar para verlo."
                .into()
        } else {
            "Operación cancelada".into()
        };
    }
    pub(crate) fn is_filled(cfg: &SourceCfg) -> bool {
        match cfg.kind {
            SrcKind::Local => !cfg.path.trim().is_empty(),
            _ => !cfg.host.trim().is_empty(),
        }
    }
    /// Convierte un lado del formulario en el perfil de la sesión y guarda su contraseña
    /// en el llavero (solo si el usuario marcó «Recordar contraseña»).
    pub(crate) fn persist_side(
        cfg: &SourceCfg,
        session: &str,
        tag: &str,
        label: &str,
        warnings: &mut Vec<String>,
    ) -> Profile {
        let key = vault::session_key(session, tag);
        let mut p = cfg.to_profile(&key);
        if cfg.kind == SrcKind::Local {
            p.remember_pw = false;
            return p;
        }
        if cfg.remember_pw {
            match cfg.secret() {
                Some(sec) if !sec.is_empty() => {
                    if let Err(e) = profiles::store_secret(&key, sec) {
                        p.remember_pw = false;
                        warnings.push(format!(
                            "{label}: la contraseña no se guardó en {} ({e})",
                            profiles::keyring_backend()
                        ));
                    }
                }
                Some(_) => {
                    if !matches!(profiles::load_secret(&key), Ok(Some(_))) {
                        p.remember_pw = false;
                        warnings.push(format!(
                            "{label}: escribe la contraseña para poder recordarla"
                        ));
                    }
                }
                None => p.remember_pw = false,
            }
        } else {
            let _ = profiles::delete_secret(&key);
        }
        p
    }

    /// Refresca el árbol de carpetas cargadas tras cambiar la selección de
    /// diferencias: se reconstruye desde las entradas y solo quedan abiertas
    /// las carpetas que contienen archivos seleccionados.
    pub(crate) fn refresh_tree_for_selection(&mut self) {
        let ancestors = ancestors_of(&self.entries, &self.selected);
        self.collapsed = self
            .entries
            .iter()
            .filter(|e| e.is_dir && !ancestors.contains(&e.rel))
            .map(|e| e.rel.clone())
            .collect();
        self.fill_trees_from_entries();
    }
}
