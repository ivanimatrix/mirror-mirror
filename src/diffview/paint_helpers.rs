use super::intraline::{DiffSpan, SpanKind};
use super::{expand_tabs, DiffView, Kind};
use crate::highlight::Line;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Painter, Rect, Sense, Stroke, Ui};

/// Contraste mínimo del código sobre fondos teñidos de diff (WCAG AA).
const DIFF_TEXT_CONTRAST: f32 = 4.5;
/// Contraste mínimo de números de línea y signos sobre fondos de diff.
const DIFF_UI_CONTRAST: f32 = 4.0;

fn srgb_to_linear(v: u8) -> f32 {
    let c = v as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let c = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (c * 255.0).round() as u8
}

/// Compone `top` (posiblemente translúcido) sobre un `bottom` opaco en espacio
/// lineal, igual que el mezclado de `Color32` en `egui`.
pub(super) fn composite_over(top: Color32, bottom: Color32) -> Color32 {
    if top.a() == 0 {
        return bottom;
    }
    if top.a() == 255 {
        return top;
    }
    let [tr, tg, tb, ta] = top.to_srgba_unmultiplied();
    let [br, bg, bb, _] = bottom.to_srgba_unmultiplied();
    let a = ta as f32 / 255.0;
    let mix = |t: u8, b: u8| linear_to_srgb(srgb_to_linear(t) * a + srgb_to_linear(b) * (1.0 - a));
    Color32::from_rgb(mix(tr, br), mix(tg, bg), mix(tb, bb))
}

/// Luminancia relativa WCAG de un color opaco.
pub(super) fn relative_luminance(c: Color32) -> f32 {
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    0.2126 * srgb_to_linear(r) + 0.7152 * srgb_to_linear(g) + 0.0722 * srgb_to_linear(b)
}

