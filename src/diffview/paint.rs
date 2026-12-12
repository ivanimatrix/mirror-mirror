use super::paint_events::apply_events;
use super::paint_helpers::{
    build_display_rows, intra_line_range, paint_empty_hatch, paint_fold_marker, paint_hbar,
    paint_line, paint_merge_ribbon, wrapped_selection_rects, DisplayRow,
};
use super::{
    col_to_x, expanded_col, original_col, word_bounds, wrapped_job, x_to_col, DiffAction, DiffView,
    DiffViewMode, Ev, Item, Kind, Search, DEFAULT_DIFF_ROW_H,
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
    #[cfg(test)]
    d.dbg_merge_buttons.clear();
    let palette = crate::ui::ThemePalette::from_mode(if dark {
        crate::ui::ThemeMode::Dark
    } else {
        crate::ui::ThemeMode::Light
    });
    // Controles de la pestaña de archivo.
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new("View:")
                .size(11.5)
                .color(palette.text_muted),
        );
        if ui
            .selectable_label(matches!(d.view_mode, DiffViewMode::SideBySide), "Side-by-Side")
            .clicked()
        {
            d.view_mode = DiffViewMode::SideBySide;
        }
        if ui
            .selectable_label(matches!(d.view_mode, DiffViewMode::Unified), "Unified")
            .clicked()
        {
            d.view_mode = DiffViewMode::Unified;
        }
        ui.separator();
        if ui.selectable_label(d.fold_unchanged, "Fold Unchanged").clicked() {
            d.fold_unchanged = !d.fold_unchanged;
            if !d.fold_unchanged {
                d.expanded_folds.clear();
            }
        }
        if ui
            .selectable_label(d.show_whitespace, "Show Whitespace")
            .clicked()
        {
            d.show_whitespace = !d.show_whitespace;
        }
        if ui.selectable_label(d.detect_moved, "Detect Moved").clicked() {
            d.detect_moved = !d.detect_moved;
            d.rebuild_view();
        }
    });
    ui.add_space(2.0);
    let fg = palette.text_primary;
    let dim = palette.text_muted;
    let acc = palette.accent;
    let row_h = (DEFAULT_DIFF_ROW_H + (font.size - 13.0) * 1.5).max(DEFAULT_DIFF_ROW_H);
    let red = palette.diff_del_bg;
    let green = palette.diff_add_bg;
    let modbg = palette.diff_mod_bg;
    let selected = palette.accent.linear_multiply(0.25);
    let text_sel_bg = palette.accent.linear_multiply(0.35);
    // Canal central Bézier de merge (28 px) y gutter de números (52 px).
    let gut = 28.0;
    let text_off = 52.0_f32.max(font.size * 3.4);
    // Minimapa / overview scrollbar a la derecha.
    let mm_w = 12.0;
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

    if matches!(d.view_mode, DiffViewMode::Unified) {
        return paint_unified(ui, d, can_l, can_r, font, &palette, row_h, cw);
    }
    let mut act = DiffAction::default();
    let mut evs: Vec<Ev> = Vec::new();
    let down = ui.input(|i| i.pointer.primary_down());

    // Ancho disponible para el texto de cada panel (descontando la barra vertical).
    let bar = ui.spacing().scroll.bar_width + ui.spacing().scroll.bar_inner_margin;
    let outer_w = ui.available_width();
    let pane_avail = ((outer_w - bar - gut - mm_w) / 2.0).max(120.0);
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

    #[cfg(test)]
    let mut dbg_buttons: Vec<(egui::Rect, usize, bool)> = Vec::new();
    let display_rows = build_display_rows(&*d);
    let mut fold_actions: Vec<usize> = Vec::new();
    let mut jump_to: Option<usize> = None;
    {
        let dv: &DiffView = &*d;
        ui.allocate_ui_with_layout(
            vec2(avail.x - mm_w, content_h),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_min_size(vec2(avail.x - mm_w, content_h));
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.spacing_mut().scroll.floating = false;
                let mut area = egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .drag_to_scroll(false); // arrastrar selecciona líneas, no desplaza
                if let Some(off) = scroll_off {
                    area = area.vertical_scroll_offset(off);
                }
                area.show_rows(ui, row_h, display_rows.len(), |ui, range| {
                    ui.set_min_width(row_w);
                    let viewport = ui.clip_rect();
                    // Desplazamiento horizontal (0 si el texto está ajustado).
                    let x_off = if wrap_w.is_some() { 0.0 } else { dv.h_off };
                    let mut seen = 0usize;
                    let mut first_seen: Option<usize> = None;
                    // Geometría de los hunks visibles para el canal Bézier.
                    let mut chan_x: Option<f32> = None;
                    let mut hunk_geo: Vec<(usize, f32, f32, Color32)> = Vec::new();
                    let mut row_geo: Vec<(usize, f32, f32)> = Vec::new();
                    let mut moved_rows: Vec<usize> = Vec::new();
                    for vi in range {
                        let h = row_h;
                        let i = match display_rows[vi] {
                            DisplayRow::FoldMarker {
                                fold_id,
                                start_line,
                                end_line,
                                hidden_count,
                            } => {
                                let (rect, _) =
                                    ui.allocate_exact_size(vec2(row_w, h), Sense::hover());
                                let (expand, show_all) = paint_fold_marker(
                                    ui,
                                    rect,
                                    hidden_count,
                                    start_line,
                                    end_line,
                                    palette.bg_chrome,
                                    palette.border_subtle,
                                    dim,
                                    acc,
                                );
                                if expand || show_all {
                                    fold_actions.push(fold_id);
                                }
                                continue;
                            }
                            DisplayRow::DiffRow(i) => i,
                        };
                        seen += 1;
                        first_seen.get_or_insert(i);
                        let row = &dv.rows[i];
                        let sense = if editable {
                            Sense::click_and_drag()
                        } else {
                            Sense::hover()
                        };
                        let (rect, resp) = ui.allocate_exact_size(vec2(row_w, h), sense);
                        row_geo.push((i, rect.top(), rect.bottom()));
                        if row.moved_peer_line.is_some() {
                            moved_rows.push(i);
                        }
                        let p = ui.painter().clone();
                        let w = (rect.width() - gut) / 2.0;
                        let lr = Rect::from_min_size(rect.min, vec2(w, h));
                        let gr =
                            Rect::from_min_size(pos2(rect.min.x + w, rect.min.y), vec2(gut, h));
                        let rr =
                            Rect::from_min_size(pos2(rect.min.x + w + gut, rect.min.y), vec2(w, h));
                        let moved = row.moved_peer_line.is_some();
                        let (mut lbg, mut rbg) = match row.kind {
                            Kind::Same => (Color32::TRANSPARENT, Color32::TRANSPARENT),
                            Kind::Changed => (modbg, modbg),
                            Kind::Removed => (red, Color32::TRANSPARENT),
                            Kind::Added => (Color32::TRANSPARENT, green),
                        };
                        if moved {
                            lbg = palette.diff_moved_bg;
                            rbg = palette.diff_moved_bg;
                            p.rect_filled(
                                Rect::from_min_size(rect.min, vec2(2.0, h)),
                                0.0,
                                palette.diff_moved_stroke,
                            );
                        }
                        // Padding de alineación: hatch diagonal en el lado vacío.
                        if row.kind == Kind::Added {
                            paint_empty_hatch(&p, lr, palette.diff_empty_hatch);
                        }
                        if row.kind == Kind::Removed {
                            paint_empty_hatch(&p, rr, palette.diff_empty_hatch);
                        }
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
                        // Resaltado intra-línea de las palabras modificadas.
                        let (word_l, word_r) = if row.kind == Kind::Changed && wrap_w.is_none() {
                            match (ltxt, rtxt) {
                                (Some(lt), Some(rt)) => {
                                    let (ls, le, rs, re) = intra_line_range(lt, rt);
                                    let (lx0, lx1) = (col_to_x(lt, ls, cw), col_to_x(lt, le, cw));
                                    let (rx0, rx1) = (col_to_x(rt, rs, cw), col_to_x(rt, re, cw));
                                    (
                                        Some((lx0, lx1.max(lx0 + 2.0), palette.diff_mod_word)),
                                        Some((rx0, rx1.max(rx0 + 2.0), palette.diff_mod_word)),
                                    )
                                }
                                _ => (None, None),
                            }
                        } else {
                            (None, None)
                        };
                        let sign = match row.kind {
                            Kind::Added => Some(('+', palette.diff_add_fg)),
                            Kind::Removed => Some(('-', palette.diff_del_fg)),
                            Kind::Changed => Some(('!', palette.diff_mod_fg)),
                            Kind::Same => None,
                        };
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
                            true,
                            app_l,
                            sp_l,
                            dark,
                            fg,
                            dim,
                            font,
                            text_off,
                            wrap_w,
                            x_off,
                            sign,
                            word_l,
                            dv.show_whitespace,
                            palette.whitespace_glyph,
                            cw,
                        );
                        paint_line(
                            &p,
                            rr,
                            rbg,
                            rno.zip(rtxt),
                            true,
                            app_r,
                            sp_r,
                            dark,
                            fg,
                            dim,
                            font,
                            text_off,
                            wrap_w,
                            x_off,
                            sign,
                            word_r,
                            dv.show_whitespace,
                            palette.whitespace_glyph,
                            cw,
                        );
                        if let Some(peer) = row.moved_peer_line {
                            let br = Rect::from_min_size(
                                pos2(rect.right() - 58.0, rect.top() + 2.0),
                                vec2(54.0, (h - 4.0).max(12.0)),
                            );
                            let bresp = ui.interact(
                                br,
                                ui.id().with(("moved_badge", i)),
                                Sense::click(),
                            );
                            p.rect(
                                br,
                                egui::Rounding::same(3.0),
                                palette.diff_moved_bg,
                                Stroke::new(1.0_f32, palette.diff_moved_stroke),
                            );
                            p.text(
                                br.center(),
                                Align2::CENTER_CENTER,
                                format!("L{} ⇄", peer),
                                FontId::proportional(10.0),
                                palette.diff_moved_stroke,
                            );
                            if bresp.clicked() {
                                jump_to = Some(
                                    dv.row_for_line(true, peer.saturating_sub(1))
                                        .or_else(|| {
                                            dv.row_for_line(false, peer.saturating_sub(1))
                                        })
                                        .unwrap_or(peer.saturating_sub(1)),
                                );
                            }
                        }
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
                                let c = acc;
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

                        p.rect_filled(gr, 0.0, palette.bg_chrome);
                        chan_x = Some(gr.left());
                        let h = dv.hunks.partition_point(|&(s, _)| s <= i).saturating_sub(1);
                        if let Some(&(s, e)) = dv.hunks.get(h) {
                            if i >= s && i < e {
                                let col = match row.kind {
                                    Kind::Changed => palette.diff_mod_fg,
                                    Kind::Added => palette.diff_add_fg,
                                    _ => palette.diff_del_fg,
                                };
                                match hunk_geo.last_mut() {
                                    Some((hh, _, bot, c)) if *hh == h => {
                                        *bot = rect.bottom();
                                        if row.kind == Kind::Changed {
                                            *c = col;
                                        }
                                    }
                                    _ => hunk_geo.push((h, rect.top(), rect.bottom(), col)),
                                }
                            }
                        }

                        // Clic y arrastre: cursor de texto, o selección de filas en el
                        // margen / con Ctrl / con Mayús.
                        let ptr = ui.input(|i| i.pointer.interact_pos());
                        let press = ui.input(|i| i.pointer.press_origin()).or(ptr);
                        if ptr.is_some_and(|p| {
                            // Solo dentro de esta fila; si no, el cursor de texto se
                            // aplicaría también sobre la barra de pestañas.
                            rect.contains(p)
                                && ((p.x >= lr.left() + text_off && p.x <= lr.right())
                                    || (p.x >= rr.left() + text_off && p.x <= rr.right()))
                        }) {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                        }
                        let (shift, cmd) =
                            ui.input(|inp| (inp.modifiers.shift, inp.modifiers.command));
                        let on_left = press.is_none_or(|pp| pp.x < rect.center().x);
                        let in_gutter = press.is_some_and(|pp| {
                            gr.contains(pp)
                                || (pp.x >= lr.left() && pp.x < lr.left() + text_off)
                                || (pp.x >= rr.left() && pp.x < rr.left() + text_off)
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

                    }
                    // Canal central Bézier de merge: cinta por hunk visible y
                    // botones → ← (20x20) en su centro vertical.
                    if let Some(cx) = chan_x {
                        let p = ui.painter();
                        for (_, top_y, bot_y, col) in &hunk_geo {
                            paint_merge_ribbon(
                                &p,
                                cx,
                                cx + gut,
                                *top_y,
                                *bot_y,
                                *top_y,
                                *bot_y,
                                *col,
                            );
                        }
                        if editable {
                            for (h, top_y, bot_y, _) in &hunk_geo {
                                let cy = ((top_y + bot_y) / 2.0)
                                    .clamp(viewport.min.y + 22.0, viewport.max.y - 22.0);
                                let btns = [
                                    (
                                        Rect::from_center_size(
                                            pos2(cx + gut / 2.0, cy - 11.0),
                                            vec2(20.0, 20.0),
                                        ),
                                        true,
                                        Icon::ArrowR,
                                        can_r,
                                        "Pasar este bloque a la derecha",
                                    ),
                                    (
                                        Rect::from_center_size(
                                            pos2(cx + gut / 2.0, cy + 11.0),
                                            vec2(20.0, 20.0),
                                        ),
                                        false,
                                        Icon::ArrowL,
                                        can_l,
                                        "Pasar este bloque a la izquierda",
                                    ),
                                ];
                                for (r, to_right, glyph, enabled, tip) in btns {
                                    #[cfg(test)]
                                    dbg_buttons.push((r, *h, to_right));
                                    let sense = if enabled {
                                        Sense::click()
                                    } else {
                                        Sense::hover()
                                    };
                                    let bresp = ui.interact(
                                        r,
                                        ui.id().with(("merge_hunk", h, to_right)),
                                        sense,
                                    );
                                    let hot = enabled && bresp.hovered();
                                    let fill = if hot { acc } else { palette.bg_elevated };
                                    p.rect(
                                        r,
                                        egui::Rounding::same(4.0),
                                        fill,
                                        Stroke::new(1.0_f32, palette.border_subtle),
                                    );
                                    paint_icon(
                                        &p,
                                        Rect::from_center_size(r.center(), vec2(12.0, 12.0)),
                                        glyph,
                                        if hot { palette.accent_text } else { fg },
                                    );
                                    if enabled {
                                        let bresp = bresp.on_hover_text(tip);
                                        if bresp.clicked() {
                                            act.hunk = Some((*h, to_right));
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if let Some(cx) = chan_x {
                        let p = ui.painter();
                        for &i in &moved_rows {
                            let Some(peer) = dv.rows[i].moved_peer_line else {
                                continue;
                            };
                            let prow = dv
                                .row_for_line(true, peer.saturating_sub(1))
                                .or_else(|| dv.row_for_line(false, peer.saturating_sub(1)));
                            let Some(prow) = prow else { continue };
                            let Some(&(_, t1, b1)) =
                                row_geo.iter().find(|(r, _, _)| *r == i)
                            else {
                                continue;
                            };
                            let Some(&(_, t2, b2)) =
                                row_geo.iter().find(|(r, _, _)| *r == prow)
                            else {
                                continue;
                            };
                            paint_merge_ribbon(
                                &p,
                                cx,
                                cx + gut,
                                t1,
                                b1,
                                t2,
                                b2,
                                palette.diff_moved_stroke,
                            );
                        }
                    }
                    seen_first = first_seen.unwrap_or(0);
                    seen_len = seen;
                });
            },
        );
        if dv.dragging && !down {
            evs.push(Ev::EndDrag);
        }
    }
    // Para las pruebas: los botones de fusión dibujados en este fotograma.
    #[cfg(test)]
    {
        d.dbg_merge_buttons = dbg_buttons;
    }
    for id in fold_actions {
        d.expanded_folds.insert(id);
    }
    if let Some(row) = jump_to {
        d.scroll_to = Some(row);
    }
    // Minimapa / overview scrollbar (12 px) a la derecha del scroll vertical.
    {
        let total = total_h();
        let mm_rect = Rect::from_min_size(
            pos2(editor_rect.right() - mm_w, editor_rect.top()),
            vec2(mm_w, content_h),
        );
        let p = ui.painter();
        p.rect_filled(mm_rect, 0.0, palette.bg_chrome);
        p.vline(
            mm_rect.left() + 0.5,
            mm_rect.y_range(),
            Stroke::new(1.0_f32, palette.border_subtle),
        );
        if total > 0.0 {
            for &(s, e) in &d.hunks {
                let y0 = offset_at(d.item_of_row(s)) / total * content_h;
                let y1 = offset_at(d.item_of_row(e.saturating_sub(1)) + 1) / total * content_h;
                let col = if d.rows[s..e].iter().any(|r| r.kind == Kind::Changed) {
                    palette.diff_mod_fg
                } else if d.rows[s..e].iter().any(|r| r.kind == Kind::Added) {
                    palette.diff_add_fg
                } else {
                    palette.diff_del_fg
                };
                p.rect_filled(
                    Rect::from_min_max(
                        pos2(mm_rect.left() + 2.0, mm_rect.top() + y0),
                        pos2(mm_rect.right() - 2.0, mm_rect.top() + y1.max(y0 + 2.0)),
                    ),
                    0.0,
                    col,
                );
            }
            // Ventana visible actual.
            let vy0 = offset_at(d.view_first) / total * content_h;
            let vy1 = offset_at((d.view_first + d.view_len).min(d.items.len())) / total * content_h;
            let vr = Rect::from_min_max(
                pos2(mm_rect.left() + 1.0, mm_rect.top() + vy0),
                pos2(mm_rect.right() - 1.0, mm_rect.top() + vy1.max(vy0 + 4.0)),
            );
            p.rect_filled(vr, 0.0, palette.accent.linear_multiply(0.25));
            p.rect_stroke(vr, 0.0, Stroke::new(1.0_f32, palette.accent.linear_multiply(0.6)));
        }
        let mm_resp = ui.interact(
            mm_rect,
            ui.id().with("diff_minimap"),
            Sense::click_and_drag(),
        );
        if mm_resp.contains_pointer() || mm_resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Default);
        }
        if (mm_resp.clicked() || mm_resp.dragged()) && total > 0.0 {
            if let Some(pos) = mm_resp.interact_pointer_pos() {
                let frac = ((pos.y - mm_rect.top()) / content_h).clamp(0.0, 1.0);
                let target = frac * total;
                let idx = match &wrap_prefix {
                    Some(pfx) => pfx[1..]
                        .partition_point(|&y| y <= target)
                        .min(d.items.len().saturating_sub(1)),
                    None => ((target / row_h) as usize).min(d.items.len().saturating_sub(1)),
                };
                if let Some(it) = d.items.get(idx) {
                    d.scroll_to = Some(match *it {
                        Item::Row(i) => i,
                        Item::Gap { start, end } => start.min(end),
                    });
                }
            }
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

/// Modo Unified: un único panel a ancho completo con doble gutter `L`/`R`.
fn paint_unified(
    ui: &mut Ui,
    d: &mut DiffView,
    _can_l: bool,
    _can_r: bool,
    font: &FontId,
    palette: &crate::ui::ThemePalette,
    row_h: f32,
    cw: f32,
) -> DiffAction {
    let act = DiffAction::default();
    let dark = ui.visuals().dark_mode;
    let display_rows = build_display_rows(&*d);
    let nav = d.scroll_to.take();
    let mut fold_actions: Vec<usize> = Vec::new();
    let mut jump_to: Option<usize> = None;
    let mut caret_click: Option<(bool, usize, usize)> = None;
    {
        let dv: &DiffView = &*d;
        let editable = dv.editable_now();
        let mut area = egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .drag_to_scroll(false);
        if let Some(row) = nav {
            area = area.vertical_scroll_offset(row as f32 * row_h);
        }
        area.show_rows(ui, row_h, display_rows.len(), |ui, range| {
            let full_w = ui.available_width().max(320.0);
            ui.set_min_width(full_w);
            for vi in range {
                match display_rows[vi] {
                    DisplayRow::FoldMarker {
                        fold_id,
                        start_line,
                        end_line,
                        hidden_count,
                    } => {
                        let (rect, _) = ui.allocate_exact_size(vec2(full_w, row_h), Sense::hover());
                        let (expand, show_all) = paint_fold_marker(
                            ui,
                            rect,
                            hidden_count,
                            start_line,
                            end_line,
                            palette.bg_chrome,
                            palette.border_subtle,
                            palette.text_muted,
                            palette.accent,
                        );
                        if expand || show_all {
                            fold_actions.push(fold_id);
                        }
                    }
                    DisplayRow::DiffRow(i) => {
                        let row = &dv.rows[i];
                        let sense = if editable {
                            Sense::click()
                        } else {
                            Sense::hover()
                        };
                        let (rect, resp) = ui.allocate_exact_size(vec2(full_w, row_h), sense);
                        let p = ui.painter().clone();
                        let moved = row.moved_peer_line.is_some();
                        let bg = match row.kind {
                            Kind::Same => Color32::TRANSPARENT,
                            Kind::Changed => palette.diff_mod_bg,
                            Kind::Removed => palette.diff_del_bg,
                            Kind::Added => palette.diff_add_bg,
                        };
                        let bg = if moved { palette.diff_moved_bg } else { bg };
                        p.rect_filled(rect, 0.0, bg);
                        let gutter = Rect::from_min_size(rect.min, vec2(106.0, row_h));
                        p.rect_filled(gutter, 0.0, palette.bg_chrome);
                        let txt_x = rect.left() + 108.0;
                        let ltxt = row.l.and_then(|n| dv.lines_l.get(n - 1)).map(String::as_str);
                        let rtxt = row.r.and_then(|n| dv.lines_r.get(n - 1)).map(String::as_str);
                        let num = |x: f32, n: Option<usize>, p: &egui::Painter| {
                            p.text(
                                pos2(x, rect.center().y),
                                Align2::RIGHT_CENTER,
                                n.map(|v| v.to_string()).unwrap_or_else(|| "-".to_owned()),
                                font.clone(),
                                palette.text_muted,
                            );
                        };
                        num(rect.left() + 40.0, row.l, &p);
                        num(rect.left() + 84.0, row.r, &p);
                        let (sch, scol) = if moved {
                            ('⇄', palette.diff_moved_stroke)
                        } else {
                            match row.kind {
                                Kind::Added => ('+', palette.diff_add_fg),
                                Kind::Removed => ('-', palette.diff_del_fg),
                                Kind::Changed => ('!', palette.diff_mod_fg),
                                Kind::Same => (' ', palette.text_muted),
                            }
                        };
                        p.text(
                            pos2(rect.left() + 96.0, rect.center().y),
                            Align2::CENTER_CENTER,
                            sch.to_string(),
                            FontId::proportional(11.0),
                            scol,
                        );
                        if moved {
                            p.rect_filled(
                                Rect::from_min_size(pos2(rect.left() + 106.0, rect.top()), vec2(2.0, row_h)),
                                0.0,
                                palette.diff_moved_stroke,
                            );
                        }
                        let text_rect = Rect::from_min_max(
                            pos2(txt_x, rect.top()),
                            rect.right_bottom(),
                        );
                        if row.kind == Kind::Changed && row.l.is_some() && row.r.is_some() {
                            let half = Rect::from_min_size(text_rect.min, vec2(text_rect.width(), row_h / 2.0));
                            let bot = Rect::from_min_size(
                                pos2(text_rect.left(), rect.center().y),
                                vec2(text_rect.width(), row_h / 2.0),
                            );
                            paint_line(
                                &p,
                                half,
                                palette.diff_del_bg,
                                row.l.zip(ltxt),
                                false,
                                false,
                                None,
                                dark,
                                palette.text_primary,
                                palette.text_muted,
                                font,
                                0.0,
                                None,
                                0.0,
                                None,
                                None,
                                dv.show_whitespace,
                                palette.whitespace_glyph,
                                cw,
                            );
                            paint_line(
                                &p,
                                bot,
                                palette.diff_add_bg,
                                row.r.zip(rtxt),
                                false,
                                false,
                                None,
                                dark,
                                palette.text_primary,
                                palette.text_muted,
                                font,
                                0.0,
                                None,
                                0.0,
                                None,
                                None,
                                dv.show_whitespace,
                                palette.whitespace_glyph,
                                cw,
                            );
                        } else {
                            let (line, text) = if row.kind == Kind::Added || row.l.is_none() {
                                (row.r, rtxt)
                            } else {
                                (row.l, ltxt)
                            };
                            paint_line(
                                &p,
                                text_rect,
                                bg,
                                line.zip(text),
                                false,
                                false,
                                None,
                                dark,
                                palette.text_primary,
                                palette.text_muted,
                                font,
                                0.0,
                                None,
                                0.0,
                                None,
                                None,
                                dv.show_whitespace,
                                palette.whitespace_glyph,
                                cw,
                            );
                        }
                        if let Some(peer) = row.moved_peer_line {
                            let br = Rect::from_min_size(
                                pos2(rect.right() - 98.0, rect.top() + 2.0),
                                vec2(94.0, (row_h - 4.0).max(12.0)),
                            );
                            let bresp = ui.interact(
                                br,
                                ui.id().with(("unified_moved", i)),
                                Sense::click(),
                            );
                            p.rect(
                                br,
                                egui::Rounding::same(3.0),
                                palette.diff_moved_bg,
                                Stroke::new(1.0_f32, palette.diff_moved_stroke),
                            );
                            p.text(
                                br.center(),
                                Align2::CENTER_CENTER,
                                format!("[Moved L{} ⇄]", peer),
                                FontId::proportional(10.0),
                                palette.diff_moved_stroke,
                            );
                            if bresp.clicked() {
                                jump_to = Some(
                                    dv.row_for_line(true, peer.saturating_sub(1))
                                        .or_else(|| {
                                            dv.row_for_line(false, peer.saturating_sub(1))
                                        })
                                        .unwrap_or(peer.saturating_sub(1)),
                                );
                            }
                        }
                        if editable && resp.clicked() {
                            if let Some(pos) = resp.interact_pointer_pos() {
                                if pos.x >= txt_x && !br_contains(rect, pos) {
                                    let old_side = row.kind == Kind::Changed
                                        && pos.y < rect.center().y;
                                    let (left, line, text) = if old_side {
                                        (true, row.l, ltxt)
                                    } else if row.kind == Kind::Added || row.l.is_none() {
                                        (false, row.r, rtxt)
                                    } else {
                                        (true, row.l, ltxt)
                                    };
                                    if let (Some(line), Some(text)) = (line, text) {
                                        let col = x_to_col(text, pos.x - txt_x, cw);
                                        caret_click = Some((left, line - 1, col));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        });
    }
    for id in fold_actions {
        d.expanded_folds.insert(id);
    }
    if let Some(row) = jump_to {
        d.scroll_to = Some(row);
    }
    if let Some((left, line, col)) = caret_click {
        let shift = ui.input(|i| i.modifiers.shift);
        d.set_caret(left, line, col, shift);
    }
    act
}

fn br_contains(rect: Rect, pos: egui::Pos2) -> bool {
    Rect::from_min_size(
        pos2(rect.right() - 98.0, rect.top() + 2.0),
        vec2(94.0, (rect.height() - 4.0).max(12.0)),
    )
    .contains(pos)
}
