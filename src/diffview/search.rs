use super::{item_row, DiffView, Item, Search};

impl DiffView {
    pub fn search(&self, left: bool) -> &Search {
        if left {
            &self.search_l
        } else {
            &self.search_r
        }
    }

    pub fn search_mut(&mut self, left: bool) -> &mut Search {
        if left {
            &mut self.search_l
        } else {
            &mut self.search_r
        }
    }

    pub fn total_lines(&self, left: bool) -> usize {
        if left {
            self.lines_l.len()
        } else {
            self.lines_r.len()
        }
    }

    /// Busca el texto en el lado indicado. Las coincidencias son filas de la vista, así
    /// que al saltar a una se desplazan los dos archivos a la vez.
    pub fn run_search(&mut self, left: bool, keep_cur: bool) {
        let (query, case) = {
            let s = self.search(left);
            (s.query.clone(), s.case)
        };
        let needle = if case { query } else { query.to_lowercase() };
        let mut matches = Vec::new();
        if !needle.is_empty() {
            let lines = if left { &self.lines_l } else { &self.lines_r };
            for (i, row) in self.rows.iter().enumerate() {
                let line = if left { row.l } else { row.r };
                if let Some(n) = line {
                    if let Some(t) = lines.get(n - 1) {
                        let hit = if case {
                            t.contains(&needle)
                        } else {
                            t.to_lowercase().contains(&needle)
                        };
                        if hit {
                            matches.push(i);
                        }
                    }
                }
            }
        }
        let s = self.search_mut(left);
        s.cur = if keep_cur {
            s.cur.filter(|&c| c < matches.len())
        } else if matches.is_empty() {
            None
        } else {
            Some(0)
        };
        s.matches = matches;
    }

    /// Se desplaza a la coincidencia actual.
    pub fn search_jump(&mut self, left: bool) {
        let row = {
            let s = self.search(left);
            s.cur.and_then(|c| s.matches.get(c).copied())
        };
        if let Some(row) = row {
            self.focus_left = left;
            let line = self
                .rows
                .get(row)
                .and_then(|r| if left { r.l } else { r.r });
            if let Some(n) = line {
                self.set_caret(left, n.saturating_sub(1), 0, false);
            }
            self.reveal_row(row);
            self.scroll_to = Some(row);
        }
    }

