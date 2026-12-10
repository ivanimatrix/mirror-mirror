use super::{char_to_byte, slice_chars, DiffView};
use eframe::egui::{self, Ui};

impl DiffView {
    // ───────────── Edición dentro de la vista alineada ─────────────

    fn line_len(&self, left: bool, line: usize) -> usize {
        let lines = if left { &self.lines_l } else { &self.lines_r };
        lines.get(line).map_or(0, |s| s.chars().count())
    }

    /// Ajusta el cursor y el ancla a líneas y columnas existentes.
    pub fn clamp_caret(&mut self) {
        let left = self.caret.left;
        let n = if left {
            self.lines_l.len()
        } else {
            self.lines_r.len()
        };
        let n = n.max(1);
        let clamp = |line: usize, col: usize, s: &Self| {
            let line = line.min(n - 1);
            (line, col.min(s.line_len(left, line)))
        };
        let (line, col) = clamp(self.caret.line, self.caret.col, self);
        let (al, ac) = clamp(self.caret.anchor_line, self.caret.anchor_col, self);
        self.caret.line = line;
        self.caret.col = col;
        self.caret.anchor_line = al;
        self.caret.anchor_col = ac;
    }

    pub(super) fn selection_bounds(&self) -> Option<(usize, usize, usize, usize)> {
        let (l1, c1, l2, c2) = (
            self.caret.anchor_line,
            self.caret.anchor_col,
            self.caret.line,
            self.caret.col,
        );
        if l1 == l2 && c1 == c2 {
            None
        } else if (l1, c1) < (l2, c2) {
            Some((l1, c1, l2, c2))
        } else {
            Some((l2, c2, l1, c1))
        }
    }

    /// ¿Hay una selección de texto (no solo una fila elegida)?
    pub fn has_text_selection(&self) -> bool {
        self.selection_bounds().is_some()
    }

    pub(super) fn clear_text_selection(&mut self) {
        self.caret.anchor_line = self.caret.line;
        self.caret.anchor_col = self.caret.col;
    }

    /// Texto seleccionado del lado del cursor.
    pub fn selected_text(&self) -> Option<String> {
        let (l1, c1, l2, c2) = self.selection_bounds()?;
        let lines = if self.caret.left {
            &self.lines_l
        } else {
            &self.lines_r
        };
        let get = |i: usize| lines.get(i).map(String::as_str).unwrap_or("");
        if l1 == l2 {
            return Some(slice_chars(get(l1), c1, c2));
        }
        let mut out = slice_chars(get(l1), c1, usize::MAX);
        for i in l1 + 1..l2 {
            out.push('\n');
            out.push_str(get(i));
        }
        out.push('\n');
        out.push_str(&slice_chars(get(l2), 0, c2));
        Some(out)
    }

    /// Borra el texto seleccionado (si hay) y deja el cursor al principio.
    fn delete_selection_raw(&mut self) -> Option<bool> {
        let (l1, c1, l2, c2) = self.selection_bounds()?;
        let left = self.caret.left;
        let structural = l1 != l2;
        {
            let lines = if left {
                &mut self.lines_l
            } else {
                &mut self.lines_r
            };
            if l1 == l2 {
                let s = lines.get(l1)?.clone();
                lines[l1] = format!(
                    "{}{}",
                    slice_chars(&s, 0, c1),
                    slice_chars(&s, c2, usize::MAX)
                );
            } else {
                let first = lines.get(l1)?.clone();
                let last = lines.get(l2)?.clone();
                lines[l1] = format!(
                    "{}{}",
                    slice_chars(&first, 0, c1),
                    slice_chars(&last, c2, usize::MAX)
                );
                if l2 < lines.len() {
                    lines.drain(l1 + 1..=l2);
                }
            }
        }
        self.caret.line = l1;
        self.caret.col = c1;
        self.caret.anchor_line = l1;
        self.caret.anchor_col = c1;
        Some(structural)
    }

    fn push_edit_history(&mut self, left: bool, now: f64) {
        let line = self.caret.line;
        let burst = now - self.typing_time < 0.7
            && self.typing_side == left
            && self.typing_line == line
            && self.selection_bounds().is_none();
        if !burst {
            self.push_history();
        }
        self.typing_time = now;
        self.typing_side = left;
        self.typing_line = line;
    }

