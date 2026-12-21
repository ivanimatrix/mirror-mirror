use super::*;
impl App {
    // ───────────── Cargar un sitio en un lado ─────────────

    /// Rellena un lado con un sitio guardado y, si no falta la contraseña, lista su contenido.
    pub fn apply_site(&mut self, left: bool, idx: usize, ctx: &egui::Context) {
        self.db_compare_open = false;
        self.db_ui.leave();
        let Some(site) = self.sites.get(idx).cloned() else {
            return;
        };
        let mut p = site.clone();
        p.name = crate::vault::site_key(&site.name);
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
            p.name = crate::vault::site_key(&s.name);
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

    pub(super) fn save_site_editor(&mut self) {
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

        let key = crate::vault::site_key(&name);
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
                            profiles::load_secret(&crate::vault::site_key(o))
                                .ok()
                                .flatten()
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
                let _ = profiles::delete_secret(&crate::vault::site_key(o));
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

    pub(crate) fn delete_site(&mut self, i: usize) {
        if i >= self.sites.len() {
            return;
        }
        let name = self.sites[i].name.clone();
        let _ = profiles::delete_secret(&crate::vault::site_key(&name));
        self.sites.remove(i);
        self.msg = match profiles::save_sites(&self.sites) {
            Ok(()) => format!("Sitio «{name}» borrado"),
            Err(e) => format!("No se pudo actualizar los sitios: {e}"),
        };
    }

    pub(super) fn open_session_editor(&mut self, index: Option<usize>) {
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

    pub(super) fn save_session_editor(&mut self) {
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
            text_exclusions_l: self.text_exclusions_l.clone(),
            text_exclusions_r: self.text_exclusions_r.clone(),
            diff_exclusions_l: self.diff_exclusions_l.clone(),
            diff_exclusions_r: self.diff_exclusions_r.clone(),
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

    pub(super) fn delete_session_at(&mut self, i: usize) {
        if i >= self.sessions.len() {
            return;
        }
        let name = self.sessions[i].name.clone();
        for tag in ["izq", "der"] {
            let _ = profiles::delete_secret(&crate::vault::session_key(&name, tag));
        }
        self.sessions.remove(i);
        self.msg = match profiles::save_sessions(&self.sessions) {
            Ok(()) => format!("Sesión «{name}» borrada"),
            Err(e) => format!("No se pudo actualizar las sesiones: {e}"),
        };
    }
}
