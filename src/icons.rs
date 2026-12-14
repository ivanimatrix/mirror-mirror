//! Iconos vectoriales dibujados con el pintor de egui.
//!
//! Las fuentes que trae egui no incluyen todas las flechas y símbolos Unicode
//! (salen como cuadros vacíos), así que los iconos se dibujan con líneas y
//! polígonos: se ven igual en cualquier sistema.

use eframe::egui::{
    pos2, vec2, Color32, FontId, Painter, Rect, Response, Sense, Shape, Stroke, Ui,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    ArrowL,
    ArrowR,
    ArrowU,
    ArrowD,
    /// Triángulo relleno (marcador de carpeta, «solo en este lado»).
    TriL,
    TriR,
    /// Carpeta cerrada (contraída).
    FolderClosed,
    /// Carpeta abierta (expandida).
    FolderOpen,
    /// Archivo.
    File,
    Undo,
    Redo,
    /// Igual (=)
    Eq,
    /// Distinto (≠)
    Neq,
    /// Cerrar (aspa)
    Close,
    /// Casi igual (≈): el contenido es igual y solo cambian los metadatos.
    Approx,
    /// Salto de línea (↵): el texto es igual y solo cambian los saltos de línea.
    Return,
    /// Información / Propiedades (i)
    Info,
    /// Sincronización (dos flechas formando un círculo)
    Sync,
    /// Rama de Git.
    Branch,
    /// Luna (tema oscuro).
    Moon,
    /// Sol (tema claro).
    Sun,
    /// Engranaje (preferencias).
    Gear,
    /// Punto de estado (cambios sin guardar).
    Dot,
    /// Guardar (disquete).
    Save,
    /// Intercambiar dos elementos (flechas horizontales opuestas).
    Swap,
    /// Panel lateral visible.
    PanelOpen,
    /// Panel lateral oculto.
    PanelClosed,
}

