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
    pub(crate) fn run_scan(&mut self, sl: Spec, sr: Spec, ctx: &egui::Context) {
        // Detiene cualquier hilo anterior y crea una bandera nueva.
        self.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        let priority = Arc::new(scan::ScanPriority::new());
        self.scan_priority = priority.clone();

        let (tx, rx) = channel();
        self.rx = Some(rx);
        self.scanning = true;
        self.selected.clear();
        self.last_clicked = None;
        self.tree_selected.clear();
        self.tree_anchor = None;
        self.tree_gen_l += 1; // descarta listados que aún estén en curso
        self.tree_gen_r += 1;
        self.stale = false;
        self.pending_entry_refreshes.clear();
        self.host_key_prompt = None;
        self.host_key_approval = None;
        self.pending = Some((sl.clone(), sr.clone()));
        self.msg = crate::i18n::tr("Conectando y comparando…").into();
        let deep = self.deep;
        let meta_check = self.meta_check;
        let exclusions_l = crate::scan::parse_text_exclusions(&self.text_exclusions_l);
        let exclusions_r = crate::scan::parse_text_exclusions(&self.text_exclusions_r);
        let diff_exclusions_l = self.diff_exclusions_l.clone();
        let diff_exclusions_r = self.diff_exclusions_r.clone();
        // Canal intermedio: un hilo ligero reenvía cada mensaje del escáner a
        // la interfaz y pide repintar, sin que los trabajadores conozcan egui.
        let (scan_tx, scan_rx) = channel::<ScanMsg>();
        let repaint_ctx = ctx.clone();
        std::thread::spawn(move || {
            while let Ok(msg) = scan_rx.recv() {
                if tx.send(msg).is_err() {
                    break;
                }
                repaint_ctx.request_repaint();
            }
        });
        std::thread::spawn(move || {
            // Conecta los dos lados en paralelo (el handshake remoto puede ser lento).
            let (fl, fr) = std::thread::scope(|s| {
                let hl = s.spawn(|| remote::connect(&sl));
                let hr = s.spawn(|| remote::connect(&sr));
                (
                    hl.join()
                        .unwrap_or_else(|_| Err(crate::i18n::tr("Falló la conexión izquierda").into())),
                    hr.join()
                        .unwrap_or_else(|_| Err(crate::i18n::tr("Falló la conexión derecha").into())),
                )
            });
            let result = match (fl, fr) {
                (Ok(fl), Ok(fr)) => {
                    let mut fl = fl;
                    let mut fr = fr;
                    let entries = scan::compare_with_progressive_specs(
                        &mut *fl,
                        &mut *fr,
                        &sl,
                        &sr,
                        deep,
                        meta_check,
                        &exclusions_l,
                        &exclusions_r,
                        &diff_exclusions_l,
                        &diff_exclusions_r,
                        &cancel,
                        &priority,
                        scan_tx.clone(),
                    );

                    match entries {
                        Ok(entries) => {
                            let res = ScanResult {
                                entries,
                                git_l: git_for(&sl),
                                git_r: git_for(&sr),
                            };
                            let _ = scan_tx.send(ScanMsg::Done(res));
                            Ok(())
                        }
                        Err(e) => Err(e),
                    }
                }
                (Err(e), _) => Err(crate::trf!("Izquierda: {e}", e = e)),
                (_, Err(e)) => Err(crate::trf!("Derecha: {e}", e = e)),
            };

            // Handle error case - send Error message
            if let Err(e) = &result {
                let _ = scan_tx.send(ScanMsg::Error(e.clone()));
            }
        });

        // Nota: `scan_tx` original se descarta al final del hilo escáner; el
        // reenviador termina cuando se cierra el canal.
    }

    /// Adelanta la verificación de una carpeta desplegada mientras la
    /// comparación sigue en curso. No bloquea: solo reordena el trabajo
    /// pendiente que consumen los hilos de verificación.
    pub(crate) fn prioritize_folder_scan(&self, rel: &Path) {
        if self.scanning && !rel.as_os_str().is_empty() {
            self.scan_priority.prioritize_folder(rel);
        }
    }

    pub(crate) fn poll(&mut self, ctx: &egui::Context) {
        self.poll_entry_updates();

        // Handle progressive scan messages. Se limita el trabajo por fotograma
        // para que una avalancha de mensajes (carpetas enormes) no congele la
        // interfaz: el resto se procesa en los siguientes repintados.
        let budget = std::time::Duration::from_millis(8);
        let started = Instant::now();
        let mut processed = 0usize;
        let mut more_pending = false;
        loop {
            if processed > 0 && (processed >= 64 || started.elapsed() >= budget) {
                more_pending = true;
                break;
            }
            let next = self.rx.as_ref().map(|rx| rx.try_recv());
            let Some(next) = next else { break };
            match next {
                Ok(msg) => {
                    processed += 1;
                    match msg {
                        ScanMsg::Listed(entries) => {
                            // Initial listing received - show immediately without badges
                            // Los orígenes ya están confirmados: fijarlos antes de que
                            // termine la verificación para poder abrir archivos mientras
                            // la comparación sigue en curso.
                            if let Some((l, r)) = self.pending.clone() {
                                self.spec_l = Some(l);
                                self.spec_r = Some(r);
                            }
                            self.scanning = true;
                            // Las rutas excluidas manualmente no deben reaparecer
                            // al llegar el listado de una comparación en curso.
                            self.entries = self.filter_excluded_entries(entries);
                            self.scan_index = None;
                            self.entries_version = self.entries_version.wrapping_add(1);
                            self.content_cache = None;
                            self.msg = crate::i18n::tr("Listado recibido, verificando contenido…").into();
                            self.fill_trees_from_entries();
                            self.tree_mode = false; // Fixed: align folders immediately upon listing
                            ctx.request_repaint();
                        }
                        ScanMsg::Verified { idx, entry } => {
                            // Verificación de un archivo completada. Lo normal
                            // es que el índice siga siendo válido (O(1)); solo si
                            // una exclusión o borrado desplazó las filas se
                            // recurre a buscar por ruta.
                            if self.path_is_excluded(&entry.rel) {
                                continue;
                            }
                            let pos = if self
                                .entries
                                .get(idx)
                                .is_some_and(|e| e.rel == entry.rel)
                            {
                                Some(idx)
                            } else {
                                if self.scan_index.is_none() {
                                    self.scan_index = Some(
                                        self.entries
                                            .iter()
                                            .enumerate()
                                            .map(|(i, e)| (e.rel.clone(), i))
                                            .collect(),
                                    );
                                }
                                self.scan_index
                                    .as_ref()
                                    .and_then(|m| m.get(&entry.rel).copied())
                            };
                            if let Some(pos) = pos {
                                self.entries[pos] = entry;
                                self.entries_version = self.entries_version.wrapping_add(1);
                                self.content_cache = None;
                            }
                        }
                        ScanMsg::Done(res) => {
                            // Final result with git info
                            self.scanning = false;
                            self.rx = None;
                            if let Some((l, r)) = self.pending.take() {
                                self.spec_l = Some(l);
                                self.spec_r = Some(r);
                            }
                            let entries = self.filter_excluded_entries(res.entries);
                            let n = entries
                                .iter()
                                .filter(|e| !e.is_dir && e.status != Status::Same)
                                .count();
                            let pre = std::mem::take(&mut self.carry_msg);
                            self.msg =
                                crate::trf!("{pre}Comparación terminada: {n} archivos con diferencias", pre = pre, n = n);
                            self.entries = entries;
                            self.scan_index = None;
                            self.entries_version = self.entries_version.wrapping_add(1);
                            self.content_cache = None;
                            self.git_l = res.git_l;
                            self.git_r = res.git_r;
                            // Vista inicial plegada: solo se muestran las raíces.
                            if self.collapse_next {
                                self.collapsed = self
                                    .entries
                                    .iter()
                                    .filter(|e| e.is_dir)
                                    .map(|e| e.rel.clone())
                                    .collect();
                                self.collapse_next = false;
                            }
                            self.fill_trees_from_entries();
                            self.tree_mode = false;
                            self.flush_pending_entry_refreshes(ctx);
                            ctx.request_repaint();
                        }
                        ScanMsg::Error(e) => {
                            self.scanning = false;
                            self.rx = None;
                            self.flush_pending_entry_refreshes(ctx);
                            if let Some((host, port, message)) = remote::parse_host_key_mismatch(&e)
                            {
                                self.host_key_prompt = Some((host, port));
                                self.msg = message;
                            } else if let Some(info) = crate::ssh::parse_host_key_approval(&e) {
                                self.msg = info.prompt_message();
                                self.host_key_approval = Some(info);
                            } else {
                                self.pending = None;
                                self.msg = crate::trf!("Error: {e}", e = e);
                            }
                            ctx.request_repaint();
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.scanning = false;
                    self.rx = None;
                    self.flush_pending_entry_refreshes(ctx);
                    break;
                }
            }
        }
        if more_pending {
            ctx.request_repaint();
        }

        let got = self.op_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(res) = got {
            self.copying = false;
            self.op_rx = None;
            match res {
                Err(e) => {
                    self.pending_save = None;
                    self.pending_undo = None;
                    if matches!(self.op_kind, OpKind::Manage) {
                        // La operación pudo dejar cambios a medias: se vuelve a comparar.
                        self.carry_msg = crate::trf!("Error: {e}. ", e = e);
                        self.msg = self.carry_msg.clone();
                        self.refresh(ctx);
                    } else {
                        self.msg = crate::trf!("Error: {e}", e = e);
                    }
                }
                Ok(OpOutcome::Copy(rep)) => {
                    let commits = if rep.commits.is_empty() {
                        String::new()
                    } else {
                        crate::trf!("Commit: {}. ", _0 = rep.commits
                                .iter()
                                .map(|c| &c[..7.min(c.len())])
                                .collect::<Vec<_>>()
                                .join(", "))
                    };
                    self.carry_msg = if rep.errors.is_empty() {
                        crate::trf!("Copiado: {} archivos, {} carpetas. {commits}", _0 = rep.files, _1 = rep.dirs, commits = commits)
                    } else {
                        crate::trf!("Copiado con {} errores (primero: {}). {commits}", _0 = rep.errors.len(), _1 = rep.errors[0], commits = commits)
                    };
                    self.msg = self.carry_msg.clone();
                    self.refresh(ctx);
                }
                Ok(OpOutcome::Saved {
                    prev,
                    commit_id,
                    head_branch,
                    target_branch,
                }) => self.on_saved(prev, commit_id, head_branch, target_branch, ctx),
                Ok(OpOutcome::Restored) => self.on_restored(ctx),
                Ok(OpOutcome::Managed(msg)) => {
                    self.carry_msg = format!("{msg}. ", msg = msg);
                    self.msg = self.carry_msg.clone();
                    self.selected.clear();
                    self.last_clicked = None;
                    self.tree_selected.clear();
                    self.tree_anchor = None;
                    if self.tree_mode || self.entries.is_empty() {
                        // Borrado desde el modo árbol: se vuelven a listar los lados.
                        self.list_side(true, ctx);
                        self.list_side(false, ctx);
                    } else {
                        self.refresh(ctx);
                    }
                }
            }
        }
    }
    /// Limita la memoria que ocupa el historial de guardados.
    pub(crate) fn trim_journal(&mut self) {
        const MAX_RECORDS: usize = 30;
        const MAX_BYTES: usize = 200 * 1024 * 1024;
        let size = |j: &Vec<SaveRecord>| -> usize {
            j.iter()
                .map(|r| r.prev.as_ref().map_or(0, |p| p.len()))
                .sum()
        };
        while self.journal.len() > MAX_RECORDS
            || (self.journal.len() > 1 && size(&self.journal) > MAX_BYTES)
        {
            self.journal.remove(0);
        }
    }
}
