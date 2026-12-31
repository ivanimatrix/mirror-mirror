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
            theme_mode,
            density_mode,
            language,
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
        // El idioma guardado debe estar activo antes de construir la interfaz.
        crate::i18n::set_language(language);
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
        let (entry_tx, entry_rx) = channel();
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
            scan_priority: Arc::new(scan::ScanPriority::new()),
            entries: vec![],
            scan_index: None,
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
            branch_mismatch_prompt: None,
            branch_compare_prompt: None,
            session_save_prompt: None,
            save_prompt: None,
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
            pending_entry_refreshes: Vec::new(),
            carry_msg: String::new(),
            diff_show_all: true,
            diff_context: 3,
            diff_highlight: true,
            diff_wrap: false,
            diff_semantic: false,
            meta_check: true,
            excluded_paths: BTreeSet::new(),
            excluded_entries_cache: Vec::new(),
            text_exclusions_l: String::new(),
            text_exclusions_r: String::new(),
            diff_exclusions_l: Vec::new(),
            diff_exclusions_r: Vec::new(),
            text_exclusions_open: false,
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
            tab_scroll_x: 0.0,
            tab_scroll_count: 0,
            tab_confirm: None,
            view_switch: None,
            path_prompt: None,
            ext_prompt: None,
            last_watch: None,
            tools: ToolsState::default(),
            tree_l: SideTree::default(),
            tree_r: SideTree::default(),
            tree_gen_l: 0,
            tree_gen_r: 0,
            tree_mode: false,
            tree_filter: String::new(),
            tree_from_listing: false,
            tree_only_diff: false,
            work_tree_open: true,
            tree_tx,
            tree_rx,
            entry_tx,
            entry_rx,
            host_key_prompt: None,
            host_key_approval: None,
            msg: crate::i18n::tr("Listo").into(),
            dark,
            theme_mode,
            density_mode,
            language,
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
            egui::FontId::new(size, egui::FontFamily::Name(crate::TREE_FONT_FAMILY.into()))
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
            egui::FontId::new(size, egui::FontFamily::Name(crate::FILE_FONT_FAMILY.into()))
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
        self.branch_compare_prompt = None;
        self.manage_prompt = None;
        self.msg = crate::i18n::tr("Lados intercambiados").into();
    }

    /// Compara los orígenes escritos en el formulario.
    pub(crate) fn start_from_form(&mut self, ctx: &egui::Context) {
        let sl = match self.cfg_l.to_spec() {
            Ok(s) => s,
            Err(e) => {
                self.msg = crate::trf!("Izquierda: {e}", e = e);
                return;
            }
        };
        let sr = match self.cfg_r.to_spec() {
            Ok(s) => s,
            Err(e) => {
                self.msg = crate::trf!("Derecha: {e}", e = e);
                return;
            }
        };
        self.excluded_paths.clear();
        self.excluded_entries_cache.clear();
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
        self.excluded_paths.clear();
        self.excluded_entries_cache.clear();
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
        self.pending_entry_refreshes.clear();
        self.scanning = false;
        self.copying = false;
        self.msg = if was_copying {
            crate::i18n::tr("Operación cancelada: puede haber archivos ya copiados. Pulsa Refrescar para verlo.")
                .into()
        } else {
            crate::i18n::tr("Operación cancelada").into()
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
                        warnings.push(crate::trf!("{label}: la contraseña no se guardó en {} ({e})", label = label, _0 = profiles::keyring_backend(), e = e));
                    }
                }
                Some(_) => {
                    if !matches!(profiles::load_secret(&key), Ok(Some(_))) {
                        p.remember_pw = false;
                        warnings.push(crate::trf!("{label}: escribe la contraseña para poder recordarla", label = label));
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

    /// Recalcula en segundo plano la fila de la comparación de carpetas que
    /// corresponde a un archivo recién guardado. Solo lista su carpeta
    /// contenedora en cada lado, sin relanzar la comparación completa.
    pub(crate) fn spawn_entry_refresh_for(
        &mut self,
        file: &crate::tabs::FileRef,
        ctx: &egui::Context,
    ) {
        let spec = &file.spec;
        let entry_side = if self.spec_l.as_ref() == Some(spec) {
            Some(true)
        } else if self.spec_r.as_ref() == Some(spec) {
            Some(false)
        } else {
            None
        };
        // El listado manual del árbol puede mostrar otra carpeta que la
        // comparación; solo se toca si coincide exactamente con el lado guardado.
        let tree_side = if self.cfg_l.to_spec().ok().as_ref() == Some(spec) {
            Some(true)
        } else if self.cfg_r.to_spec().ok().as_ref() == Some(spec) {
            Some(false)
        } else {
            None
        };

        let has_entry = entry_side.is_some() && self.entries.iter().any(|e| e.rel == file.rel);
        let tree_has_row = self.tree_mode
            && tree_side.is_some_and(|left| {
                let tree = if left { &self.tree_l } else { &self.tree_r };
                tree.rows.iter().any(|r| r.rel == file.rel)
            });

        if !has_entry && !tree_has_row {
            // Un archivo nuevo (o fuera de la comparación) no tiene fila que
            // actualizar: se deja el refresco completo para cuando haga falta.
            let inside_compared = entry_side.is_some()
                && self
                    .entries
                    .iter()
                    .any(|e| e.is_dir && file.rel.starts_with(&e.rel));
            if inside_compared {
                self.stale = true;
            }
            return;
        }

        let rel = file.rel.clone();
        let saved_spec = file.spec.clone();
        let version = self.entries_version;
        let meta_check = self.meta_check;
        let exclusions_l = crate::scan::parse_text_exclusions(&self.text_exclusions_l);
        let exclusions_r = crate::scan::parse_text_exclusions(&self.text_exclusions_r);
        let diff_exclusions_l = self.diff_exclusions_l.clone();
        let diff_exclusions_r = self.diff_exclusions_r.clone();
        let tx = self.entry_tx.clone();
        let ctx = ctx.clone();

        // Qué lado y qué comparación usar para recalcular la fila.
        let (side, other) = if has_entry {
            let side = entry_side.unwrap_or(true);
            let other = if side { &self.spec_r } else { &self.spec_l };
            let Some(other) = other.clone() else {
                return;
            };
            (side, Some(other))
        } else {
            (tree_side.unwrap_or(true), None)
        };

        std::thread::spawn(move || {
            let update = if let Some(other) = other {
                // Fila de la comparación: se coteja el archivo con el otro lado.
                // La verificación remota ahora siempre descarga y compara contenido (deep = true).
                (|| -> Result<crate::EntryUpdate, String> {
                    let mut saved = crate::remote::connect(&saved_spec)?;
                    let mut other = crate::remote::connect(&other)?;
                    let entry = if side {
                        crate::scan::compare_entry(
                            &mut *saved,
                            &mut *other,
                            &rel,
                            true,
                            true,
                            meta_check,
                            &exclusions_l,
                            &exclusions_r,
                            &diff_exclusions_l,
                            &diff_exclusions_r,
                        )?
                    } else {
                        crate::scan::compare_entry(
                            &mut *other,
                            &mut *saved,
                            &rel,
                            false,
                            true,
                            meta_check,
                            &exclusions_r,
                            &exclusions_l,
                            &diff_exclusions_r,
                            &diff_exclusions_l,
                        )?
                    };
                    Ok(crate::EntryUpdate::Compared { rel, entry })
                })()
            } else {
                // Fila del listado de árbol: basta con los metadatos del archivo.
                (|| -> Result<crate::EntryUpdate, String> {
                    let mut saved = crate::remote::connect(&saved_spec)?;
                    let st = saved.stat(&rel);
                    let meta = if st.size == 0 && st.modified.is_none() {
                        None
                    } else {
                        Some(crate::scan::Meta {
                            size: st.size,
                            modified: st.modified,
                            mode: st.mode,
                        })
                    };
                    Ok(crate::EntryUpdate::TreeRow { rel, meta })
                })()
            };
            let _ = tx.send(crate::EntryMsg {
                side,
                version,
                update,
            });
            ctx.request_repaint();
        });
    }

    /// Actualiza la fila de un archivo guardado. Si la comparación de carpetas
    /// sigue en curso, se difiere hasta que termine para no perderla cuando el
    /// escaneo reemplace la lista de entradas.
    pub(crate) fn refresh_file_entry(
        &mut self,
        file: &crate::tabs::FileRef,
        ctx: &egui::Context,
    ) {
        if self.scanning {
            self.pending_entry_refreshes.push(file.clone());
        } else {
            self.spawn_entry_refresh_for(file, ctx);
        }
    }

    /// Lanza los refrescos de fila que quedaron pendientes durante el escaneo.
    pub(crate) fn flush_pending_entry_refreshes(&mut self, ctx: &egui::Context) {
        let pending = std::mem::take(&mut self.pending_entry_refreshes);
        for file in pending {
            self.spawn_entry_refresh_for(&file, ctx);
        }
    }

    /// Aplica las filas recalculadas en segundo plano tras un guardado.
    pub(crate) fn poll_entry_updates(&mut self) {
        while let Ok(msg) = self.entry_rx.try_recv() {
            match msg.update {
                Ok(crate::EntryUpdate::Compared { rel, entry }) => {
                    // Un escaneo completo pudo reemplazar la lista entretanto.
                    if msg.version != self.entries_version {
                        continue;
                    }
                    match entry {
                        Some(entry) => self.apply_entry_update(msg.side, entry),
                        // Ya no existe o quedó oculta por las exclusiones de texto.
                        None => self.remove_entry(&rel),
                    }
                }
                Ok(crate::EntryUpdate::TreeRow { rel, meta }) => {
                    self.apply_tree_row_update(msg.side, &rel, meta);
                }
                // Si no se pudo recalcular, la próxima vista de carpetas hará
                // una comparación completa.
                Err(_) => self.stale = true,
            }
        }
    }

    /// Actualiza en el sitio la fila del listado de árbol del lado indicado.
    fn apply_tree_row_update(
        &mut self,
        side: bool,
        rel: &std::path::Path,
        meta: Option<crate::scan::Meta>,
    ) {
        let tree = if side {
            &mut self.tree_l
        } else {
            &mut self.tree_r
        };
        if let Some(row) = tree.rows.iter_mut().find(|r| r.rel == rel) {
            if let Some(m) = meta {
                row.size = m.size;
                row.modified = m.modified;
            }
        }
    }

    /// ¿La ruta relativa está excluida de la comparación actual?
    pub(crate) fn path_is_excluded(&self, rel: &Path) -> bool {
        Self::path_excluded_by(&self.excluded_paths, rel)
    }

    fn path_excluded_by(excluded: &BTreeSet<PathBuf>, rel: &Path) -> bool {
        !rel.as_os_str().is_empty()
            && excluded
                .iter()
                .any(|p| rel == p.as_path() || rel.starts_with(p))
    }

    /// Excluye una o varias rutas (archivos o carpetas) de la comparación
    /// actual, eliminando sus filas de ambos paneles al instante.
    pub(crate) fn exclude_paths<I>(&mut self, rels: I)
    where
        I: IntoIterator<Item = PathBuf>,
    {
        let mut count = 0usize;
        for rel in rels {
            if rel.as_os_str().is_empty() {
                continue;
            }
            // Si ya está cubierta por una exclusión existente no se duplica.
            if Self::path_excluded_by(&self.excluded_paths, &rel) {
                continue;
            }
            // Una carpeta excluida sustituye exclusiones hijas redundantes.
            self.excluded_paths.retain(|p| !p.starts_with(&rel));
            self.excluded_paths.insert(rel);
            count += 1;
        }
        if count == 0 {
            return;
        }
        self.apply_excluded_paths();
        self.msg = if count == 1 {
            crate::i18n::tr("Elemento excluido de la comparación").into()
        } else {
            crate::trf!("{count} elementos excluidos de la comparación", count = count)
        };
    }

    /// Quita de `entries` las rutas excluidas y recalcula qué carpetas
    /// contienen diferencias. Guarda una copia de las filas quitadas para
    /// poder restaurarlas al deshacer la exclusión. No relanza la comparación.
    pub(crate) fn filter_excluded_entries(&mut self, entries: Vec<Entry>) -> Vec<Entry> {
        if self.excluded_paths.is_empty() {
            return entries;
        }
        let mut kept: Vec<Entry> = Vec::with_capacity(entries.len());
        for e in entries {
            if Self::path_excluded_by(&self.excluded_paths, &e.rel) {
                self.cache_excluded_entry(e);
            } else {
                kept.push(e);
            }
        }
        Self::recompute_entry_diffs(&mut kept);
        kept
    }

    fn cache_excluded_entry(&mut self, entry: Entry) {
        if let Some(slot) = self
            .excluded_entries_cache
            .iter_mut()
            .find(|e| e.rel == entry.rel)
        {
            *slot = entry;
        } else {
            self.excluded_entries_cache.push(entry);
        }
    }

    /// Devuelve a la comparación actual las rutas indicadas que estaban
    /// excluidas, sin volver a comparar. Las filas se restauran desde la copia
    /// guardada al excluirlas.
    pub(crate) fn unexclude_paths<I>(&mut self, rels: I)
    where
        I: IntoIterator<Item = PathBuf>,
    {
        let mut removed = 0usize;
        for rel in rels {
            if self.excluded_paths.remove(&rel) {
                removed += 1;
            }
        }
        if removed == 0 {
            return;
        }

        let selected_rels: HashSet<PathBuf> = self
            .selected
            .iter()
            .filter_map(|&i| self.entries.get(i).map(|e| e.rel.clone()))
            .collect();
        let last_rel = self
            .last_clicked
            .and_then(|i| self.entries.get(i).map(|e| e.rel.clone()));

        let mut restored_root = false;
        let mut restored_any = false;
        let remaining = std::mem::take(&mut self.excluded_entries_cache);
        for entry in remaining {
            if Self::path_excluded_by(&self.excluded_paths, &entry.rel) {
                self.excluded_entries_cache.push(entry);
                continue;
            }
            if entry.depth == 0 {
                restored_root = true;
            }
            restored_any = true;
            if let Some(pos) = self.entries.iter().position(|e| e.rel == entry.rel) {
                self.entries[pos] = entry;
            } else {
                self.entries.push(entry);
            }
        }

        if restored_any {
            self.scan_index = None;
            crate::scan::sort_entries_like_explorer(&mut self.entries);
            Self::recompute_entry_diffs(&mut self.entries);
            self.selected = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| selected_rels.contains(&e.rel))
                .map(|(i, _)| i)
                .collect();
            self.last_clicked = last_rel.and_then(|r| self.entries.iter().position(|e| e.rel == r));
            self.entries_version = self.entries_version.wrapping_add(1);
            self.content_cache = None;
            if restored_root {
                // Mantiene sincronizado el árbol lateral cuando reaparece una
                // entrada de la raíz.
                self.fill_trees_from_entries();
            }
        }
        self.msg = if removed == 1 {
            crate::i18n::tr("Elemento incluido de nuevo en la comparación").into()
        } else {
            crate::trf!("{removed} elementos incluidos de nuevo en la comparación", removed = removed)
        };
    }

    fn recompute_entry_diffs(entries: &mut [Entry]) {
        let mut dirty: HashSet<PathBuf> = HashSet::new();
        for e in entries.iter() {
            if !e.excluded && e.status != Status::Same {
                for anc in e.rel.ancestors().skip(1) {
                    if anc.as_os_str().is_empty() {
                        break;
                    }
                    dirty.insert(anc.to_path_buf());
                }
            }
        }
        for e in entries.iter_mut() {
            if e.is_dir {
                e.has_diff = (!e.excluded && e.status != Status::Same)
                    || dirty.contains(&e.rel);
            } else {
                e.has_diff = !e.excluded && e.status != Status::Same;
            }
        }
    }

    /// Aplica las exclusiones actuales sobre las filas ya cargadas, ajusta la
    /// selección y limpia el árbol lateral sin tocar el hilo de comparación.
    pub(crate) fn apply_excluded_paths(&mut self) {
        if self.excluded_paths.is_empty() {
            return;
        }
        let has_removed = self
            .entries
            .iter()
            .any(|e| Self::path_excluded_by(&self.excluded_paths, &e.rel));
        if has_removed {
            self.scan_index = None;
            let excluded = self.excluded_paths.clone();
            let old = std::mem::take(&mut self.entries);
            let mut old_to_new = vec![None; old.len()];
            let mut kept = Vec::with_capacity(old.len());
            let mut removed = Vec::new();
            for (old_idx, e) in old.into_iter().enumerate() {
                if Self::path_excluded_by(&excluded, &e.rel) {
                    removed.push(e);
                    continue;
                }
                old_to_new[old_idx] = Some(kept.len());
                kept.push(e);
            }
            self.entries = kept;
            for e in removed {
                self.cache_excluded_entry(e);
            }
            Self::recompute_entry_diffs(&mut self.entries);
            self.selected = self
                .selected
                .iter()
                .filter_map(|&i| old_to_new.get(i).copied().flatten())
                .collect();
            self.last_clicked = self
                .last_clicked
                .and_then(|i| old_to_new.get(i).copied().flatten());
            self.entries_version = self.entries_version.wrapping_add(1);
            self.content_cache = None;
        }
        let excluded = self.excluded_paths.clone();
        self.tree_l
            .rows
            .retain(|r| !Self::path_excluded_by(&excluded, &r.rel));
        self.tree_r
            .rows
            .retain(|r| !Self::path_excluded_by(&excluded, &r.rel));
    }

    /// Sustituye una sola entrada de la comparación y recalcula el estado
    /// «contiene diferencias» de sus carpetas padre.
    pub(crate) fn apply_entry_update(&mut self, side: bool, entry: crate::scan::Entry) {
        if self.path_is_excluded(&entry.rel) {
            // Mantiene fresca la copia usada si luego se vuelve a incluir.
            self.cache_excluded_entry(entry);
            return;
        }
        let Some(idx) = self.entries.iter().position(|e| e.rel == entry.rel) else {
            return;
        };
        let rel = entry.rel.clone();
        let is_dir = entry.is_dir;
        let status = entry.status;
        let meta = if side {
            entry.left.clone()
        } else {
            entry.right.clone()
        };
        let excluded = entry.excluded;
        self.scan_index = None;
        self.entries[idx].left = entry.left;
        self.entries[idx].right = entry.right;
        self.entries[idx].is_dir = is_dir;
        self.entries[idx].status = status;
        self.entries[idx].text_diff = entry.text_diff;
        self.entries[idx].excluded = excluded;
        let self_diff = !excluded && status != Status::Same;
        let children_diff = is_dir
            && self.entries.iter().any(|e| {
                e.rel != rel
                    && e.rel.starts_with(&rel)
                    && !e.excluded
                    && e.status != Status::Same
            });
        self.entries[idx].has_diff = self_diff || children_diff;

        let mut parent = rel.parent();
        while let Some(p) = parent {
            if p.as_os_str().is_empty() {
                break;
            }
            if let Some(i) = self.entries.iter().position(|e| e.rel == p) {
                let has = (!self.entries[i].excluded && self.entries[i].status != Status::Same)
                    || self.entries.iter().any(|e| {
                        e.rel != p
                            && e.rel.starts_with(p)
                            && !e.excluded
                            && e.status != Status::Same
                    });
                self.entries[i].has_diff = has;
            }
            parent = p.parent();
        }

        // Si el árbol de ese lado ya tiene cargada la fila, se actualiza en el
        // sitio (sin reconstruir ni perder las carpetas desplegadas).
        if let Some(m) = meta {
            let tree = if side {
                &mut self.tree_l
            } else {
                &mut self.tree_r
            };
            if let Some(row) = tree.rows.iter_mut().find(|r| r.rel == rel) {
                row.size = m.size;
                row.modified = m.modified;
                row.is_dir = is_dir;
            }
        }
        // El filtro «Solo contenido» se recalcula de forma perezosa en memoria.
        self.content_cache = None;
    }

    /// Quita una fila que ya no debe mostrarse (archivo eliminado o excluido
    /// por el filtro de texto) y actualiza las carpetas padre.
    pub(crate) fn remove_entry(&mut self, rel: &std::path::Path) {
        let Some(pos) = self.entries.iter().position(|e| e.rel == rel) else {
            return;
        };
        self.entries.remove(pos);
        self.scan_index = None;
        self.selected = self
            .selected
            .iter()
            .filter_map(|&i| match i.cmp(&pos) {
                std::cmp::Ordering::Less => Some(i),
                std::cmp::Ordering::Equal => None,
                std::cmp::Ordering::Greater => Some(i - 1),
            })
            .collect();
        self.last_clicked = self.last_clicked.and_then(|i| match i.cmp(&pos) {
            std::cmp::Ordering::Less => Some(i),
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => Some(i - 1),
        });
        let mut parent = rel.parent();
        while let Some(p) = parent {
            if p.as_os_str().is_empty() {
                break;
            }
            if let Some(i) = self.entries.iter().position(|e| e.rel == p) {
                let has = (!self.entries[i].excluded && self.entries[i].status != Status::Same)
                    || self.entries.iter().any(|e| {
                        e.rel != p
                            && e.rel.starts_with(p)
                            && !e.excluded
                            && e.status != Status::Same
                    });
                self.entries[i].has_diff = has;
            }
            parent = p.parent();
        }
        self.content_cache = None;
    }
}