/// Dibuja un icono centrado en `rect`.
pub fn paint_icon(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let s = rect.width().min(rect.height()) * 0.5;
    let st = Stroke::new((s * 0.28).max(1.4), color);
    let line = |a: (f32, f32), b: (f32, f32)| {
        p.line_segment(
            [
                pos2(c.x + a.0 * s, c.y + a.1 * s),
                pos2(c.x + b.0 * s, c.y + b.1 * s),
            ],
            st,
        );
    };
    let tri = |pts: [(f32, f32); 3]| {
        let points = pts
            .iter()
            .map(|q| pos2(c.x + q.0 * s, c.y + q.1 * s))
            .collect();
        p.add(Shape::convex_polygon(points, color, Stroke::NONE));
    };

    match icon {
        Icon::ArrowR => {
            line((-0.85, 0.0), (0.85, 0.0));
            line((0.85, 0.0), (0.2, -0.65));
            line((0.85, 0.0), (0.2, 0.65));
        }
        Icon::ArrowL => {
            line((0.85, 0.0), (-0.85, 0.0));
            line((-0.85, 0.0), (-0.2, -0.65));
            line((-0.85, 0.0), (-0.2, 0.65));
        }
        Icon::ArrowD => {
            line((0.0, -0.85), (0.0, 0.85));
            line((0.0, 0.85), (-0.65, 0.2));
            line((0.0, 0.85), (0.65, 0.2));
        }
        Icon::ArrowU => {
            line((0.0, 0.85), (0.0, -0.85));
            line((0.0, -0.85), (-0.65, -0.2));
            line((0.0, -0.85), (0.65, -0.2));
        }
        Icon::TriR => {
            tri([(-0.5, -0.75), (-0.5, 0.75), (0.8, 0.0)]);
        }
        Icon::TriL => {
            tri([(0.5, -0.75), (0.5, 0.75), (-0.8, 0.0)]);
        }
        Icon::FolderClosed => {
            // Carpeta sólida con pestaña.
            let body =
                Rect::from_min_size(pos2(c.x - 0.85 * s, c.y - 0.3 * s), vec2(1.7 * s, 1.05 * s));
            let tab = Rect::from_min_size(
                pos2(c.x - 0.85 * s, c.y - 0.62 * s),
                vec2(0.65 * s, 0.35 * s),
            );
            p.rect_filled(tab, 0.05 * s, color);
            p.rect_filled(body, 0.07 * s, color);
        }
        Icon::FolderOpen => {
            // Carpeta abierta: parte trasera atenuada y solapa delantera.
            let back = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 150);
            let body =
                Rect::from_min_size(pos2(c.x - 0.85 * s, c.y - 0.45 * s), vec2(1.7 * s, 1.0 * s));
            let tab = Rect::from_min_size(
                pos2(c.x - 0.85 * s, c.y - 0.77 * s),
                vec2(0.65 * s, 0.35 * s),
            );
            p.rect_filled(tab, 0.05 * s, back);
            p.rect_filled(body, 0.07 * s, back);
            let flap = vec![
                pos2(c.x - 1.0 * s, c.y + 0.62 * s),
                pos2(c.x - 0.72 * s, c.y - 0.12 * s),
                pos2(c.x + 1.0 * s, c.y - 0.12 * s),
                pos2(c.x + 0.78 * s, c.y + 0.62 * s),
            ];
            p.add(Shape::convex_polygon(flap, color, Stroke::NONE));
        }
        Icon::File => {
            // Hoja de papel con esquina doblada.
            line((-0.5, -0.8), (0.22, -0.8));
            line((0.22, -0.8), (0.55, -0.47));
            line((0.55, -0.47), (0.55, 0.8));
            line((0.55, 0.8), (-0.5, 0.8));
            line((-0.5, 0.8), (-0.5, -0.8));
            line((0.22, -0.8), (0.22, -0.47));
            line((0.22, -0.47), (0.55, -0.47));
        }
        Icon::Approx => {
            // Dos líneas onduladas
            for off in [-0.38_f32, 0.38_f32] {
                let mut prev: Option<(f32, f32)> = None;
                for k in 0..=10 {
                    let t = k as f32 / 10.0;
                    let x = -0.8 + 1.6 * t;
                    let y = off + 0.2 * (t * std::f32::consts::TAU).sin();
                    if let Some(pq) = prev {
                        line(pq, (x, y));
                    }
                    prev = Some((x, y));
                }
            }
        }
        Icon::Return => {
            line((0.65, -0.7), (0.65, 0.15));
            line((0.65, 0.15), (-0.6, 0.15));
            line((-0.6, 0.15), (-0.05, -0.38));
            line((-0.6, 0.15), (-0.05, 0.68));
        }
        Icon::Eq => {
            line((-0.75, -0.3), (0.75, -0.3));
            line((-0.75, 0.3), (0.75, 0.3));
        }
        Icon::Neq => {
            line((-0.75, -0.3), (0.75, -0.3));
            line((-0.75, 0.3), (0.75, 0.3));
            line((-0.45, 0.85), (0.45, -0.85));
        }
        Icon::Close => {
            line((-0.7, -0.7), (0.7, 0.7));
            line((-0.7, 0.7), (0.7, -0.7));
        }
        Icon::Undo | Icon::Redo => {
            // Arco por arriba con la punta al final: Deshacer gira a la izquierda, Rehacer a la derecha.
            let dir = if icon == Icon::Undo { 1.0 } else { -1.0 };
            let (r, cy) = (0.62_f32, 0.12_f32);
            let mut prev: Option<(f32, f32)> = None;
            for k in 0..=12 {
                let a = std::f32::consts::PI * (k as f32 / 12.0);
                let q = (dir * r * a.cos(), cy - r * a.sin());
                if let Some(pq) = prev {
                    line(pq, q);
                }
                prev = Some(q);
            }
            tri([
                (-dir * r - 0.4, cy - 0.05),
                (-dir * r + 0.4, cy - 0.05),
                (-dir * r, cy + 0.55),
            ]);
        }
        Icon::Info => {
            // Círculo con 'i' en el centro
            let r = s * 0.6;
            p.circle_stroke(c, r, st);
            // Punto superior de la i
            p.circle_filled(pos2(c.x, c.y - r * 0.35), s * 0.1, color);
            // Línea vertical de la i
            let line_st = Stroke::new((s * 0.18).max(1.2), color);
            p.line_segment(
                [pos2(c.x, c.y - r * 0.1), pos2(c.x, c.y + r * 0.45)],
                line_st,
            );
        }
        Icon::Branch => {
            // Línea principal, rama lateral y nodos.
            line((-0.55, -0.8), (-0.55, 0.8));
            line((-0.55, 0.05), (0.4, 0.42));
            line((0.4, 0.42), (0.4, 0.8));
            p.circle_filled(pos2(c.x - 0.55 * s, c.y - 0.62 * s), s * 0.17, color);
            p.circle_filled(pos2(c.x - 0.55 * s, c.y + 0.62 * s), s * 0.17, color);
            p.circle_filled(pos2(c.x + 0.4 * s, c.y + 0.62 * s), s * 0.15, color);
        }
        Icon::Moon => {
            // Creciente construido como polígono cóncavo (arco exterior + corte).
            let mut pts = Vec::with_capacity(34);
            let steps = 16;
            for k in 0..=steps {
                let a = -std::f32::consts::FRAC_PI_2
                    + std::f32::consts::TAU * (k as f32 / steps as f32);
                pts.push(pos2(c.x + 0.78 * s * a.cos(), c.y + 0.78 * s * a.sin()));
            }
            for k in 0..=steps {
                let a = -std::f32::consts::FRAC_PI_2
                    - std::f32::consts::TAU * (k as f32 / steps as f32);
                pts.push(pos2(
                    c.x + 0.26 * s + 0.64 * s * a.cos(),
                    c.y - 0.16 * s + 0.64 * s * a.sin(),
                ));
            }
            p.add(Shape::Path(eframe::egui::epaint::PathShape {
                points: pts,
                closed: true,
                fill: color,
                stroke: Stroke::NONE.into(),
            }));
        }
        Icon::Sun => {
            p.circle_filled(c, s * 0.34, color);
            for k in 0..8 {
                let a = std::f32::consts::TAU * (k as f32 / 8.0);
                let (cos, sin) = (a.cos(), a.sin());
                line((0.52 * cos, 0.52 * sin), (0.9 * cos, 0.9 * sin));
            }
        }
        Icon::Gear => {
            p.circle_stroke(c, s * 0.42, st);
            p.circle_stroke(c, s * 0.16, st);
            for k in 0..8 {
                let a = std::f32::consts::TAU * (k as f32 / 8.0);
                let (cos, sin) = (a.cos(), a.sin());
                line((0.55 * cos, 0.55 * sin), (0.88 * cos, 0.88 * sin));
            }
        }
        Icon::Dot => {
            p.circle_filled(c, s * 0.34, color);
        }
        Icon::Swap => {
            // ⇄: flecha superior a la derecha, inferior a la izquierda.
            line((-0.85, -0.35), (0.85, -0.35));
            line((0.85, -0.35), (0.3, -0.9));
            line((0.85, -0.35), (0.3, 0.2));
            line((0.85, 0.35), (-0.85, 0.35));
            line((-0.85, 0.35), (-0.3, -0.2));
            line((-0.85, 0.35), (-0.3, 0.9));
        }
        Icon::Save => {
            // Disquete: contorno del cuerpo, pestaña superior y etiqueta.
            let body = Rect::from_center_size(c, vec2(1.5 * s, 1.5 * s));
            p.rect_stroke(body, 0.1 * s, Stroke::new((s * 0.18).max(1.1), color));
            let shutter = Rect::from_min_size(
                pos2(c.x - 0.4 * s, c.y - 0.72 * s),
                vec2(0.8 * s, 0.5 * s),
            );
            p.rect_filled(shutter, 0.04 * s, color);
            let label = Rect::from_min_size(
                pos2(c.x - 0.5 * s, c.y + 0.25 * s),
                vec2(1.0 * s, 0.45 * s),
            );
            p.rect_stroke(label, 0.04 * s, Stroke::new((s * 0.16).max(1.0), color));
        }
        Icon::PanelOpen => {
            // Panel lateral con la columna izquierda rellena: árbol visible.
            let body = Rect::from_center_size(c, vec2(1.5 * s, 1.25 * s));
            let st = Stroke::new((s * 0.16).max(1.0), color);
            p.rect_stroke(body, 0.08 * s, st);
            let w = body.width() * 0.34;
            p.rect_filled(
                Rect::from_min_size(body.min, vec2(w, body.height())),
                0.0,
                color,
            );
        }
        Icon::PanelClosed => {
            // Panel lateral con la columna izquierda solo delineada: árbol oculto.
            let body = Rect::from_center_size(c, vec2(1.5 * s, 1.25 * s));
            let st = Stroke::new((s * 0.16).max(1.0), color);
            p.rect_stroke(body, 0.08 * s, st);
            let x = body.left() + body.width() * 0.30;
            p.line_segment([pos2(x, body.top()), pos2(x, body.bottom())], st);
        }
        Icon::Sync => {
            // Dos flechas formando un círculo (sincronización)
            let r_outer = s * 0.6;
            let r_inner = s * 0.35;
            let arrow_len = (r_outer - r_inner) * 0.7;

            // Flecha superior (horario)
            let cx = c.x;
            let cy = c.y;
            // Arco superior
            let mut prev: Option<(f32, f32)> = None;
            for k in 0..=16 {
                let a =
                    -std::f32::consts::PI * 0.5 + std::f32::consts::PI * (k as f32 / 16.0) * 1.5;
                let q = (cx + r_outer * a.cos(), cy + r_outer * a.sin());
                if let Some(pq) = prev {
                    p.line_segment([pos2(pq.0, pq.1), pos2(q.0, q.1)], st);
                }
                prev = Some(q);
            }
            // Punta de flecha superior
            let a = std::f32::consts::PI * 0.25;
            let tip = (cx + r_outer * a.cos(), cy + r_outer * a.sin());
            let base1 = (
                cx + (r_outer - arrow_len) * (a + 0.5).cos(),
                cy + (r_outer - arrow_len) * (a + 0.5).sin(),
            );
            let base2 = (
                cx + (r_outer - arrow_len) * (a - 0.5).cos(),
                cy + (r_outer - arrow_len) * (a - 0.5).sin(),
            );
            p.add(Shape::convex_polygon(
                vec![
                    pos2(tip.0, tip.1),
                    pos2(base1.0, base1.1),
                    pos2(base2.0, base2.1),
                ],
                color,
                Stroke::NONE,
            ));

            // Flecha inferior (antihorario)
            prev = None;
            for k in 0..=16 {
                let a = std::f32::consts::PI * 0.5 + std::f32::consts::PI * (k as f32 / 16.0) * 1.5;
                let q = (cx + r_outer * a.cos(), cy + r_outer * a.sin());
                if let Some(pq) = prev {
                    p.line_segment([pos2(pq.0, pq.1), pos2(q.0, q.1)], st);
                }
                prev = Some(q);
            }
            // Punta de flecha inferior
            let a = -std::f32::consts::PI * 0.25;
            let tip = (cx + r_outer * a.cos(), cy + r_outer * a.sin());
            let base1 = (
                cx + (r_outer - arrow_len) * (a + 0.5).cos(),
                cy + (r_outer - arrow_len) * (a + 0.5).sin(),
            );
            let base2 = (
                cx + (r_outer - arrow_len) * (a - 0.5).cos(),
                cy + (r_outer - arrow_len) * (a - 0.5).sin(),
            );
            p.add(Shape::convex_polygon(
                vec![
                    pos2(tip.0, tip.1),
                    pos2(base1.0, base1.1),
                    pos2(base2.0, base2.1),
                ],
                color,
                Stroke::NONE,
            ));
        }
    }
}

