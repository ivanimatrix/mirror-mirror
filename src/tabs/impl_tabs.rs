use super::*;
// ───────────────────────────── Gestión de pestañas ─────────────────────────────

impl App {
    pub fn tab_index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    /// Construye el origen de un sitio guardado, recuperando la contraseña del llavero
    /// si el sitio la recuerda. Reutiliza la misma lógica que el formulario de carpetas.
    pub(super) fn spec_from_site(site: &Profile) -> Result<Spec, String> {
        let mut cfg = crate::SourceCfg::new();
        let mut p = site.clone();
        p.name = format!("sitio:{}", site.name);
        if let Some(note) = cfg.apply_profile(&p) {
            return Err(note);
        }
        if cfg.secret().is_some_and(|s| s.is_empty()) {
            return Err(format!(
                "El sitio «{}» necesita contraseña: cárgalo primero en la pestaña Carpetas",
                site.name
            ));
        }
        cfg.to_spec()
    }

    /// Abre (o activa, si ya estaba abierta) la comparación de dos archivos.
    pub fn open_tab(&mut self, left: FileRef, right: FileRef, ctx: &egui::Context) {
        let (kl, kr) = (left.key(), right.key());
        if let Some(i) = self
            .tabs
            .iter()
            .position(|t| t.left.key() == kl && t.right.key() == kr)
        {
            self.active = i + 1;
            return;
        }
        self.next_tab_id += 1;
        let rx = spawn_load(&left, &right, ctx);
        self.tabs.push(FileTab {
            id: self.next_tab_id,
            left,
            right,
            diff: None,
            rx: Some(rx),
            hl_rx: None,
            hl_done: false,
            hl_version: 0,
            stamp_l: None,
            stamp_r: None,
            ext_l: false,
            ext_r: false,
        });
        self.active = self.tabs.len();
    }

    /// Abre en una pestaña el archivo de una fila de la comparación de carpetas.
    pub fn open_entry_tab(&mut self, i: usize, ctx: &egui::Context) {
        let (Some(sl), Some(sr)) = (self.spec_l.clone(), self.spec_r.clone()) else {
            return;
        };
        let Some(e) = self.entries.get(i) else {
            return;
        };
        let left = FileRef {
            spec: sl,
            rel: e.rel.clone(),
            exists: e.left.is_some(),
        };
        let right = FileRef {
            spec: sr,
            rel: e.rel.clone(),
            exists: e.right.is_some(),
        };
        self.open_tab(left, right, ctx);
    }

    pub fn reload_tab(&mut self, id: u64, ctx: &egui::Context) {
        let Some(i) = self.tab_index(id) else {
            return;
        };
        let (l, r) = (self.tabs[i].left.clone(), self.tabs[i].right.clone());
        self.tabs[i].diff = None;
        self.tabs[i].hl_rx = None;
        self.tabs[i].hl_done = false;
        self.tabs[i].rx = Some(spawn_load(&l, &r, ctx));
    }

    /// Recarga las pestañas (sin cambios pendientes) que muestran este archivo.
    pub fn reload_matching(&mut self, file: &FileRef, except: Option<u64>, ctx: &egui::Context) {
        let k = file.key();
        let ids: Vec<u64> = self
            .tabs
            .iter()
            .filter(|t| {
                Some(t.id) != except && !t.dirty() && (t.left.key() == k || t.right.key() == k)
            })
            .map(|t| t.id)
            .collect();
        for id in ids {
            self.reload_tab(id, ctx);
        }
    }

