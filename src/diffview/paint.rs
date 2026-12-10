use super::paint_events::apply_events;
use super::paint_helpers::{paint_hbar, paint_line, wrapped_selection_rects};
use super::{
    col_to_x, expanded_col, original_col, word_bounds, wrapped_job, x_to_col, DiffAction, DiffView,
    Ev, Item, Kind, Search, DEFAULT_DIFF_ROW_H, GUTTER,
};
use crate::icons::{paint_icon, Icon};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke, Ui};
use std::sync::Arc;

/// Dibuja la vista alineada editable con la fuente predeterminada.
#[cfg(test)]
pub fn paint_diff(ui: &mut Ui, d: &mut DiffView, can_l: bool, can_r: bool) -> DiffAction {
    let font = FontId::monospace(13.0);
    paint_diff_with_font(ui, d, can_l, can_r, &font)
}

/// Dibuja la vista alineada editable: texto, cursor, selección de texto y de
/// filas, flechas de fusión y búsqueda. También procesa el teclado cuando el
/// editor tiene el foco.
pub fn paint_diff_with_font(
    ui: &mut Ui,
    d: &mut DiffView,
    can_l: bool,
    can_r: bool,
    font: &FontId,
) -> DiffAction {
    let dark = ui.visuals().dark_mode;
    let editable = d.editable_now();
    let fg = ui.visuals().text_color();
    let dim = ui.visuals().weak_text_color();
    let acc = if dark {
        Color32::from_rgb(79, 134, 247)
    } else {
        Color32::from_rgb(45, 100, 220)
    };
    let row_h = (DEFAULT_DIFF_ROW_H + (font.size - 13.0) * 1.5).max(DEFAULT_DIFF_ROW_H);
    let a = if dark { 58 } else { 55 };
    let red = Color32::from_rgba_unmultiplied(255, 80, 80, a);
    let green = Color32::from_rgba_unmultiplied(60, 190, 120, a);
    let empty = Color32::from_rgba_unmultiplied(128, 128, 128, 18);
    let selected = Color32::from_rgba_unmultiplied(79, 134, 247, if dark { 60 } else { 50 });
    let text_sel_bg = Color32::from_rgba_unmultiplied(79, 134, 247, if dark { 90 } else { 70 });
    // La columna de números crece con la fuente para no invadir el texto.
    let gut = if editable {
        GUTTER.max(font.size * 3.4)
    } else {
        2.0
    };
    let text_off = if editable {
        (gut - 10.0).max(38.0)
    } else {
        48.0
    };
    let focus_id = ui.id().with("diff_editor_focus");
    // Hay que registrar el foco como un widget de este fotograma; si no, egui lo
    // descarta al final del pase y el teclado deja de llegar al editor.
    let editor_rect = ui.available_rect_before_wrap();
    let _focus_slot = ui.interact(
        editor_rect,
        focus_id,
        egui::Sense::focusable_noninteractive(),
    );
    if d.focus_editor {
        ui.memory_mut(|m| m.request_focus(focus_id));
        d.focus_editor = false;
    }
    let focused = ui.memory(|m| m.has_focus(focus_id));
    if focused {
        // Sin esto, egui usa las flechas (y Ctrl+flechas) para moverse entre
        // widgets y el foco salta a los botones mientras se selecciona texto.
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                focus_id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            );
        });
    }
    d.handle_editor_keys(ui, focused && editable);
    // Ancho real de una celda alineada al píxel. `glyph_width` devuelve el avance
    // sin redondear y acumulaba un desfase del cursor a lo largo de la línea.
    let cw = ui.fonts(|f| {
        f.layout_no_wrap("0000".to_owned(), font.clone(), Color32::WHITE)
            .size()
            .x
            / 4.0
    });

    let mut act = DiffAction::default();
    let mut evs: Vec<Ev> = Vec::new();
    let down = ui.input(|i| i.pointer.primary_down());

    // Ancho disponible para el texto de cada panel (descontando la barra vertical).
    let bar = ui.spacing().scroll.bar_width + ui.spacing().scroll.bar_inner_margin;
    let outer_w = ui.available_width();
    let pane_avail = ((outer_w - bar - gut) / 2.0).max(120.0);
    let wrap_w = if d.wrap {
        Some((pane_avail - text_off - 10.0).max(48.0))
    } else {
        None
    };
    // Ancho necesario para la línea más larga y desplazamiento máximo.
    let need_pane = text_off + d.max_cells_l.max(d.max_cells_r) as f32 * cw + 12.0;
    let max_off = if wrap_w.is_some() {
        0.0
    } else {
        (need_pane - pane_avail).max(0.0)
    };
    if wrap_w.is_some() {
        d.h_off = 0.0;
    } else {
        d.h_off = d.h_off.clamp(0.0, max_off);
    }
    let row_w = pane_avail * 2.0 + gut;
    // Alturas de cada elemento visible. Con ajuste de líneas dependen del texto;
    // se cachean (como sumas acumuladas) hasta que cambie el contenido o el ancho.
    let wrap_prefix: Option<Arc<Vec<f32>>> = match wrap_w {
        Some(ww) => {
            let key = (d.edit_version, ww.to_bits());
            let cached = d
                .wrap_cache
                .as_ref()
                .filter(|(v, w, p)| *v == key.0 && *w == key.1 && p.len() == d.items.len() + 1)
                .map(|(_, _, p)| Arc::clone(p));
            match cached {
                Some(p) => Some(p),
                None => {
                    let wrap_h = |text: Option<&str>| -> f32 {
                        match text {
                            Some(t) if !t.is_empty() => {
                                ui.fonts(|f| f.layout_job(wrapped_job(t, font, Color32::WHITE, ww)))
                                    .size()
                                    .y
                            }
                            _ => 0.0,
                        }
                    };
                    let mut prefix = Vec::with_capacity(d.items.len() + 1);
                    prefix.push(0.0f32);
                    let mut acc = 0.0f32;
                    for it in &d.items {
                        let h = match *it {
                            Item::Row(i) => {
                                let row = &d.rows[i];
                                let lh = row
                                    .l
                                    .and_then(|n| d.lines_l.get(n - 1))
                                    .map(String::as_str)
                                    .map(|t| wrap_h(Some(t)))
                                    .unwrap_or(0.0);
                                let rh = row
                                    .r
                                    .and_then(|n| d.lines_r.get(n - 1))
                                    .map(String::as_str)
                                    .map(|t| wrap_h(Some(t)))
                                    .unwrap_or(0.0);
                                lh.max(rh).max(row_h - 2.0) + 2.0
                            }
                            Item::Gap { .. } => row_h,
                        };
                        acc += h;
                        prefix.push(acc);
                    }
                    let p = Arc::new(prefix);
                    d.wrap_cache = Some((key.0, key.1, Arc::clone(&p)));
                    Some(p)
                }
            }
        }
        None => None,
    };
    let height_at = |vi: usize| -> f32 {
        match &wrap_prefix {
            Some(p) => p[vi + 1] - p[vi],
            None => row_h,
        }
    };
    let total_h = || -> f32 {
        match &wrap_prefix {
            Some(p) => p.last().copied().unwrap_or(0.0),
            None => d.items.len() as f32 * row_h,
        }
    };
    let offset_at = |idx: usize| -> f32 {
        match &wrap_prefix {
            Some(p) => p[idx.min(p.len().saturating_sub(1))],
            None => idx as f32 * row_h,
        }
    };

    // Desplazamiento pedido: al navegar se deja margen arriba; si es el cursor,
    // se mueve lo justo para que quede visible.
    let nav_scroll = d.scroll_to.take();
    let caret_scroll = d.caret_scroll.take();
    let scroll_off = nav_scroll
        .map(|row| offset_at(d.item_of_row(row).saturating_sub(2)))
        .or_else(|| {
            caret_scroll.map(|row| {
                let it = d.item_of_row(row);
                let len = d.view_len.max(1);
                if it < d.view_first {
                    offset_at(it.saturating_sub(1))
                } else {
                    offset_at((it + 1).saturating_sub(len))
                }
            })
        });
    let cur_hunk = d.current_hunk().map(|h| d.hunks[h]);
    let (mut seen_first, mut seen_len) = (d.view_first, d.view_len);

    let has_bars = max_off > 0.5;
    let bar_h = if has_bars { 16.0 } else { 0.0 };
    let avail = ui.available_size_before_wrap();
    let content_h = (avail.y - bar_h).max(40.0);

    {
        let dv: &DiffView = &*d;
        ui.allocate_ui_with_layout(
            vec2(avail.x, content_h),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_min_size(vec2(avail.x, content_h));
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.spacing_mut().scroll.floating = false;
                let mut area = egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .drag_to_scroll(false); // arrastrar selecciona líneas, no desplaza
                if let Some(off) = scroll_off {
                    area = area.vertical_scroll_offset(off);
                }
                area.show_viewport(ui, |ui, viewport| {
                    let total_h = total_h();
                    ui.set_min_height(total_h);
                    // Desplazamiento horizontal (0 si el texto está ajustado).
                    let x_off = if wrap_w.is_some() { 0.0 } else { dv.h_off };
                    // Primera fila visible: búsqueda binaria sobre las alturas
                    // acumuladas (o aritmética directa si todas son iguales).
                    let (first, top) = match &wrap_prefix {
                        Some(p) => {
                            let i = p[1..].partition_point(|&y| y <= viewport.min.y);
                            (i, p[i])
                        }
                        None => {
                            let i = ((viewport.min.y / row_h).floor().max(0.0) as usize)
                                .min(dv.items.len());
                            (i, i as f32 * row_h)
                        }
                    };
                    ui.add_space(top);
                    seen_first = first;
                    let mut seen = 0usize;
                    let mut yy = top;
                    for vi in first..dv.items.len() {
                        let h = height_at(vi);
                        if yy > viewport.max.y {
                            break;
                        }
                        yy += h;
                        seen += 1;
                        let i = match dv.items[vi] {
                            Item::Row(i) => i,
                            Item::Gap { start, end } => {
                                let (rect, resp) =
                                    ui.allocate_exact_size(vec2(row_w, h), Sense::click());
                                let p = ui.painter().clone();
                                let a = if resp.hovered() { 44 } else { 24 };
                                p.rect_filled(
                                    rect,
                                    0.0,
                                    Color32::from_rgba_unmultiplied(128, 128, 128, a),
                                );
                                p.text(
                                    pos2(ui.clip_rect().center().x, rect.center().y),
                                    Align2::CENTER_CENTER,
                                    format!(
                                        "···  {} líneas iguales (clic para mostrarlas)  ···",
                                        end - start
                                    ),
                                    FontId::proportional(12.0),
                                    dim,
                                );
                                if resp.clicked() {
                                    evs.push(Ev::Expand(start, end));
                                }
                                continue;
                            }
                        };
                        let row = &dv.rows[i];
                        let sense = if editable {
                            Sense::click_and_drag()
                        } else {
                            Sense::hover()
                        };
                        let (rect, resp) = ui.allocate_exact_size(vec2(row_w, h), sense);
                        let p = ui.painter().clone();
                        let w = (rect.width() - gut) / 2.0;
                        let lr = Rect::from_min_size(rect.min, vec2(w, h));
                        let gr =
                            Rect::from_min_size(pos2(rect.min.x + w, rect.min.y), vec2(gut, h));
                        let rr =
                            Rect::from_min_size(pos2(rect.min.x + w + gut, rect.min.y), vec2(w, h));
                        let (lbg, rbg) = match row.kind {
                            Kind::Same => (Color32::TRANSPARENT, Color32::TRANSPARENT),
                            Kind::Changed => (red, green),
                            Kind::Removed => (red, empty),
                            Kind::Added => (empty, green),
                        };
                        let app_l = row.l.is_some_and(|n| dv.applied_l.contains(&(n - 1)));
                        let app_r = row.r.is_some_and(|n| dv.applied_r.contains(&(n - 1)));
                        let sp_l = if dv.highlight {
                            row.l
                                .and_then(|n| dv.spans_l.get(n - 1))
                                .and_then(|o| o.as_ref())
                        } else {
                            None
                        };
                        let sp_r = if dv.highlight {
                            row.r
                                .and_then(|n| dv.spans_r.get(n - 1))
                                .and_then(|o| o.as_ref())
                        } else {
                            None
                        };
                        // El texto se lee del modelo actual, así las ediciones se ven al instante.
                        let lno = row.l;
                        let rno = row.r;
                        let ltxt = lno.and_then(|n| dv.lines_l.get(n - 1)).map(String::as_str);
                        let rtxt = rno.and_then(|n| dv.lines_r.get(n - 1)).map(String::as_str);
                        // Fondo de la selección de texto del lado activo.
                        let sel = dv.selection_bounds();
                        for (left_side, pane, line_no, text) in
                            [(true, lr, lno, ltxt), (false, rr, rno, rtxt)]
                        {
                            if dv.caret.left != left_side {
                                continue;
                            }
                            let Some((l1, c1, l2, c2)) = sel else {
                                continue;
                            };
                            let Some(text) = text else { continue };
                            let Some(n) = line_no else { continue };
                            let l0 = n - 1;
                            if l0 < l1 || l0 > l2 {
                                continue;
                            }
                            let len = text.chars().count();
                            let (a, b) = if l1 == l2 {
                                (c1, c2)
                            } else if l0 == l1 {
                                (c1, len)
                            } else if l0 == l2 {
                                (0, c2)
                            } else {
                                (0, len)
                            };
                            if let Some(ww) = wrap_w {
                                let galley =
                                    p.layout_job(wrapped_job(text, font, Color32::WHITE, ww));
                                let ea = expanded_col(text, a);
                                let eb = expanded_col(text, b);
                                let pc = p.with_clip_rect(pane);
                                for r in wrapped_selection_rects(&galley, ea, eb) {
                                    pc.rect_filled(
                                        r.translate(vec2(pane.left() + text_off, pane.top() + 2.0)),
                                        0.0,
                                        text_sel_bg,
                                    );
                                }
                            } else {
                                let x0 = pane.left() + text_off + col_to_x(text, a, cw) - x_off;
                                let x1 = pane.left() + text_off + col_to_x(text, b, cw) - x_off;
                                let clip = Rect::from_min_max(
                                    pos2(pane.left() + text_off, pane.top()),
                                    pane.right_bottom(),
                                );
                                p.with_clip_rect(clip).rect_filled(
                                    Rect::from_min_max(
                                        pos2(x0, pane.top() + 1.0),
                                        pos2((x1).max(x0 + 2.0), pane.bottom() - 1.0),
                                    ),
                                    0.0,
                                    text_sel_bg,
                                );
                            }
                        }
                        paint_line(
                            &p,
                            lr,
                            lbg,
                            lno.zip(ltxt),
                            app_l,
                            sp_l,
                            dark,
                            fg,
                            dim,
                            font,
                            text_off,
                            wrap_w,
                            x_off,
                        );
                        paint_line(
                            &p,
                            rr,
                            rbg,
                            rno.zip(rtxt),
                            app_r,
                            sp_r,
                            dark,
                            fg,
                            dim,
                            font,
                            text_off,
                            wrap_w,
                            x_off,
                        );
                        // Coincidencias de la búsqueda (amarillo) y línea a la que se saltó (contorno)
                        let found = |s: &Search, row: usize| -> (bool, bool) {
                            if !s.open || s.query.is_empty() {
                                return (false, false);
                            }
                            let hit = s.matches.binary_search(&row).is_ok();
                            let cur = s
                                .cur
                                .and_then(|c| s.matches.get(c))
                                .is_some_and(|&r| r == row);
                            (hit, cur)
                        };
                        for (pane, search) in [(lr, &dv.search_l), (rr, &dv.search_r)] {
                            let (hit, cur) = found(search, i);
                            if hit {
                                let a = if cur { 150 } else { 70 };
                                p.rect_filled(
                                    pane,
                                    0.0,
                                    Color32::from_rgba_unmultiplied(255, 205, 0, a),
                                );
                                if cur {
                                    p.rect_stroke(
                                        pane,
                                        0.0,
                                        Stroke::new(1.5_f32, Color32::from_rgb(255, 190, 0)),
                                    );
                                }
                            }
                        }
                        if let Some((side_left, mrow)) = dv.goto_mark {
                            if mrow == i {
                                p.rect_stroke(
                                    if side_left { lr } else { rr },
                                    0.0,
                                    Stroke::new(2.0_f32, acc),
                                );
                            }
                        }
                        if let Some((s, e)) = cur_hunk {
                            if i >= s && i < e {
                                // Contorno de la diferencia actual
                                let c = Color32::from_rgb(240, 160, 40);
                                let h = rect.height();
                                p.rect_filled(Rect::from_min_size(rect.min, vec2(2.0, h)), 0.0, c);
                                p.rect_filled(
                                    Rect::from_min_size(
                                        pos2(rect.right() - 2.0, rect.top()),
                                        vec2(2.0, h),
                                    ),
                                    0.0,
                                    c,
                                );
                                if i == s {
                                    p.rect_filled(
                                        Rect::from_min_size(rect.min, vec2(rect.width(), 2.0)),
                                        0.0,
                                        c,
                                    );
                                }
                                if i + 1 == e {
                                    p.rect_filled(
                                        Rect::from_min_size(
                                            pos2(rect.left(), rect.bottom() - 2.0),
                                            vec2(rect.width(), 2.0),
                                        ),
                                        0.0,
                                        c,
                                    );
                                }
                            }
                        }
                        if dv.row_sel && dv.sel.contains(&i) && !dv.has_text_selection() {
                            p.rect_filled(rect, 0.0, selected);
                        }
                        // Cursor de texto del lado activo.
                        if focused {
                            let (pane, line_no, text) = if dv.caret.left {
                                (lr, lno, ltxt)
                            } else {
                                (rr, rno, rtxt)
                            };
                            if line_no.is_some_and(|n| n - 1 == dv.caret.line) {
                                if let Some(text) = text {
                                    let pc = p.with_clip_rect(pane);
                                    if let Some(ww) = wrap_w {
                                        let galley = pc.layout_job(wrapped_job(
                                            text,
                                            font,
                                            Color32::WHITE,
                                            ww,
                                        ));
                                        let ec = expanded_col(text, dv.caret.col);
                                        let cur = galley.from_ccursor(egui::text::CCursor::new(ec));
                                        let r = galley.pos_from_cursor(&cur);
                                        let x = pane.left() + text_off + r.left();
                                        let y0 = pane.top() + 2.0 + r.top();
                                        let y1 = y0 + r.height().max(4.0);
                                        pc.line_segment(
                                            [pos2(x, y0), pos2(x, y1)],
                                            Stroke::new(1.6_f32, fg),
                                        );
                                    } else {
                                        let x = pane.left()
                                            + text_off
                                            + col_to_x(text, dv.caret.col, cw)
                                            - x_off;
                                        let clip = Rect::from_min_max(
                                            pos2(pane.left() + text_off, pane.top()),
                                            pane.right_bottom(),
                                        );
                                        p.with_clip_rect(clip).line_segment(
                                            [
                                                pos2(x, pane.top() + 2.0),
                                                pos2(x, pane.bottom() - 2.0),
                                            ],
                                            Stroke::new(1.6_f32, fg),
                                        );
                                    }
                                }
                            }
                        }
                        if !editable {
                            continue;
                        }

                        if row.kind != Kind::Same {
                            p.rect_filled(
                                gr,
                                0.0,
                                Color32::from_rgba_unmultiplied(128, 128, 128, 14),
                            );
                        }

                        // Clic y arrastre: cursor de texto, o selección de filas en el
                        // margen / con Ctrl / con Mayús.
                        let ptr = ui.input(|i| i.pointer.interact_pos());
                        let press = ui.input(|i| i.pointer.press_origin()).or(ptr);
                        if ptr.is_some_and(|p| {
                            // Solo dentro de esta fila; si no, el cursor de texto se
                            // aplicaría también sobre la barra de pestañas.
                            rect.contains(p)
                                && ((p.x >= lr.left() + 44.0 && p.x <= lr.right())
                                    || (p.x >= rr.left() + 44.0 && p.x <= rr.right()))
                        }) {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                        }
                        let (shift, cmd) =
                            ui.input(|inp| (inp.modifiers.shift, inp.modifiers.command));
                        let on_left = press.is_none_or(|pp| pp.x < rect.center().x);
                        let in_gutter = press.is_some_and(|pp| {
                            gr.contains(pp)
                                || (pp.x >= lr.left() && pp.x < lr.left() + 44.0)
                                || (pp.x >= rr.left() && pp.x < rr.left() + 44.0)
                        });
                        let map_caret = |pos: Option<egui::Pos2>| -> Option<(bool, usize, usize)> {
                            let pos = pos?;
                            let (left_side, pane, line, text) =
                                if pos.x >= lr.left() && pos.x <= lr.right() {
                                    (true, lr, lno, ltxt)
                                } else if pos.x >= rr.left() && pos.x <= rr.right() {
                                    (false, rr, rno, rtxt)
                                } else {
                                    return None;
                                };
                            let (n, t) = line.zip(text)?;
                            let col = if let Some(ww) = wrap_w {
                                let galley = ui.fonts(|f| {
                                    f.layout_job(wrapped_job(t, font, Color32::WHITE, ww))
                                });
                                let local = vec2(
                                    pos.x - (pane.left() + text_off),
                                    pos.y - (pane.top() + 2.0),
                                );
                                let cur = galley.cursor_from_pos(local);
                                original_col(t, cur.ccursor.index)
                            } else {
                                x_to_col(t, pos.x - (pane.left() + text_off) + x_off, cw)
                            };
                            Some((left_side, n - 1, col))
                        };
                        let caret_at = map_caret(press);
                        let hover_caret_at = map_caret(ptr);
                        if resp.drag_started() {
                            if let (Some((left_side, line, col)), false, false) =
                                (caret_at, cmd, in_gutter)
                            {
                                evs.push(Ev::CaretStart(left_side, line, col));
                                ui.memory_mut(|m| m.request_focus(focus_id));
                            } else {
                                evs.push(Ev::DragStart(i, on_left));
                            }
                        } else if resp.clicked() {
                            if cmd || in_gutter {
                                evs.push(Ev::Click(i, shift, cmd, on_left));
                            } else if let Some((left_side, line, col)) = caret_at {
                                evs.push(Ev::CaretClick(left_side, line, col, shift));
                                ui.memory_mut(|m| m.request_focus(focus_id));
                            } else {
                                evs.push(Ev::Click(i, shift, false, on_left));
                            }
                        }
                        if resp.double_clicked() {
                            if !in_gutter && !cmd {
                                if let Some((left_side, line, col)) = caret_at {
                                    let text = if left_side { ltxt } else { rtxt }.unwrap_or("");
                                    let (a, b) = word_bounds(text, col);
                                    evs.push(Ev::CaretClick(left_side, line, a, false));
                                    evs.push(Ev::CaretClick(left_side, line, b, true));
                                    ui.memory_mut(|m| m.request_focus(focus_id));
                                }
                            } else {
                                evs.push(Ev::Double(i));
                            }
                        }
                        if resp.secondary_clicked() {
                            evs.push(Ev::Right(i));
                        }
                        if dv.dragging && down && ui.rect_contains_pointer(rect) {
                            if dv.text_drag {
                                if let Some((left_side, line, col)) = hover_caret_at {
                                    evs.push(Ev::CaretMove(left_side, line, col));
                                }
                            } else {
                                evs.push(Ev::Over(i));
                            }
                        }
                        resp.context_menu(|ui| {
                            let has = dv.selection_has_changes();
                            if ui
                                .add_enabled(
                                    has && can_r,
                                    egui::Button::new("Pasar selección a la derecha"),
                                )
                                .clicked()
                            {
                                act.apply_sel = Some(true);
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(
                                    has && can_l,
                                    egui::Button::new("Pasar selección a la izquierda"),
                                )
                                .clicked()
                            {
                                act.apply_sel = Some(false);
                                ui.close_menu();
                            }
                        });

                        // Flechas para pasar el bloque completo
                        if let Ok(h) = dv.hunks.binary_search_by_key(&i, |h| h.0) {
                            let b_right = Rect::from_min_size(
                                pos2(gr.left() + 3.0, gr.top() + 1.0),
                                vec2(24.0, row_h - 2.0),
                            );
                            let b_left = Rect::from_min_size(
                                pos2(gr.left() + 31.0, gr.top() + 1.0),
                                vec2(24.0, row_h - 2.0),
                            );
                            let btns = [
                                (
                                    b_right,
                                    Icon::ArrowR,
                                    true,
                                    can_r,
                                    "Pasar este bloque a la derecha",
                                ),
                                (
                                    b_left,
                                    Icon::ArrowL,
                                    false,
                                    can_l,
                                    "Pasar este bloque a la izquierda",
                                ),
                            ];
                            for (r, glyph, to_right, enabled, tip) in btns {
                                let sense = if enabled {
                                    Sense::click()
                                } else {
                                    Sense::hover()
                                };
                                let bresp =
                                    ui.interact(r, ui.id().with(("hunk", i, to_right)), sense);
                                let hot = enabled && bresp.hovered();
                                let fill = if hot {
                                    acc
                                } else {
                                    Color32::from_rgba_unmultiplied(
                                        128,
                                        128,
                                        128,
                                        if enabled { 60 } else { 20 },
                                    )
                                };
                                p.rect_filled(r, 4.0, fill);
                                paint_icon(
                                    &p,
                                    Rect::from_center_size(r.center(), vec2(13.0, 13.0)),
                                    glyph,
                                    if hot { Color32::WHITE } else { fg },
                                );
                                if enabled {
                                    let bresp = bresp.on_hover_text(tip);
                                    if bresp.clicked() {
                                        act.hunk = Some((h, to_right));
                                    }
                                }
                            }
                        }
                    }
                    seen_len = seen;
                });
            },
        );
        if dv.dragging && !down {
            evs.push(Ev::EndDrag);
        }
    }
    // Una barra por panel, ambas sobre el mismo desplazamiento.
    if has_bars {
        let (bar_rect, _) = ui.allocate_exact_size(vec2(avail.x, bar_h), Sense::hover());
        let left_rect = Rect::from_min_size(bar_rect.min, vec2(pane_avail, bar_h));
        let right_rect = Rect::from_min_size(
            pos2(bar_rect.left() + pane_avail + gut, bar_rect.top()),
            vec2(pane_avail, bar_h),
        );
        paint_hbar(
            ui,
            left_rect,
            &mut d.h_off,
            max_off,
            ui.id().with("hbar_izq"),
        );
        paint_hbar(
            ui,
            right_rect,
            &mut d.h_off,
            max_off,
            ui.id().with("hbar_der"),
        );
    }

    d.view_first = seen_first;
    d.view_len = seen_len;

    apply_events(d, evs);
    act
}