    /// Salta a la coincidencia siguiente o anterior (da la vuelta al llegar al final).
    pub fn search_step(&mut self, left: bool, next: bool) {
        let n = self.search(left).matches.len();
        if n == 0 {
            return;
        }
        let idx = match (self.search(left).cur, next) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(c), true) => (c + 1) % n,
            (Some(c), false) => (c + n - 1) % n,
        };
        self.search_mut(left).cur = Some(idx);
        self.search_jump(left);
    }

    /// Salta a una línea del archivo de un lado; el otro lado queda en la fila asociada.
    pub fn goto_line(&mut self, left: bool, n: usize) -> Result<(), String> {
        let total = self.total_lines(left);
        if total == 0 {
            return Err(crate::i18n::tr("El archivo está vacío").into());
        }
        if n == 0 || n > total {
            return Err(crate::trf!("La línea debe estar entre 1 y {total}", total = total));
        }
        let row = self.rows.iter().position(|r| {
            let l = if left { r.l } else { r.r };
            l == Some(n)
        });
        let Some(row) = row else {
            return Err(crate::i18n::tr("No se encontró la línea").into());
        };
        self.goto_mark = Some((left, row));
        self.focus_left = left;
        self.set_caret(left, n - 1, 0, false);
        self.focus_editor = true;
        self.reveal_row(row);
        self.scroll_to = Some(row);
        Ok(())
    }

    /// En «Solo diferencias», si la fila está en un tramo oculto, lo despliega.
    pub(super) fn reveal_row(&mut self, row: usize) {
        if self.show_all {
            return;
        }
        let it = self.item_of_row(row);
        if matches!(self.items.get(it), Some(Item::Gap { .. })) {
            self.expanded
                .push((row.saturating_sub(3), (row + 4).min(self.rows.len())));
            self.rebuild_view();
        }
    }

    /// Elige la vista: todo el código, o solo las diferencias.
    pub fn set_view(&mut self, show_all: bool, context: usize) {
        // Al cambiar de modo se conserva lo que el usuario estaba viendo.
        let top = self.items.get(self.view_first).map(item_row);
        self.show_all = show_all;
        self.context = context;
        self.expanded.clear();
        self.rebuild_view();
        if let Some(t) = top {
            self.scroll_to = Some(t);
        }
    }

    // ───────────── Navegación entre diferencias ─────────────

    /// Posición (en `items`) del elemento que contiene la fila `row`.
    pub(super) fn item_of_row(&self, row: usize) -> usize {
        self.items
            .partition_point(|it| item_row(it) <= row)
            .saturating_sub(1)
    }

    /// Punto de partida para navegar: la última diferencia visitada si sigue a la vista;
    /// si no, la parte superior de lo que se ve. El booleano indica si viene de la navegación.
    fn nav_reference(&self) -> (usize, bool) {
        if let Some(r) = self.nav_row {
            let it = self.item_of_row(r);
            if it >= self.view_first && it < self.view_first + self.view_len.max(1) {
                return (r, true);
            }
        }
        (
            self.items.get(self.view_first).map(item_row).unwrap_or(0),
            false,
        )
    }

    fn go_hunk(&mut self, idx: usize) {
        let start = self.hunks[idx].0;
        self.nav_row = Some(start);
        self.focus_editor = true;
        if let Some(row) = self.rows.get(start) {
            if let Some(n) = row.l {
                self.set_caret(true, n.saturating_sub(1), 0, false);
            } else if let Some(n) = row.r {
                self.set_caret(false, n.saturating_sub(1), 0, false);
            }
        }
        self.scroll_to = Some(start);
    }

    /// Va a la diferencia siguiente (da la vuelta al llegar a la última).
    pub fn goto_next(&mut self) {
        if self.hunks.is_empty() {
            return;
        }
        let (r, from_nav) = self.nav_reference();
        let found = self
            .hunks
            .iter()
            .position(|h| if from_nav { h.0 > r } else { h.0 >= r });
        self.go_hunk(found.unwrap_or(0));
    }

    /// Va a la diferencia anterior (da la vuelta al llegar a la primera).
    pub fn goto_prev(&mut self) {
        if self.hunks.is_empty() {
            return;
        }
        let (r, _) = self.nav_reference();
        let found = self.hunks.iter().rposition(|h| h.0 < r);
        self.go_hunk(found.unwrap_or(self.hunks.len() - 1));
    }

    /// Índice de la diferencia en la que se está (la última visitada), si aún existe.
    pub fn current_hunk(&self) -> Option<usize> {
        self.nav_row
            .and_then(|r| self.hunks.iter().position(|h| r >= h.0 && r < h.1))
    }

    /// Si el cursor quedó fuera de la parte visible, pide desplazar la vista hasta él.
    pub(super) fn ensure_caret_visible(&mut self) {
        let Some(row) = self.row_for_line(self.caret.left, self.caret.line) else {
            return;
        };
        let it = self.item_of_row(row);
        if it < self.view_first || it >= self.view_first + self.view_len.max(1) {
            self.caret_scroll = Some(row);
        }
    }

    /// Fila de la vista que contiene la línea indicada (o la más cercana de ese lado).
    pub fn row_for_line(&self, left: bool, line0: usize) -> Option<usize> {
        let target = line0 + 1;
        let mut best: Option<(usize, usize)> = None;
        for (i, row) in self.rows.iter().enumerate() {
            let side = if left { row.l } else { row.r };
            let Some(n) = side else {
                continue;
            };
            if n == target {
                return Some(i);
            }
            let dist = n.abs_diff(target);
            if best.is_none_or(|(d, _)| dist < d) {
                best = Some((dist, i));
            }
        }
        best.map(|(_, i)| i)
    }
}