    fn rebuild_side(&mut self, left: bool) {
        if left {
            Self::write_text_of(&self.lines_l, self.trail_l, &mut self.buf_l);
            self.lines_stale_l = false;
            self.applied_l.clear();
        } else {
            Self::write_text_of(&self.lines_r, self.trail_r, &mut self.buf_r);
            self.lines_stale_r = false;
            self.applied_r.clear();
        }
    }

    /// Cierra una edición: actualiza buffer, estado de cambios y diferencias.
    fn after_edit(&mut self, left: bool, structural: bool, now: f64) {
        self.clamp_caret();
        self.rebuild_side(left);
        self.refresh_dirty();
        self.last_edit = Some(now);
        self.edit_version = self.edit_version.wrapping_add(1);
        if structural {
            self.recompute();
        } else {
            let line = self.caret.line;
            let spans = if left {
                &mut self.spans_l
            } else {
                &mut self.spans_r
            };
            if let Some(sp) = spans.get_mut(line) {
                *sp = None;
            }
        }
        self.clamp_caret();
        // La selección de filas pasa a ser la línea donde quedó el cursor.
        self.row_sel = false;
        self.sel.clear();
        if let Some(row) = self.row_for_line(self.caret.left, self.caret.line) {
            self.sel.insert(row);
            self.anchor = Some(row);
            self.reveal_row(row);
        } else {
            self.anchor = None;
        }
        self.ensure_caret_visible();
    }

    /// Inserta texto en el cursor, reemplazando la selección si la hay.
    pub fn insert_text(&mut self, text: &str, now: f64) {
        if !self.editable_now() {
            return;
        }
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        if text.is_empty() {
            return;
        }
        self.clamp_caret();
        let left = self.caret.left;
        let mut structural = self
            .selection_bounds()
            .is_some_and(|(l1, _, l2, _)| l1 != l2);
        if self.selection_bounds().is_some() {
            self.push_edit_history(left, now);
            self.delete_selection_raw();
        } else {
            self.push_edit_history(left, now);
        }
        let line = self.caret.line;
        let col = self.caret.col;
        let parts: Vec<&str> = text.split('\n').collect();
        {
            let lines = if left {
                &mut self.lines_l
            } else {
                &mut self.lines_r
            };
            if lines.is_empty() {
                lines.push(String::new());
            }
            let line = line.min(lines.len() - 1);
            let cur = lines[line].clone();
            let pre = slice_chars(&cur, 0, col);
            let suf = slice_chars(&cur, col, usize::MAX);
            if parts.len() == 1 {
                lines[line] = format!("{pre}{}{suf}", parts[0]);
                self.caret.col = col + parts[0].chars().count();
                self.caret.line = line;
            } else {
                structural = true;
                let mut new_lines = Vec::with_capacity(parts.len());
                new_lines.push(format!("{pre}{}", parts[0]));
                for mid in &parts[1..parts.len() - 1] {
                    new_lines.push((*mid).to_string());
                }
                let last = parts[parts.len() - 1];
                new_lines.push(format!("{last}{suf}"));
                lines.splice(line..=line, new_lines);
                self.caret.line = line + parts.len() - 1;
                self.caret.col = last.chars().count();
            }
        }
        self.caret.anchor_line = self.caret.line;
        self.caret.anchor_col = self.caret.col;
        self.after_edit(left, structural, now);
    }

    /// Borra hacia atrás; al principio de una línea une con la anterior.
    pub fn backspace(&mut self, now: f64) {
        if !self.editable_now() {
            return;
        }
        self.clamp_caret();
        let left = self.caret.left;
        if let Some((l1, _, l2, _)) = self.selection_bounds() {
            self.push_edit_history(left, now);
            self.delete_selection_raw();
            self.after_edit(left, l1 != l2, now);
            return;
        }
        let line = self.caret.line;
        let col = self.caret.col;
        if col > 0 {
            self.push_edit_history(left, now);
            {
                let lines = if left {
                    &mut self.lines_l
                } else {
                    &mut self.lines_r
                };
                if let Some(s) = lines.get_mut(line) {
                    let a = char_to_byte(s, col - 1);
                    let b = char_to_byte(s, col);
                    s.replace_range(a..b, "");
                }
            }
            self.caret.col -= 1;
        } else if line > 0 {
            self.push_edit_history(left, now);
            {
                let lines = if left {
                    &mut self.lines_l
                } else {
                    &mut self.lines_r
                };
                if line < lines.len() {
                    let cur = lines.remove(line);
                    let prev_len = lines[line - 1].chars().count();
                    lines[line - 1].push_str(&cur);
                    self.caret.line = line - 1;
                    self.caret.col = prev_len;
                }
            }
            self.after_edit(left, true, now);
            return;
        } else {
            return;
        }
        self.caret.anchor_line = self.caret.line;
        self.caret.anchor_col = self.caret.col;
        self.after_edit(left, false, now);
    }

