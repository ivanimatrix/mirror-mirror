use super::*;
impl App {
    pub(super) fn apply_tree_font(
        &mut self,
        ctx: &egui::Context,
        path: Option<String>,
        index: u32,
        name: Option<String>,
    ) {
        let file_source = self
            .file_font_path
            .as_deref()
            .map(|path| (path, self.file_font_index));
        let tree_source = path.as_deref().map(|path| (path, index));
        let (tree_loaded, file_loaded) = crate::install_fonts_with(ctx, tree_source, file_source);
        if !file_loaded {
            self.file_font_path = None;
            self.file_font_index = 0;
            self.file_font_name = None;
        }

        match path {
            Some(path) if tree_loaded => {
                self.tree_font_path = Some(path);
                self.tree_font_index = index;
                self.tree_font_name = name;
                self.preferences_error = None;
            }
            Some(_) => {
                self.tree_font_path = None;
                self.tree_font_index = 0;
                self.tree_font_name = None;
                self.preferences_error = Some(crate::i18n::tr("No se pudo cargar la fuente seleccionada.").into());
            }
            None => {
                self.tree_font_path = None;
                self.tree_font_index = 0;
                self.tree_font_name = None;
                self.preferences_error = None;
            }
        }
        // Las definiciones nuevas se aplican al comenzar el próximo fotograma.
        self.tree_font_loaded = false;
        self.file_font_loaded = false;
        self.fonts_pending = true;
        ctx.request_repaint();
        self.save_preferences();
    }

    pub(super) fn apply_file_font(
        &mut self,
        ctx: &egui::Context,
        path: Option<String>,
        index: u32,
        name: Option<String>,
    ) {
        let tree_source = self
            .tree_font_path
            .as_deref()
            .map(|path| (path, self.tree_font_index));
        let file_source = path.as_deref().map(|path| (path, index));
        let (tree_loaded, file_loaded) = crate::install_fonts_with(ctx, tree_source, file_source);
        if !tree_loaded {
            self.tree_font_path = None;
            self.tree_font_index = 0;
            self.tree_font_name = None;
        }

        match path {
            Some(path) if file_loaded => {
                self.file_font_path = Some(path);
                self.file_font_index = index;
                self.file_font_name = name;
                self.preferences_error = None;
            }
            Some(_) => {
                self.file_font_path = None;
                self.file_font_index = 0;
                self.file_font_name = None;
                self.preferences_error = Some(crate::i18n::tr("No se pudo cargar la fuente seleccionada.").into());
            }
            None => {
                self.file_font_path = None;
                self.file_font_index = 0;
                self.file_font_name = None;
                self.preferences_error = None;
            }
        }
        // Las definiciones nuevas se aplican al comenzar el próximo fotograma.
        self.tree_font_loaded = false;
        self.file_font_loaded = false;
        self.fonts_pending = true;
        self.invalidate_file_layouts();
        ctx.request_repaint();
        self.save_preferences();
    }

    pub(crate) fn invalidate_file_layouts(&mut self) {
        for tab in &mut self.tabs {
            if let Some(diff) = tab.diff.as_mut() {
                diff.invalidate_layout();
            }
        }
    }

    pub(crate) fn save_preferences(&mut self) {
        #[cfg(not(test))]
        {
            let preferences = Preferences {
                dark: self.dark,
                theme_mode: self.theme_mode,
                density_mode: self.density_mode,
                language: self.language,
                tree_font_path: self.tree_font_path.clone(),
                tree_font_name: self.tree_font_name.clone(),
                tree_font_index: self.tree_font_index,
                tree_font_size: self.tree_font_size,
                file_font_path: self.file_font_path.clone(),
                file_font_name: self.file_font_name.clone(),
                file_font_index: self.file_font_index,
                file_font_size: self.file_font_size,
            };
            self.preferences_error = preferences
                .save()
                .err()
                .map(|error| crate::trf!("No se pudieron guardar las preferencias: {error}", error = error));
        }
    }

    pub(super) fn poll_font_scan(&mut self) {
        let Some(receiver) = self.font_scan_rx.take() else {
            return;
        };
        match receiver.try_recv() {
            Ok(fonts) => {
                self.font_choices = Some(fonts);
                self.font_scanning = false;
            }
            Err(TryRecvError::Empty) => {
                self.font_scan_rx = Some(receiver);
            }
            Err(TryRecvError::Disconnected) => {
                self.font_scanning = false;
                self.font_choices = Some(Vec::new());
            }
        }
    }

    pub(super) fn ensure_font_scan(&mut self, ctx: &egui::Context) {
        if self.font_choices.is_some() || self.font_scan_rx.is_some() {
            return;
        }
        self.start_font_scan(ctx);
    }

    pub(super) fn restart_font_scan(&mut self, ctx: &egui::Context) {
        self.font_scan_rx = None;
        self.font_choices = None;
        self.font_scanning = false;
        self.start_font_scan(ctx);
    }

    pub(super) fn start_font_scan(&mut self, ctx: &egui::Context) {
        self.font_scanning = true;
        if cfg!(test) {
            self.font_choices = Some(Vec::new());
            self.font_scanning = false;
            return;
        }
        let (tx, rx) = channel();
        self.font_scan_rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let fonts = detect_system_fonts();
            let _ = tx.send(fonts);
            ctx.request_repaint();
        });
    }
}
