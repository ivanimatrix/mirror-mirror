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
    /// Prepara la copia de la selección y abre el diálogo de confirmación.
    pub(crate) fn request_copy(&mut self, from_left: bool, force: bool) {
        match self.plan_copy(from_left, force) {
            Ok(p) => self.copy_prompt = Some(p),
            Err(e) => self.msg = e,
        }
    }

    pub(crate) fn plan_copy(&self, from_left: bool, force: bool) -> Result<CopyPlan, String> {
        let (Some(sl), Some(sr)) = (&self.spec_l, &self.spec_r) else {
            return Err("No hay ninguna comparación cargada".into());
        };
        let (src, dst) = if from_left { (sl, sr) } else { (sr, sl) };
        if !dst.accepts_changes() {
            return Err("El destino no puede recibir cambios".into());
        }
        let sel: Vec<&PathBuf> = self
            .selected
            .iter()
            .filter_map(|&i| self.entries.get(i))
            .map(|e| &e.rel)
            .collect();
        if sel.is_empty() {
            return Err("Selecciona algún archivo o carpeta".into());
        }
        let commit_branch = match dst {
            Spec::Git { branch, .. } => Some(branch.clone()),
            _ => None,
        };
        let commit_message = commit_branch
            .as_ref()
            .map(|branch| format!("Aplicar diferencias desde {} en «{branch}»", src.describe()))
            .unwrap_or_default();
        let mut plan = CopyPlan {
            from_left,
            items: vec![],
            new_files: 0,
            replaced: 0,
            dirs: 0,
            skipped: 0,
            bytes: 0,
            src: src.describe(),
            dst: dst.describe(),
            remote: src.is_remote() || dst.is_remote(),
            commit_branch,
            commit_message,
        };
        for e in &self.entries {
            // Incluye lo seleccionado y todo lo que cuelga de una carpeta seleccionada.
            if !sel.iter().any(|r| e.rel.starts_with(r.as_path())) {
                continue;
            }
            let (sm, dm) = if from_left {
                (&e.left, &e.right)
            } else {
                (&e.right, &e.left)
            };
            let Some(sm) = sm else { continue }; // no existe en el origen
            if e.is_dir {
                if dm.is_none() {
                    plan.dirs += 1;
                    plan.items.push(CopyItem {
                        rel: e.rel.clone(),
                        is_dir: true,
                        mtime: sm.modified,
                    });
                }
                continue;
            }
            if e.status == Status::Same && !force {
                plan.skipped += 1;
                continue;
            }
            if dm.is_some() {
                plan.replaced += 1;
            } else {
                plan.new_files += 1;
            }
            plan.bytes += sm.size;
            plan.items.push(CopyItem {
                rel: e.rel.clone(),
                is_dir: false,
                mtime: sm.modified,
            });
        }
        if plan.items.is_empty() {
            return Err(format!(
                "Nada que copiar ({} archivos ya son idénticos o no existen en el origen)",
                plan.skipped
            ));
        }
        Ok(plan)
    }

    pub(crate) fn start_copy(&mut self, plan: CopyPlan, ctx: &egui::Context) {
        let (Some(l), Some(r)) = (self.spec_l.clone(), self.spec_r.clone()) else {
            return;
        };
        let (src, dst) = if plan.from_left { (l, r) } else { (r, l) };
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        let (tx, rx) = channel();
        self.op_rx = Some(rx);
        self.op_kind = OpKind::Copy;
        self.copying = true;
        self.total = plan.items.len();
        self.progress.store(0, Ordering::Relaxed);
        self.msg = format!("Copiando 0/{}…", self.total);
        let progress = self.progress.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let run = || -> Result<OpOutcome, String> {
                let mut s = remote::connect(&src).map_err(|e| format!("Origen: {e}"))?;
                let mut d = remote::connect(&dst).map_err(|e| format!("Destino: {e}"))?;
                let mut ensured: HashSet<PathBuf> = HashSet::new();
                let mut rep = CopyReport {
                    files: 0,
                    dirs: 0,
                    errors: vec![],
                    commits: vec![],
                };
                for it in &plan.items {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(remote::CANCELLED.into());
                    }
                    match copy_one(&mut *s, &mut *d, it, &mut ensured) {
                        Ok(()) => {
                            if it.is_dir {
                                rep.dirs += 1;
                            } else {
                                rep.files += 1;
                            }
                        }
                        Err(e) => {
                            if rep.errors.len() < 20 {
                                rep.errors.push(format!("{}: {e}", it.rel.display()));
                            }
                        }
                    }
                    progress.fetch_add(1, Ordering::Relaxed);
                    ctx.request_repaint();
                }
                match d.finish(&plan.commit_message) {
                    Ok(Some(commit)) => rep.commits.push(commit),
                    Ok(None) => {}
                    Err(e) => {
                        if rep.errors.len() < 20 {
                            rep.errors.push(e);
                        }
                    }
                }
                Ok(OpOutcome::Copy(rep))
            };
            let _ = tx.send(run());
            ctx.request_repaint();
        });
    }

    pub(crate) fn copy_window(&mut self, ctx: &egui::Context) {
        let Some(mut p) = self.copy_prompt.take() else {
            return;
        };
        let deep = self.deep;
        let (mut go, mut close) = (false, false);
        egui::Window::new("Copiar")
            .collapsible(false)
            .fixed_size([500.0, if p.commit_branch.is_some() { 360.0 } else { 240.0 }])
            .vscroll(true)
            .fade_in(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(480.0);
                let dir = if p.from_left { "De izquierda a derecha" } else { "De derecha a izquierda" };
                ui.label(RichText::new(dir).strong());
                ui.label(RichText::new(format!("{}\nhacia {}", p.src, p.dst)).weak().size(12.0));
                ui.add_space(2.0);
                let mut parts = vec![];
                if p.new_files > 0 {
                    parts.push(format!("{} archivos nuevos", p.new_files));
                }
                if p.replaced > 0 {
                    parts.push(format!("{} reemplazados", p.replaced));
                }
                if p.dirs > 0 {
                    parts.push(format!("{} carpetas nuevas", p.dirs));
                }
                ui.label(format!("{} · {}", parts.join(", "), human(p.bytes)));
                if p.skipped > 0 {
                    ui.label(RichText::new(format!("{} archivos idénticos se omiten", p.skipped)).weak().size(12.0));
                }
                if p.replaced > 0 {
                    ui.label(
                        RichText::new("Atención: los archivos reemplazados se sobrescriben y no se pueden recuperar.")
                            .color(warn_color(ui.visuals().dark_mode))
                            .size(12.5),
                    );
                }
                if p.remote && !deep {
                    ui.label(
                        RichText::new("Con servidores remotos «idéntico» se decidió por tamaño. Activa «Verificar contenido remoto» y refresca si dudas.")
                            .weak()
                            .size(11.5),
                    );
                }
                if let Some(branch) = &p.commit_branch {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "El destino es la rama «{branch}»: se creará un commit con estos cambios."
                        ))
                        .color(ui.visuals().selection.bg_fill)
                        .size(12.5),
                    );
                    ui.label(RichText::new("Mensaje del commit:").weak().size(11.5));
                    ui.add(
                        egui::TextEdit::singleline(&mut p.commit_message)
                            .desired_width(460.0)
                            .hint_text("Mensaje del commit"),
                    );
                    if p.commit_message.trim().is_empty() {
                        ui.label(
                            RichText::new("Escribe un mensaje para el commit.")
                                .color(warn_color(ui.visuals().dark_mode))
                                .size(11.5),
                        );
                    }
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let commit_ok =
                        p.commit_branch.is_none() || !p.commit_message.trim().is_empty();
                    if ui
                        .add_enabled(commit_ok, egui::Button::new("Copiar"))
                        .clicked()
                    {
                        go = true;
                    }
                    if ui.button("Cancelar").clicked() {
                        close = true;
                    }
                });
            });
        if close {
            // Ya se tomó el plan: no hay nada que restaurar.
        } else if go {
            self.start_copy(p, ctx);
        } else {
            self.copy_prompt = Some(p);
        }
    }
}