    /// Recibe los archivos que terminaron de cargarse y el resaltado en segundo plano.
    pub fn poll_tabs(&mut self, ctx: &egui::Context) {
        let (all, context, hl) = (self.diff_show_all, self.diff_context, self.diff_highlight);
        let (wrap, semantic) = (self.diff_wrap, self.diff_semantic);
        let mut repaint = false;
        for t in self.tabs.iter_mut() {
            match t.rx.as_ref().map(|rx| rx.try_recv()) {
                Some(Ok(mut dv)) => {
                    dv.set_view(all, context);
                    dv.highlight = hl;
                    dv.wrap = wrap;
                    dv.set_semantic(semantic, &t.left.name(), &t.right.name());
                    t.diff = Some(dv);
                    t.rx = None;
                    t.hl_done = false;
                    t.hl_rx = None;
                    t.reset_stamps();
                }
                Some(Err(TryRecvError::Disconnected)) => {
                    t.diff = Some(DiffView::with_note("No se pudo cargar el archivo".into()));
                    t.rx = None;
                    t.hl_done = true;
                    t.reset_stamps();
                }
                _ => {}
            }
            if let Some(rx) = t.hl_rx.as_ref() {
                match rx.try_recv() {
                    Ok((l, r)) => {
                        if let Some(d) = t.diff.as_mut() {
                            d.set_highlight(l, r);
                        }
                        let stale = t
                            .diff
                            .as_ref()
                            .is_some_and(|d| d.edit_version != t.hl_version);
                        t.hl_rx = None;
                        t.hl_done = !stale;
                        repaint = true;
                    }
                    Err(TryRecvError::Disconnected) => {
                        t.hl_rx = None;
                        t.hl_done = true;
                    }
                    Err(TryRecvError::Empty) => {}
                }
            }
        }
        if repaint {
            self.ctx_repaint(ctx);
        }
    }

    /// Pide repintar (el resaltado llegó tarde).
    fn ctx_repaint(&self, ctx: &egui::Context) {
        ctx.request_repaint();
    }

    /// Recarga un solo lado porque cambió en disco. Las ediciones del otro lado se conservan.
    pub fn reload_side(&mut self, id: u64, left: bool, ctx: &egui::Context) {
        let Some(i) = self.tab_index(id) else {
            return;
        };
        let mut f = if left {
            self.tabs[i].left.clone()
        } else {
            self.tabs[i].right.clone()
        };
        if let Some(p) = f.local_path() {
            f.exists = std::fs::metadata(&p).map(|m| m.is_file()).unwrap_or(false);
        }
        match load_side(&f) {
            Ok(side) => {
                let stamp = f.local_path().and_then(|p| file_stamp(&p));
                if let Some(d) = self.tabs[i].diff.as_mut() {
                    match &side {
                        Some(s) => d.reload_side(left, &s.text, true, Some(s.info.clone()), s.utf8),
                        None => d.reload_side(left, "", false, None, true),
                    }
                }
                if left {
                    self.tabs[i].left.exists = f.exists;
                    self.tabs[i].stamp_l = stamp;
                    self.tabs[i].ext_l = false;
                } else {
                    self.tabs[i].right.exists = f.exists;
                    self.tabs[i].stamp_r = stamp;
                    self.tabs[i].ext_r = false;
                }
                self.tabs[i].hl_done = false;
                self.tabs[i].hl_rx = None;
                self.msg = "Archivo recargado desde el disco".into();
            }
            Err(m) => {
                // Si no se puede leer (binario, permisos…), se acepta la firma actual
                // para no preguntar en bucle; el mensaje explica lo que pasó.
                let stamp = f.local_path().and_then(|p| file_stamp(&p));
                if left {
                    self.tabs[i].stamp_l = stamp;
                    self.tabs[i].ext_l = false;
                } else {
                    self.tabs[i].stamp_r = stamp;
                    self.tabs[i].ext_r = false;
                }
                self.msg = format!("No se pudo recargar el archivo: {m}");
            }
        }
        ctx.request_repaint();
    }

