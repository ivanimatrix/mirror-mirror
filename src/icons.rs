//! Iconos vectoriales dibujados con el pintor de egui.
//!
//! Las fuentes que trae egui no incluyen todas las flechas y símbolos Unicode
//! (salen como cuadros vacíos), así que los iconos se dibujan con líneas y
//! polígonos: se ven igual en cualquier sistema.

use eframe::egui::{pos2, vec2, Color32, FontId, Painter, Rect, Response, Sense, Shape, Stroke, Ui};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    ArrowL,
    ArrowR,
    ArrowU,
    ArrowD,
    /// Triángulo relleno (marcador de carpeta, «solo en este lado»).
    TriL,
    TriR,
    /// Triángulo hacia abajo (carpeta expandida).
    TriD,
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
}

/// Dibuja un icono centrado en `rect`.
pub fn paint_icon(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let s = rect.width().min(rect.height()) * 0.5;
    let st = Stroke::new((s * 0.28).max(1.4), color);
    let line = |a: (f32, f32), b: (f32, f32)| {
        p.line_segment(
            [pos2(c.x + a.0 * s, c.y + a.1 * s), pos2(c.x + b.0 * s, c.y + b.1 * s)],
            st,
        );
    };
    let tri = |pts: [(f32, f32); 3]| {
        let points = pts.iter().map(|q| pos2(c.x + q.0 * s, c.y + q.1 * s)).collect();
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
        Icon::TriD => {
            tri([(-0.75, -0.5), (0.75, -0.5), (0.0, 0.8)]);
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
    }
}

/// Botón con icono vectorial y texto. Las flechas hacia la derecha van después del texto;
/// el resto, antes. Si `enabled` es falso se ve atenuado y no responde al clic.
pub fn icon_button(ui: &mut Ui, icon: Icon, text: &str, enabled: bool) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(14.0), Color32::PLACEHOLDER);
    let icon_sz = 14.0;
    let gap = 6.0;
    let pad = vec2(12.0, 5.0);
    let text_size = galley.size();
    let size = vec2(
        pad.x * 2.0 + icon_sz + gap + text_size.x,
        text_size.y.max(icon_sz) + pad.y * 2.0,
    );
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);

    if ui.is_rect_visible(rect) {
        let v = if enabled {
            *ui.style().interact(&resp)
        } else {
            ui.visuals().widgets.noninteractive
        };
        let color = if enabled { v.text_color() } else { ui.visuals().weak_text_color() };
        let p = ui.painter();
        p.rect(rect.expand(v.expansion), v.rounding, v.weak_bg_fill, v.bg_stroke);

        let inner = rect.shrink2(pad);
        let cy = inner.center().y;
        let icon_after = matches!(icon, Icon::ArrowR | Icon::TriR);
        let icon_x = if icon_after { inner.right() - icon_sz } else { inner.left() };
        let text_x = if icon_after { inner.left() } else { inner.left() + icon_sz + gap };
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
