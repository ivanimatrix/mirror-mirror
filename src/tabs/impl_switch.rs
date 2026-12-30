use super::*;

/// Decisión del usuario ante un cambio de vista con cambios sin guardar.
enum SwitchDecision {
    Save,
    Discard,
    Cancel,
}

impl App {
    /// Pestañas con cambios sin guardar: `(id, título, lado izquierdo, lado derecho)`.
    pub(super) fn dirty_tabs(&self) -> Vec<(u64, String, bool, bool)> {
        self.tabs
            .iter()
            .filter(|t| t.dirty())
            .map(|t| {
                let (dl, dr) = t
                    .diff
                    .as_ref()
                    .map(|d| (d.dirty_l, d.dirty_r))
                    .unwrap_or((false, false));
                (t.id, t.title(), dl, dr)
            })
            .collect()
    }

    /// Pide cambiar de vista. Si hay pestañas con cambios sin guardar se pide
    /// confirmación; si no, el cambio se aplica directamente.
    pub fn request_view_switch(&mut self, target: ViewTarget, ctx: &egui::Context) {
        if target == ViewTarget::Database && self.db_compare_open {
            return;
        }
        if self.dirty_tabs().is_empty() {
            self.apply_view_switch(target, ctx);
        } else {
            self.view_switch = Some(ViewSwitch { target });
        }
    }

    /// Aplica el cambio de vista: cierra las pestañas de archivos (sus cambios ya
    /// están guardados o se descartaron) y muestra la vista solicitada.
    pub(super) fn apply_view_switch(&mut self, target: ViewTarget, ctx: &egui::Context) {
        self.tabs.clear();
        self.active = 0;
        self.path_prompt = None;
        self.ext_prompt = None;
        self.tab_confirm = None;
        match target {
            ViewTarget::Database => {
                self.db_compare_open = true;
                self.msg = crate::i18n::tr("Comparación de bases de datos").into();
            }
            ViewTarget::Folders => {
                self.db_compare_open = false;
                self.db_ui.leave();
                self.msg = crate::i18n::tr("Listo").into();
                if self.stale {
                    self.stale = false;
                    self.refresh(ctx);
                }
            }
        }
    }

    /// Guarda de forma síncrona todos los lados con cambios de todas las pestañas.
    /// Se usa antes de cerrarlas al cambiar de vista. Devuelve cuántos lados guardó.
    pub(super) fn save_dirty_tabs_blocking(
        &mut self,
        ctx: &egui::Context,
    ) -> Result<usize, String> {
        let mut saved = 0;
        let mut changed_files: Vec<crate::tabs::FileRef> = Vec::new();
        for i in 0..self.tabs.len() {
            let (dl, dr) = match self.tabs[i].diff.as_ref() {
                Some(d) => (d.dirty_l, d.dirty_r),
                None => continue,
            };
            for left in [true, false] {
                if !(if left { dl } else { dr }) {
                    continue;
                }
                let t = &self.tabs[i];
                let Some(d) = &t.diff else { continue };
                let existed = if left { d.exists_l } else { d.exists_r };
                let file = if left {
                    t.left.clone()
                } else {
                    t.right.clone()
                };
                let bytes = d.try_bytes(left).map_err(|e| {
                    crate::trf!(
                        "No se pudo guardar «{}»: {e}",
                        _0 = file.rel.display(),
                        e = e
                    )
                })?;

                let mut fs = remote::connect(&file.spec)?;
                let prev = if existed {
                    Some(fs.read(&file.rel, COPY_MAX).map_err(|e| {
                        crate::trf!("No se pudo respaldar «{}» antes de guardar: {e}", _0 = file.rel.display(), e = e)
                    })?)
                } else {
                    None
                };
                if let Some(parent) = file.rel.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs.mkdir_all(parent)?;
                    }
                }
                fs.write(&file.rel, &bytes, None)?;

                self.journal.push(SaveRecord {
                    file: file.clone(),
                    left,
                    prev: prev.map(Arc::new),
                    when: chrono::Local::now().format("%H:%M:%S").to_string(),
                });
                self.trim_journal();
                if left {
                    self.tabs[i].left.exists = true;
                } else {
                    self.tabs[i].right.exists = true;
                }
                if let Some(d) = self.tabs[i].diff.as_mut() {
                    d.mark_saved(left);
                }
                self.tabs[i].reset_stamp(left);
                changed_files.push(file);
                saved += 1;
            }
        }
        // Solo se recalcula en segundo plano cada archivo guardado.
        for file in &changed_files {
            self.refresh_file_entry(file, ctx);
        }
        Ok(saved)
    }

    /// Ventana que avisa de las pestañas con cambios antes de cambiar de vista.
    pub(super) fn view_switch_window(&mut self, ctx: &egui::Context) {
        let Some(target) = self.view_switch.as_ref().map(|v| v.target) else {
            return;
        };
        let target_name = match target {
            ViewTarget::Database => crate::i18n::tr("la comparación de bases de datos"),
            ViewTarget::Folders => crate::i18n::tr("la comparación de carpetas"),
        };
        let dirty = self.dirty_tabs();
        let mut decision: Option<SwitchDecision> = None;
        egui::Window::new(crate::i18n::tr("Cambios sin guardar"))
            .collapsible(false)
            .fixed_size([480.0, 320.0])
            .vscroll(true)
            .fade_in(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(460.0);
                ui.label(crate::trf!("Para pasar a {target_name} se cerrarán las pestañas de archivos abiertas.", target_name = target_name));
                ui.add_space(6.0);
                ui.label(RichText::new(crate::i18n::tr("Archivos con cambios sin guardar:")).strong());
                for (_, title, dl, dr) in &dirty {
                    let sides = match (dl, dr) {
                        (true, true) => crate::i18n::tr("ambos lados"),
                        (true, false) => crate::i18n::tr("lado izquierdo"),
                        (false, true) => crate::i18n::tr("lado derecho"),
                        _ => crate::i18n::tr("sin cambios"),
                    };
                    ui.label(format!("• {title} ({sides})", title = title, sides = sides));
                }
                ui.add_space(8.0);
                ui.label(crate::i18n::tr("¿Qué quieres hacer con estos cambios?"));
                ui.horizontal(|ui| {
                    if ui.button(crate::i18n::tr("Guardar y continuar")).clicked() {
                        decision = Some(SwitchDecision::Save);
                    }
                    if ui.button(crate::i18n::tr("Descartar y continuar")).clicked() {
                        decision = Some(SwitchDecision::Discard);
                    }
                    if ui.button(crate::i18n::tr("Cancelar")).clicked() {
                        decision = Some(SwitchDecision::Cancel);
                    }
                });
            });
        match decision {
            Some(SwitchDecision::Save) => {
                if self.copying {
                    self.msg =
                        crate::i18n::tr("Espera a que termine la operación en curso antes de guardar y cambiar de vista")
                            .into();
                } else if let Some(vs) = self.view_switch.take() {
                    match self.save_dirty_tabs_blocking(ctx) {
                        Ok(_) => self.apply_view_switch(vs.target, ctx),
                        Err(e) => {
                            self.msg = crate::trf!("No se pudieron guardar todos los cambios: {e}", e = e);
                        }
                    }
                }
            }
            Some(SwitchDecision::Discard) => {
                if let Some(vs) = self.view_switch.take() {
                    self.apply_view_switch(vs.target, ctx);
                }
            }
            Some(SwitchDecision::Cancel) => self.view_switch = None,
            None => {}
        }
    }
}