/// Botón con icono vectorial y texto. Las flechas hacia la derecha van después del texto;
/// el resto, antes. Si `enabled` es falso se ve atenuado y no responde al clic.
pub fn icon_button(ui: &mut Ui, icon: Icon, text: &str, enabled: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        FontId::proportional(14.0),
        Color32::PLACEHOLDER,
    );
    let icon_sz = 14.0;
    let gap = 6.0;
    let pad = vec2(12.0, 5.0);
    let text_size = galley.size();
    let size = vec2(
        pad.x * 2.0 + icon_sz + gap + text_size.x,
        text_size.y.max(icon_sz) + pad.y * 2.0,
    );
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);

    if ui.is_rect_visible(rect) {
        let v = if enabled {
            *ui.style().interact(&resp)
        } else {
            ui.visuals().widgets.noninteractive
        };
        let color = if enabled {
            v.text_color()
        } else {
            ui.visuals().weak_text_color()
        };
        let p = ui.painter();
        p.rect(
            rect.expand(v.expansion),
            v.rounding,
            v.weak_bg_fill,
            v.bg_stroke,
        );

        let inner = rect.shrink2(pad);
        let cy = inner.center().y;
        let icon_after = matches!(icon, Icon::ArrowR | Icon::TriR);
        let icon_x = if icon_after {
            inner.right() - icon_sz
        } else {
            inner.left()
        };
        let text_x = if icon_after {
            inner.left()
        } else {
            inner.left() + icon_sz + gap
        };
        paint_icon(
            p,
            Rect::from_min_size(pos2(icon_x, cy - icon_sz / 2.0), vec2(icon_sz, icon_sz)),
            icon,
            color,
        );
        p.galley(pos2(text_x, cy - text_size.y / 2.0), galley, color);
    }
    resp
}