    /// Borra hacia delante; al final de una línea une con la siguiente.
    pub fn delete_forward(&mut self, now: f64) {
        if !self.editable_now() {
            return;
        }
        self.clamp_caret();
        let left = self.caret.left;
        if let Some((l1, _, l2, _)) = self.selection_bounds() {
            self.push_edit_history(left, now);
            self.delete_selection_raw();
            self.after_edit(left, l1 != l2, now);
            return;
        }
        let line = self.caret.line;
        let col = self.caret.col;
        let len = self.line_len(left, line);
        if col < len {
            self.push_edit_history(left, now);
            {
                let lines = if left {
                    &mut self.lines_l
                } else {
                    &mut self.lines_r
                };
                if let Some(s) = lines.get_mut(line) {
                    let a = char_to_byte(s, col);
                    let b = char_to_byte(s, col + 1);
                    s.replace_range(a..b, "");
                }
            }
        } else {
            let count = if left {
                self.lines_l.len()
            } else {
                self.lines_r.len()
            };
            if line + 1 >= count {
                return;
            }
            self.push_edit_history(left, now);
            {
                let lines = if left {
                    &mut self.lines_l
                } else {
                    &mut self.lines_r
                };
                let next = lines.remove(line + 1);
                lines[line].push_str(&next);
            }
            self.after_edit(left, true, now);
            return;
        }
        self.after_edit(left, false, now);
    }

    /// Coloca el cursor; `extend` mantiene el ancla para ampliar la selección.
    pub fn set_caret(&mut self, left: bool, line: usize, col: usize, extend: bool) {
        if !self.editable_now() {
            return;
        }
        // No se puede ampliar una selección cambiando de archivo.
        let extend = extend && self.caret.left == left;
        self.caret.left = left;
        self.focus_left = left;
        let n = if left {
            self.lines_l.len()
        } else {
            self.lines_r.len()
        };
        let line = line.min(n.saturating_sub(1));
        let col = col.min(self.line_len(left, line));
        self.caret.line = line;
        self.caret.col = col;
        if !extend {
            self.caret.anchor_line = line;
            self.caret.anchor_col = col;
        }
        self.caret.preferred_col = None;
        if let Some(row) = self.row_for_line(left, line) {
            self.reveal_row(row);
        }
        self.ensure_caret_visible();
    }

    pub fn select_all(&mut self) {
        let left = self.caret.left;
        let n = if left {
            self.lines_l.len()
        } else {
            self.lines_r.len()
        };
        let last = n.saturating_sub(1);
        self.caret.left = left;
        self.caret.anchor_line = 0;
        self.caret.anchor_col = 0;
        self.caret.line = last;
        self.caret.col = self.line_len(left, last);
        self.focus_left = left;
    }

    fn set_caret_pos(&mut self, line: usize, col: usize, extend: bool) {
        let left = self.caret.left;
        self.caret.line = line;
        self.caret.col = col;
        if !extend {
            self.caret.anchor_line = line;
            self.caret.anchor_col = col;
        }
        self.clamp_caret();
        let _ = left;
        if let Some(row) = self.row_for_line(left, line) {
            self.reveal_row(row);
        }
        self.ensure_caret_visible();
    }

    fn collapse_to(&mut self, start: bool) {
        if let Some((l1, c1, l2, c2)) = self.selection_bounds() {
            let (l, c) = if start { (l1, c1) } else { (l2, c2) };
            self.caret.line = l;
            self.caret.col = c;
            self.caret.anchor_line = l;
            self.caret.anchor_col = c;
        }
    }

