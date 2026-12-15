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

/// Botón de filtro tipo *pill* para la barra de herramientas contextual.
/// Activo: relleno de acento al 18 %, borde y texto de acento. Inactivo:
/// superficie de chrome, borde sutil y texto secundario.
pub(crate) fn ui_filter_pill(
    ui: &mut Ui,
    palette: &crate::ui::ThemePalette,
    label: &str,
    count: Option<usize>,
    active: bool,
) -> egui::Response {
    let text = match count {
        Some(n) => format!("{label} · {n}"),
        None => label.to_string(),
    };
    let font = egui::TextStyle::Small.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(text, font, Color32::PLACEHOLDER);
    let pad = vec2(10.0, 3.0);
    let size = galley.size() + pad * 2.0;
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered() && ui.is_enabled();
        let (fill, border, fg) = if active {
            (
                palette.accent.linear_multiply(0.18),
                palette.accent,
                palette.accent,
            )
        } else if hovered {
            (
                palette.bg_elevated,
                palette.border_strong,
                palette.text_primary,
            )
        } else {
            (
                palette.bg_chrome,
                palette.border_subtle,
                palette.text_secondary,
            )
        };
        let p = ui.painter();
        p.rect(
            rect,
            Rounding::same(rect.height() / 2.0),
            fill,
            Stroke::new(1.0_f32, border),
        );
        p.galley(rect.center() - galley.size() / 2.0, galley, fg);
    }
    resp
}

/// Botón de acción primaria: relleno sólido de acento, texto contrastado y
/// esquinas de 4 px.
pub(crate) fn ui_primary_button(
    ui: &mut Ui,
    palette: &crate::ui::ThemePalette,
    label: &str,
    enabled: bool,
) -> egui::Response {
    let btn = egui::Button::new(RichText::new(label).strong().color(palette.accent_text))
        .fill(palette.accent)
        .rounding(4.0)
        .stroke(Stroke::NONE);
    ui.add_enabled(enabled, btn)
}

/// Modal unificado compartido (definido en `crate::ui` para que también lo
/// usen las vistas del motor de bases de datos).
pub(crate) use crate::ui::{ide_modal_footer, show_ide_modal};