/// Relación de contraste WCAG entre dos colores (1:1 a 21:1).
pub(super) fn contrast_ratio(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Aclara u oscurece `fg` lo justo (preservando su tono) para alcanzar el
/// contraste mínimo sobre `bg`. Si ya cumple, devuelve `fg` sin cambios.
pub(super) fn ensure_contrast(fg: Color32, bg: Color32, min_ratio: f32) -> Color32 {
    if fg.a() < 255 || contrast_ratio(fg, bg) >= min_ratio {
        return fg;
    }
    // El extremo con mayor contraste posible marca la dirección del ajuste.
    let toward_white = contrast_ratio(Color32::WHITE, bg) >= contrast_ratio(Color32::BLACK, bg);
    let target = if toward_white { 255.0 } else { 0.0 };
    let [fr, fg_, fb, _] = fg.to_srgba_unmultiplied();
    let mix = |t: f32| {
        Color32::from_rgb(
            (fr as f32 + (target - fr as f32) * t).round() as u8,
            (fg_ as f32 + (target - fg_ as f32) * t).round() as u8,
            (fb as f32 + (target - fb as f32) * t).round() as u8,
        )
    };
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    for _ in 0..16 {
        let mid = (lo + hi) * 0.5;
        if contrast_ratio(mix(mid), bg) >= min_ratio {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    mix(hi)
}

/// De dos fondos candidatos devuelve el más desfavorable para el texto del
/// tema: el más claro en oscuro (texto claro) y el más oscuro en claro.
fn worst_bg(dark: bool, a: Color32, b: Color32) -> Color32 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    if dark == (la >= lb) {
        a
    } else {
        b
    }
}

#[derive(Clone, Copy, Debug)]
pub enum DisplayRow {
    DiffRow(usize),
    FoldMarker {
        fold_id: usize,
        start_line: usize,
        end_line: usize,
        hidden_count: usize,
    },
}

/// Proyección ligera de filas visibles: colapsa tramos largos de líneas
/// idénticas en un único marcador de pliegue expandible. Devuelve también un
/// mapa fila del modelo → índice de la proyección (las filas plegadas apuntan
/// a su marcador), para navegar y desplazar con altura variable.
#[allow(clippy::needless_range_loop)]
pub(super) fn build_display_rows(d: &DiffView) -> (Vec<DisplayRow>, Vec<usize>) {
    let mut out = Vec::new();
    let mut map = vec![0usize; d.rows.len()];
    let mut i = 0usize;
    while i < d.rows.len() {
        let equal = |r: &super::Row| r.kind == Kind::Same && r.moved_peer_line.is_none();
        if d.fold_unchanged && equal(&d.rows[i]) {
            let start = i;
            while i < d.rows.len() && equal(&d.rows[i]) {
                i += 1;
            }
            let end = i;
            let len = end - start;
            let ctx = d.fold_context.max(1);
            if len > ctx * 2 + 2 {
                let fold_id = start;
                if d.expanded_folds.contains(&fold_id) {
                    for k in start..end {
                        map[k] = out.len();
                        out.push(DisplayRow::DiffRow(k));
                    }
                } else {
                    for k in start..start + ctx {
                        map[k] = out.len();
                        out.push(DisplayRow::DiffRow(k));
                    }
                    let start_line = d.rows[start].l.or(d.rows[start].r).unwrap_or(start + 1);
                    let end_line = d.rows[end - 1].l.or(d.rows[end - 1].r).unwrap_or(end);
                    let marker = out.len();
                    out.push(DisplayRow::FoldMarker {
                        fold_id,
                        start_line,
                        end_line,
                        hidden_count: len.saturating_sub(ctx * 2),
                    });
                    for k in start + ctx..end - ctx {
                        map[k] = marker;
                    }
                    for k in end - ctx..end {
                        map[k] = out.len();
                        out.push(DisplayRow::DiffRow(k));
                    }
                }
            } else {
                for k in start..end {
                    map[k] = out.len();
                    out.push(DisplayRow::DiffRow(k));
                }
            }
            continue;
        }
        map[i] = out.len();
        out.push(DisplayRow::DiffRow(i));
        i += 1;
    }
    (out, map)
}

/// Franja de pliegue a ancho completo con texto centrado y dos acciones inline.
/// Devuelve `(expandir_10, mostrar_todo)`.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_fold_marker(
    ui: &mut Ui,
    rect: Rect,
    hidden_count: usize,
    start_line: usize,
    end_line: usize,
    bg: Color32,
    border: Color32,
    text: Color32,
    button: Color32,
) -> (bool, bool) {
    let p = ui.painter().clone();
    p.rect_filled(rect, 0.0, bg);
    let dash = 5.0;
    let mut y = rect.top() + 1.0;
    while y < rect.bottom() {
        let y1 = (y + dash).min(rect.bottom() - 1.0);
        p.line_segment(
            [pos2(rect.left(), y), pos2(rect.left(), y1)],
            Stroke::new(1.0_f32, border),
        );
        p.line_segment(
            [pos2(rect.right(), y), pos2(rect.right(), y1)],
            Stroke::new(1.0_f32, border),
        );
        y += dash * 2.0;
    }
    let label =
        crate::trf!("⋯ {hidden_count} identical lines collapsed (lines {start_line}-{end_line}) ⋯", hidden_count = hidden_count, start_line = start_line, end_line = end_line);
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.5),
        text,
    );
    let bh = (rect.height() - 4.0).max(14.0);
    let expand = Rect::from_min_size(
        pos2(rect.right() - 172.0, rect.center().y - bh / 2.0),
        vec2(82.0, bh),
    );
    let show_all = Rect::from_min_size(
        pos2(rect.right() - 84.0, rect.center().y - bh / 2.0),
        vec2(78.0, bh),
    );
    let mut hit = (false, false);
    for (r, txt, idx) in [(expand, crate::i18n::tr("Expand 10 ↑↓"), 0), (show_all, crate::i18n::tr("Show All"), 1)] {
        let resp = ui
            .interact(
                r,
                ui.id().with(("fold_btn", r.left() as i32, idx)),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        p.rect(
            r,
            egui::Rounding::same(3.0),
            if resp.hovered() {
                button.linear_multiply(0.25)
            } else {
                bg
            },
            Stroke::new(1.0_f32, border),
        );
        p.text(
            r.center(),
            Align2::CENTER_CENTER,
            txt,
            FontId::proportional(10.5),
            button,
        );
        if resp.clicked() {
            if idx == 0 {
                hit.0 = true;
            } else {
                hit.1 = true;
            }
        }
    }
    hit
}

/// Glifos de espacios (punto) y tabulaciones (flecha) sobre el texto ya pintado.
pub(super) fn paint_whitespace_glyphs(
    p: &Painter,
    rect: Rect,
    text_x: f32,
    text: &str,
    char_width: f32,
    color: Color32,
) {
    let mut col = 0usize;
    for ch in text.chars() {
        match ch {
            ' ' => {
                let x = text_x + col as f32 * char_width + char_width * 0.5;
                p.circle_filled(pos2(x, rect.center().y), 1.1, color);
                col += 1;
            }
            '\t' => {
                let x = text_x + col as f32 * char_width + 2.0;
                let x1 = x + char_width * 3.0;
                let stroke = Stroke::new(1.0_f32, color);
                p.line_segment(
                    [pos2(x, rect.center().y), pos2(x1, rect.center().y)],
                    stroke,
                );
                p.line_segment(
                    [
                        pos2(x1 - 3.0, rect.center().y - 3.0),
                        pos2(x1, rect.center().y),
                    ],
                    stroke,
                );
                p.line_segment(
                    [
                        pos2(x1 - 3.0, rect.center().y + 3.0),
                        pos2(x1, rect.center().y),
                    ],
                    stroke,
                );
                col += 4;
            }
            _ => col += 1,
        }
    }
}

