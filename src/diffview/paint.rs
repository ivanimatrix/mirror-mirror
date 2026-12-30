use super::intraline::span_rects;
use super::paint_events::apply_events;
use super::paint_helpers::{
    build_display_rows, paint_empty_hatch, paint_fold_marker, paint_hbar, paint_line,
    paint_merge_ribbon, paint_moved_ribbon, wrapped_selection_rects, DisplayRow,
};
use super::{
    col_to_x, expanded_col, original_col, word_bounds, wrapped_job, x_to_col, DiffAction,
    DiffAlgorithm, DiffView, DiffViewMode, Ev, Item, Kind, Search, DEFAULT_DIFF_ROW_H,
};
use crate::icons::{paint_icon, Icon};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke, Ui};
use std::sync::Arc;

/// Botón *pill* compacto de los controles de la vista de diff. Activo: relleno
/// de acento al 18 %, borde y texto de acento; inactivo: chrome con borde sutil.
fn diff_pill(
    ui: &mut Ui,
    palette: &crate::ui::ThemePalette,
    label: &str,
    active: bool,
) -> egui::Response {
    let font = egui::TextStyle::Small.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    let pad = vec2(9.0, 2.5);
    // Clicables pero sin foco de teclado: las flechas deben seguir en el editor.
    let sense = egui::Sense {
        click: true,
        drag: false,
        focusable: false,
    };
    let (rect, resp) = ui.allocate_exact_size(galley.size() + pad * 2.0, sense);
    if ui.is_rect_visible(rect) {
        let (fill, border, fg) = if active {
            (
                palette.accent.linear_multiply(0.18),
                palette.accent,
                palette.accent,
            )
        } else if resp.hovered() {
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
            egui::Rounding::same(rect.height() / 2.0),
            fill,
            Stroke::new(1.0_f32, border),
        );
        p.galley(rect.center() - galley.size() / 2.0, galley, fg);
    }
    resp
}

/// Fila del lado opuesto que contiene la línea emparejada de un movimiento.
/// Buscar siempre en el lado contrario evita enlazar con una fila homónima del
/// mismo panel cuando ambos archivos comparten numeración.
pub(super) fn moved_peer_row(dv: &DiffView, row: usize, peer_line: usize) -> Option<usize> {
    let line0 = peer_line.saturating_sub(1);
    let r = dv.rows.get(row)?;
    match (r.l.is_some(), r.r.is_some()) {
        (true, false) => dv.row_for_line(false, line0),
        (false, true) => dv.row_for_line(true, line0),
        _ => dv
            .row_for_line(true, line0)
            .or_else(|| dv.row_for_line(false, line0)),
    }
}

/// Rango vertical en pantalla de una fila del modelo. Si la fila está fuera
/// del viewport se deduce del prefijo de alturas usando una fila visible como
/// ancla, para poder dibujar conectores que continúan fuera de pantalla.
pub(super) fn row_screen_span(
    row: usize,
    row_geo: &[(usize, f32, f32)],
    row_map: &[usize],
    offset_at: impl Fn(usize) -> f32,
) -> Option<(f32, f32)> {
    if let Ok(pos) = row_geo.binary_search_by_key(&row, |(r, _, _)| *r) {
        let (_, top, bottom) = row_geo[pos];
        return Some((top, bottom));
    }
    let &(anchor_row, anchor_top, _) = row_geo.first()?;
    let anchor_idx = *row_map.get(anchor_row)?;
    let idx = *row_map.get(row)?;
    let top = anchor_top + offset_at(idx) - offset_at(anchor_idx);
    let height = (offset_at(idx + 1) - offset_at(idx)).max(1.0);
    Some((top, top + height))
}

fn clip_span_to_viewport(
    top: f32,
    bottom: f32,
    viewport_top: f32,
    viewport_bottom: f32,
) -> Option<(f32, f32)> {
    let top = top.max(viewport_top);
    let bottom = bottom.min(viewport_bottom);
    (bottom - top > 0.5).then_some((top, bottom))
}