/// Botón pequeño y cuadrado con solo un icono (por ejemplo, cerrar una pestaña).
pub fn icon_only(ui: &mut Ui, icon: Icon, tip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let v = *ui.style().interact(&resp);
        let p = ui.painter();
        if resp.hovered() {
            p.rect_filled(rect, 4.0, v.weak_bg_fill);
        }
        paint_icon(p, rect.shrink(4.0), icon, v.text_color());
    }
    resp.on_hover_text(tip)
}

/// Botón pequeño con solo un icono vectorial y estado habilitado/deshabilitado.
/// Se usa en la barra de rutas (atrás, adelante, refrescar) para no depender de
/// glifos Unicode que la fuente de egui no incluye.
pub fn icon_small_button(ui: &mut Ui, icon: Icon, tip: &str, enabled: bool) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(18.0, 18.0), sense);
    if ui.is_rect_visible(rect) {
        let color = if enabled {
            ui.visuals().text_color()
        } else {
            ui.visuals().weak_text_color()
        };
        if enabled && resp.hovered() {
            ui.painter()
                .rect_filled(rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
        }
        paint_icon(ui.painter(), rect.shrink(4.0), icon, color);
    }
    resp.on_hover_text(tip)
}

/// Elemento de menú contextual con icono vectorial y texto, con el mismo
/// aspecto y tamaño que un botón de menú de egui.
///
/// Las flechas hacia la derecha (`ArrowR`, `TriR`) se dibujan después del texto;
/// el resto, antes. Si `enabled` es falso se ve atenuado y no responde al clic.
pub fn menu_icon_item(ui: &mut Ui, icon: Icon, text: &str, enabled: bool) -> Response {
    let frame = ui.visuals().button_frame;
    let pad = if frame {
        ui.spacing().button_padding
    } else {
        vec2(0.0, 0.0)
    };
    let font = ui
        .style()
        .text_styles
        .get(&eframe::egui::TextStyle::Button)
        .cloned()
        .unwrap_or_else(|| FontId::proportional(14.0));
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font, Color32::PLACEHOLDER);
    let text_size = galley.size();
    let icon_sz = text_size.y.max(12.0);
    let gap = ui.spacing().icon_spacing;

    let mut size = vec2(
        pad.x * 2.0 + icon_sz + gap + text_size.x,
        text_size.y.max(icon_sz) + pad.y * 2.0,
    );
    size.y = size.y.max(ui.spacing().interact_size.y);

    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);

    if ui.is_rect_visible(rect) {
        let v = if enabled {
            *ui.style().interact(&resp)
        } else {
            ui.visuals().widgets.noninteractive
        };
        let color = if enabled {
            v.text_color()
        } else {
            ui.visuals().weak_text_color()
        };
        let p = ui.painter();
        if frame {
            p.rect(
                rect.expand2(vec2(v.expansion, v.expansion)),
                v.rounding,
                v.weak_bg_fill,
                v.bg_stroke,
            );
        }

        let inner = rect.shrink2(pad);
        let cy = inner.center().y;
        let icon_after = matches!(icon, Icon::ArrowR | Icon::TriR);
        let icon_x = if icon_after {
            inner.right() - icon_sz
        } else {
            inner.left()
        };
        let text_x = if icon_after {
            inner.left()
        } else {
            inner.left() + icon_sz + gap
        };
        paint_icon(
            p,
            Rect::from_min_size(pos2(icon_x, cy - icon_sz / 2.0), vec2(icon_sz, icon_sz)),
            icon,
            color,
        );
        p.galley(pos2(text_x, cy - text_size.y / 2.0), galley, color);
    }

    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Los iconos de carpeta y archivo se dibujan sin entrar en pánico
    /// (por ejemplo, si un polígono no fuese convexo).
    #[test]
    fn los_iconos_se_dibujan_sin_panico() {
        let ctx = eframe::egui::Context::default();
        let raw = eframe::egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 200.0))),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            eframe::egui::CentralPanel::default().show(ctx, |ui| {
                let p = ui.painter().clone();
                let icons = [
                    Icon::FolderClosed,
                    Icon::FolderOpen,
                    Icon::File,
                    Icon::TriL,
                    Icon::TriR,
                    Icon::Eq,
                    Icon::Neq,
                ];
                for (k, icon) in icons.into_iter().enumerate() {
                    let rect =
                        Rect::from_min_size(pos2(10.0 + k as f32 * 30.0, 10.0), vec2(16.0, 16.0));
                    paint_icon(&p, rect, icon, Color32::WHITE);
                }
            });
        });
    }
}
