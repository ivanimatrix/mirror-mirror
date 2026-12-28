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
    /// Comprueba el nombre y devuelve la ruta destino de la operación.
    pub(crate) fn validate_manage(&self, p: &ManagePrompt) -> Result<PathBuf, String> {
        let target = match p.act {
            ManageAct::Delete => {
                if p.rel.as_os_str().is_empty() {
                    return Err(crate::i18n::tr("No se puede borrar la carpeta raíz").into());
                }
                p.rel.clone()
            }
            ManageAct::Rename => {
                if p.rel.as_os_str().is_empty() {
                    return Err(crate::i18n::tr("No se puede renombrar la carpeta raíz").into());
                }
                validate_name(&p.name)?;
                let parent = p.rel.parent().unwrap_or_else(|| Path::new(""));
                let target = parent.join(p.name.trim());
                if target == p.rel {
                    return Err(crate::i18n::tr("El nombre es el mismo").into());
                }
                target
            }
            ManageAct::NewDir | ManageAct::NewFile => {
                validate_name(&p.name)?;
                p.rel.join(p.name.trim())
            }
        };
        if !matches!(p.act, ManageAct::Delete) {
            let exists = self.entries.iter().any(|e| {
                e.rel == target
                    && if p.left {
                        e.left.is_some()
                    } else {
                        e.right.is_some()
                    }
            });
            if exists {
                return Err(crate::trf!("Ya existe «{}» en este lado", _0 = target.display()));
            }
        }
        if matches!(p.act, ManageAct::Rename | ManageAct::Delete) {
            let exists = self.entries.iter().any(|e| {
                e.rel == p.rel
                    && if p.left {
                        e.left.is_some()
                    } else {
                        e.right.is_some()
                    }
            });
            if !exists {
                return Err(crate::i18n::tr("Ese elemento no existe en este lado").into());
            }
        }
        Ok(target)
    }

    pub(crate) fn start_manage(&mut self, p: ManagePrompt, target: PathBuf, ctx: &egui::Context) {
        if self.busy() {
            self.msg = crate::i18n::tr("Hay otra operación en curso").into();
            return;
        }
        let spec = if p.left {
            self.spec_l.clone()
        } else {
            self.spec_r.clone()
        };
        let Some(spec) = spec else {
            return;
        };
        if !spec.writable() {
            self.msg = crate::i18n::tr("Ese lado es una rama de git en solo lectura").into();
            return;
        }
        let (tx, rx) = channel();
        self.op_rx = Some(rx);
        self.op_kind = OpKind::Manage;
        self.copying = true;
        self.total = 1;
        self.progress.store(0, Ordering::Relaxed);
        self.msg = match p.act {
            ManageAct::NewDir => crate::i18n::tr("Creando carpeta…"),
            ManageAct::NewFile => crate::i18n::tr("Creando archivo…"),
            ManageAct::Rename => crate::i18n::tr("Renombrando…"),
            ManageAct::Delete => crate::i18n::tr("Borrando…"),
        }
        .into();
        let side = if p.left { crate::i18n::tr("izquierda") } else { crate::i18n::tr("derecha") };
        let rel = p.rel.clone();
        let is_dir = p.is_dir;
        let act = p.act;
        let shown = if matches!(act, ManageAct::Rename | ManageAct::Delete) {
            rel.display().to_string()
        } else {
            target.display().to_string()
        };
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let run = || -> Result<OpOutcome, String> {
                let mut fs = remote::connect(&spec)?;
                match act {
                    ManageAct::NewDir => fs.mkdir_all(&target)?,
                    ManageAct::NewFile => {
                        if let Some(parent) = target.parent() {
                            if !parent.as_os_str().is_empty() {
                                fs.mkdir_all(parent)?;
                            }
                        }
                        fs.write(&target, b"", None)?;
                    }
                    ManageAct::Rename => fs.rename(&rel, &target)?,
                    ManageAct::Delete => {
                        if is_dir {
                            fs.remove_dir(&rel)?;
                        } else {
                            fs.remove_file(&rel)?;
                        }
                    }
                }
                let commit_msg = match act {
                    ManageAct::NewDir => crate::i18n::tr("Crear carpeta"),
                    ManageAct::NewFile => crate::i18n::tr("Crear archivo"),
                    ManageAct::Rename => crate::i18n::tr("Renombrar"),
                    ManageAct::Delete => crate::i18n::tr("Borrar"),
                };
                fs.finish(commit_msg)?;
                let what = match act {
                    ManageAct::NewDir => crate::i18n::tr("Carpeta creada"),
                    ManageAct::NewFile => crate::i18n::tr("Archivo creado"),
                    ManageAct::Rename => crate::i18n::tr("Renombrado"),
                    ManageAct::Delete => crate::i18n::tr("Borrado"),
                };
                Ok(OpOutcome::Managed(crate::trf!("{what} en la {side}: {shown}", what = what, side = side, shown = shown)))
            };
            let _ = tx.send(run());
            ctx.request_repaint();
        });
    }

    pub(crate) fn manage_window(&mut self, ctx: &egui::Context) {
        let Some(mut p) = self.manage_prompt.clone() else {
            return;
        };
        let (mut go, mut cancel) = (false, false);
        let title = match p.act {
            ManageAct::NewDir => crate::i18n::tr("Nueva carpeta"),
            ManageAct::NewFile => crate::i18n::tr("Nuevo archivo"),
            ManageAct::Rename => crate::i18n::tr("Renombrar"),
            ManageAct::Delete => crate::i18n::tr("Borrar"),
        };
        let side = if p.left { crate::i18n::tr("izquierda") } else { crate::i18n::tr("derecha") };
        egui::Window::new(title)
            .collapsible(false)
            .fixed_size([480.0, 240.0])
            .vscroll(true)
            .fade_in(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(460.0);
                match p.act {
                    ManageAct::Delete => {
                        ui.label(crate::trf!("Se va a borrar de la {side}:", side = side));
                        ui.label(RichText::new(p.rel.display().to_string()).monospace());
                        let warning = if p.is_dir {
                            crate::i18n::tr("Se borrarán también todos los archivos y carpetas que contiene. Esta acción no se puede deshacer.")
                        } else {
                            crate::i18n::tr("Esta acción no se puede deshacer.")
                        };
                        ui.label(RichText::new(warning).color(warn_color(ui.visuals().dark_mode)).size(12.5));
                    }
                    _ => {
                        let parent = if p.act == ManageAct::Rename {
                            p.rel.parent().map(|x| x.display().to_string()).unwrap_or_default()
                        } else {
                            p.rel.display().to_string()
                        };
                        let where_ = if parent.is_empty() { crate::i18n::tr("(raíz)").to_string() } else { parent };
                        ui.label(crate::trf!("Lado {side}. Ubicación: {where_}", side = side, where_ = where_));
                        ui.add_space(4.0);
                        ui.label(crate::i18n::tr("Nombre:"));
                        let resp = ui.add(egui::TextEdit::singleline(&mut p.name).desired_width(400.0));
                        if p.focus {
                            resp.request_focus();
                            p.focus = false;
                        }
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            go = true;
                        }
                    }
                }
                if let Some(e) = &p.error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(e).color(warn_color(ui.visuals().dark_mode)).size(12.5));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let label = match p.act {
                        ManageAct::Delete => crate::i18n::tr("Borrar"),
                        ManageAct::Rename => crate::i18n::tr("Renombrar"),
                        _ => crate::i18n::tr("Crear"),
                    };
                    let button = if p.act == ManageAct::Delete {
                        egui::Button::new(RichText::new(label).color(Color32::from_rgb(230, 90, 90)))
                    } else {
                        egui::Button::new(label)
                    };
                    if ui.add(button).clicked() {
                        go = true;
                    }
                    if ui.button(crate::i18n::tr("Cancelar")).clicked() {
                        cancel = true;
                    }
                });
            });
        if cancel {
            self.manage_prompt = None;
        } else if go {
            match self.validate_manage(&p) {
                Ok(target) => {
                    self.manage_prompt = None;
                    self.start_manage(p, target, ctx);
                }
                Err(e) => {
                    p.error = Some(e);
                    self.manage_prompt = Some(p);
                }
            }
        } else {
            // Conserva lo que se está escribiendo mientras la ventana siga abierta.
            self.manage_prompt = Some(p);
        }
    }

    /// Ventana de confirmación para borrar la selección (uno o ambos lados).
    pub(crate) fn delete_window(&mut self, ctx: &egui::Context) {
        let Some(p) = self.delete_prompt.take() else {
            return;
        };
        let exists_l = p.items.iter().any(|i| i.in_left);
        let exists_r = p.items.iter().any(|i| i.in_right);
        let target = match (p.left, p.right) {
            (true, true) => crate::i18n::tr("ambos lados"),
            (true, false) => crate::i18n::tr("el lado izquierdo"),
            (false, true) => crate::i18n::tr("el lado derecho"),
            (false, false) => crate::i18n::tr("ningún lado"),
        };

        let mut close = false;
        let mut go = false;
        egui::Window::new(crate::i18n::tr("Borrar selección"))
            .collapsible(false)
            .fixed_size([480.0, 380.0])
            .vscroll(true)
            .fade_in(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_min_width(460.0);
                ui.label(
                    RichText::new(crate::trf!("Se borrarán {} elemento(s) de {target}.", _0 = p.items.len(), target = target))
                    .strong(),
                );
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .id_salt("delete_list")
                    .max_height(200.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for it in p.items.iter().take(300) {
                            let suffix = if it.is_dir { crate::i18n::tr(" (carpeta)") } else { "" };
                            ui.label(
                                RichText::new(format!("{}{}", it.rel.display(), suffix))
                                    .monospace()
                                    .size(12.0),
                            );
                        }
                        if p.items.len() > 300 {
                            ui.label(
                                RichText::new(crate::trf!("… y {} más", _0 = p.items.len() - 300)).weak(),
                            );
                        }
                    });
                ui.add_space(4.0);
                let deleting_dir = p.items.iter().any(|i| {
                    i.is_dir && ((p.left && i.in_left) || (p.right && i.in_right))
                });
                let warning = if deleting_dir {
                    crate::i18n::tr("Las carpetas se borran con todo su contenido. Esta acción no se puede deshacer.")
                } else {
                    crate::i18n::tr("Esta acción no se puede deshacer.")
                };
                ui.label(RichText::new(warning).color(warn_color(ui.visuals().dark_mode)).size(12.5));
                if !p.left && !p.right {
                    ui.label(
                        RichText::new(crate::i18n::tr("No hay ningún lado escribible con elementos seleccionados."))
                            .color(warn_color(ui.visuals().dark_mode))
                            .size(12.5),
                    );
                }
                if let Some(e) = &p.error {
                    ui.label(RichText::new(e).color(warn_color(ui.visuals().dark_mode)).size(12.5));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let valid = (p.left && exists_l) || (p.right && exists_r);
                    let button =
                        egui::Button::new(RichText::new(crate::i18n::tr("Borrar")).color(Color32::from_rgb(230, 90, 90)));
                    let btn = ui.add_enabled(valid, button);
                    #[cfg(test)]
                    {
                        self.dbg.dialog_delete = Some(btn.rect);
                    }
                    if btn.clicked() {
                        go = true;
                    }
                    if ui.button(crate::i18n::tr("Cancelar")).clicked() {
                        close = true;
                    }
                });
            });

        if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            return;
        }
        if go {
            self.start_batch_delete(p, ctx);
        } else {
            self.delete_prompt = Some(p);
        }
    }

    /// Ejecuta el borrado por lotes en segundo plano.
    pub(crate) fn start_batch_delete(&mut self, p: DeletePrompt, ctx: &egui::Context) {
        if self.busy() {
            self.msg = crate::i18n::tr("Hay otra operación en curso").into();
            return;
        }
        // Puede ocurrir en el modo árbol, antes de haber comparado: los
        // orígenes aún no están cargados pero sí el formulario.
        let spec_l = self.spec_l.clone().or_else(|| self.cfg_l.to_spec().ok());
        let spec_r = self.spec_r.clone().or_else(|| self.cfg_r.to_spec().ok());
        let do_l = p.left && spec_l.as_ref().is_some_and(|s| s.writable());
        let do_r = p.right && spec_r.as_ref().is_some_and(|s| s.writable());
        if !do_l && !do_r {
            self.msg = crate::i18n::tr("No hay ningún lado escribible seleccionado").into();
            return;
        }
        let (spec_l, spec_r) = (
            if do_l { spec_l } else { None },
            if do_r { spec_r } else { None },
        );

        let (tx, rx) = channel();
        self.op_rx = Some(rx);
        self.op_kind = OpKind::Manage;
        self.copying = true;
        self.total = p.items.len();
        self.progress.store(0, Ordering::Relaxed);
        self.msg = crate::i18n::tr("Borrando…").into();
        let progress = self.progress.clone();
        let ctx = ctx.clone();

        std::thread::spawn(move || {
            let run = || -> Result<OpOutcome, String> {
                let mut left_fs = match &spec_l {
                    Some(s) => Some(remote::connect(s).map_err(|e| crate::trf!("Izquierda: {e}", e = e))?),
                    None => None,
                };
                let mut right_fs = match &spec_r {
                    Some(s) => Some(remote::connect(s).map_err(|e| crate::trf!("Derecha: {e}", e = e))?),
                    None => None,
                };
                let mut files = 0usize;
                let mut dirs = 0usize;
                let mut errors: Vec<String> = Vec::new();

                for it in &p.items {
                    if do_l && it.in_left {
                        if let Some(fs) = left_fs.as_mut() {
                            let res = if it.is_dir {
                                fs.remove_dir(&it.rel)
                            } else {
                                fs.remove_file(&it.rel)
                            };
                            match res {
                                Ok(()) if it.is_dir => dirs += 1,
                                Ok(()) => files += 1,
                                Err(e) if errors.len() < 20 => {
                                    errors.push(crate::trf!("izquierda: {}: {e}", _0 = it.rel.display(), e = e))
                                }
                                Err(_) => {}
                            }
                        }
                    }
                    if do_r && it.in_right {
                        if let Some(fs) = right_fs.as_mut() {
                            let res = if it.is_dir {
                                fs.remove_dir(&it.rel)
                            } else {
                                fs.remove_file(&it.rel)
                            };
                            match res {
                                Ok(()) if it.is_dir => dirs += 1,
                                Ok(()) => files += 1,
                                Err(e) if errors.len() < 20 => {
                                    errors.push(crate::trf!("derecha: {}: {e}", _0 = it.rel.display(), e = e))
                                }
                                Err(_) => {}
                            }
                        }
                    }
                    progress.fetch_add(1, Ordering::Relaxed);
                    ctx.request_repaint();
                }

                if let Some(fs) = left_fs.as_mut() {
                    fs.finish(crate::i18n::tr("Borrar por lotes"))?;
                }
                if let Some(fs) = right_fs.as_mut() {
                    fs.finish(crate::i18n::tr("Borrar por lotes"))?;
                }

                let summary = if errors.is_empty() {
                    crate::trf!("Borrado: {files} archivos, {dirs} carpetas", files = files, dirs = dirs)
                } else {
                    crate::trf!("Borrado con {} errores (primero: {})", _0 = errors.len(), _1 = errors[0])
                };
                Ok(OpOutcome::Managed(summary))
            };
            let _ = tx.send(run());
            ctx.request_repaint();
        });
    }
}
