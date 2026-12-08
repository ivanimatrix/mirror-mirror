use super::{DiffView, Ev};

pub(super) fn apply_events(d: &mut DiffView, evs: Vec<Ev>) {
    // Aplica los eventos de selección ya fuera del cierre de dibujo.
    for ev in evs {
        match ev {
            Ev::Click(i, shift, cmd, on_left) => {
                d.text_drag = false;
                d.row_sel = true;
                d.clear_text_selection();
                d.focus_left = on_left;
                d.goto_mark = None;
                if shift {
                    if let Some(a) = d.anchor {
                        if !cmd {
                            d.sel.clear();
                        }
                        for k in a.min(i)..=a.max(i) {
                            d.sel.insert(k);
                        }
                    } else {
                        d.sel.clear();
                        d.sel.insert(i);
                        d.anchor = Some(i);
                    }
                } else if cmd {
                    if !d.sel.remove(&i) {
                        d.sel.insert(i);
                    }
                    d.anchor = Some(i);
                } else {
                    d.sel.clear();
                    d.sel.insert(i);
                    d.anchor = Some(i);
                }
            }
            Ev::DragStart(i, on_left) => {
                d.clear_text_selection();
                d.row_sel = true;
                d.focus_left = on_left;
                d.goto_mark = None;
                d.sel.clear();
                d.sel.insert(i);
                d.anchor = Some(i);
                d.dragging = true;
                d.text_drag = false;
            }
            Ev::CaretClick(left_side, line, col, shift) => {
                d.goto_mark = None;
                d.set_caret(left_side, line, col, shift);
                d.text_drag = false;
                d.row_sel = false;
                if let Some(i) = d.row_for_line(left_side, line) {
                    if shift {
                        if let Some(a) = d.anchor {
                            d.sel.clear();
                            for k in a.min(i)..=a.max(i) {
                                d.sel.insert(k);
                            }
                        } else {
                            d.sel.clear();
                            d.sel.insert(i);
                            d.anchor = Some(i);
                        }
                    } else {
                        d.sel.clear();
                        d.sel.insert(i);
                        d.anchor = Some(i);
                    }
                }
            }
            Ev::CaretStart(left_side, line, col) => {
                d.goto_mark = None;
                d.row_sel = false;
                d.set_caret(left_side, line, col, false);
                d.sel.clear();
                if let Some(i) = d.row_for_line(left_side, line) {
                    d.sel.insert(i);
                    d.anchor = Some(i);
                }
                d.dragging = true;
                d.text_drag = true;
            }
            Ev::CaretMove(left_side, line, col) => {
                if d.caret.left != left_side {
                    continue;
                }
                d.set_caret(left_side, line, col, true);
                if let Some(i) = d.row_for_line(left_side, line) {
                    if let Some(a) = d.anchor {
                        d.sel.clear();
                        for k in a.min(i)..=a.max(i) {
                            d.sel.insert(k);
                        }
                    }
                }
            }
            Ev::Over(i) => {
                if let Some(a) = d.anchor {
                    d.sel.clear();
                    for k in a.min(i)..=a.max(i) {
                        d.sel.insert(k);
                    }
                }
            }
            Ev::Double(i) => {
                d.clear_text_selection();
                d.row_sel = true;
                if let Some(&(s, e)) = d.hunks.iter().find(|h| i >= h.0 && i < h.1) {
                    d.sel.clear();
                    for k in s..e {
                        d.sel.insert(k);
                    }
                    d.anchor = Some(s);
                }
            }
            Ev::Right(i) => {
                d.clear_text_selection();
                d.row_sel = true;
                if !d.sel.contains(&i) {
                    d.sel.clear();
                    d.sel.insert(i);
                    d.anchor = Some(i);
                }
            }
            Ev::EndDrag => {
                d.dragging = false;
                d.text_drag = false;
            }
            Ev::Expand(s, e) => {
                d.expanded.push((s, e));
                d.rebuild_view();
            }
        }
    }
}