    fn move_h(&mut self, delta: isize, extend: bool) {
        if !extend && self.selection_bounds().is_some() {
            self.collapse_to(delta > 0);
            return;
        }
        let line = self.caret.line;
        let col = self.caret.col;
        let len = self.line_len(self.caret.left, line);
        if delta < 0 {
            if col > 0 {
                self.set_caret_pos(line, col - 1, extend);
            } else if line > 0 {
                let prev = line - 1;
                let col = self.line_len(self.caret.left, prev);
                self.set_caret_pos(prev, col, extend);
            }
        } else if col < len {
            self.set_caret_pos(line, col + 1, extend);
        } else {
            let count = if self.caret.left {
                self.lines_l.len()
            } else {
                self.lines_r.len()
            };
            if line + 1 < count {
                self.set_caret_pos(line + 1, 0, extend);
            }
        }
        self.caret.preferred_col = None;
    }

    fn move_v(&mut self, delta: isize, extend: bool) {
        if !extend && self.selection_bounds().is_some() {
            self.collapse_to(delta > 0);
        }
        let left = self.caret.left;
        let n = if left {
            self.lines_l.len()
        } else {
            self.lines_r.len()
        };
        if n == 0 {
            return;
        }
        let preferred = self.caret.preferred_col.unwrap_or(self.caret.col);
        let line = if delta < 0 {
            self.caret.line.saturating_sub((-delta) as usize)
        } else {
            (self.caret.line + delta as usize).min(n - 1)
        };
        let col = preferred.min(self.line_len(left, line));
        self.set_caret_pos(line, col, extend);
        self.caret.preferred_col = Some(preferred);
    }

    fn doc_edge(&mut self, start: bool, extend: bool) {
        let left = self.caret.left;
        let n = if left {
            self.lines_l.len()
        } else {
            self.lines_r.len()
        };
        let line = if start { 0 } else { n.saturating_sub(1) };
        let col = if start { 0 } else { self.line_len(left, line) };
        self.set_caret_pos(line, col, extend);
        self.caret.preferred_col = None;
    }

    fn line_edge(&mut self, start: bool, extend: bool) {
        let col = if start {
            0
        } else {
            self.line_len(self.caret.left, self.caret.line)
        };
        self.set_caret_pos(self.caret.line, col, extend);
        self.caret.preferred_col = None;
    }

    fn word_h(&mut self, right: bool, extend: bool) {
        if !extend {
            self.collapse_to(right);
        }
        let left = self.caret.left;
        let lines = if left { &self.lines_l } else { &self.lines_r };
        let line = self.caret.line.min(lines.len().saturating_sub(1));
        let text: Vec<char> = lines
            .get(line)
            .map(|s| s.chars().collect())
            .unwrap_or_default();
        let mut col = self.caret.col.min(text.len());
        if right {
            while col < text.len() && text[col].is_alphanumeric() {
                col += 1;
            }
            while col < text.len() && !text[col].is_alphanumeric() {
                col += 1;
            }
        } else {
            while col > 0 && !text[col - 1].is_alphanumeric() {
                col -= 1;
            }
            while col > 0 && text[col - 1].is_alphanumeric() {
                col -= 1;
            }
        }
        self.set_caret_pos(line, col, extend);
        self.caret.preferred_col = None;
    }

    /// Mueve el cursor al principio o al final del párrafo (bloque entre líneas vacías).
    fn paragraph_v(&mut self, up: bool, extend: bool) {
        if !extend && self.selection_bounds().is_some() {
            self.collapse_to(!up);
        }
        let left = self.caret.left;
        let lines = if left { &self.lines_l } else { &self.lines_r };
        let n = lines.len();
        if n == 0 {
            return;
        }
        let line = self.caret.line.min(n - 1);
        let (target_line, target_col) = if up {
            let mut l = line;
            while l > 0 && !lines[l - 1].trim().is_empty() {
                l -= 1;
            }
            if l == line && self.caret.col == 0 && l > 0 {
                l -= 1;
                while l > 0 && !lines[l - 1].trim().is_empty() {
                    l -= 1;
                }
            }
            (l, 0)
        } else {
            let mut l = line;
            while l + 1 < n && !lines[l + 1].trim().is_empty() {
                l += 1;
            }
            (l, lines.get(l).map_or(0, |s| s.chars().count()))
        };
        self.set_caret_pos(target_line, target_col, extend);
        self.caret.preferred_col = None;
    }

    fn copy_selection(&self, ui: &Ui) {
        let text = self.selected_text().unwrap_or_else(|| {
            let lines = if self.caret.left {
                &self.lines_l
            } else {
                &self.lines_r
            };
            lines.get(self.caret.line).cloned().unwrap_or_default()
        });
        ui.ctx().copy_text(text);
    }

