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
        self.host_key_prompt = None;
        self.host_key_approval = None;
        self.pending = Some((sl.clone(), sr.clone()));
        self.msg = "Conectando y comparando…".into();
        let deep = self.deep;
        let meta_check = self.meta_check;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let run = || -> Result<ScanResult, String> {
                // Conecta los dos lados en paralelo (el handshake remoto puede ser lento).
                let (fl, fr) = std::thread::scope(|s| {
                    let hl = s.spawn(|| remote::connect(&sl));
                    let hr = s.spawn(|| remote::connect(&sr));
                    (
                        hl.join()
                            .unwrap_or_else(|_| Err("Falló la conexión izquierda".into())),
                        hr.join()
                            .unwrap_or_else(|_| Err("Falló la conexión derecha".into())),
                    )
                });
                let mut fl = fl.map_err(|e| format!("Izquierda: {e}"))?;
                let mut fr = fr.map_err(|e| format!("Derecha: {e}"))?;
                let entries = scan::compare(&mut *fl, &mut *fr, deep, meta_check, &cancel)?;
                Ok(ScanResult {
                    entries,
                    git_l: git_for(&sl),
                    git_r: git_for(&sr),
                })
            };
            let _ = tx.send(run());
            ctx.request_repaint();
        });
    }

    pub(crate) fn poll(&mut self, ctx: &egui::Context) {
        self.poll_entry_updates();
        let got = self.rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(res) = got {
            self.scanning = false;
            self.rx = None;
            match res {
                Ok(res) => {
                    if let Some((l, r)) = self.pending.take() {
                        self.spec_l = Some(l);
                        self.spec_r = Some(r);
                    }
                    let n = res
                        .entries
                        .iter()
                        .filter(|e| !e.is_dir && e.status != Status::Same)
                        .count();
                    let pre = std::mem::take(&mut self.carry_msg);
                    self.msg = format!("{pre}Comparación terminada: {n} archivos con diferencias");
                    self.entries = res.entries;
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
                }
                Err(e) => {
                    if let Some((host, port, message)) = remote::parse_host_key_mismatch(&e) {
                        // Se conserva `pending` para reintentar exactamente la
                        // misma conexión después de actualizar la clave.
                        self.host_key_prompt = Some((host, port));
                        self.msg = message;
                    } else if let Some(info) = crate::ssh::parse_host_key_approval(&e) {
                        // Se conserva `pending`: al confiar en esta huella se
                        // reintenta la misma conexión.
                        self.msg = info.prompt_message();
                        self.host_key_approval = Some(info);
                    } else {
                        self.pending = None;
                        self.msg = format!("Error: {e}");
                    }
                }
            }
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
                        self.carry_msg = format!("Error: {e}. ");
                        self.msg = self.carry_msg.clone();
                        self.refresh(ctx);
                    } else {
                        self.msg = format!("Error: {e}");
                    }
                }
                Ok(OpOutcome::Copy(rep)) => {
                    let commits = if rep.commits.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "Commit: {}. ",
                            rep.commits
                                .iter()
                                .map(|c| &c[..7.min(c.len())])
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    };
                    self.carry_msg = if rep.errors.is_empty() {
                        format!(
                            "Copiado: {} archivos, {} carpetas. {commits}",
                            rep.files, rep.dirs
                        )
                    } else {
                        format!(
                            "Copiado con {} errores (primero: {}). {commits}",
                            rep.errors.len(),
                            rep.errors[0]
                        )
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
                    self.carry_msg = format!("{msg}. ");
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
