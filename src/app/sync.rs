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
    /// Abre el diálogo de sincronización.
    pub(crate) fn open_sync(&mut self) {
        if self.spec_l.is_some() && self.spec_r.is_some() {
            self.sync_prompt = Some(SyncPrompt::new());
        } else {
            self.msg = crate::i18n::tr("Primero carga y compara dos carpetas").into();
        }
    }
    /// Ventana modal de sincronización (dos pasos: configuración/dry-run y confirmación).
    pub(crate) fn sync_window(&mut self, ctx: &egui::Context) {
        let Some(mut p) = self.sync_prompt.take() else {
            return;
        };
        self.sync_window_main(&mut p, ctx);
        // Vuelve a guardar el prompt si no se cerró (step 2 = cerrado/ejecutando).
        if p.step < 2 {
            self.sync_prompt = Some(p);
        }
    }
    /// Lanza el dry-run en segundo plano.
    pub(crate) fn start_sync_dryrun(&mut self, p: &mut SyncPrompt, ctx: &egui::Context) {
        let (Some(spec_l), Some(spec_r)) = (self.spec_l.clone(), self.spec_r.clone()) else {
            p.error = Some(crate::i18n::tr("No hay comparación cargada").into());
            return;
        };
        let entries = self.entries.clone();
        let options = p.options.clone();
        let cancel = self.cancel.clone();
        let ctx = ctx.clone();

        p.loading = true;
        p.error = None;
        p.plan = None;

        let (tx, rx) = channel();
        p.rx = Some(rx);

        std::thread::spawn(move || {
            let res = compute_sync_plan(entries, &options, &spec_l, &spec_r, &cancel);
            let _ = tx.send(res);
            ctx.request_repaint();
        });
    }

    /// Recibe el resultado del dry-run.
    pub(crate) fn poll_sync_dryrun(&mut self) {
        let Some(p) = &mut self.sync_prompt else {
            return;
        };
        if let Some(rx) = p.rx.take() {
            match rx.try_recv() {
                Ok(res) => {
                    p.loading = false;
                    match res {
                        Ok(plan) => {
                            if p.commit_message.trim().is_empty() {
                                p.commit_message = plan.commit_message.clone();
                            }
                            p.plan = Some(plan);
                            p.step = 1;
                        }
                        Err(e) => {
                            p.error = Some(e);
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    p.rx = Some(rx);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    p.loading = false;
                    p.error = Some(crate::i18n::tr("El hilo de simulación se cerró inesperadamente").into());
                }
            }
        }
    }

    /// Lanza la ejecución real del plan de sincronización.
    pub(crate) fn start_sync_execute(&mut self, p: &mut SyncPrompt, ctx: &egui::Context) {
        let Some(mut plan) = p.plan.take() else {
            return;
        };
        if !p.commit_message.trim().is_empty() {
            plan.commit_message = p.commit_message.trim().to_string();
        }
        // Solo se ejecutan las acciones que el usuario dejó seleccionadas.
        let selected = plan.selected.clone();
        let mut index = 0usize;
        plan.items.retain(|_| {
            let keep = selected.contains(&index);
            index += 1;
            keep
        });
        let (Some(spec_l), Some(spec_r)) = (self.spec_l.clone(), self.spec_r.clone()) else {
            return;
        };
        let cancel = self.cancel.clone();
        let ctx = ctx.clone();

        p.step = 2; // el diálogo se cierra; la ejecución sigue en segundo plano
        self.copying = true;
        self.op_kind = OpKind::Copy; // Reutilizamos el tipo de operación
        self.progress = Arc::new(AtomicUsize::new(0));
        self.total = plan
            .items
            .iter()
            .filter(|i| !matches!(i.action, SyncAction::Conflict))
            .count();
        self.msg = crate::i18n::tr("Sincronizando…").into();
        let progress = self.progress.clone();

        let (tx, rx) = channel();
        self.op_rx = Some(rx);

        std::thread::spawn(move || {
            let res = execute_sync_plan(plan, &spec_l, &spec_r, &cancel, &progress, &ctx);
            let _ = tx.send(res);
            ctx.request_repaint();
        });
    }
}