/// Geometría visible de la cinta de un bloque movido. Cada bloque se recorta
/// de forma independiente al viewport: si el bloque sigue fuera de pantalla
/// por arriba o por abajo, la cinta nace o termina en el borde visible de ese
/// mismo lado, en lugar de proyectar curvas gigantes hacia filas lejanas.
pub(super) fn moved_ribbon_spans(
    left: std::ops::Range<usize>,
    right: std::ops::Range<usize>,
    row_geo: &[(usize, f32, f32)],
    row_map: &[usize],
    offset_at: impl Fn(usize) -> f32,
    viewport_top: f32,
    viewport_bottom: f32,
) -> Option<((f32, f32), (f32, f32))> {
    if left.is_empty() || right.is_empty() {
        return None;
    }
    let (left_top, _) = row_screen_span(left.start, row_geo, row_map, &offset_at)?;
    let (_, left_bottom) = row_screen_span(left.end - 1, row_geo, row_map, &offset_at)?;
    let (right_top, _) = row_screen_span(right.start, row_geo, row_map, &offset_at)?;
    let (_, right_bottom) = row_screen_span(right.end - 1, row_geo, row_map, &offset_at)?;
    let left = clip_span_to_viewport(left_top, left_bottom, viewport_top, viewport_bottom)?;
    let right = clip_span_to_viewport(right_top, right_bottom, viewport_top, viewport_bottom)?;
    Some((left, right))
}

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
    // Aplica la comparación de fondo si terminó (archivos grandes).
    d.poll_pending_diff();
    let dark = ui.visuals().dark_mode;
    let editable = d.editable_now();
    #[cfg(test)]
    {
        d.dbg_merge_buttons.clear();
        d.dbg_painted = true;
    }
    let palette = crate::ui::ThemePalette::from_mode(if dark {
        crate::ui::ThemeMode::Dark
    } else {
        crate::ui::ThemeMode::Light
    });
    // Controles de la pestaña de archivo: selector segmentado y toggles *pill*.
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new(crate::i18n::tr("View:"))
                .size(11.5)
                .color(palette.text_muted),
        );
        if diff_pill(
            ui,
            &palette,
            crate::i18n::tr("Side-by-Side"),
            matches!(d.view_mode, DiffViewMode::SideBySide),
        )
        .on_hover_text(crate::i18n::tr("Dos paneles alineados, con conectores entre bloques"))
        .clicked()
        {
            d.view_mode = DiffViewMode::SideBySide;
        }
        if diff_pill(
            ui,
            &palette,
            crate::i18n::tr("Unified"),
            matches!(d.view_mode, DiffViewMode::Unified),
        )
        .on_hover_text(crate::i18n::tr("Una sola columna con doble numeración L/R y líneas -/+"))
        .clicked()
        {
            d.view_mode = DiffViewMode::Unified;
        }
        if diff_pill(
            ui,
            &palette,
            crate::i18n::tr("Inline"),
            matches!(d.view_mode, DiffViewMode::Inline),
        )
        .on_hover_text(crate::i18n::tr("Una sola columna compacta: solo diferencias, con contexto plegable"))
        .clicked()
        {
            d.view_mode = DiffViewMode::Inline;
        }
        ui.separator();
        if diff_pill(ui, &palette, crate::i18n::tr("Fold Unchanged"), d.fold_unchanged)
            .on_hover_text(crate::i18n::tr("Colapsa los tramos largos de líneas idénticas"))
            .clicked()
        {
            d.fold_unchanged = !d.fold_unchanged;
            if !d.fold_unchanged {
                d.expanded_folds.clear();
            }
        }
        if diff_pill(ui, &palette, crate::i18n::tr("Show Whitespace"), d.show_whitespace)
            .on_hover_text(crate::i18n::tr("Muestra puntos en los espacios y flechas en las tabulaciones"))
            .clicked()
        {
            d.show_whitespace = !d.show_whitespace;
        }
        if diff_pill(ui, &palette, crate::i18n::tr("Detect Moved"), d.detect_moved)
            .on_hover_text(crate::i18n::tr("Detecta bloques de líneas trasladados de sitio"))
            .clicked()
        {
            d.detect_moved = !d.detect_moved;
            // La detección vive en el modelo: hay que recalcularla de verdad
            // (no basta con reconstruir la vista).
            d.refresh_moved();
        }
        // Selector de algoritmo como pill no focuseable: las flechas del teclado
        // deben seguir en el editor (un widget focuseable aquí robaría el foco).
        let next_alg = match d.algorithm {
            DiffAlgorithm::Histogram => DiffAlgorithm::Myers,
            DiffAlgorithm::Myers => DiffAlgorithm::Patience,
            DiffAlgorithm::Patience => DiffAlgorithm::Histogram,
        };
        if diff_pill(
            ui,
            &palette,
            &crate::trf!("Alg: {}", _0 = d.algorithm.label()),
            false,
        )
        .on_hover_text(crate::trf!(
            "Algoritmo de comparación de líneas. Clic para cambiar a {}.",
            _0 = next_alg.label()
        ))
        .clicked()
        {
            d.algorithm = next_alg;
            let top = d.items.get(d.view_first).map(super::item_row);
            d.recompute();
            if let Some(t) = top {
                d.scroll_to = Some(t);
            }
        }
        if d.diff_pending() {
            ui.add(egui::Spinner::new().size(12.0));
            ui.label(
                egui::RichText::new(crate::i18n::tr("Comparando…"))
                    .size(11.5)
                    .color(palette.text_muted),
            );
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
    // Vistas estructurales de solo lectura (por nodos / tabular CSV).
    if d.structural || d.csv_table {
        return super::paint_struct::paint_structured(ui, d, &palette);
    }
    // Ancho real de una celda alineada al píxel. `glyph_width` devuelve el avance
    // sin redondear y acumulaba un desfase del cursor a lo largo de la línea.
    let cw = ui.fonts(|f| {
        f.layout_no_wrap("0000".to_owned(), font.clone(), Color32::WHITE)
            .size()
            .x
            / 4.0
    });

    match d.view_mode {
        DiffViewMode::Unified => {
            return paint_column(ui, d, can_l, can_r, font, &palette, row_h, cw, false);
        }
        DiffViewMode::Inline => {
            return paint_column(ui, d, can_l, can_r, font, &palette, row_h, cw, true);
        }
        DiffViewMode::SideBySide => {}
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
    // Proyección visible (con pliegues) y mapa fila del modelo → índice visible.
    let (display_rows, row_map) = build_display_rows(&*d);
    let disp_idx = |row: usize| row_map.get(row).copied().unwrap_or(0);
    // Alturas de cada elemento visible. Con ajuste de líneas dependen del texto;
    // se cachean (como sumas acumuladas) hasta que cambie el contenido o el ancho.
    let wrap_prefix: Option<Arc<Vec<f32>>> = match wrap_w {
        Some(ww) => {
            let key = (d.edit_version, ww.to_bits());
            let cached = d
                .wrap_cache
                .as_ref()
                .filter(|(v, w, p)| *v == key.0 && *w == key.1 && p.len() == display_rows.len() + 1)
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
                    let mut prefix = Vec::with_capacity(display_rows.len() + 1);
                    prefix.push(0.0f32);
                    let mut acc = 0.0f32;
                    for dr in &display_rows {
                        let h = match *dr {
                            DisplayRow::DiffRow(i) => {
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
                            DisplayRow::FoldMarker { .. } => row_h,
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
            None => display_rows.len() as f32 * row_h,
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
        .map(|row| offset_at(disp_idx(row).saturating_sub(2)))
        .or_else(|| {
            caret_scroll.map(|row| {
                let it = disp_idx(row);
                let first = disp_idx(d.view_first);
                let len = d.view_len.max(1);
                if it < first {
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
                    // Botones interactivos dibujados sobre el texto: mientras el
                    // puntero esté encima, no debe imponerse el cursor de texto.
                    let mut over_pointer_button = false;
                    // Geometría de los hunks visibles para el canal Bézier.
                    let mut chan_x: Option<f32> = None;
                    let mut hunk_geo: Vec<(usize, f32, f32, Color32)> = Vec::new();
                    let mut row_geo: Vec<(usize, f32, f32)> = Vec::new();
                    let mut prev_moved = false;
                    for vi in range {
                        // Altura real de la fila (con word wrap puede ocupar
                        // varias líneas visuales; la caché de prefijos la fija).
                        let h = match &wrap_prefix {
                            Some(p) if vi + 1 < p.len() => (p[vi + 1] - p[vi]).max(1.0),
                            _ => row_h,
                        };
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
                                prev_moved = false;
                                continue;
                            }
                            DisplayRow::DiffRow(i) => i,
                        };
                        seen += 1;
                        first_seen.get_or_insert(i);
                        let row = &dv.rows[i];
                        let moved = row.moved_peer_line.is_some();
                        let first_moved = moved && !prev_moved;
                        prev_moved = moved;
                        let sense = if editable {
                            Sense::click_and_drag()
                        } else {
                            Sense::hover()
                        };
                        let (rect, resp) = ui.allocate_exact_size(vec2(row_w, h), sense);
                        row_geo.push((i, rect.top(), rect.bottom()));
                        let p = ui.painter().clone();
                        let w = (rect.width() - gut) / 2.0;
                        let lr = Rect::from_min_size(rect.min, vec2(w, h));
                        let gr =
                            Rect::from_min_size(pos2(rect.min.x + w, rect.min.y), vec2(gut, h));
                        let rr =
                            Rect::from_min_size(pos2(rect.min.x + w + gut, rect.min.y), vec2(w, h));
                        chan_x.get_or_insert(gr.left());
                        let (mut lbg, mut rbg) = match row.kind {
                            Kind::Same => (Color32::TRANSPARENT, Color32::TRANSPARENT),
                            Kind::Changed => (modbg, modbg),
                            Kind::Removed => (red, Color32::TRANSPARENT),
                            Kind::Added => (Color32::TRANSPARENT, green),
                        };
                        if moved {
                            if row.l.is_some() {
                                lbg = palette.diff_moved_bg;
                                p.rect_filled(
                                    Rect::from_min_size(lr.min, vec2(2.0, h)),
                                    0.0,
                                    palette.diff_moved_stroke,
                                );
                            }
                            if row.r.is_some() {
                                rbg = palette.diff_moved_bg;
                                p.rect_filled(
                                    Rect::from_min_size(rr.min, vec2(2.0, h)),
                                    0.0,
                                    palette.diff_moved_stroke,
                                );
                            }
                        }
                        // Padding de alineación: hatch diagonal en el lado vacío.
                        if row.kind == Kind::Added {
                            paint_empty_hatch(&p, lr, palette.diff_empty_hatch);
                        }
                        if row.kind == Kind::Removed {
                            paint_empty_hatch(&p, rr, palette.diff_empty_hatch);
                        }
                        // Franja de contraste en el borde interior de cada panel.
                        if !moved {
                            let stripe = 2.5_f32;
                            match row.kind {
                                Kind::Added => {
                                    p.rect_filled(
                                        Rect::from_min_size(rr.min, vec2(stripe, h)),
                                        0.0,
                                        palette.diff_add_fg,
                                    );
                                }
                                Kind::Removed => {
                                    p.rect_filled(
                                        Rect::from_min_size(lr.min, vec2(stripe, h)),
                                        0.0,
                                        palette.diff_del_fg,
                                    );
                                }
                                Kind::Changed => {
                                    p.rect_filled(
                                        Rect::from_min_size(lr.min, vec2(stripe, h)),
                                        0.0,
                                        palette.diff_mod_fg,
                                    );
                                    p.rect_filled(
                                        Rect::from_min_size(rr.min, vec2(stripe, h)),
                                        0.0,
                                        palette.diff_mod_fg,
                                    );
                                }
                                Kind::Same => {}
                            }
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
                        // Resaltado intralínea de múltiples segmentos, también
                        // con word wrap (se integra como fondo del texto).
                        let (words_l, words_r, wd_l, wd_r) = if row.kind == Kind::Changed {
                            match (ltxt, rtxt) {
                                (Some(lt), Some(rt)) => {
                                    let (sl, sr) = dv.intra_spans(lt, rt);
                                    if wrap_w.is_none() {
                                        (
                                            span_rects(lt, &sl, cw, palette.diff_mod_word),
                                            span_rects(rt, &sr, cw, palette.diff_mod_word),
                                            None,
                                            None,
                                        )
                                    } else {
                                        (
                                            Vec::new(),
                                            Vec::new(),
                                            Some((sl, palette.diff_mod_word)),
                                            Some((sr, palette.diff_mod_word)),
                                        )
                                    }
                                }
                                _ => (Vec::new(), Vec::new(), None, None),
                            }
                        } else {
                            (Vec::new(), Vec::new(), None, None)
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
                            palette.bg_base,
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
                            &words_l,
                            wd_l.as_ref().map(|(s, c)| (s.as_slice(), *c)),
                            dv.show_whitespace,
                            palette.whitespace_glyph,
                            cw,
                        );
                        paint_line(
                            &p,
                            rr,
                            rbg,
                            palette.bg_base,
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
                            &words_r,
                            wd_r.as_ref().map(|(s, c)| (s.as_slice(), *c)),
                            dv.show_whitespace,
                            palette.whitespace_glyph,
                            cw,
                        );
                        if first_moved {
                            if let Some(peer) = row.moved_peer_line {
                                // Origen (solo izquierda): el bloque se movió a la
                                // derecha. Destino (solo derecha): vino de la izquierda.
                                let approx = if row.moved_fuzzy { "≈ " } else { "" };
                                let label = if row.l.is_some() && row.r.is_none() {
                                    crate::trf!("{approx}[Moved to L{peer} ↘]", approx = approx, peer = peer)
                                } else if row.r.is_some() && row.l.is_none() {
                                    crate::trf!("{approx}[Moved from L{peer} ↖]", approx = approx, peer = peer)
                                } else {
                                    crate::trf!("{approx}[Moved L{peer} ⇄]", approx = approx, peer = peer)
                                };
                                let br = Rect::from_min_size(
                                    pos2(rect.right() - 118.0, rect.top() + 2.0),
                                    vec2(114.0, (h - 4.0).max(12.0)),
                                );
                                let bresp = ui
                                    .interact(br, ui.id().with(("moved_badge", i)), Sense::click())
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                if bresp.hovered() {
                                    over_pointer_button = true;
                                }
                                p.rect(
                                    br,
                                    egui::Rounding::same(3.0),
                                    palette.diff_moved_bg,
                                    Stroke::new(1.0_f32, palette.diff_moved_stroke),
                                );
                                p.text(
                                    br.center(),
                                    Align2::CENTER_CENTER,
                                    label,
                                    FontId::proportional(9.5),
                                    palette.diff_moved_stroke,
                                );
                                let bresp = bresp.on_hover_cursor(egui::CursorIcon::PointingHand);
                                if bresp.clicked() {
                                    jump_to = Some(
                                        moved_peer_row(dv, i, peer)
                                            .unwrap_or(peer.saturating_sub(1)),
                                    );
                                }
                            }
                        }
                        // Flecha flotante para pasar la selección de texto al otro
                        // lado. Se dibuja junto al extremo activo (el cursor), hacia
                        // el destino, y es un botón circular de acento: distinto de
                        // las flechas rectangulares neutras del canal central.
                        if editable {
                            let active_left = dv.caret.left;
                            let (pane, line_no, text) = if active_left {
                                (lr, lno, ltxt)
                            } else {
                                (rr, rno, rtxt)
                            };
                            let dest_writable = if active_left { can_r } else { can_l };
                            let on_caret_row = line_no.is_some_and(|n| n - 1 == dv.caret.line);
                            if dest_writable
                                && on_caret_row
                                && dv.has_text_selection()
                                && dv.selection_has_changes()
                            {
                                if let Some(text) = text {
                                    let base =
                                        pane.left() + text_off + col_to_x(text, dv.caret.col, cw)
                                            - x_off;
                                    let radius = 8.0;
                                    let cx = if wrap_w.is_some() {
                                        if active_left {
                                            pane.right() - radius - 4.0
                                        } else {
                                            pane.left() + radius + 4.0
                                        }
                                    } else if active_left {
                                        base + radius + 7.0
                                    } else {
                                        base - radius - 7.0
                                    }
                                    .clamp(pane.left() + radius + 2.0, pane.right() - radius - 2.0);
                                    let center = pos2(cx, rect.center().y);
                                    let br = Rect::from_center_size(
                                        center,
                                        vec2(radius * 2.0 + 4.0, radius * 2.0 + 4.0),
                                    );
                                    let bresp = ui.interact(
                                        br,
                                        ui.id().with(("apply_text_sel", i, active_left)),
                                        egui::Sense {
                                            click: true,
                                            drag: false,
                                            focusable: false,
                                        },
                                    );
                                    let hot = bresp.hovered();
                                    if hot {
                                        over_pointer_button = true;
                                    }
                                    let r = radius + if hot { 1.5 } else { 0.0 };
                                    p.circle_filled(center, r, palette.accent);
                                    p.circle_stroke(
                                        center,
                                        r,
                                        Stroke::new(
                                            1.0_f32,
                                            palette.accent_text.linear_multiply(0.55),
                                        ),
                                    );
                                    paint_icon(
                                        &p,
                                        Rect::from_center_size(center, vec2(9.0, 9.0)),
                                        if active_left {
                                            Icon::ArrowR
                                        } else {
                                            Icon::ArrowL
                                        },
                                        palette.accent_text,
                                    );
                                    let tip = if active_left {
                                        crate::i18n::tr("Pasar la selección a la derecha")
                                    } else {
                                        crate::i18n::tr("Pasar la selección a la izquierda")
                                    };
                                    if bresp
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .on_hover_text(tip)
                                        .clicked()
                                    {
                                        act.apply_sel = Some(active_left);
                                    }
                                }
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
                        }) && !over_pointer_button
                        {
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
                                    egui::Button::new(crate::i18n::tr("Pasar selección a la derecha")),
                                )
                                .clicked()
                            {
                                act.apply_sel = Some(true);
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(
                                    has && can_l,
                                    egui::Button::new(crate::i18n::tr("Pasar selección a la izquierda")),
                                )
                                .clicked()
                            {
                                act.apply_sel = Some(false);
                                ui.close_menu();
                            }
                        });
                    }
                    // Canal central Bézier de merge: cinta por hunk visible y
                    // botones ← → centrados. Las cintas enormes se omiten para no
                    // tapar la comparación; en ese caso mandan los botones.
                    if let Some(cx) = chan_x {
                        let p = ui.painter();
                        let clipped = p.with_clip_rect(viewport);
                        for (_, top_y, bot_y, col) in &hunk_geo {
                            if (*bot_y - *top_y) <= row_h * 8.0 {
                                paint_merge_ribbon(
                                    p,
                                    cx,
                                    cx + gut,
                                    *top_y,
                                    *bot_y,
                                    *top_y,
                                    *bot_y,
                                    *col,
                                );
                            }
                        }
                        // Una sola cinta por bloque movido, conectando la parte
                        // visible del origen en el panel izquierdo con la parte
                        // visible del destino en el derecho.
                        let first_vis = row_geo.first().map_or(usize::MAX, |r| r.0);
                        let last_vis = row_geo.last().map_or(0, |r| r.0);
                        for pair in &dv.moved_pairs {
                            let left_near =
                                pair.left.end > first_vis && pair.left.start <= last_vis;
                            let right_near =
                                pair.right.end > first_vis && pair.right.start <= last_vis;
                            if !left_near && !right_near {
                                continue;
                            }
                            let Some((left, right)) = moved_ribbon_spans(
                                pair.left.clone(),
                                pair.right.clone(),
                                &row_geo,
                                &row_map,
                                offset_at,
                                viewport.min.y,
                                viewport.max.y,
                            ) else {
                                continue;
                            };
                            paint_moved_ribbon(
                                &clipped,
                                cx,
                                cx + gut,
                                left.0,
                                left.1,
                                right.0,
                                right.1,
                                palette.diff_moved_bg,
                                Stroke::new(1.2_f32, palette.diff_moved_stroke),
                            );
                        }
                        if editable {
                            for (h, top_y, bot_y, _) in &hunk_geo {
                                let cy = ((top_y + bot_y) / 2.0)
                                    .clamp(viewport.min.y + 10.0, viewport.max.y - 10.0);
                                // Dos acciones compactas, una al lado de la otra y
                                // centradas en el canal: ← a la izquierda y → a la derecha.
                                let bw = 12.0;
                                let bh = 18.0;
                                let gap = 2.0;
                                let step = (bw + gap) / 2.0;
                                let center_x = cx + gut / 2.0;
                                let btns = [
                                    (
                                        Rect::from_center_size(
                                            pos2(center_x - step, cy),
                                            vec2(bw, bh),
                                        ),
                                        false,
                                        Icon::ArrowL,
                                        can_l,
                                        crate::i18n::tr("Pasar este bloque a la izquierda"),
                                    ),
                                    (
                                        Rect::from_center_size(
                                            pos2(center_x + step, cy),
                                            vec2(bw, bh),
                                        ),
                                        true,
                                        Icon::ArrowR,
                                        can_r,
                                        crate::i18n::tr("Pasar este bloque a la derecha"),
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
                                        egui::Rounding::same(3.0),
                                        fill,
                                        Stroke::new(1.0_f32, palette.border_subtle),
                                    );
                                    paint_icon(
                                        p,
                                        Rect::from_center_size(r.center(), vec2(9.0, 9.0)),
                                        glyph,
                                        if hot { palette.accent_text } else { fg },
                                    );
                                    if enabled {
                                        let bresp = bresp
                                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                                            .on_hover_text(tip);
                                        if bresp.clicked() {
                                            act.hunk = Some((*h, to_right));
                                        }
                                    }
                                }
                            }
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
                let y0 = offset_at(disp_idx(s)) / total * content_h;
                let y1 = offset_at(disp_idx(e.saturating_sub(1)) + 1) / total * content_h;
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
            let vy0 = offset_at(disp_idx(d.view_first)) / total * content_h;
            let last_row = (d.view_first + d.view_len).min(d.rows.len().saturating_sub(1));
            let vy1 = offset_at(disp_idx(last_row) + 1) / total * content_h;
            let vr = Rect::from_min_max(
                pos2(mm_rect.left() + 1.0, mm_rect.top() + vy0),
                pos2(mm_rect.right() - 1.0, mm_rect.top() + vy1.max(vy0 + 4.0)),
            );
            p.rect_filled(vr, 0.0, palette.accent.linear_multiply(0.25));
            p.rect_stroke(
                vr,
                0.0,
                Stroke::new(1.0_f32, palette.accent.linear_multiply(0.6)),
            );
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
                        .min(display_rows.len().saturating_sub(1)),
                    None => ((target / row_h) as usize).min(display_rows.len().saturating_sub(1)),
                };
                if let Some(dr) = display_rows.get(idx) {
                    d.scroll_to = Some(match *dr {
                        DisplayRow::DiffRow(i) => i,
                        DisplayRow::FoldMarker { fold_id, .. } => fold_id,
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

// ───────────────────────── Vista de una sola columna ─────────────────────────
//
// Unified y Inline consumen el mismo modelo de filas que Side-by-side: cada
// fila modificada se presenta como dos líneas consecutivas (- antigua, + nueva)
// a altura completa, con doble numeración, resaltado intralínea, word wrap,
// scroll horizontal, plegado de contexto y acciones de combinación.

/// Línea de la proyección de columna única.
#[derive(Clone, Copy)]
enum ColRow {
    /// `left`: muestra el lado izquierdo; `context`: fila sin cambios.
    Line {
        row: usize,
        left: bool,
        context: bool,
    },
    Fold {
        fold_id: usize,
        start_line: usize,
        end_line: usize,
        hidden: usize,
    },
    Gap {
        start: usize,
        end: usize,
    },
}

fn col_emit_line(out: &mut Vec<ColRow>, map: &mut [usize], row: usize, left: bool, context: bool) {
    if map[row] == usize::MAX {
        map[row] = out.len();
    }
    out.push(ColRow::Line { row, left, context });
}

fn col_emit_model_row(d: &DiffView, out: &mut Vec<ColRow>, map: &mut [usize], row: usize) {
    match d.rows[row].kind {
        Kind::Same => col_emit_line(out, map, row, true, true),
        Kind::Changed => {
            col_emit_line(out, map, row, true, false);
            col_emit_line(out, map, row, false, false);
        }
        Kind::Removed => col_emit_line(out, map, row, true, false),
        Kind::Added => col_emit_line(out, map, row, false, false),
    }
}

/// Tramo de filas iguales: plegable si es largo (siempre en Inline, según
/// `fold_unchanged` en Unified) y no está expandido por el usuario.
fn col_emit_same_run(
    d: &DiffView,
    out: &mut Vec<ColRow>,
    map: &mut [usize],
    start: usize,
    end: usize,
    force_fold: bool,
) {
    let len = end - start;
    let ctx = d.fold_context.max(1);
    let fold =
        (force_fold || d.fold_unchanged) && len > ctx * 2 + 2 && !d.expanded_folds.contains(&start);
    if !fold {
        for k in start..end {
            col_emit_line(out, map, k, true, true);
        }
        return;
    }
    for k in start..start + ctx {
        col_emit_line(out, map, k, true, true);
    }
    let marker = out.len();
    let start_line = d.rows[start].l.or(d.rows[start].r).unwrap_or(start + 1);
    let end_line = d.rows[end - 1].l.or(d.rows[end - 1].r).unwrap_or(end);
    out.push(ColRow::Fold {
        fold_id: start,
        start_line,
        end_line,
        hidden: len.saturating_sub(ctx * 2),
    });
    map[start + ctx..end - ctx].fill(marker);
    for k in end - ctx..end {
        col_emit_line(out, map, k, true, true);
    }
}

/// Proyección de columna única y mapa fila del modelo → índice visible.
/// Unified respeta «Solo diferencias» (`items`); Inline parte de los bloques
/// de diferencias con el contexto siempre plegable.
fn build_col_rows(d: &DiffView, inline: bool) -> (Vec<ColRow>, Vec<usize>) {
    let mut out = Vec::new();
    let mut map = vec![usize::MAX; d.rows.len()];
    if inline {
        let mut prev = 0usize;
        for &(s, e) in &d.hunks {
            if s > prev {
                col_emit_same_run(d, &mut out, &mut map, prev, s, true);
            }
            for k in s..e {
                col_emit_model_row(d, &mut out, &mut map, k);
            }
            prev = e;
        }
        if prev < d.rows.len() {
            col_emit_same_run(d, &mut out, &mut map, prev, d.rows.len(), true);
        }
    } else {
        let mut i = 0usize;
        while i < d.items.len() {
            match d.items[i] {
                Item::Gap { start, end } => {
                    let marker = out.len();
                    map[start..end.min(d.rows.len())].fill(marker);
                    out.push(ColRow::Gap { start, end });
                    i += 1;
                }
                Item::Row(r) => {
                    let same = |k: usize| {
                        d.rows[k].kind == Kind::Same && d.rows[k].moved_peer_line.is_none()
                    };
                    if same(r) {
                        let start = r;
                        let mut end = r + 1;
                        let mut j = i + 1;
                        while j < d.items.len() {
                            if let Item::Row(k) = d.items[j] {
                                if k == end && same(k) {
                                    end = k + 1;
                                    j += 1;
                                    continue;
                                }
                            }
                            break;
                        }
                        col_emit_same_run(d, &mut out, &mut map, start, end, false);
                        i = j;
                    } else {
                        col_emit_model_row(d, &mut out, &mut map, r);
                        i += 1;
                    }
                }
            }
        }
    }
    (out, map)
}

/// Modo Unified / Inline: un único panel a ancho completo con doble gutter
/// `L`/`R`, líneas -/+ a altura completa y las mismas acciones de combinación.
#[allow(clippy::too_many_arguments)]
fn paint_column(
    ui: &mut Ui,
    d: &mut DiffView,
    can_l: bool,
    can_r: bool,
    font: &FontId,
    palette: &crate::ui::ThemePalette,
    row_h: f32,
    cw: f32,
    inline: bool,
) -> DiffAction {
    let mut act = DiffAction::default();
    let mut evs: Vec<Ev> = Vec::new();
    let dark = ui.visuals().dark_mode;
    let editable = d.editable_now();
    let focus_id = ui.id().with("diff_editor_focus");
    let focused = ui.memory(|m| m.has_focus(focus_id));
    let text_sel_bg = palette.accent.linear_multiply(0.35);
    let selected = palette.accent.linear_multiply(0.25);
    let text_off = 110.0_f32;
    let (col_rows, row_map) = build_col_rows(d, inline);
    let disp_idx = |row: usize| row_map.get(row).copied().unwrap_or(0);

    let bar = ui.spacing().scroll.bar_width + ui.spacing().scroll.bar_inner_margin;
    let avail = ui.available_size_before_wrap();
    let pane_w = (avail.x - bar).max(320.0);
    let wrap_w = if d.wrap {
        Some((pane_w - text_off - 12.0).max(48.0))
    } else {
        None
    };
    let need = text_off + d.max_cells_l.max(d.max_cells_r) as f32 * cw + 12.0;
    let max_off = if wrap_w.is_some() {
        0.0
    } else {
        (need - pane_w).max(0.0)
    };
    if wrap_w.is_some() {
        d.h_off = 0.0;
    } else {
        d.h_off = d.h_off.clamp(0.0, max_off);
    }
    let has_bars = max_off > 0.5;
    let bar_h = if has_bars { 16.0 } else { 0.0 };
    let content_h = (avail.y - bar_h).max(40.0);

    // Alturas por línea visible (word wrap), cacheadas como sumas acumuladas.
    let wrap_prefix: Option<Arc<Vec<f32>>> = match wrap_w {
        Some(ww) => {
            let key = ((d.edit_version << 1) | u64::from(inline), ww.to_bits());
            let cached = d
                .col_wrap_cache
                .as_ref()
                .filter(|(v, w, p)| *v == key.0 && *w == key.1 && p.len() == col_rows.len() + 1)
                .map(|(_, _, p)| Arc::clone(p));
            match cached {
                Some(p) => Some(p),
                None => {
                    let mut prefix = Vec::with_capacity(col_rows.len() + 1);
                    prefix.push(0.0f32);
                    let mut acc = 0.0f32;
                    for cr in &col_rows {
                        let h = match *cr {
                            ColRow::Line { row, left, .. } => {
                                let r = &d.rows[row];
                                let n = if left { r.l.or(r.r) } else { r.r };
                                let lines = if left { &d.lines_l } else { &d.lines_r };
                                let t = n.and_then(|n| lines.get(n - 1)).map(String::as_str);
                                let th = match t {
                                    Some(t) if !t.is_empty() => {
                                        ui.fonts(|f| {
                                            f.layout_job(wrapped_job(t, font, Color32::WHITE, ww))
                                        })
                                        .size()
                                        .y
                                    }
                                    _ => 0.0,
                                };
                                th.max(row_h - 2.0) + 2.0
                            }
                            _ => row_h,
                        };
                        acc += h;
                        prefix.push(acc);
                    }
                    let p = Arc::new(prefix);
                    d.col_wrap_cache = Some((key.0, key.1, Arc::clone(&p)));
                    Some(p)
                }
            }
        }
        None => None,
    };
    let offset_at = |idx: usize| -> f32 {
        match &wrap_prefix {
            Some(p) => p[idx.min(p.len().saturating_sub(1))],
            None => idx as f32 * row_h,
        }
    };
    let nav_scroll = d.scroll_to.take();
    let caret_scroll = d.caret_scroll.take();
    let scroll_off = nav_scroll
        .map(|row| offset_at(disp_idx(row).saturating_sub(2)))
        .or_else(|| caret_scroll.map(|row| offset_at(disp_idx(row).saturating_sub(1))));

    // Botones de fusión: en la primera línea visible de cada bloque.
    let hunk_buttons: Vec<(usize, usize)> = d
        .hunks
        .iter()
        .enumerate()
        .map(|(h, &(s, _))| (disp_idx(s), h))
        .collect();
    let cur_hunk = d.current_hunk().map(|h| d.hunks[h]);
    let (mut seen_first, mut seen_len) = (d.view_first, d.view_len);
    let mut fold_actions: Vec<usize> = Vec::new();
    let mut jump_to: Option<usize> = None;
    #[cfg(test)]
    let mut dbg_buttons: Vec<(egui::Rect, usize, bool)> = Vec::new();
    {
        let dv: &DiffView = &*d;
        let down = ui.input(|i| i.pointer.primary_down());
        ui.allocate_ui_with_layout(
            vec2(avail.x, content_h),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_min_size(vec2(avail.x, content_h));
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.spacing_mut().scroll.floating = false;
                let mut area = egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .drag_to_scroll(false);
                if let Some(off) = scroll_off {
                    area = area.vertical_scroll_offset(off);
                }
                area.show_rows(ui, row_h, col_rows.len(), |ui, range| {
                    ui.set_min_width(pane_w);
                    let x_off = if wrap_w.is_some() { 0.0 } else { dv.h_off };
                    let mut prev_moved = false;
                    let mut first_seen: Option<usize> = None;
                    let mut seen = 0usize;
                    for vi in range {
                        let mut over_pointer_button = false;
                        let h = match &wrap_prefix {
                            Some(p) if vi + 1 < p.len() => (p[vi + 1] - p[vi]).max(1.0),
                            _ => row_h,
                        };
                        let (row, left, context) = match col_rows[vi] {
                            ColRow::Fold {
                                fold_id,
                                start_line,
                                end_line,
                                hidden,
                            } => {
                                let (rect, _) =
                                    ui.allocate_exact_size(vec2(pane_w, h), Sense::hover());
                                let (expand, show_all) = paint_fold_marker(
                                    ui,
                                    rect,
                                    hidden,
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
                                prev_moved = false;
                                continue;
                            }
                            ColRow::Gap { start, end } => {
                                let (rect, resp) =
                                    ui.allocate_exact_size(vec2(pane_w, h), Sense::click());
                                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                                let p = ui.painter();
                                p.rect_filled(rect, 0.0, palette.bg_chrome);
                                p.text(
                                    rect.center(),
                                    Align2::CENTER_CENTER,
                                    crate::trf!(
                                        "⋯ {} líneas ocultas (clic para mostrar) ⋯",
                                        _0 = end - start
                                    ),
                                    FontId::proportional(11.5),
                                    palette.text_muted,
                                );
                                if resp.clicked() {
                                    evs.push(Ev::Expand(start, end));
                                }
                                prev_moved = false;
                                continue;
                            }
                            ColRow::Line { row, left, context } => (row, left, context),
                        };
                        seen += 1;
                        first_seen.get_or_insert(row);
                        let r = &dv.rows[row];
                        let moved = r.moved_peer_line.is_some();
                        let first_moved = moved && !prev_moved;
                        prev_moved = moved;
                        let sense = if editable {
                            Sense::click_and_drag()
                        } else {
                            Sense::hover()
                        };
                        let (rect, resp) = ui.allocate_exact_size(vec2(pane_w, h), sense);
                        let p = ui.painter().clone();
                        let lno = r.l;
                        let rno = r.r;
                        let ltxt = lno.and_then(|n| dv.lines_l.get(n - 1)).map(String::as_str);
                        let rtxt = rno.and_then(|n| dv.lines_r.get(n - 1)).map(String::as_str);
                        // Texto y numeración de esta línea.
                        let (line_no, text) = if left {
                            (lno.or(rno), ltxt.or(rtxt))
                        } else {
                            (rno, rtxt)
                        };
                        let side_left = left || context;
                        let bg = if moved {
                            palette.diff_moved_bg
                        } else if context {
                            Color32::TRANSPARENT
                        } else if left {
                            palette.diff_del_bg
                        } else {
                            palette.diff_add_bg
                        };
                        p.rect_filled(rect, 0.0, bg);
                        let gutter = Rect::from_min_size(rect.min, vec2(106.0, h));
                        p.rect_filled(gutter, 0.0, palette.bg_chrome);
                        let txt_x = rect.left() + text_off;
                        if !moved && !context {
                            let col = if left {
                                palette.diff_del_fg
                            } else {
                                palette.diff_add_fg
                            };
                            p.rect_filled(
                                Rect::from_min_size(pos2(txt_x, rect.top()), vec2(2.5, h)),
                                0.0,
                                col,
                            );
                        }
                        if moved {
                            p.rect_filled(
                                Rect::from_min_size(
                                    pos2(rect.left() + 106.0, rect.top()),
                                    vec2(2.0, h),
                                ),
                                0.0,
                                palette.diff_moved_stroke,
                            );
                        }
                        let num = |x: f32, n: Option<usize>| {
                            if let Some(v) = n {
                                p.text(
                                    pos2(x, rect.top() + 2.0),
                                    Align2::RIGHT_TOP,
                                    v.to_string(),
                                    font.clone(),
                                    palette.text_muted,
                                );
                            }
                        };
                        if context {
                            num(rect.left() + 40.0, lno);
                            num(rect.left() + 84.0, rno);
                        } else if left {
                            num(rect.left() + 40.0, lno);
                        } else {
                            num(rect.left() + 84.0, rno);
                        }
                        let (sch, scol) = if moved {
                            ('⇄', palette.diff_moved_stroke)
                        } else if context {
                            (' ', palette.text_muted)
                        } else if left {
                            ('-', palette.diff_del_fg)
                        } else {
                            ('+', palette.diff_add_fg)
                        };
                        p.text(
                            pos2(rect.left() + 96.0, rect.top() + 2.0),
                            Align2::CENTER_TOP,
                            sch.to_string(),
                            FontId::proportional(11.0),
                            scol,
                        );
                        // Resaltado intralínea del par modificado (multi-segmento).
                        let (words, wrap_diff) = if r.kind == Kind::Changed && !context {
                            match (ltxt, rtxt) {
                                (Some(lt), Some(rt)) => {
                                    let (sl, sr) = dv.intra_spans(lt, rt);
                                    let (sp, col) = if left {
                                        (sl, palette.diff_del_word)
                                    } else {
                                        (sr, palette.diff_add_word)
                                    };
                                    let t = if left { lt } else { rt };
                                    if wrap_w.is_none() {
                                        (span_rects(t, &sp, cw, col), None)
                                    } else {
                                        (Vec::new(), Some((sp, col)))
                                    }
                                }
                                _ => (Vec::new(), None),
                            }
                        } else {
                            (Vec::new(), None)
                        };
                        let spans = if dv.highlight {
                            let n = if side_left { lno } else { rno };
                            let sp = if side_left { &dv.spans_l } else { &dv.spans_r };
                            n.and_then(|n| sp.get(n - 1)).and_then(|o| o.as_ref())
                        } else {
                            None
                        };
                        let applied = if side_left {
                            lno.is_some_and(|n| dv.applied_l.contains(&(n - 1)))
                        } else {
                            rno.is_some_and(|n| dv.applied_r.contains(&(n - 1)))
                        };
                        let text_rect =
                            Rect::from_min_max(pos2(txt_x, rect.top()), rect.right_bottom());
                        // Selección de texto del lado activo.
                        if dv.caret.left == side_left {
                            if let (Some((l1, c1, l2, c2)), Some(n), Some(t)) =
                                (dv.selection_bounds(), line_no, text)
                            {
                                let l0 = n - 1;
                                if l0 >= l1 && l0 <= l2 {
                                    let len = t.chars().count();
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
                                            p.layout_job(wrapped_job(t, font, Color32::WHITE, ww));
                                        let ea = expanded_col(t, a);
                                        let eb = expanded_col(t, b);
                                        let pc = p.with_clip_rect(text_rect);
                                        for sr in wrapped_selection_rects(&galley, ea, eb) {
                                            pc.rect_filled(
                                                sr.translate(vec2(txt_x, rect.top() + 2.0)),
                                                0.0,
                                                text_sel_bg,
                                            );
                                        }
                                    } else {
                                        let x0 = txt_x + col_to_x(t, a, cw) - x_off;
                                        let x1 = txt_x + col_to_x(t, b, cw) - x_off;
                                        p.with_clip_rect(text_rect).rect_filled(
                                            Rect::from_min_max(
                                                pos2(x0, rect.top() + 1.0),
                                                pos2(x1.max(x0 + 2.0), rect.bottom() - 1.0),
                                            ),
                                            0.0,
                                            text_sel_bg,
                                        );
                                    }
                                }
                            }
                        }
                        paint_line(
                            &p,
                            text_rect,
                            Color32::TRANSPARENT,
                            palette.bg_base,
                            bg,
                            line_no.zip(text),
                            false,
                            applied,
                            spans,
                            dark,
                            palette.text_primary,
                            palette.text_muted,
                            font,
                            0.0,
                            wrap_w,
                            x_off,
                            None,
                            &words,
                            wrap_diff.as_ref().map(|(s, c)| (s.as_slice(), *c)),
                            dv.show_whitespace,
                            palette.whitespace_glyph,
                            cw,
                        );
                        // Cursor de texto del lado activo.
                        if focused && editable && dv.caret.left == side_left {
                            if let (Some(n), Some(t)) = (line_no, text) {
                                if n - 1 == dv.caret.line {
                                    let pc = p.with_clip_rect(text_rect);
                                    if let Some(ww) = wrap_w {
                                        let galley =
                                            pc.layout_job(wrapped_job(t, font, Color32::WHITE, ww));
                                        let ec = expanded_col(t, dv.caret.col);
                                        let cur = galley.from_ccursor(egui::text::CCursor::new(ec));
                                        let cr = galley.pos_from_cursor(&cur);
                                        let x = txt_x + cr.left();
                                        let y0 = rect.top() + 2.0 + cr.top();
                                        let y1 = y0 + cr.height().max(4.0);
                                        pc.line_segment(
                                            [pos2(x, y0), pos2(x, y1)],
                                            Stroke::new(1.6_f32, palette.text_primary),
                                        );
                                    } else {
                                        let x = txt_x + col_to_x(t, dv.caret.col, cw) - x_off;
                                        pc.line_segment(
                                            [
                                                pos2(x, rect.top() + 2.0),
                                                pos2(x, rect.bottom() - 2.0),
                                            ],
                                            Stroke::new(1.6_f32, palette.text_primary),
                                        );
                                    }
                                }
                            }
                        }
                        // Búsqueda, salto a línea y diferencia actual.
                        let found = |s: &Search| -> (bool, bool) {
                            if !s.open || s.query.is_empty() {
                                return (false, false);
                            }
                            let hit = s.matches.binary_search(&row).is_ok();
                            let cur = s
                                .cur
                                .and_then(|c| s.matches.get(c))
                                .is_some_and(|&x| x == row);
                            (hit, cur)
                        };
                        let search = if side_left {
                            &dv.search_l
                        } else {
                            &dv.search_r
                        };
                        let (hit, cur) = found(search);
                        if hit {
                            let a = if cur { 150 } else { 70 };
                            p.rect_filled(
                                rect,
                                0.0,
                                Color32::from_rgba_unmultiplied(255, 205, 0, a),
                            );
                            if cur {
                                p.rect_stroke(
                                    rect,
                                    0.0,
                                    Stroke::new(1.5_f32, Color32::from_rgb(255, 190, 0)),
                                );
                            }
                        }
                        if let Some((sl, mrow)) = dv.goto_mark {
                            if mrow == row && sl == side_left {
                                p.rect_stroke(rect, 0.0, Stroke::new(2.0_f32, palette.accent));
                            }
                        }
                        if let Some((s, e)) = cur_hunk {
                            if row >= s && row < e {
                                p.rect_filled(
                                    Rect::from_min_size(rect.min, vec2(2.0, h)),
                                    0.0,
                                    palette.accent,
                                );
                            }
                        }
                        if dv.row_sel && dv.sel.contains(&row) && !dv.has_text_selection() {
                            p.rect_filled(rect, 0.0, selected);
                        }
                        // Insignia de bloque movido (con referencia cruzada).
                        if first_moved {
                            if let Some(peer) = r.moved_peer_line {
                                let approx = if r.moved_fuzzy { "≈ " } else { "" };
                                let label = if r.l.is_some() && r.r.is_none() {
                                    crate::trf!("{approx}[Moved to L{peer} ↘]", approx = approx, peer = peer)
                                } else if r.r.is_some() && r.l.is_none() {
                                    crate::trf!("{approx}[Moved from L{peer} ↖]", approx = approx, peer = peer)
                                } else {
                                    crate::trf!("{approx}[Moved L{peer} ⇄]", approx = approx, peer = peer)
                                };
                                let br = Rect::from_min_size(
                                    pos2(rect.right() - 152.0, rect.top() + 2.0),
                                    vec2(114.0, (h - 4.0).max(12.0)),
                                );
                                let bresp = ui
                                    .interact(br, ui.id().with(("col_moved", vi)), Sense::click())
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                if bresp.hovered() {
                                    over_pointer_button = true;
                                }
                                p.rect(
                                    br,
                                    egui::Rounding::same(3.0),
                                    palette.diff_moved_bg,
                                    Stroke::new(1.0_f32, palette.diff_moved_stroke),
                                );
                                p.text(
                                    br.center(),
                                    Align2::CENTER_CENTER,
                                    label,
                                    FontId::proportional(9.5),
                                    palette.diff_moved_stroke,
                                );
                                if bresp.clicked() {
                                    jump_to = Some(
                                        moved_peer_row(dv, row, peer)
                                            .unwrap_or(peer.saturating_sub(1)),
                                    );
                                }
                            }
                        }
                        // Flechas de fusión del bloque (en su primera línea visible).
                        if editable {
                            if let Some(&(_, hidx)) =
                                hunk_buttons.iter().find(|&&(idx, _)| idx == vi)
                            {
                                let cy = rect.center().y;
                                let btns = [
                                    (
                                        Rect::from_center_size(
                                            pos2(rect.right() - 26.0, cy),
                                            vec2(12.0, 18.0),
                                        ),
                                        false,
                                        Icon::ArrowL,
                                        can_l,
                                        crate::i18n::tr("Pasar este bloque a la izquierda"),
                                    ),
                                    (
                                        Rect::from_center_size(
                                            pos2(rect.right() - 10.0, cy),
                                            vec2(12.0, 18.0),
                                        ),
                                        true,
                                        Icon::ArrowR,
                                        can_r,
                                        crate::i18n::tr("Pasar este bloque a la derecha"),
                                    ),
                                ];
                                for (br, to_right, glyph, enabled, tip) in btns {
                                    #[cfg(test)]
                                    dbg_buttons.push((br, hidx, to_right));
                                    let sense = if enabled {
                                        Sense::click()
                                    } else {
                                        Sense::hover()
                                    };
                                    let bresp = ui.interact(
                                        br,
                                        ui.id().with(("col_merge", hidx, to_right)),
                                        sense,
                                    );
                                    let hot = enabled && bresp.hovered();
                                    p.rect(
                                        br,
                                        egui::Rounding::same(3.0),
                                        if hot {
                                            palette.accent
                                        } else {
                                            palette.bg_elevated
                                        },
                                        Stroke::new(1.0_f32, palette.border_subtle),
                                    );
                                    paint_icon(
                                        &p,
                                        Rect::from_center_size(br.center(), vec2(9.0, 9.0)),
                                        glyph,
                                        if hot {
                                            palette.accent_text
                                        } else {
                                            palette.text_primary
                                        },
                                    );
                                    if enabled {
                                        let bresp = bresp
                                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                                            .on_hover_text(tip);
                                        if bresp.hovered() {
                                            over_pointer_button = true;
                                        }
                                        if bresp.clicked() {
                                            act.hunk = Some((hidx, to_right));
                                        }
                                    }
                                }
                            }
                        }
                        if !editable {
                            continue;
                        }
                        // Interacción: cursor de texto, selección de filas y arrastre.
                        let ptr = ui.input(|i| i.pointer.interact_pos());
                        let press = ui.input(|i| i.pointer.press_origin()).or(ptr);
                        if ptr.is_some_and(|pp| rect.contains(pp) && pp.x >= txt_x)
                            && !over_pointer_button
                        {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                        }
                        let (shift, cmd) =
                            ui.input(|inp| (inp.modifiers.shift, inp.modifiers.command));
                        let in_gutter = press.is_some_and(|pp| pp.x < txt_x);
                        let map_caret = |pos: Option<egui::Pos2>| -> Option<(bool, usize, usize)> {
                            let pos = pos?;
                            if pos.x < txt_x {
                                return None;
                            }
                            let (n, t) = line_no.zip(text)?;
                            let col = if let Some(ww) = wrap_w {
                                let galley = ui.fonts(|f| {
                                    f.layout_job(wrapped_job(t, font, Color32::WHITE, ww))
                                });
                                let local = vec2(pos.x - txt_x, pos.y - (rect.top() + 2.0));
                                let cur = galley.cursor_from_pos(local);
                                original_col(t, cur.ccursor.index)
                            } else {
                                x_to_col(t, pos.x - txt_x + x_off, cw)
                            };
                            Some((side_left, n - 1, col))
                        };
                        let caret_at = map_caret(press);
                        let hover_caret_at = map_caret(ptr);
                        if resp.drag_started() {
                            if let (Some((sl, line, col)), false, false) =
                                (caret_at, cmd, in_gutter)
                            {
                                evs.push(Ev::CaretStart(sl, line, col));
                                ui.memory_mut(|m| m.request_focus(focus_id));
                            } else {
                                evs.push(Ev::DragStart(row, side_left));
                            }
                        } else if resp.clicked() {
                            if cmd || in_gutter {
                                evs.push(Ev::Click(row, shift, cmd, side_left));
                            } else if let Some((sl, line, col)) = caret_at {
                                evs.push(Ev::CaretClick(sl, line, col, shift));
                                ui.memory_mut(|m| m.request_focus(focus_id));
                            } else {
                                evs.push(Ev::Click(row, shift, false, side_left));
                            }
                        }
                        if resp.double_clicked() {
                            if !in_gutter && !cmd {
                                if let Some((sl, line, col)) = caret_at {
                                    let t = text.unwrap_or("");
                                    let (a, b) = word_bounds(t, col);
                                    evs.push(Ev::CaretClick(sl, line, a, false));
                                    evs.push(Ev::CaretClick(sl, line, b, true));
                                    ui.memory_mut(|m| m.request_focus(focus_id));
                                }
                            } else {
                                evs.push(Ev::Double(row));
                            }
                        }
                        if resp.secondary_clicked() {
                            evs.push(Ev::Right(row));
                        }
                        if dv.dragging && down && ui.rect_contains_pointer(rect) {
                            if dv.text_drag {
                                if let Some((sl, line, col)) = hover_caret_at {
                                    evs.push(Ev::CaretMove(sl, line, col));
                                }
                            } else {
                                evs.push(Ev::Over(row));
                            }
                        }
                        resp.context_menu(|ui| {
                            let has = dv.selection_has_changes();
                            if ui
                                .add_enabled(
                                    has && can_r,
                                    egui::Button::new(crate::i18n::tr("Pasar selección a la derecha")),
                                )
                                .clicked()
                            {
                                act.apply_sel = Some(true);
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(
                                    has && can_l,
                                    egui::Button::new(crate::i18n::tr("Pasar selección a la izquierda")),
                                )
                                .clicked()
                            {
                                act.apply_sel = Some(false);
                                ui.close_menu();
                            }
                        });
                    }
                    seen_first = first_seen.unwrap_or(0);
                    seen_len = seen;
                });
                if dv.dragging && !down {
                    evs.push(Ev::EndDrag);
                }
            },
        );
    }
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
    if has_bars {
        let (bar_rect, _) = ui.allocate_exact_size(vec2(avail.x, bar_h), Sense::hover());
        paint_hbar(
            ui,
            bar_rect,
            &mut d.h_off,
            max_off,
            ui.id().with("col_hbar"),
        );
    }
    d.view_first = seen_first;
    d.view_len = seen_len;
    apply_events(d, evs);
    act
}
