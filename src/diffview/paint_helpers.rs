use super::expand_tabs;
use crate::highlight::Line;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Painter, Rect, Sense, Ui};

/// `applied`: la línea se pasó desde el otro lado (se marca en turquesa).
/// `spans`: colores de sintaxis de la línea, si hay.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_line(
    p: &Painter,
    r: Rect,
    bg: Color32,
    line: Option<(usize, &str)>,
    applied: bool,
    spans: Option<&Line>,
    dark: bool,
    fg: Color32,
    dim: Color32,
    font: &FontId,
    text_off: f32,
    wrap: Option<f32>,
    x_off: f32,
) {
    p.rect_filled(r, 0.0, bg);
    if applied && line.is_some() {
        p.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(0, 190, 200, 36));
        p.rect_filled(
            Rect::from_min_size(r.min, vec2(3.0, r.height())),
            0.0,
            Color32::from_rgb(0, 190, 200),
        );
    }
    if let Some((n, s)) = line {
        let num_right = r.left() + text_off - 8.0;
        let (num_pos, num_align) = if wrap.is_some() {
            (pos2(num_right, r.top() + 2.0), Align2::RIGHT_TOP)
        } else {
            (pos2(num_right, r.center().y), Align2::RIGHT_CENTER)
        };
        p.text(num_pos, num_align, n.to_string(), font.clone(), dim);
        let text_x = r.left() + text_off - x_off;
        let clip = Rect::from_min_max(pos2(r.left() + text_off, r.top()), r.right_bottom());
        let pc = p.with_clip_rect(clip);
        if let Some(ww) = wrap {
            let mut job = egui::text::LayoutJob::default();
            job.wrap.max_width = ww;
            job.wrap.break_anywhere = false;
            match spans {
                Some(sp) if !sp.is_empty() => {
                    for span in sp.iter() {
                        let col = if dark { span.dark } else { span.light };
                        job.append(
                            &expand_tabs(&span.text),
                            0.0,
                            egui::TextFormat {
                                font_id: font.clone(),
                                color: col,
                                ..Default::default()
                            },
                        );
                    }
                }
                _ => {
                    job.append(
                        &expand_tabs(s),
                        0.0,
                        egui::TextFormat {
                            font_id: font.clone(),
                            color: fg,
                            ..Default::default()
                        },
                    );
                }
            }
            let galley = pc.layout_job(job);
            pc.galley(pos2(text_x, r.top() + 2.0), galley, fg);
            return;
        }
        match spans {
            Some(sp) if !sp.is_empty() => {
                let mut x = text_x;
                for span in sp.iter() {
                    let col = if dark { span.dark } else { span.light };
                    let galley =
                        pc.layout_no_wrap(expand_tabs(&span.text).into_owned(), font.clone(), col);
                    let w = galley.size().x;
                    let h = galley.size().y;
                    pc.galley(pos2(x, r.center().y - h / 2.0), galley, col);
                    x += w;
                    if x > r.right() {
                        break;
                    }
                }
            }
            _ => {
                pc.text(
                    pos2(text_x, r.center().y),
                    Align2::LEFT_CENTER,
                    expand_tabs(s),
                    font.clone(),
                    fg,
                );
            }
        }
    }
}

/// Barra de desplazamiento horizontal propia de un panel. El desplazamiento
/// es compartido, así que mover una barra mueve el texto de ambos paneles.
pub(super) fn paint_hbar(ui: &mut Ui, rect: Rect, off: &mut f32, max_off: f32, id: egui::Id) {
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    // Mismo cursor que la barra vertical de egui (flecha), incluso si una fila
    // de texto queda detrás de la barra.
    if resp.contains_pointer() || resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Default);
    }
    let track = rect.shrink2(vec2(4.0, 5.0));
    if track.width() <= 4.0 {
        return;
    }
    let vis = ui.visuals();
    let p = ui.painter();
    p.rect_filled(
        track,
        4.0,
        vis.widgets.inactive.bg_fill.gamma_multiply(0.55),
    );
    let visible_frac = (track.width() / (track.width() + max_off)).clamp(0.04, 1.0);
    let thumb_w = (track.width() * visible_frac).clamp(24.0, track.width());
    let t = if max_off > 0.0 {
        (*off / max_off).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let thumb_x = track.left() + t * (track.width() - thumb_w);
    let thumb = Rect::from_min_size(pos2(thumb_x, track.top()), vec2(thumb_w, track.height()));
    let col = if resp.dragged() {
        vis.widgets.active.bg_fill
    } else if resp.hovered() {
        vis.widgets.hovered.bg_fill
    } else {
        vis.widgets.inactive.bg_fill
    };
    p.rect_filled(thumb, 4.0, col);
    let range = (track.width() - thumb_w).max(1.0);
    if resp.dragged() {
        let dx = ui.input(|i| i.pointer.delta().x);
        *off = (*off + dx * (max_off / range)).clamp(0.0, max_off);
    } else if resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let t = ((pos.x - track.left() - thumb_w * 0.5) / range).clamp(0.0, 1.0);
            *off = t * max_off;
        }
    }
}

/// Rectángulos (relativos a la galley) que cubren una selección de caracteres
/// `[a, b)` dentro de un texto ajustado en varias líneas visuales.
pub(super) fn wrapped_selection_rects(galley: &egui::Galley, a: usize, b: usize) -> Vec<Rect> {
    let mut out = Vec::new();
    if a >= b {
        return out;
    }
    let mut idx = 0usize;
    for row in &galley.rows {
        let n = row.glyphs.len();
        let start = idx;
        let end = idx + n;
        idx = end;
        if b <= start || a >= end {
            continue;
        }
        let lo = a.max(start) - start;
        let hi = b.min(end) - start;
        let x0 = if lo == 0 {
            row.rect.left()
        } else {
            row.glyphs[lo].pos.x
        };
        let x1 = if hi == 0 {
            row.rect.left()
        } else {
            let g = &row.glyphs[hi - 1];
            g.pos.x + g.advance_width
        };
        out.push(Rect::from_min_max(
            pos2(x0, row.rect.top()),
            pos2(x1, row.rect.bottom()),
        ));
    }
    out
}