/// LayoutJob con word wrap que combina el resaltado sintáctico (color de texto)
/// con los segmentos intralínea (color de fondo), respetando los tabuladores.
#[allow(clippy::too_many_arguments)]
fn wrapped_diff_job(
    text: &str,
    spans: Option<&Line>,
    diff: &[DiffSpan],
    diff_color: Color32,
    font: &FontId,
    fg: Color32,
    dark: bool,
    row_bg: Color32,
    ww: f32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = ww;
    job.wrap.break_anywhere = false;
    // Límites acumulados (en caracteres) de los tramos de sintaxis.
    let mut syn: Vec<(usize, Color32)> = Vec::new();
    if let Some(sp) = spans {
        let mut acc = 0usize;
        for s in sp.iter() {
            acc += s.text.chars().count();
            syn.push((acc, if dark { s.dark } else { s.light }));
        }
    }
    let (mut si, mut di) = (0usize, 0usize);
    let mut cur = String::new();
    let mut cur_fmt: Option<(Color32, Color32)> = None;
    fn append_seg(
        job: &mut egui::text::LayoutJob,
        text: &str,
        font: &FontId,
        color: Color32,
        background: Color32,
    ) {
        if text.is_empty() {
            return;
        }
        job.append(
            text,
            0.0,
            egui::TextFormat {
                font_id: font.clone(),
                color,
                background,
                ..Default::default()
            },
        );
    }
    for (i, c) in text.chars().enumerate() {
        while si < syn.len() && syn[si].0 <= i {
            si += 1;
        }
        let f = if si < syn.len() { syn[si].1 } else { fg };
        while di < diff.len() && diff[di].end <= i {
            di += 1;
        }
        let b = if di < diff.len() && diff[di].start <= i && diff[di].kind != SpanKind::Unchanged {
            diff_color
        } else {
            Color32::TRANSPARENT
        };
        // El color de sintaxis debe leerse tanto sobre la fila como sobre la
        // palabra resaltada; se ajusta solo la luminosidad, no el tono.
        let f = if b.a() == 0 {
            ensure_contrast(f, row_bg, DIFF_TEXT_CONTRAST)
        } else {
            ensure_contrast(f, composite_over(b, row_bg), DIFF_TEXT_CONTRAST)
        };
        if cur_fmt != Some((f, b)) {
            if let Some((cf, cb)) = cur_fmt {
                append_seg(&mut job, &cur, font, cf, cb);
                cur.clear();
            }
            cur_fmt = Some((f, b));
        }
        if c == '\t' {
            cur.push_str("    ");
        } else {
            cur.push(c);
        }
    }
    if let Some((cf, cb)) = cur_fmt {
        append_seg(&mut job, &cur, font, cf, cb);
    }
    job
}

/// Padding de alineación: trama diagonal muy sutil en el lado donde no existe
/// la línea (sin insertar líneas falsas en el buffer y sin bordes repetidos que
/// ensucien los bloques largos).
pub(super) fn paint_empty_hatch(p: &Painter, r: Rect, color: Color32) {
    let pc = p.with_clip_rect(r);
    let stroke = Stroke::new(1.0_f32, color);
    let step = 10.0;
    let mut x = r.left() - r.height();
    while x < r.right() {
        pc.line_segment([pos2(x, r.bottom()), pos2(x + r.height(), r.top())], stroke);
        x += step;
    }
}

/// Canal central de merge: cinta cerrada entre los dos lados del hunk,
/// rellena con el color semántico (alpha 35) y bordes de 1.2 px.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_merge_ribbon(
    p: &Painter,
    xl: f32,
    xr: f32,
    lt: f32,
    lb: f32,
    rt: f32,
    rb: f32,
    color: Color32,
) {
    paint_ribbon(
        p,
        xl,
        xr,
        lt,
        lb,
        rt,
        rb,
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 35),
        Stroke::new(
            1.2_f32,
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 140),
        ),
    );
}