/// Panel de un lado. Devuelve eventos para listar, navegar, etc.
pub(crate) fn source_panel(
    ui: &mut Ui,
    id: &str,
    label: &str,
    c: &mut SourceCfg,
    sites: &[Profile],
) -> SideEvent {
    let mut list = false;
    let mut browse = false;
    let mut site: Option<usize> = None;
    let mut local_folder = false;

    // ── ComboBox "Lugares": SIEMPRE visible ───────────────────────────────
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).strong());

        egui::ComboBox::new((id, "lugares"), "")
            .width(100.0)
            .selected_text("Lugares")
            .show_ui(ui, |ui| {
                // Opción "Este equipo" - abre diálogo de carpeta local
                if ui.selectable_label(false, "🖥  Este equipo").clicked() {
                    local_folder = true;
                }
                ui.separator();
                // Sitios guardados
                if sites.is_empty() {
                    ui.label(RichText::new("(no hay sitios guardados)").weak());
                    ui.label(RichText::new("Menú «Administrar sitios»").weak().size(11.5));
                } else {
                    for (i, s) in sites.iter().enumerate() {
                        let site_label = format!("🌐  {}", s.name);
                        if ui
                            .selectable_label(false, site_label)
                            .on_hover_text(describe_profile(s, &None))
                            .clicked()
                        {
                            site = Some(i);
                        }
                    }
                }
            });
    });

    // ── Procesar eventos del ComboBox ─────────────────────────────────────
    // Si se seleccionó un sitio o "Este equipo", devolver el evento inmediatamente
    // SIN mostrar el panel simplificado (evita que el panel quede en estado inconsistente)
    if let Some(i) = site {
        return SideEvent {
            list,
            browse,
            site: Some(i),
            local_folder,
        };
    }

    // Si se seleccionó "Este equipo", abrir diálogo de carpeta local
    if local_folder {
        return SideEvent {
            list: false,
            browse: false,
            site: None,
            local_folder: true,
        };
    }

    // ── Panel simplificado cuando site_just_loaded es true ─────────────────
    // Muestra solo: "Sitio cargado: <nombre>", ruta remota, y botones Listar/Navegar
    // Solo se muestra si no hay intentos de cambio de sitio pendientes
    if c.site_just_loaded {
        ui.add_space(4.0);
        // Mostrar nombre del sitio cargado como etiqueta
        ui.horizontal(|ui| {
            ui.label(RichText::new("Sitio cargado:").weak());
            ui.label(RichText::new(&c.site_name).strong());
        });
        ui.horizontal(|ui| {
            ui.label("Ruta remota");
            let w = (ui.available_width() - 190.0).max(80.0);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut c.remote_path)
                    .desired_width(w)
                    .hint_text("/var/www  (vacío = carpeta de inicio)"),
            );
            // Enter en la ruta remota lista esa carpeta (igual que el botón «Listar»).
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                list = true;
            }
            if ui
                .button("Listar")
                .on_hover_text("Se conecta y muestra el contenido de la carpeta remota")
                .clicked()
            {
                list = true;
            }
            if ui
                .button("Navegar…")
                .on_hover_text(
                    "Explora las carpetas del servidor y elige la ruta que quieres cargar",
                )
                .clicked()
            {
                browse = true;
            }
        });
        // Preservar local_folder del ComboBox (para "Este equipo")
        return SideEvent {
            list,
            browse,
            site: None,
            local_folder,
        };
    }

    // ── Panel para sitio remoto (SFTP/FTP) ────────────────────────────────
    // Mostramos directamente los campos de conexión (sin dropdown Local/SFTP/FTP)
    if c.kind != SrcKind::Local {
        // Host y Puerto en una línea
        ui.horizontal(|ui| {
            ui.label("Host");
            ui.add(
                egui::TextEdit::singleline(&mut c.host)
                    .desired_width(180.0)
                    .hint_text("servidor.com"),
            );
            ui.label("Puerto");
            ui.add(egui::TextEdit::singleline(&mut c.port).desired_width(50.0));
        });

        // Usuario y autenticación
        ui.horizontal(|ui| {
            ui.label("Usuario");
            ui.add(egui::TextEdit::singleline(&mut c.user).desired_width(120.0));
            if c.kind == SrcKind::Sftp {
                egui::ComboBox::new((id, "auth"), "")
                    .width(120.0)
                    .selected_text(auth_name(c.auth))
                    .show_ui(ui, |ui| {
                        for a in [Auth::Password, Auth::Key, Auth::Agent] {
                            ui.selectable_value(&mut c.auth, a, auth_name(a));
                        }
                    });
            }
            if c.kind == SrcKind::Ftp || c.auth == Auth::Password {
                ui.label("Contraseña");
                let show_id = egui::Id::new((id, "show_pw"));
                let mut show = ui
                    .ctx()
                    .data(|d| d.get_temp::<bool>(show_id).unwrap_or(false));
                ui.add(
                    egui::TextEdit::singleline(&mut c.password)
                        .password(!show)
                        .desired_width(130.0),
                );
                if ui
                    .small_button(if show { "Ocultar" } else { "Ver" })
                    .on_hover_text("Mostrar u ocultar la contraseña")
                    .clicked()
                {
                    show = !show;
                    ui.ctx().data_mut(|d| d.insert_temp(show_id, show));
                }
            }
        });

        // Clave SSH y frase si es SFTP con clave
        if c.kind == SrcKind::Sftp && c.auth == Auth::Key {
            ui.horizontal(|ui| {
                ui.label("Clave");
                ui.add(egui::TextEdit::singleline(&mut c.key_path).desired_width(220.0));
                if ui.button("Elegir…").clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_file() {
                        c.key_path = p.display().to_string();
                    }
                }
                ui.label("Frase");
                let show_id = egui::Id::new((id, "show_phrase"));
                let mut show = ui
                    .ctx()
                    .data(|d| d.get_temp::<bool>(show_id).unwrap_or(false));
                ui.add(
                    egui::TextEdit::singleline(&mut c.passphrase)
                        .password(!show)
                        .desired_width(110.0),
                );
                if ui
                    .small_button(if show { "Ocultar" } else { "Ver" })
                    .on_hover_text("Mostrar u ocultar la frase de la clave")
                    .clicked()
                {
                    show = !show;
                    ui.ctx().data_mut(|d| d.insert_temp(show_id, show));
                }
            });
        }

        // Recordar contraseña
        if c.kind == SrcKind::Ftp || c.auth != Auth::Agent {
            ui.checkbox(
                &mut c.remember_pw,
                format!(
                    "Recordar contraseña (con la sesión) en {}",
                    profiles::keyring_backend()
                ),
            )
                .on_hover_text(
                    "Se guarda cifrada en el almacén de secretos del sistema cuando guardas la sesión.\nSe rellena sola al cargarla.",
                );
        }

        // Ruta remota + Listar + Navegar
        ui.horizontal(|ui| {
            ui.label("Ruta remota");
            let w = (ui.available_width() - 190.0).max(80.0);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut c.remote_path)
                    .desired_width(w)
                    .hint_text("/var/www  (vacío = carpeta de inicio)"),
            );
            // Enter en la ruta remota lista esa carpeta (igual que el botón «Listar»).
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                list = true;
            }
            if ui
                .button("Listar")
                .on_hover_text("Se conecta y muestra el contenido de la carpeta remota")
                .clicked()
            {
                list = true;
            }
            if ui
                .button("Navegar…")
                .on_hover_text(
                    "Explora las carpetas del servidor y elige la ruta que quieres cargar",
                )
                .clicked()
            {
                browse = true;
            }
        });

        if c.kind == SrcKind::Ftp {
            ui.checkbox(&mut c.secure, "FTPS (TLS explícito)")
                .on_hover_text(
                    "Cifra la conexión y las credenciales con TLS y verifica el certificado del servidor.",
                );
            if !c.secure {
                ui.label(
                    RichText::new("FTP no cifra la conexión (la contraseña viaja en claro). Activa FTPS o usa SFTP si el servidor lo permite.")
                        .size(11.0)
                        .color(warn_color(ui.visuals().dark_mode)),
                );
            }
        }
    } else {
        // ── Modo Local: campo de ruta con botón Examinar a la derecha ──
        // Asegurarnos de que site_just_loaded esté desactivado en modo Local
        if c.site_just_loaded {
            c.site_just_loaded = false;
            c.site_name.clear();
        }
        ui.horizontal(|ui| {
            // Campo de ruta: ocupa el espacio disponible (egui lo expande naturalmente)
            let resp = ui.add(
                egui::TextEdit::singleline(&mut c.path)
                    .hint_text("Ruta de la carpeta local (Enter para ver su contenido)"),
            );
            if resp.lost_focus() && !c.path.trim().is_empty() {
                list = true;
            }
            // Botón Examinar: egui lo coloca inmediatamente después del campo de texto,
            // quedando alineado a la derecha sin solaparse
            if ui.button("Examinar…").clicked() {
                if let Some(p) = rfd::FileDialog::new().pick_folder() {
                    c.path = p.display().to_string();
                    list = true;
                }
            }
        });
    }

    SideEvent {
        list,
        browse,
        site: None,
        local_folder: false,
    }
}
/// Tarjeta de información de git de un lado. Devuelve la acción pulsada, si hay.
pub(crate) fn git_card(
    ui: &mut Ui,
    id: &str,
    info: &Option<GitInfo>,
    remote: Option<&str>,
) -> Option<GitCardAction> {
    let dark = ui.visuals().dark_mode;
    let mut clicked: Option<GitCardAction> = None;
    Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if let Some(desc) = remote {
            chip(
                ui,
                "servidor remoto",
                ui.visuals().widgets.inactive.bg_fill,
                ui.visuals().text_color(),
            );
            ui.label(RichText::new(desc).weak().size(11.5));
            ui.label(
                RichText::new("La información de git no está disponible en conexiones remotas")
                    .weak()
                    .size(11.0),
            );
            return;
        }
        let Some(g) = info else {
            ui.label(RichText::new("Sin repositorio git").weak());
            return;
        };
        let current = g.snapshot.clone().unwrap_or_else(|| g.head.clone());

        ui.horizontal_wrapped(|ui| {
            let title = if let Some(s) = &g.snapshot {
                format!("rama: {s}")
            } else if g.detached {
                format!("HEAD desacoplado ({})", g.head)
            } else {
                format!("rama: {}", g.head)
            };
            chip(ui, &title, accent(dark), Color32::WHITE);
            if g.snapshot.is_some() {
                ui.label(
                    RichText::new(format!("tu carpeta de trabajo está en «{}»", g.head))
                        .weak()
                        .size(12.0),
                );
                ui.label(
                    RichText::new("las copias hacia esta rama se guardan como un commit")
                        .weak()
                        .size(11.5),
                );
            } else {
                if let Some((a, b)) = g
                    .branches
                    .iter()
                    .find(|b| b.is_head)
                    .and_then(|b| b.ahead_behind)
                {
                    if a + b > 0 {
                        ui.label(format!("{a} por delante, {b} por detrás"));
                    }
                }
                let n = g.dirty.len();
                if n > 0 {
                    ui.label(
                        RichText::new(format!("{n} cambios sin confirmar"))
                            .color(warn_color(ui.visuals().dark_mode)),
                    );
                } else {
                    ui.label(RichText::new("Sin cambios pendientes").weak());
                }
            }
        });
        if g.snapshot.is_none() && !g.head_summary.is_empty() {
            ui.label(RichText::new(&g.head_summary).weak().size(12.0));
        }
        if let Some(snap) = &g.snapshot {
            // La comparación puede estar viendo otra rama; desde aquí se puede
            // cambiar la carpeta de trabajo a esa misma rama.
            if snap != &g.head {
                ui.horizontal(|ui| {
                    if ui
                        .button(format!("Checkout de «{snap}» en la carpeta de trabajo"))
                        .on_hover_text(format!(
                            "Cambia la carpeta de trabajo de «{}» a «{snap}» (git checkout). \
                             La comparación entre ramas no cambia. Si hay cambios que se \
                             sobrescribirían, no se toca nada.",
                            g.head
                        ))
                        .clicked()
                    {
                        clicked = Some(GitCardAction::CheckoutWorktree);
                    }
                });
            }
        }
        if g.branches.len() > 1 || g.snapshot.is_some() {
            // Lista desplegable para elegir la rama que se carga en este lado.
            let current_label = if let Some(s) = &g.snapshot {
                format!("{s} (recibe commits)")
            } else {
                current.clone()
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new("Rama:").weak());
                egui::ComboBox::from_id_salt(id)
                    .selected_text(current_label)
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        for b in &g.branches {
                            let label = if b.is_head && g.snapshot.is_some() {
                                format!("{} (carpeta de trabajo)", b.name)
                            } else {
                                b.name.clone()
                            };
                            let hint = if b.is_head && g.snapshot.is_some() {
                                "Volver a la carpeta de trabajo"
                            } else if b.name == current {
                                "Rama cargada"
                            } else {
                                "Cargar esta rama"
                            };
                            let resp = ui
                                .selectable_label(b.name == current, label)
                                .on_hover_text(format!("{}\n{hint}", b.summary));
                            if resp.clicked() {
                                clicked = Some(GitCardAction::Load(b.name.clone()));
                            }
                        }
                    });
            });
        }
        ui.label(
            RichText::new(g.root.display().to_string())
                .weak()
                .size(11.0),
        );
    });
    clicked
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_side(
    p: &Painter,
    rect: Rect,
    name: &str,
    depth: usize,
    is_dir: bool,
    open: bool,
    meta: &Meta,
    dirty: bool,
    contains_diff: bool,
    fg: Color32,
    dim: Color32,
    font: &FontId,
    name_col: Color32,
    reserve_icon: bool,
) -> f32 {
    let cy = rect.center().y;
    // En tema claro los ámbar vivos se lavan: se usan tonos más profundos.
    let light = fg.r() < 128;
    if dirty {
        p.circle_filled(pos2(rect.left() + 7.0, cy), 3.0, warn_color(!light));
    }

    // Columnas de metadatos calculadas con el ancho real del texto. Así el
    // peso y la fecha siguen legibles cuando el usuario aumenta la fuente.
    let meta_col = fg.lerp_to_gamma(dim, 0.35);
    let date_text = fmt_time(meta.modified);
    let size_text = if is_dir {
        "—".to_string()
    } else {
        human(meta.size)
    };
    let date_galley = p.layout_no_wrap(date_text, font.clone(), meta_col);
    let size_galley = p.layout_no_wrap(size_text, font.clone(), meta_col);
    let right = rect.right() - 8.0;
    let gap = (font.size * 0.55).clamp(6.0, 16.0);
    let date_left = right - date_galley.size().x;
    let size_right = date_left - gap;
    let size_left = size_right - size_galley.size().x;
    let meta_left = size_left;
    let icon_reserve = if reserve_icon { 28.0 } else { 4.0 };
    let name_right = (meta_left - icon_reserve).max(rect.left() + 48.0);
    let clip = Rect::from_min_max(rect.min, pos2(name_right, rect.bottom()));
    let x0 = rect.left() + 16.0 + depth as f32 * 16.0;
    let tx = x0 + 16.0;
    let icon_rect = Rect::from_center_size(pos2(x0 + 4.0, cy), vec2(13.0, 13.0));
    if is_dir {
        // Carpeta abierta/cerrada según su estado de expansión. Si contiene
        // diferencias, se tiñe de un naranja más intenso para distinguirla de
        // una carpeta realmente igual.
        let folder_col = if light {
            if contains_diff {
                Color32::from_rgb(186, 96, 40)
            } else {
                Color32::from_rgb(168, 122, 34)
            }
        } else if contains_diff {
            Color32::from_rgb(226, 126, 62)
        } else {
            Color32::from_rgb(222, 174, 68)
        };
        let icon = if open {
            Icon::FolderOpen
        } else {
            Icon::FolderClosed
        };
        paint_icon(&p.with_clip_rect(clip), icon_rect, icon, folder_col);
    } else {
        paint_icon(&p.with_clip_rect(clip), icon_rect, Icon::File, fg);
    }
    p.with_clip_rect(clip).text(
        pos2(tx, cy),
        Align2::LEFT_CENTER,
        name.to_string(),
        font.clone(),
        name_col,
    );
    // Metadatos sin negrita, pero con contraste suficiente sobre el tinte de la
    // fila: un punto por debajo del texto principal y muy por encima del gris
    // apagado anterior.
    p.galley(
        pos2(size_left, cy - size_galley.size().y / 2.0),
        size_galley,
        meta_col,
    );
    p.galley(
        pos2(date_left, cy - date_galley.size().y / 2.0),
        date_galley,
        meta_col,
    );
    meta_left
}