    /// Vigila los archivos locales abiertos y avisa si otro programa los modificó.
    /// Solo se pregunta por la pestaña que tiene el foco.
    pub fn poll_external_changes(&mut self, ctx: &egui::Context) {
        let has_local = self.tabs.iter().any(|t| {
            t.diff.as_ref().is_some_and(|d| d.note.is_none())
                && (t.left.local_path().is_some() || t.right.local_path().is_some())
        });
        if !has_local {
            return;
        }
        // Mientras guardamos nosotros mismos, el archivo cambia por una razón conocida.
        if self.copying || self.pending_save.is_some() {
            return;
        }
        // Sin interacción también hay que repintar para poder revisar el disco.
        ctx.request_repaint_after(Duration::from_secs(1));
        let now = Instant::now();
        if let Some(prev) = self.last_watch {
            if now.duration_since(prev) < Duration::from_secs(1) {
                return;
            }
        }
        self.last_watch = Some(now);

        // El aviso pertenece a una pestaña: si el usuario cambia de pestaña, se oculta.
        if let Some(c) = &self.ext_prompt {
            let active_id = self
                .active
                .checked_sub(1)
                .and_then(|i| self.tabs.get(i))
                .map(|t| t.id);
            if active_id != Some(c.tab_id) {
                self.ext_prompt = None;
            }
        }

        let mut found: Option<ExtChange> = None;
        for (i, t) in self.tabs.iter_mut().enumerate() {
            if t.diff.is_none() || t.rx.is_some() {
                continue;
            }
            // Binarios, archivos demasiado grandes o errores: no hay texto que recargar.
            if t.diff.as_ref().is_some_and(|d| d.note.is_some()) {
                continue;
            }
            if let Some(p) = t.left.local_path() {
                if file_stamp(&p) != t.stamp_l {
                    t.ext_l = true;
                }
            }
            if let Some(p) = t.right.local_path() {
                if file_stamp(&p) != t.stamp_r {
                    t.ext_r = true;
                }
            }
            if (t.ext_l || t.ext_r)
                && self.ext_prompt.is_none()
                && self.active == i + 1
                && found.is_none()
            {
                found = Some(ExtChange {
                    tab_id: t.id,
                    left: t.ext_l,
                    right: t.ext_r,
                });
            }
        }
        if let Some(c) = found {
            self.ext_prompt = Some(c);
        }
    }

    /// El usuario decidió no recargar: se acepta el estado actual del disco como referencia.
    pub fn dismiss_external_change(&mut self, tab_id: u64) {
        if let Some(i) = self.tab_index(tab_id) {
            self.tabs[i].reset_stamps();
        }
        self.ext_prompt = None;
    }

    /// Recarga los lados indicados y cierra el aviso.
    pub fn accept_external_change(&mut self, ctx: &egui::Context) {
        let Some(c) = self.ext_prompt.take() else {
            return;
        };
        if c.left {
            self.reload_side(c.tab_id, true, ctx);
        }
        if c.right {
            self.reload_side(c.tab_id, false, ctx);
        }
    }

    pub fn request_close(&mut self, id: u64, ctx: &egui::Context) {
        let Some(i) = self.tab_index(id) else {
            return;
        };
        if self.tabs[i].dirty() {
            self.tab_confirm = Some(TabConfirm::Close(id));
        } else {
            self.close_tab(id, ctx);
        }
    }

    pub fn close_tab(&mut self, id: u64, ctx: &egui::Context) {
        let Some(i) = self.tab_index(id) else {
            return;
        };
        let idx = i + 1;
        self.tabs.remove(i);
        if self.active == idx {
            self.active = idx - 1;
        } else if self.active > idx {
            self.active -= 1;
        }
        if self.active == 0 && self.stale {
            self.stale = false;
            self.refresh(ctx);
        }
    }

    /// Cambia el archivo de un lado de la pestaña por otro cualquiera.
    pub fn change_file(&mut self, id: u64, left: bool, new: FileRef, ctx: &egui::Context) {
        let Some(i) = self.tab_index(id) else {
            return;
        };
        if self.tabs[i].diff.as_ref().is_some_and(|d| d.dirty(left)) {
            self.tab_confirm = Some(TabConfirm::Change { id, left, new });
            return;
        }
        self.apply_change(id, left, new, ctx);
    }

    pub(super) fn apply_change(&mut self, id: u64, left: bool, new: FileRef, ctx: &egui::Context) {
        let Some(i) = self.tab_index(id) else {
            return;
        };
        if left {
            self.tabs[i].left = new;
        } else {
            self.tabs[i].right = new;
        }
        self.reload_tab(id, ctx);
    }
}
