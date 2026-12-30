use super::*;
impl App {
    // ───────────── Guardar, copiar y deshacer ─────────────

    /// Escribe un archivo. Antes de sobrescribir lee y conserva lo que había, para poder
    /// deshacer el guardado.
    #[allow(clippy::too_many_arguments)]
    fn begin_write(
        &mut self,
        file: FileRef,
        existed: bool,
        payload: Payload,
        kind: OpKind,
        tab_id: u64,
        left: bool,
        reload: bool,
        commit_message: String,
        ctx: &egui::Context,
    ) {
        if self.copying {
            return;
        }
        self.pending_save = Some(PendingSave {
            tab_id,
            file: file.clone(),
            left,
            reload,
        });
        let (tx, rx) = channel();
        self.op_rx = Some(rx);
        self.op_kind = kind;
        self.copying = true;
        self.total = 1;
        self.progress.store(0, Ordering::Relaxed);
        self.msg = crate::i18n::tr("Guardando…").into();
        let ctx = ctx.clone();
        let commit_msg_for_finish = if commit_message.trim().is_empty() {
            crate::i18n::tr("Guardar archivo").to_string()
        } else {
            commit_message
        };
        std::thread::spawn(move || {
            let run = || -> Result<OpOutcome, String> {
                let bytes = match payload {
                    Payload::Bytes(b) => b,
                    Payload::Copy(src) => {
                        let mut s = remote::connect(&src.spec)?;
                        s.read(&src.rel, COPY_MAX)?
                    }
                };
                let mut fs = remote::connect(&file.spec)?;
                let prev = if existed {
                    Some(fs.read(&file.rel, COPY_MAX).map_err(|e| {
                        crate::trf!("No se pudo respaldar el archivo antes de guardar (no se guardó nada): {e}", e = e)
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
                let finish_result = fs.finish_with_info(&commit_msg_for_finish)?;
                // Get target branch from the file spec for mismatch detection
                let target_branch = match &file.spec {
                    remote::Spec::Git { branch, .. } => Some(branch.clone()),
                    _ => None,
                };
                Ok(OpOutcome::Saved {
                    prev,
                    commit_id: finish_result.commit_id,
                    head_branch: finish_result.head_branch,
                    target_branch,
                })
            };
            let _ = tx.send(run());
            ctx.request_repaint();
        });
    }

    /// Prepara los bytes que se guardarán en un lado. Si algún carácter no se
    /// puede representar en su codificación, avisa y devuelve `None`.
    fn bytes_to_save(&mut self, tab_id: u64, left: bool) -> Option<(Vec<u8>, bool, FileRef)> {
        let (res, existed, file) = {
            let Some(i) = self.tab_index(tab_id) else {
                return None;
            };
            let t = &self.tabs[i];
            let Some(d) = &t.diff else {
                return None;
            };
            let existed = if left { d.exists_l } else { d.exists_r };
            let file = if left {
                t.left.clone()
            } else {
                t.right.clone()
            };
            (d.try_bytes(left), existed, file)
        };
        match res {
            Ok(bytes) => Some((bytes, existed, file)),
            Err(e) => {
                self.msg = crate::trf!(
                    "No se guardó «{}»: {e}",
                    _0 = file.rel.display(),
                    e = e
                )
                .into();
                None
            }
        }
    }

    /// Guarda el contenido fusionado de un lado de la pestaña.
    pub fn start_save(&mut self, tab_id: u64, left: bool, ctx: &egui::Context) {
        let Some((bytes, existed, file)) = self.bytes_to_save(tab_id, left) else {
            return;
        };
        // Check if saving to a git branch - if so, show save prompt first
        match &file.spec {
            remote::Spec::Git { branch, .. } => {
                // Get HEAD branch for the prompt
                let head_branch = self.get_head_branch(&file.spec);
                // Si la rama destino no es la rama activa (HEAD), avisar antes de guardar.
                if !head_branch.is_empty() && head_branch != *branch {
                    self.branch_mismatch_prompt = Some(BranchMismatchPrompt {
                        tab_id,
                        left,
                        target_branch: branch.clone(),
                        head_branch,
                    });
                } else {
                    self.save_prompt = Some(SavePrompt {
                        tab_id,
                        left,
                        commit_message: String::new(),
                        target_branch: branch.clone(),
                        head_branch,
                        error: None,
                    });
                }
            }
            _ => {
                // Non-git save, proceed directly
                self.begin_write(
                    file,
                    existed,
                    Payload::Bytes(bytes),
                    OpKind::Save,
                    tab_id,
                    left,
                    false,
                    crate::i18n::tr("Guardar archivo").to_string(),
                    ctx,
                );
            }
        }
    }

    /// Guarda el contenido fusionado de un lado de la pestaña con un mensaje de commit.
    pub fn start_save_with_message(
        &mut self,
        tab_id: u64,
        left: bool,
        commit_message: String,
        ctx: &egui::Context,
    ) {
        let Some((bytes, existed, file)) = self.bytes_to_save(tab_id, left) else {
            return;
        };
        self.begin_write(
            file,
            existed,
            Payload::Bytes(bytes),
            OpKind::Save,
            tab_id,
            left,
            false,
            commit_message,
            ctx,
        );
    }

    /// Obtiene el nombre de la rama HEAD actual para un origen.
    fn get_head_branch(&self, spec: &Spec) -> String {
        match spec {
            Spec::Local(dir) => crate::gitinfo::current_branch(dir),
            Spec::Git { dir, .. } => crate::gitinfo::current_branch(dir),
            _ => String::new(),
        }
    }

    /// Reemplaza el archivo de un lado por el del otro, tal cual.
    pub fn copy_whole(&mut self, tab_id: u64, from_left: bool, ctx: &egui::Context) {
        let Some(i) = self.tab_index(tab_id) else {
            return;
        };
        let t = &self.tabs[i];
        let Some(d) = &t.diff else {
            return;
        };
        let (src, dst, existed) = if from_left {
            (t.left.clone(), t.right.clone(), d.exists_r)
        } else {
            (t.right.clone(), t.left.clone(), d.exists_l)
        };
        let dst_left = !from_left;
        self.begin_write(
            dst,
            existed,
            Payload::Copy(src),
            OpKind::Save,
            tab_id,
            dst_left,
            true,
            crate::i18n::tr("Guardar archivo").to_string(),
            ctx,
        );
    }

    /// Restaura un archivo al contenido que tenía antes de un guardado.
    pub fn undo_save(&mut self, idx: usize, ctx: &egui::Context) {
        if self.copying || idx >= self.journal.len() {
            return;
        }
        let rec = &self.journal[idx];
        let (file, prev) = (rec.file.clone(), rec.prev.clone());
        self.pending_undo = Some(idx);
        let (tx, rx) = channel();
        self.op_rx = Some(rx);
        self.op_kind = OpKind::Undo;
        self.copying = true;
        self.total = 1;
        self.progress.store(0, Ordering::Relaxed);
        self.msg = crate::i18n::tr("Restaurando…").into();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let run = || -> Result<OpOutcome, String> {
                let mut fs = remote::connect(&file.spec)?;
                match &prev {
                    Some(bytes) => {
                        if let Some(parent) = file.rel.parent() {
                            if !parent.as_os_str().is_empty() {
                                fs.mkdir_all(parent)?;
                            }
                        }
                        fs.write(&file.rel, bytes, None)?;
                    }
                    // El archivo no existía antes de guardar: se vuelve a borrar.
                    None => fs.remove_file(&file.rel)?,
                }
                fs.finish(crate::i18n::tr("Deshacer guardado"))?;
                Ok(OpOutcome::Restored)
            };
            let _ = tx.send(run());
            ctx.request_repaint();
        });
    }

    /// Un guardado terminó bien: se anota para poder deshacerlo.
    pub fn on_saved(
        &mut self,
        prev: Option<Vec<u8>>,
        commit_id: Option<String>,
        _head_branch: Option<String>,
        _target_branch: Option<String>,
        ctx: &egui::Context,
    ) {
        let Some(ps) = self.pending_save.take() else {
            return;
        };
        self.journal.push(SaveRecord {
            file: ps.file.clone(),
            left: ps.left,
            prev: prev.map(Arc::new),
            when: chrono::Local::now().format("%H:%M:%S").to_string(),
        });
        self.trim_journal();
        if let Some(i) = self.tab_index(ps.tab_id) {
            if ps.left {
                self.tabs[i].left.exists = true;
            } else {
                self.tabs[i].right.exists = true;
            }
            if !ps.reload {
                if let Some(d) = self.tabs[i].diff.as_mut() {
                    d.mark_saved(ps.left);
                }
            }
            // El archivo en disco acaba de cambiar por nosotros: esa es la nueva referencia.
            self.tabs[i].reset_stamp(ps.left);
        }
        if ps.reload {
            self.reload_tab(ps.tab_id, ctx);
        }
        self.reload_matching(&ps.file, Some(ps.tab_id), ctx);
        // En vez de repetir la comparación completa, se recalcula en segundo
        // plano únicamente la fila de la carpeta afectada.
        self.refresh_file_entry(&ps.file, ctx);
        let msg = match &commit_id {
            Some(id) => crate::trf!("Archivo guardado (commit {}). Puedes revertirlo con «Deshacer guardado».", _0 = id.chars().take(7).collect::<String>()),
            None => crate::i18n::tr("Archivo guardado. Puedes revertirlo con «Deshacer guardado».").to_string(),
        };
        self.msg = msg;
    }

    /// Un guardado se deshizo: se recargan las pestañas afectadas.
    pub fn on_restored(&mut self, ctx: &egui::Context) {
        if let Some(i) = self.pending_undo.take() {
            if i < self.journal.len() {
                let rec = self.journal.remove(i);
                let k = rec.file.key();
                let exists = rec.prev.is_some();
                for t in self.tabs.iter_mut() {
                    if t.left.key() == k {
                        t.left.exists = exists;
                    }
                    if t.right.key() == k {
                        t.right.exists = exists;
                    }
                }
                self.reload_matching(&rec.file, None, ctx);
                // Igual que al guardar: se actualiza solo la fila afectada.
                self.refresh_file_entry(&rec.file, ctx);
            }
        }
        self.msg = crate::i18n::tr("Guardado deshecho: el archivo volvió a su contenido anterior").into();
    }

    /// Elige dos archivos cualesquiera y los abre en una pestaña.
    pub fn pick_two_files(&mut self, ctx: &egui::Context) {
        if let Some(a) = rfd::FileDialog::new()
            .set_title(crate::i18n::tr("Archivo de la izquierda"))
            .pick_file()
        {
            if let Some(b) = rfd::FileDialog::new()
                .set_title(crate::i18n::tr("Archivo de la derecha"))
                .pick_file()
            {
                self.open_tab(local_ref(&a), local_ref(&b), ctx);
            }
        }
    }
}