/// Variante discreta para conectar bloques movidos: relleno tenue y borde suave.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_moved_ribbon(
    p: &Painter,
    xl: f32,
    xr: f32,
    lt: f32,
    lb: f32,
    rt: f32,
    rb: f32,
    fill: Color32,
    stroke: Stroke,
) {
    paint_ribbon(p, xl, xr, lt, lb, rt, rb, fill, stroke);
}

#[allow(clippy::too_many_arguments)]
fn paint_ribbon(
    p: &Painter,
    xl: f32,
    xr: f32,
    lt: f32,
    lb: f32,
    rt: f32,
    rb: f32,
    fill: Color32,
    edge: Stroke,
) {
    let mid = (xl + xr) / 2.0;
    let top = [pos2(xl, lt), pos2(mid, lt), pos2(mid, rt), pos2(xr, rt)];
    let bot = [pos2(xl, lb), pos2(mid, lb), pos2(mid, rb), pos2(xr, rb)];
    let cubic = |pts: [egui::Pos2; 4], t: f32| -> egui::Pos2 {
        let u = 1.0 - t;
        let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        pos2(
            a * pts[0].x + b * pts[1].x + c * pts[2].x + d * pts[3].x,
            a * pts[0].y + b * pts[1].y + c * pts[2].y + d * pts[3].y,
        )
    };
    let n = 16;
    let mut mesh = egui::epaint::Mesh::default();
    for k in 0..=n {
        let t = k as f32 / n as f32;
        let i = mesh.vertices.len() as u32;
        mesh.colored_vertex(cubic(top, t), fill);
        mesh.colored_vertex(cubic(bot, t), fill);
        if k > 0 {
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i + 1, i);
        }
    }
    p.add(egui::Shape::mesh(mesh));
    p.add(egui::epaint::CubicBezierShape::from_points_stroke(
        top,
        false,
        Color32::TRANSPARENT,
        edge,
    ));
    p.add(egui::epaint::CubicBezierShape::from_points_stroke(
        bot,
        false,
        Color32::TRANSPARENT,
        edge,
    ));
}

