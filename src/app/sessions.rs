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
    /// Construye la sesión con la configuración actual, conservando la fecha
    /// de creación de la sesión existente si la hay.
    pub(crate) fn build_current_session(
        &self,
        name: String,
        existing: Option<&Session>,
        warnings: &mut Vec<String>,
    ) -> Session {
        let left = Self::persist_side(&self.cfg_l, &name, "izq", crate::i18n::tr("Izquierda"), warnings);
        let right = Self::persist_side(&self.cfg_r, &name, "der", crate::i18n::tr("Derecha"), warnings);
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
        let created_at = Session::preserving_created_at(existing, &now);
        Session {
            name,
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
            excluded_paths: self.excluded_paths.iter().cloned().collect(),
            hide_gitignore_l: self.tree_l.hide_gitignored,
            hide_gitignore_r: self.tree_r.hide_gitignored,
            saved_at: now,
            created_at,
        }
    }

    pub(crate) fn save_session(&mut self) {
        let name = self.session_name.trim().to_string();
        if name.is_empty() {
            self.msg = crate::i18n::tr("Escribe un nombre para la sesión").into();
            return;
        }
        if !Self::is_filled(&self.cfg_l) || !Self::is_filled(&self.cfg_r) {
            self.msg = crate::i18n::tr("Completa los dos lados antes de guardar la sesión").into();
            return;
        }
        let mut warnings: Vec<String> = Vec::new();
        let existing = self.sessions.iter().find(|s| s.name == name);
        let session = self.build_current_session(name.clone(), existing, &mut warnings);
        if let Some(x) = self.sessions.iter_mut().find(|s| s.name == name) {
            *x = session;
        } else {
            self.sessions.push(session);
            self.sessions.sort_by_key(|s| s.name.to_lowercase());
        }
        self.msg = match profiles::save_sessions(&self.sessions) {
            Ok(()) if warnings.is_empty() => crate::trf!("Sesión «{name}» guardada", name = name),
            Ok(()) => crate::trf!("Sesión «{name}» guardada. Aviso: {}", name = name, _0 = warnings.join("; ")),
            Err(e) => crate::trf!("No se pudo guardar la sesión: {e}", e = e),
        };
    }

    /// Restaura los dos orígenes y las opciones de una sesión, y compara de inmediato.
    pub(crate) fn load_session(&mut self, idx: usize, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        self.db_compare_open = false;
        self.db_ui.leave();
        let Some(s) = self.sessions.get(idx).cloned() else {
            return;
        };
        let mut notes: Vec<String> = Vec::new();
        if let Some(n) = self.cfg_l.apply_profile(&s.left) {
            notes.push(crate::trf!("Izquierda: {n}", n = n));
        }
        if let Some(n) = self.cfg_r.apply_profile(&s.right) {
            notes.push(crate::trf!("Derecha: {n}", n = n));
        }
        self.only_diff = s.only_diff;
        self.content_only = s.content_only;
        self.deep = s.deep;
        self.meta_check = s.meta_check;
        self.text_exclusions_l = s.text_exclusions_l.clone();
        self.text_exclusions_r = s.text_exclusions_r.clone();
        self.diff_exclusions_l = s.diff_exclusions_l.clone();
        self.diff_exclusions_r = s.diff_exclusions_r.clone();
        self.tree_l.hide_gitignored = s.hide_gitignore_l;
        self.tree_r.hide_gitignored = s.hide_gitignore_r;
        self.session_name = s.name.clone();

        let mut sl = match self.cfg_l.to_spec() {
            Ok(x) => x,
            Err(e) => {
                self.msg = crate::trf!("Sesión «{}», izquierda: {e}", _0 = s.name, e = e);
                return;
            }
        };
        let mut sr = match self.cfg_r.to_spec() {
            Ok(x) => x,
            Err(e) => {
                self.msg = crate::trf!("Sesión «{}», derecha: {e}", _0 = s.name, e = e);
                return;
            }
        };
        // Si el lado estaba viendo otra rama, se vuelve a abrir esa rama.
        let bl = match (&s.left_branch, &sl) {
            (Some(b), Spec::Local(dir)) => Some(Spec::Git {
                dir: dir.clone(),
                branch: b.clone(),
            }),
            _ => None,
        };
        if let Some(x) = bl {
            sl = x;
        }
        let br = match (&s.right_branch, &sr) {
            (Some(b), Spec::Local(dir)) => Some(Spec::Git {
                dir: dir.clone(),
                branch: b.clone(),
            }),
            _ => None,
        };
        if let Some(x) = br {
            sr = x;
        }
        self.excluded_paths = s
            .excluded_paths
            .iter()
            .filter(|p| !p.as_os_str().is_empty())
            .cloned()
            .collect();
        self.excluded_entries_cache.clear();
        self.collapse_next = true;
        self.run_scan(sl, sr, ctx);
        if !notes.is_empty() {
            self.carry_msg = format!("{}. ", notes.join(". "));
        }
    }

    // ───────────── Ramas git ─────────────

    pub(crate) fn on_branch_click(&mut self, left: bool, branch: String) {
        let Some(g) = (if left { &self.git_l } else { &self.git_r }) else {
            return;
        };
        let is_head = g.branches.iter().any(|b| b.is_head && b.name == branch);
        if is_head && g.snapshot.is_none() {
            return; // ya es la rama cargada
        }
        self.branch_prompt = Some(BranchPrompt {
            left,
            branch,
            is_head,
            dirty: g.dirty.len(),
        });
    }

    /// Hace checkout en la carpeta de trabajo de la rama que ese lado compara,
    /// sin abandonar la comparación entre ramas.
    pub(crate) fn checkout_branch_from_compare(&mut self, left: bool, ctx: &egui::Context) {
        let Some(branch) = (if left { &self.git_l } else { &self.git_r })
            .as_ref()
            .and_then(|g| g.snapshot.clone())
        else {
            return;
        };
        let Some(dir) = (if left { &self.spec_l } else { &self.spec_r })
            .as_ref()
            .and_then(|s| s.git_dir())
            .map(Path::to_path_buf)
        else {
            return;
        };
        match gitinfo::checkout(&dir, &branch) {
            Ok(()) => {
                let notice = crate::trf!("Carpeta de trabajo cambiada a «{branch}»", branch = branch);
                // Si el otro lado es la carpeta de trabajo, su contenido acaba
                // de cambiar y hay que volver a comparar. Si los dos lados son
                // ramas, basta con refrescar la información de git.
                let touches_worktree = [&self.spec_l, &self.spec_r]
                    .iter()
                    .any(|s| matches!(s, Some(Spec::Local(p)) if p == &dir));
                if touches_worktree {
                    self.carry_msg = format!("{notice}. ", notice = notice);
                    self.refresh(ctx);
                } else {
                    self.msg = notice;
                    self.git_l = self.spec_l.as_ref().and_then(git_for);
                    self.git_r = self.spec_r.as_ref().and_then(git_for);
                    ctx.request_repaint();
                }
            }
            Err(e) => {
                self.msg = crate::trf!("No se pudo cambiar la carpeta de trabajo a «{branch}»: {e}", branch = branch, e = e);
            }
        }
    }

    pub(crate) fn apply_branch(
        &mut self,
        left: bool,
        branch: &str,
        action: BranchAction,
        ctx: &egui::Context,
    ) {
        let (Some(l), Some(r)) = (self.spec_l.clone(), self.spec_r.clone()) else {
            return;
        };
        let Some(dir) = (if left { &l } else { &r })
            .git_dir()
            .map(|d| d.to_path_buf())
        else {
            return;
        };
        let new = match action {
            BranchAction::Work => Spec::Local(dir),
            BranchAction::Snapshot => Spec::Git {
                dir,
                branch: branch.to_string(),
            },
            BranchAction::Checkout => match gitinfo::checkout(&dir, branch) {
                Ok(()) => Spec::Local(dir),
                Err(e) => {
                    self.msg = crate::trf!("No se pudo cambiar a «{branch}»: {e}", branch = branch, e = e);
                    return;
                }
            },
        };
        let (sl, sr) = if left { (new, r) } else { (l, new) };
        self.collapse_next = true;
        self.run_scan(sl, sr, ctx);
    }

    pub(crate) fn branch_window(&mut self, ctx: &egui::Context) {
        let Some(p) = self.branch_prompt.clone() else {
            return;
        };
        let mut action = None;
        let mut close = false;
        egui::Window::new(crate::trf!("Rama «{}»", _0 = p.branch))
            .collapsible(false)
            .fixed_size([450.0, 280.0])
            .vscroll(true)
            .fade_in(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                if p.is_head {
                    ui.label(crate::trf!("Este lado está viendo otra rama. ¿Volver a la carpeta de trabajo (rama «{}»)?", _0 = p.branch));
                    ui.horizontal(|ui| {
                        if ui.button(crate::i18n::tr("Volver a la carpeta de trabajo")).clicked() {
                            action = Some(BranchAction::Work);
                        }
                        if ui.button(crate::i18n::tr("Cancelar")).clicked() {
                            close = true;
                        }
                    });
                    return;
                }
                ui.label(crate::i18n::tr("¿Cómo quieres cargar esta rama?"));
                ui.label(RichText::new(crate::i18n::tr("- Ver la rama: compara su contenido sin tocar tus archivos; las copias hacia ella se guardan como commits.")).size(12.5));
                ui.label(RichText::new(crate::i18n::tr("- Checkout: cambia los archivos de la carpeta a esa rama (git checkout).")).size(12.5));
                if p.dirty > 0 {
                    ui.label(
                        RichText::new(crate::trf!("Atención: hay {} cambios sin confirmar. El checkout no sobrescribe nada: fallará si hay conflictos.", _0 = p.dirty))
                        .color(warn_color(ui.visuals().dark_mode))
                        .size(12.5),
                    );
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button(crate::i18n::tr("Ver la rama")).clicked() {
                        action = Some(BranchAction::Snapshot);
                    }
                    if ui.button(crate::i18n::tr("Hacer checkout")).clicked() {
                        action = Some(BranchAction::Checkout);
                    }
                    if ui.button(crate::i18n::tr("Cancelar")).clicked() {
                        close = true;
                    }
                });
            });
        if close {
            self.branch_prompt = None;
        }
        if let Some(a) = action {
            self.branch_prompt = None;
            self.apply_branch(p.left, &p.branch, a, ctx);
        }
    }

    // ───────────── Ventana de guardar sesión ─────────────

    pub(crate) fn session_save_window(&mut self, ctx: &egui::Context) {
        let Some(prompt) = self.session_save_prompt.clone() else {
            return;
        };
        let dark = ctx.style().visuals.dark_mode;
        let warn = warn_color(dark);
        let accent = ctx.style().visuals.selection.bg_fill;

        let mut prompt_ui = prompt.clone();
        let mut save = false;
        let mut close = false;
        let title = if prompt.save_as {
            crate::i18n::tr("Guardar sesión como…")
        } else {
            crate::i18n::tr("Guardar sesión")
        };

        egui::Window::new(title)
            .collapsible(false)
            .fixed_size([420.0, 240.0])
            .vscroll(true)
            .fade_in(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                ui.set_min_width(380.0);
                ui.vertical(|ui| {
                    ui.add_space(4.0);
                    ui.label(RichText::new(crate::i18n::tr("Nombre de la sesión")).strong().size(12.5));
                    ui.add_space(4.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut prompt_ui.name)
                            .desired_width(f32::INFINITY)
                            .hint_text(crate::i18n::tr("Mi proyecto")),
                    );
                    if let Some(e) = &prompt_ui.error {
                        ui.add_space(4.0);
                        ui.label(RichText::new(e).color(warn).size(11.0));
                    }
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let cancel_btn = ui.button(crate::i18n::tr("Cancelar"));
                            if cancel_btn.clicked() {
                                close = true;
                            }
                            let save_btn = ui.add(
                                egui::Button::new(
                                    RichText::new(crate::i18n::tr("Guardar")).strong().color(Color32::WHITE),
                                )
                                .fill(accent),
                            );
                            if save_btn.clicked() {
                                save = true;
                            }
                        });
                    });
                });
            });

        if close {
            self.session_save_prompt = None;
        }
        if let Some(p) = self.session_save_prompt.as_mut() {
            p.name = prompt_ui.name;
        }
        if save {
            let Some(prompt) = self.session_save_prompt.as_ref() else {
                return;
            };
            let name = prompt.name.trim().to_string();
            let save_as = prompt.save_as;
            if name.is_empty() {
                if let Some(p) = self.session_save_prompt.as_mut() {
                    p.error = Some(crate::i18n::tr("Escribe un nombre para la sesión").into());
                }
                return;
            }
            // Validar nombre duplicado si es "Guardar como" o sesión nueva
            if save_as && self.sessions.iter().any(|s| s.name == name) {
                if let Some(p) = self.session_save_prompt.as_mut() {
                    p.error = Some(crate::i18n::tr("Ya existe una sesión con ese nombre").into());
                }
                return;
            }
            if !Self::is_filled(&self.cfg_l) || !Self::is_filled(&self.cfg_r) {
                if let Some(p) = self.session_save_prompt.as_mut() {
                    p.error = Some(crate::i18n::tr("Completa los dos lados antes de guardar la sesión").into());
                }
                return;
            }
            self.session_name = name.clone();
            self.session_save_prompt = None;
            self.save_session();
        }
    }

    // ───────────── Ventana de guardado con mensaje de commit ─────────────

    /// Muestra el prompt para pedir mensaje de commit al guardar en una rama git.
    pub(crate) fn save_window(&mut self, ctx: &egui::Context) {
        let Some(prompt) = self.save_prompt.clone() else {
            return;
        };
        let warn = warn_color(ctx.style().visuals.dark_mode);
        let accent = ctx.style().visuals.selection.bg_fill;

        let mut prompt_ui = prompt.clone();
        let mut close = false;

        // Título con información de la rama actual si es diferente
        let mut title = crate::trf!("Guardar en «{}»", _0 = prompt.target_branch);
        if !prompt.head_branch.is_empty() && prompt.head_branch != prompt.target_branch {
            title.push_str(&crate::trf!(" (HEAD: «{}»)", _0 = prompt.head_branch));
        }

        egui::Window::new(title)
            .collapsible(false)
            .fixed_size([420.0, 240.0])
            .vscroll(true)
            .fade_in(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                ui.set_min_width(380.0);
                ui.vertical(|ui| {
                    ui.add_space(4.0);
                    ui.label(RichText::new(crate::i18n::tr("Mensaje del commit:")).size(12.5));
                    ui.add_space(4.0);
                    ui.add(
                        egui::TextEdit::multiline(&mut prompt_ui.commit_message)
                            .desired_width(f32::INFINITY)
                            .desired_rows(4)
                            .hint_text(crate::i18n::tr("Describe los cambios...")),
                    );
                    if let Some(e) = &prompt_ui.error {
                        ui.add_space(4.0);
                        ui.label(RichText::new(e).color(warn).size(11.0));
                    }
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let cancel_btn = ui.button(crate::i18n::tr("Cancelar"));
                            if cancel_btn.clicked() {
                                close = true;
                            }
                            let save_btn = ui.add(
                                egui::Button::new(
                                    RichText::new(crate::i18n::tr("Guardar")).strong().color(Color32::WHITE),
                                )
                                .fill(accent),
                            );
                            if save_btn.clicked() {
                                if prompt_ui.commit_message.trim().is_empty() {
                                    if let Some(p) = self.save_prompt.as_mut() {
                                        p.error = Some(crate::i18n::tr("Escribe un mensaje para el commit").into());
                                    }
                                    return;
                                }
                                self.save_prompt = None;
                                self.start_save_with_message(
                                    prompt.tab_id,
                                    prompt.left,
                                    prompt_ui.commit_message.clone(),
                                    ctx,
                                );
                            }
                        });
                    });
                });
            });

        if close {
            self.save_prompt = None;
        }
        if let Some(p) = self.save_prompt.as_mut() {
            p.commit_message = prompt_ui.commit_message;
        }
    }

    // ───────────── Advertencia de rama de destino ─────────────

    /// Muestra advertencia cuando se guarda en una rama que no es HEAD.
    pub(crate) fn branch_mismatch_window(&mut self, ctx: &egui::Context) {
        let Some(p) = self.branch_mismatch_prompt.clone() else {
            return;
        };
        let accent = ctx.style().visuals.selection.bg_fill;
        let mut close = false;
        let mut proceed = false;

        egui::Window::new(crate::trf!("Advertencia: rama «{}»", _0 = p.target_branch))
            .collapsible(false)
            .fixed_size([400.0, 200.0])
            .vscroll(true)
            .fade_in(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(380.0);
                ui.set_min_width(340.0);
                ui.vertical(|ui| {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(crate::trf!("La rama destino «{}» no es la rama actual HEAD «{}».\n\nLos cambios se guardarán en «{}» aunque tu carpeta de trabajo esté en «{}».", _0 = p.target_branch, _1 = p.head_branch, _2 = p.target_branch, _3 = p.head_branch))
                        .size(12.5),
                    );
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button(crate::i18n::tr("Cancelar")).clicked() {
                                close = true;
                            }
                            if ui
                                .add_sized([120.0, 30.0], egui::Button::new(crate::i18n::tr("Continuar")).fill(accent))
                                .clicked()
                            {
                                proceed = true;
                            }
                        });
                    });
                });
            });

        if close {
            self.branch_mismatch_prompt = None;
        }
        if proceed {
            // El usuario aceptó guardar en una rama que no es HEAD: pedir el
            // mensaje de commit y continuar con el guardado.
            self.save_prompt = Some(SavePrompt {
                tab_id: p.tab_id,
                left: p.left,
                commit_message: String::new(),
                target_branch: p.target_branch,
                head_branch: p.head_branch,
                error: None,
            });
        }
    }
}
