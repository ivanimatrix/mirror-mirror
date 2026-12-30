use super::*;
impl App {
    /// Los dos listados, lado a lado.
    pub fn tree_panes(&mut self, ui: &mut Ui) {
        let mut back_to_table = false;
        if !self.entries.is_empty() && self.tree_mode && self.tree_from_listing {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(crate::i18n::tr("Cambiaste una carpeta: se muestra su contenido. Pulsa «Comparar» para compararlas."))
                        .color(warn_color(ui.visuals().dark_mode))
                        .size(12.5),
                );
                if ui.button(crate::i18n::tr("Ver la comparación anterior")).clicked() {
                    back_to_table = true;
                }
            });
        } else if self.tree_l.rows.is_empty()
            && self.tree_r.rows.is_empty()
            && !self.tree_l.loading
            && !self.tree_r.loading
        {
            ui.add_space(8.0);
            ui.vertical_centered(|ui| {
                if self.scanning {
                    ui.heading(crate::i18n::tr("Comparando…"));
                } else {
                    ui.heading(crate::i18n::tr("Elige una carpeta a cada lado"));
                    ui.label(
                        RichText::new(crate::i18n::tr("Su contenido se lista al instante. Después pulsa «Comparar». Pueden ser carpetas locales o servidores SFTP/FTP."))
                            .weak(),
                    );
                }
            });
            ui.add_space(6.0);
        }
        if back_to_table {
            self.tree_mode = false;
            return;
        }

        if !ui.ctx().wants_keyboard_input()
            && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::F))
            && self.search_prompt.is_none()
        {
            self.search_prompt = Some(crate::SearchPrompt::new());
        }

        // Barra de acciones del árbol: filtro, .gitignore, expandir/contraer y comparar.
        // En modo árbol se prioriza la carpeta del formulario (lo que se está
        // listando), con la de la comparación como respaldo.
        let writable_l = if self.tree_mode {
            self.cfg_l
                .to_spec()
                .ok()
                .map(|s| s.writable())
                .or_else(|| self.spec_l.as_ref().map(|s| s.writable()))
                .unwrap_or(false)
        } else {
            self.spec_l
                .as_ref()
                .map(|s| s.writable())
                .or_else(|| self.cfg_l.to_spec().ok().map(|s| s.writable()))
                .unwrap_or(false)
        };
        let writable_r = if self.tree_mode {
            self.cfg_r
                .to_spec()
                .ok()
                .map(|s| s.writable())
                .or_else(|| self.spec_r.as_ref().map(|s| s.writable()))
                .unwrap_or(false)
        } else {
            self.spec_r
                .as_ref()
                .map(|s| s.writable())
                .or_else(|| self.cfg_r.to_spec().ok().map(|s| s.writable()))
                .unwrap_or(false)
        };
        let mut want_delete: Option<Option<bool>> = None;
        let mut clear_sel = false;
        let mut sel_all = false;
        let mut expand_all = false;
        let mut collapse_all = false;

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(crate::i18n::tr("selecciona una carpeta a cada lado y compara cuando quieras"))
                    .weak()
                    .size(11.5),
            );
            ui.add_space(6.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.tree_filter)
                    .desired_width(250.0)
                    .hint_text(crate::i18n::tr("Filtrar lo listado…")),
            )
            .on_hover_text(
                crate::i18n::tr("Filtra las filas ya cargadas. Ctrl+F abre el buscador de carpetas y archivos."),
            );
            if !self.tree_filter.is_empty()
                && ui
                    .small_button("×")
                    .on_hover_text(crate::i18n::tr("Quitar filtro"))
                    .clicked()
            {
                self.tree_filter.clear();
            }
            // Opción de comparación: solo cuando ya hay una comparación generada.
            if !self.entries.is_empty() {
                ui.add_enabled(
                    !self.entries.is_empty(),
                    egui::Checkbox::new(&mut self.tree_only_diff, crate::i18n::tr("Solo diferencias")),
                )
                .on_hover_text(crate::i18n::tr("Oculta las filas idénticas: deja solo lo que cambia entre lados"));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let has_rows = !self.tree_l.rows.is_empty() || !self.tree_r.rows.is_empty();
                if ui
                    .add_enabled(has_rows, egui::Button::new(crate::i18n::tr("Contraer")))
                    .on_hover_text(crate::i18n::tr("Contrae todas las carpetas de ambos lados"))
                    .clicked()
                {
                    collapse_all = true;
                }
                if ui
                    .add_enabled(has_rows, egui::Button::new(crate::i18n::tr("Expandir")))
                    .on_hover_text(crate::i18n::tr("Expande todas las carpetas de ambos lados (carga diferida)"))
                    .clicked()
                {
                    expand_all = true;
                }
            });
        });

        if expand_all {
            for t in [&mut self.tree_l, &mut self.tree_r] {
                t.expand_all = true;
                t.expanded
                    .extend(t.rows.iter().filter(|r| r.is_dir).map(|r| r.rel.clone()));
            }
        }
        if collapse_all {
            for t in [&mut self.tree_l, &mut self.tree_r] {
                t.expand_all = false;
                t.expanded.clear();
            }
        }

        // Segunda fila: creación y selección. Se mantienen todas las acciones
        // que ya existían, pero separadas del filtro y de la navegación.
        let mut actions_diff_btn: Option<PathBuf> = None;
        let mut pending_diff: Option<PathBuf> = None;
        ui.horizontal_wrapped(|ui| {
            let mut root_manage: Option<ManagePrompt> = None;
            ui.menu_button(crate::i18n::tr("Nuevo"), |ui| {
                if ui
                    .add_enabled(writable_l, egui::Button::new(crate::i18n::tr("Carpeta en la izquierda…")))
                    .clicked()
                {
                    root_manage = Some(ManagePrompt {
                        left: true,
                        act: ManageAct::NewDir,
                        rel: PathBuf::new(),
                        name: String::new(),
                        is_dir: true,
                        error: None,
                        focus: true,
                    });
                    ui.close_menu();
                }
                if ui
                    .add_enabled(writable_r, egui::Button::new(crate::i18n::tr("Carpeta en la derecha…")))
                    .clicked()
                {
                    root_manage = Some(ManagePrompt {
                        left: false,
                        act: ManageAct::NewDir,
                        rel: PathBuf::new(),
                        name: String::new(),
                        is_dir: true,
                        error: None,
                        focus: true,
                    });
                    ui.close_menu();
                }
                ui.separator();
                if ui
                    .add_enabled(writable_l, egui::Button::new(crate::i18n::tr("Archivo en la izquierda…")))
                    .clicked()
                {
                    root_manage = Some(ManagePrompt {
                        left: true,
                        act: ManageAct::NewFile,
                        rel: PathBuf::new(),
                        name: String::new(),
                        is_dir: false,
                        error: None,
                        focus: true,
                    });
                    ui.close_menu();
                }
                if ui
                    .add_enabled(writable_r, egui::Button::new(crate::i18n::tr("Archivo en la derecha…")))
                    .clicked()
                {
                    root_manage = Some(ManagePrompt {
                        left: false,
                        act: ManageAct::NewFile,
                        rel: PathBuf::new(),
                        name: String::new(),
                        is_dir: false,
                        error: None,
                        focus: true,
                    });
                    ui.close_menu();
                }
            })
            .response
            .on_hover_text(crate::i18n::tr("Crea una carpeta o un archivo en la raíz de un lado"));
            if let Some(p) = root_manage {
                self.manage_prompt = Some(p);
            }
            ui.separator();
            ui.label(crate::trf!("{} seleccionados", _0 = self.tree_selected.len()));
            let any = !self.tree_selected.is_empty() && (writable_l || writable_r);
            let del_btn = ui
                .add_enabled(any, egui::Button::new(crate::i18n::tr("Borrar selección…")))
                .on_hover_text(crate::i18n::tr("Borra de un lado o de ambos los archivos y carpetas seleccionados"));
            #[cfg(test)]
            {
                self.dbg.toolbar_delete = Some(del_btn.rect);
            }
            if del_btn.clicked() {
                want_delete = Some(None);
            }
            if ui
                .add_enabled(!self.tree_selected.is_empty(), egui::Button::new(crate::i18n::tr("Limpiar")))
                .clicked()
            {
                clear_sel = true;
            }
            if ui
                .button(crate::i18n::tr("Seleccionar todo"))
                .on_hover_text(crate::i18n::tr("Selecciona todos los elementos de ambos lados (también Ctrl+A)"))
                .clicked()
            {
                sel_all = true;
            }
            let single_both = self.tree_selected.len() == 1
                && self.tree_selected.iter().next().is_some_and(|rel| {
                    self.entries
                        .iter()
                        .any(|e| &e.rel == rel && e.left.is_some() && e.right.is_some())
                });
            if ui
                .add_enabled(single_both, egui::Button::new(crate::i18n::tr("Ver diferencias")))
                .on_hover_text(
                    crate::i18n::tr("Abre la comparación del elemento seleccionado (también Enter o doble clic)"),
                )
                .clicked()
            {
                if let Some(rel) = self.tree_selected.iter().next().cloned() {
                    actions_diff_btn = Some(rel);
                }
            }
        });
        if let Some(rel) = actions_diff_btn {
            pending_diff = Some(rel);
        }
        if clear_sel {
            self.tree_selected.clear();
            self.tree_anchor = None;
        }
        let ctrl_a = !ui.ctx().wants_keyboard_input()
            && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::A));
        if sel_all || ctrl_a {
            self.tree_selected.clear();
            for r in self.tree_l.rows.iter().chain(self.tree_r.rows.iter()) {
                self.tree_selected.insert(r.rel.clone());
            }
            self.tree_anchor = None;
        }
        // Tecla Supr: borrar la selección del árbol.
        if !self.tree_selected.is_empty()
            && (writable_l || writable_r)
            && !ui.ctx().wants_keyboard_input()
            && ui.input(|i| i.key_pressed(egui::Key::Delete))
        {
            want_delete = Some(None);
        }
        ui.add_space(2.0);
        ui.label(
            RichText::new(
                crate::i18n::tr("Clic: seleccionar y enlazar el otro panel · Doble clic: diferencias · Enter: ver diferencias · Ctrl+clic: varios · Mayús+clic: rango · Clic derecho: acciones · Supr: borrar"),
            )
            .weak()
            .size(11.5),
        );

        let entries = &self.entries;
        let diffs = paths_with_diffs(entries);
        let statuses: HashMap<PathBuf, Status> =
            entries.iter().map(|e| (e.rel.clone(), e.status)).collect();
        let can_l = writable_l;
        let can_r = writable_r;
        let info_l = self.tree_pane_info(true);
        let info_r = self.tree_pane_info(false);
        let filter = self.tree_filter.clone();
        // Sin comparación previa no hay diferencias que filtrar.
        let only_diff = self.tree_only_diff && !entries.is_empty();

        // Filtro por panel de referencia: el lado opuesto solo muestra lo que
        // también existe en el lado elegido.
        let present: HashSet<PathBuf> = entries
            .iter()
            .filter(|e| side_matches(e, self.diff_side))
            .map(|e| e.rel.clone())
            .collect();
        let mut rows_l = self.tree_l.rows.clone();
        let mut rows_r = self.tree_r.rows.clone();
        match self.diff_side {
            DiffSide::Both => {}
            DiffSide::Left => rows_r.retain(|r| present.contains(&r.rel)),
            DiffSide::Right => rows_l.retain(|r| present.contains(&r.rel)),
        }

        // Aplica filtro .gitignore antes de mostrar.
        let filtered_l = filter_gitignored(
            &rows_l,
            self.tree_l.gitignore.as_ref(),
            self.tree_l.hide_gitignored,
        );
        let filtered_r = filter_gitignored(
            &rows_r,
            self.tree_r.gitignore.as_ref(),
            self.tree_r.hide_gitignored,
        );

        // Guardamos las filas filtradas temporalmente para el árbol.
        let orig_l = std::mem::replace(&mut self.tree_l.rows, filtered_l);
        let orig_r = std::mem::replace(&mut self.tree_r.rows, filtered_r);

        let mut actions = TreeActions::default();
        if let Some(rel) = pending_diff {
            actions.diff = Some(rel);
        }
        // Enter: abre la diferencia del único elemento seleccionado (como en la tabla).
        if !ui.ctx().wants_keyboard_input()
            && ui.input(|i| i.key_pressed(egui::Key::Enter))
            && self.tree_selected.len() == 1
        {
            if let Some(rel) = self.tree_selected.iter().next().cloned() {
                if entries
                    .iter()
                    .any(|e| e.rel == rel && e.left.is_some() && e.right.is_some())
                {
                    actions.diff = Some(rel);
                }
            }
        }
        // Enlace entre paneles: cada lado pide desplazar al contraparte.
        let mut link_right: Option<PathBuf> = None;
        let mut link_left: Option<PathBuf> = None;
        let tree_font = self.tree_font();
        let tree_row_h = crate::ui::DensityMetrics::from_mode(self.density_mode).row_height
            + (tree_font.size - 13.0).max(0.0) * 1.9;
        ui.columns(2, |c| {
            tree_side(
                &mut c[0],
                "arbol_izq",
                crate::i18n::tr("IZQ"),
                &mut self.tree_l,
                &diffs,
                &statuses,
                entries,
                true,
                can_l,
                can_r,
                &info_l,
                &filter,
                &mut self.tree_selected,
                &mut self.tree_anchor,
                &mut want_delete,
                &mut actions,
                only_diff,
                &mut link_right,
                &tree_font,
                tree_row_h,
                #[cfg(test)]
                &mut self.dbg.rows,
            );
            tree_side(
                &mut c[1],
                "arbol_der",
                crate::i18n::tr("DER"),
                &mut self.tree_r,
                &diffs,
                &statuses,
                entries,
                false,
                can_l,
                can_r,
                &info_r,
                &filter,
                &mut self.tree_selected,
                &mut self.tree_anchor,
                &mut want_delete,
                &mut actions,
                only_diff,
                &mut link_left,
                &tree_font,
                tree_row_h,
                #[cfg(test)]
                &mut self.dbg.rows,
            );
        });
        // Desplaza y abre el camino del contraparte para que la fila quede a la vista.
        for (rel, tree) in [
            (link_right, &mut self.tree_r),
            (link_left, &mut self.tree_l),
        ] {
            if let Some(rel) = rel {
                let mut parent = rel.parent();
                while let Some(p) = parent {
                    if p.as_os_str().is_empty() {
                        break;
                    }
                    tree.expanded.insert(p.to_path_buf());
                    parent = p.parent();
                }
                tree.scroll_to = Some(rel);
            }
        }

        // Restauramos las filas originales.
        self.tree_l.rows = orig_l;
        self.tree_r.rows = orig_r;
        // Carga diferida: pide el contenido de las carpetas recién desplegadas.
        let ctx = ui.ctx().clone();
        self.ensure_tree_loaded(true, &ctx);
        self.ensure_tree_loaded(false, &ctx);

        // Acciones pedidas desde el menú contextual del árbol.
        if let Some(p) = actions.manage {
            self.manage_prompt = Some(p);
        }
        if let Some(from_left) = actions.copy {
            if self.busy() {
                self.msg = crate::i18n::tr("Hay una operación en curso").into();
            } else {
                let idxs: BTreeSet<usize> = self
                    .entries
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| {
                        self.tree_selected.contains(&e.rel)
                            && if from_left {
                                e.left.is_some()
                            } else {
                                e.right.is_some()
                            }
                    })
                    .map(|(i, _)| i)
                    .collect();
                if idxs.is_empty() {
                    self.msg = crate::i18n::tr("Selecciona algún elemento comparado para copiarlo").into();
                } else {
                    self.selected = idxs;
                    self.last_clicked = None;
                    self.request_copy(from_left, false);
                }
            }
        }
        if let Some(rel) = actions.diff {
            if let Some(i) = self
                .entries
                .iter()
                .position(|e| e.rel == rel && e.left.is_some() && e.right.is_some())
            {
                let ctx = ui.ctx().clone();
                self.open_entry_tab(i, &ctx);
            }
        }
        if let Some((left, rel)) = actions.properties {
            let props = {
                let spec = if left { &self.spec_l } else { &self.spec_r };
                self.entries
                    .iter()
                    .find(|e| e.rel == rel)
                    .map(|e| PropertiesDialog::new(left, e, spec, &self.entries))
            };
            if let Some(p) = props {
                self.properties = Some(p);
            }
        }
        if actions.sync {
            self.open_sync();
        }
        if let Some(rel) = actions.prioritize_folder {
            self.prioritize_folder_scan(&rel);
        }
        // Doble clic en una carpeta aún sin comparar: si ambos lados son
        // válidos, se lanza la comparación en segundo plano y esa carpeta se
        // adelanta en la cola paralela sin bloquear la interfaz.
        if let Some(rel) = actions.compare_folder {
            if !self.scanning && self.cfg_l.to_spec().is_ok() && self.cfg_r.to_spec().is_ok() {
                let ctx = ui.ctx().clone();
                if self.maybe_autocompare(&ctx) {
                    // La carpeta que el usuario acaba de abrir queda desplegada
                    // al llegar el listado, no plegada como el resto.
                    self.collapse_next = false;
                    self.collapsed
                        .retain(|p| p != &rel && !rel.starts_with(p));
                    self.prioritize_folder_scan(&rel);
                }
            }
        }

        // Abre el diálogo de borrado por lotes para la selección del árbol.
        if let Some(side) = want_delete {
            let mut rows: Vec<(PathBuf, bool, bool, bool)> = Vec::new();
            for rel in &self.tree_selected {
                let l = self.tree_l.rows.iter().find(|r| &r.rel == rel);
                let rr = self.tree_r.rows.iter().find(|r| &r.rel == rel);
                let is_dir = l.or(rr).map(|r| r.is_dir).unwrap_or(false);
                if l.is_some() || rr.is_some() {
                    rows.push((rel.clone(), is_dir, l.is_some(), rr.is_some()));
                }
            }
            if let Some(p) = DeletePrompt::from_rows(rows, writable_l, writable_r, side) {
                self.delete_prompt = Some(p);
            }
        }
    }
}