    fn cut_selection(&mut self, ui: &Ui, now: f64) {
        let Some((l1, _, l2, _)) = self.selection_bounds() else {
            return;
        };
        self.copy_selection(ui);
        let left = self.caret.left;
        self.push_edit_history(left, now);
        self.delete_selection_raw();
        self.after_edit(left, l1 != l2, now);
    }

    /// Procesa teclado y portapapeles cuando el editor tiene el foco.
    pub fn handle_editor_keys(&mut self, ui: &Ui, focused: bool) {
        if !focused || !self.editable_now() {
            return;
        }
        let now = ui.input(|i| i.time);
        let events = ui.input(|i| i.events.clone());
        let mut consumed: Vec<usize> = Vec::new();
        for (idx, event) in events.iter().enumerate() {
            match event {
                egui::Event::Text(t) => {
                    // El tabulador llega como tecla; se inserta una sola vez.
                    if !t.is_empty() && t != "\t" {
                        self.insert_text(t, now);
                        consumed.push(idx);
                    }
                }
                egui::Event::Paste(t) => {
                    self.insert_text(t, now);
                    consumed.push(idx);
                }
                egui::Event::Copy => {
                    self.copy_selection(ui);
                    consumed.push(idx);
                }
                egui::Event::Cut => {
                    self.cut_selection(ui, now);
                    consumed.push(idx);
                }
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    // Alt+Flecha y otras combinaciones son atajos globales de la pestaña.
                    if modifiers.alt {
                        continue;
                    }
                    let shift = modifiers.shift;
                    let handled = if modifiers.command {
                        match key {
                            egui::Key::A => {
                                self.select_all();
                                true
                            }
                            egui::Key::C => {
                                self.copy_selection(ui);
                                true
                            }
                            egui::Key::X => {
                                self.cut_selection(ui, now);
                                true
                            }
                            egui::Key::Home => {
                                self.doc_edge(true, shift);
                                true
                            }
                            egui::Key::End => {
                                self.doc_edge(false, shift);
                                true
                            }
                            egui::Key::ArrowLeft => {
                                self.word_h(false, shift);
                                true
                            }
                            egui::Key::ArrowRight => {
                                self.word_h(true, shift);
                                true
                            }
                            egui::Key::ArrowUp => {
                                self.paragraph_v(true, shift);
                                true
                            }
                            egui::Key::ArrowDown => {
                                self.paragraph_v(false, shift);
                                true
                            }
                            _ => false,
                        }
                    } else {
                        match key {
                            egui::Key::ArrowLeft => {
                                self.move_h(-1, shift);
                                true
                            }
                            egui::Key::ArrowRight => {
                                self.move_h(1, shift);
                                true
                            }
                            egui::Key::ArrowUp => {
                                self.move_v(-1, shift);
                                true
                            }
                            egui::Key::ArrowDown => {
                                self.move_v(1, shift);
                                true
                            }
                            egui::Key::Home => {
                                self.line_edge(true, shift);
                                true
                            }
                            egui::Key::End => {
                                self.line_edge(false, shift);
                                true
                            }
                            egui::Key::PageUp => {
                                self.move_v(-(self.view_len.max(5) as isize), shift);
                                true
                            }
                            egui::Key::PageDown => {
                                self.move_v(self.view_len.max(5) as isize, shift);
                                true
                            }
                            egui::Key::Backspace => {
                                self.backspace(now);
                                true
                            }
                            egui::Key::Delete => {
                                self.delete_forward(now);
                                true
                            }
                            egui::Key::Enter => {
                                self.insert_text("\n", now);
                                true
                            }
                            egui::Key::Tab => {
                                self.insert_text("\t", now);
                                true
                            }
                            egui::Key::Escape => {
                                self.collapse_to(true);
                                true
                            }
                            _ => false,
                        }
                    };
                    if handled {
                        consumed.push(idx);
                    }
                }
                _ => {}
            }
        }
        if !consumed.is_empty() {
            ui.input_mut(|i| {
                for idx in consumed.into_iter().rev() {
                    if idx < i.events.len() {
                        i.events.remove(idx);
                    }
                }
            });
            ui.ctx().request_repaint();
        }
    }
}