/// `applied`: la línea se pasó desde el otro lado (se marca en turquesa).
/// `spans`: colores de sintaxis de la línea, si hay.
/// `sign`: marcador (+, -, !) en el borde interior del gutter.
/// `words`: rectángulos intralínea (x0, x1 relativos al inicio del texto) que
/// se pintan sobre el fondo de fila y bajo el texto (sin word wrap).
/// `wrap_diff`: segmentos intralínea en caracteres + color de fondo, para
/// integrarlos en el texto ajustado (con word wrap).
/// `bg`: fondo que pinta esta función (puede ser transparente si la fila ya se
/// pintó fuera); `row_tint`: tinte real ya presente bajo `r`, usado junto a
/// `base_bg` (fondo opaco del panel) para calcular el contraste real del texto.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_line(
    p: &Painter,
    r: Rect,
    bg: Color32,
    base_bg: Color32,
    row_tint: Color32,
    line: Option<(usize, &str)>,
    show_number: bool,
    applied: bool,
    spans: Option<&Line>,
    dark: bool,
    fg: Color32,
    dim: Color32,
    font: &FontId,
    text_off: f32,
    wrap: Option<f32>,
    x_off: f32,
    sign: Option<(char, Color32)>,
    words: &[(f32, f32, Color32)],
    wrap_diff: Option<(&[DiffSpan], Color32)>,
    show_whitespace: bool,
    ws_glyph: Color32,
    char_width: f32,
) {
    p.rect_filled(r, 0.0, bg);
    let applied_fill = Color32::from_rgba_unmultiplied(0, 190, 200, 36);
    let base_row = composite_over(row_tint, base_bg);
    let has_applied = applied && line.is_some();
    let row_bg = if has_applied {
        composite_over(applied_fill, base_row)
    } else {
        base_row
    };
    // Las líneas idénticas conservan el resaltado de sintaxis original. En las
    // filas teñidas se ajusta la luminosidad del texto para mantener el
    // contraste sobre rojo/verde/ámbar (el tono se conserva).
    let tinted = row_tint.a() != 0 || has_applied;
    let dim = if tinted {
        ensure_contrast(dim, row_bg, DIFF_UI_CONTRAST)
    } else {
        dim
    };
    if wrap.is_none() && !words.is_empty() {
        let clip = Rect::from_min_max(pos2(r.left() + text_off, r.top()), r.right_bottom());
        let pc = p.with_clip_rect(clip);
        for &(x0, x1, col) in words {
            pc.rect_filled(
                Rect::from_min_max(
                    pos2(r.left() + text_off + x0 - x_off, r.top() + 1.0),
                    pos2(r.left() + text_off + x1 - x_off, r.bottom() - 1.0),
                ),
                0.0,
                col,
            );
        }
    }
    if let Some((ch, col)) = sign {
        let col = if tinted {
            ensure_contrast(col, row_bg, DIFF_UI_CONTRAST)
        } else {
            col
        };
        p.text(
            pos2(r.left() + text_off - 2.0, r.center().y),
            Align2::RIGHT_CENTER,
            ch.to_string(),
            FontId::proportional(font.size * 0.8),
            col,
        );
    }
    if has_applied {
        p.rect_filled(r, 0.0, applied_fill);
        p.rect_filled(
            Rect::from_min_size(r.min, vec2(3.0, r.height())),
            0.0,
            Color32::from_rgb(0, 190, 200),
        );
    }
    if let Some((n, s)) = line {
        let num_right = r.left() + text_off - 8.0;
        if show_number {
            let (num_pos, num_align) = if wrap.is_some() {
                (pos2(num_right, r.top() + 2.0), Align2::RIGHT_TOP)
            } else {
                (pos2(num_right, r.center().y), Align2::RIGHT_CENTER)
            };
            p.text(num_pos, num_align, n.to_string(), font.clone(), dim);
        }
        let text_x = r.left() + text_off - x_off;
        let clip = Rect::from_min_max(pos2(r.left() + text_off, r.top()), r.right_bottom());
        let pc = p.with_clip_rect(clip);
        // Peor fondo entre la fila y las palabras resaltadas, para el texto sin
        // spans de sintaxis o para el fallback de la galera.
        let mut worst_text_bg = row_bg;
        if tinted {
            for &(_, _, wcol) in words {
                worst_text_bg = worst_bg(dark, worst_text_bg, composite_over(wcol, row_bg));
            }
            if let Some((d, wcol)) = wrap_diff {
                if d.iter().any(|sp| sp.kind != SpanKind::Unchanged) {
                    worst_text_bg = worst_bg(dark, worst_text_bg, composite_over(wcol, row_bg));
                }
            }
        }
        let fg_eff = if tinted {
            ensure_contrast(fg, worst_text_bg, DIFF_TEXT_CONTRAST)
        } else {
            fg
        };
        if let Some(ww) = wrap {
            let has_diff =
                wrap_diff.is_some_and(|(d, _)| d.iter().any(|s| s.kind != SpanKind::Unchanged));
            let job = if has_diff {
                let (d, dcol) = wrap_diff.unwrap();
                wrapped_diff_job(s, spans, d, dcol, font, fg, dark, row_bg, ww)
            } else {
                let mut job = egui::text::LayoutJob::default();
                job.wrap.max_width = ww;
                job.wrap.break_anywhere = false;
                match spans {
                    Some(sp) if !sp.is_empty() => {
                        for span in sp.iter() {
                            let base_col = if dark { span.dark } else { span.light };
                            let col = if tinted {
                                ensure_contrast(base_col, row_bg, DIFF_TEXT_CONTRAST)
                            } else {
                                base_col
                            };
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
                                color: fg_eff,
                                ..Default::default()
                            },
                        );
                    }
                }
                job
            };
            let galley = pc.layout_job(job);
            pc.galley(pos2(text_x, r.top() + 2.0), galley, fg_eff);
            return;
        }
        match spans {
            Some(sp) if !sp.is_empty() => {
                let mut x = text_x;
                for span in sp.iter() {
                    let base_col = if dark { span.dark } else { span.light };
                    let expanded = expand_tabs(&span.text).into_owned();
                    let span_bg = if tinted && !words.is_empty() {
                        // Misma rejilla monoespaceada que `span_rects`, sin
                        // necesidad de maquetar dos veces por el color.
                        let x0 = x - text_x;
                        let x1 = x0 + expanded.chars().count() as f32 * char_width;
                        let mut bg = row_bg;
                        for &(wx0, wx1, wcol) in words {
                            if x1 > wx0 && x0 < wx1 {
                                bg = worst_bg(dark, bg, composite_over(wcol, row_bg));
                            }
                        }
                        bg
                    } else {
                        row_bg
                    };
                    let col = if tinted {
                        ensure_contrast(base_col, span_bg, DIFF_TEXT_CONTRAST)
                    } else {
                        base_col
                    };
                    let galley = pc.layout_no_wrap(expanded, font.clone(), col);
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
                    fg_eff,
                );
            }
        }
        if show_whitespace {
            paint_whitespace_glyphs(&pc, r, text_x, s, char_width, ws_glyph);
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
