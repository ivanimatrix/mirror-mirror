use crate::*;
use eframe::egui::{self, Align2, RichText};
use std::path::Path;

/// Ramas locales de la carpeta y rama activa. Falla si la carpeta no existe o
/// no pertenece a un repositorio git.
pub(crate) fn branch_choices(folder: &str) -> Result<(Vec<String>, String), String> {
    let folder = folder.trim();
    if folder.is_empty() {
        return Err(crate::i18n::tr("Escribe la carpeta que quieres comparar").into());
    }
    if !Path::new(folder).is_dir() {
        return Err(crate::i18n::tr("La carpeta no existe o no es un directorio").into());
    }
    let g = gitinfo::read(Path::new(folder)).ok_or(
        crate::i18n::tr("La carpeta no pertenece a un repositorio git. Para comparar la misma carpeta \
         entre ramas, primero debe ser un repositorio git."),
    )?;
    let mut branches: Vec<String> = g.branches.into_iter().map(|b| b.name).collect();
    branches.sort_by_key(|b| b.to_lowercase());
    Ok((branches, g.head))
}

/// Valida la petición y construye los dos orígenes de la comparación.
pub(crate) fn branch_compare_specs(
    folder: &str,
    left: &str,
    right: &str,
) -> Result<(Spec, Spec), String> {
    let folder = folder.trim();
    let left = left.trim();
    let right = right.trim();
    if folder.is_empty() {
        return Err(crate::i18n::tr("Escribe la carpeta que quieres comparar").into());
    }
    if left.is_empty() || right.is_empty() {
        return Err(crate::i18n::tr("Elige una rama para cada lado").into());
    }
    if left == right {
        return Err(crate::i18n::tr("Elige dos ramas distintas para poder ver diferencias").into());
    }
    let (branches, _) = branch_choices(folder)?;
    if !branches.iter().any(|b| b == left) {
        return Err(crate::trf!("La rama «{left}» no existe en este repositorio", left = left));
    }
    if !branches.iter().any(|b| b == right) {
        return Err(crate::trf!("La rama «{right}» no existe en este repositorio", right = right));
    }
    let dir = std::path::PathBuf::from(folder);
    Ok((
        Spec::Git {
            dir: dir.clone(),
            branch: left.to_string(),
        },
        Spec::Git {
            dir,
            branch: right.to_string(),
        },
    ))
}

fn reload(p: &mut BranchComparePrompt) {
    match branch_choices(&p.folder) {
        Ok((branches, head)) => {
            p.loaded_folder = p.folder.trim().to_string();
            if !branches.contains(&p.left) {
                p.left = if branches.contains(&head) {
                    head.clone()
                } else {
                    branches.first().cloned().unwrap_or_default()
                };
            }
            if !branches.contains(&p.right) || p.right == p.left {
                p.right = branches
                    .iter()
                    .find(|b| **b != p.left)
                    .cloned()
                    .unwrap_or_default();
            }
            p.branches = branches;
            p.error = None;
        }
        Err(e) => {
            p.branches.clear();
            p.loaded_folder = p.folder.trim().to_string();
            p.error = Some(e);
        }
    }
}

impl App {
    /// Abre el diálogo de comparación de una misma carpeta entre dos ramas.
    pub(crate) fn open_branch_compare(&mut self) {
        let folder = [&self.cfg_l, &self.cfg_r]
            .iter()
            .find(|c| c.kind == SrcKind::Local && !c.path.trim().is_empty())
            .map(|c| c.path.trim().to_string())
            .unwrap_or_default();
        let mut p = BranchComparePrompt {
            folder,
            left: String::new(),
            right: String::new(),
            branches: Vec::new(),
            loaded_folder: String::new(),
            error: None,
        };
        if !p.folder.is_empty() {
            reload(&mut p);
        }
        self.branch_compare_prompt = Some(p);
    }

    pub(crate) fn start_branch_compare(
        &mut self,
        p: &BranchComparePrompt,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        let (sl, sr) = branch_compare_specs(&p.folder, &p.left, &p.right)?;
        let folder = p.folder.trim().to_string();
        for cfg in [&mut self.cfg_l, &mut self.cfg_r] {
            cfg.kind = SrcKind::Local;
            cfg.path = folder.clone();
            cfg.site_just_loaded = false;
            cfg.site_name.clear();
        }
        self.session_name.clear();
        self.collapse_next = true;
        self.run_scan(sl, sr, ctx);
        Ok(())
    }

    pub(crate) fn branch_compare_window(&mut self, ctx: &egui::Context) {
        let Some(mut p) = self.branch_compare_prompt.clone() else {
            return;
        };
        let dark = ctx.style().visuals.dark_mode;
        let (mut go, mut close, mut browse, mut refresh) = (false, false, false, false);
        egui::Window::new(crate::i18n::tr("Comparar la misma carpeta entre ramas"))
            .collapsible(false)
            .fixed_size([620.0, 360.0])
            .vscroll(true)
            .fade_in(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(590.0);
                ui.label(
                    RichText::new(
                        crate::i18n::tr("Compara el contenido de la misma carpeta en dos ramas de git. \
                         La carpeta debe pertenecer a un repositorio git."),
                    )
                    .size(12.5),
                );
                ui.label(
                    RichText::new(
                        crate::i18n::tr("Al copiar diferencias hacia una rama se crea un commit; si esa rama \
                         está activa, también se actualizan los archivos de la carpeta de trabajo."),
                    )
                    .weak()
                    .size(11.5),
                );
                ui.add_space(6.0);

                ui.label(RichText::new(crate::i18n::tr("Carpeta del repositorio")).strong().size(12.0));
                ui.horizontal(|ui| {
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut p.folder)
                            .desired_width(420.0)
                            .hint_text("/ruta/al/repositorio"),
                    );
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        refresh = true;
                    }
                    if ui.button(crate::i18n::tr("Examinar…")).clicked() {
                        browse = true;
                    }
                    if ui
                        .button(crate::i18n::tr("Cargar ramas"))
                        .on_hover_text(crate::i18n::tr("Vuelve a leer las ramas locales del repositorio"))
                        .clicked()
                    {
                        refresh = true;
                    }
                });
                if p.loaded_folder != p.folder.trim() {
                    ui.label(
                        RichText::new(
                            crate::i18n::tr("La carpeta cambió: pulsa «Cargar ramas» para actualizar la lista."),
                        )
                        .weak()
                        .size(11.0),
                    );
                }
                ui.add_space(8.0);

                let enabled = !p.branches.is_empty();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(crate::i18n::tr("Rama izquierda")).size(12.0));
                        egui::ComboBox::from_id_salt("branch_compare_left")
                            .selected_text(if p.left.is_empty() {
                                crate::i18n::tr("(elige una rama)")
                            } else {
                                &p.left
                            })
                            .width(220.0)
                            .show_ui(ui, |ui| {
                                ui.add_enabled_ui(enabled, |ui| {
                                    for b in &p.branches {
                                        ui.selectable_value(&mut p.left, b.clone(), b);
                                    }
                                });
                            });
                    });
                    ui.add_space(18.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(crate::i18n::tr("Rama derecha")).size(12.0));
                        egui::ComboBox::from_id_salt("branch_compare_right")
                            .selected_text(if p.right.is_empty() {
                                crate::i18n::tr("(elige una rama)")
                            } else {
                                &p.right
                            })
                            .width(220.0)
                            .show_ui(ui, |ui| {
                                ui.add_enabled_ui(enabled, |ui| {
                                    for b in &p.branches {
                                        ui.selectable_value(&mut p.right, b.clone(), b);
                                    }
                                });
                            });
                    });
                });
                ui.add_space(4.0);
                if let Some(e) = &p.error {
                    ui.label(RichText::new(e).color(warn_color(dark)).size(12.0));
                } else if p.branches.len() < 2 && !p.branches.is_empty() {
                    ui.label(
                        RichText::new(
                            crate::i18n::tr("El repositorio solo tiene una rama. Crea otra para poder compararlas."),
                        )
                        .color(warn_color(dark))
                        .size(12.0),
                    );
                }
                ui.add_space(8.0);
                ui.separator();
                ui.horizontal(|ui| {
                    let valid = !p.branches.is_empty()
                        && !p.left.is_empty()
                        && !p.right.is_empty()
                        && p.left != p.right;
                    if ui
                        .add_enabled(valid, egui::Button::new(crate::i18n::tr("Comparar ramas")))
                        .clicked()
                    {
                        go = true;
                    }
                    if ui.button(crate::i18n::tr("Cancelar")).clicked() {
                        close = true;
                    }
                });
            });
        if browse {
            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                p.folder = folder.display().to_string();
                refresh = true;
            }
        }
        if refresh {
            reload(&mut p);
        }
        if close {
            self.branch_compare_prompt = None;
        } else if go {
            match self.start_branch_compare(&p, ctx) {
                Ok(()) => self.branch_compare_prompt = None,
                Err(e) => {
                    p.error = Some(e);
                    self.branch_compare_prompt = Some(p);
                }
            }
        } else {
            self.branch_compare_prompt = Some(p);
        }
    }
}
