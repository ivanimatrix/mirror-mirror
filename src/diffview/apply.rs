use super::{DiffView, Kind};
use std::collections::BTreeSet;

impl DiffView {
    // ───────────── Fusión ─────────────

    /// Pasa las filas `chosen` de un lado al otro (`to_right`: izquierda → derecha).
    ///
    /// En las filas elegidas el destino toma las líneas del origen (si el origen no
    /// tiene línea ahí, la del destino desaparece); las demás filas no cambian.
    /// Las líneas pasadas quedan marcadas para poder ver el resultado.
    pub fn apply_rows(&mut self, chosen: &BTreeSet<usize>, to_right: bool) {
        if !self.editable_now() {
            return;
        }
        let old_applied = if to_right {
            &self.applied_r
        } else {
            &self.applied_l
        };
        let mut out: Vec<String> = Vec::new();
        let mut new_applied: BTreeSet<usize> = BTreeSet::new();
        for (i, row) in self.rows.iter().enumerate() {
            let take_src = chosen.contains(&i);
            // El texto se toma del modelo actual, no de la copia guardada en la fila.
            let src_left = to_right == take_src;
            let src_n = match (to_right, take_src) {
                (true, true) | (false, false) => row.l,
                (true, false) | (false, true) => row.r,
            };
            let dest_n = if to_right { row.r } else { row.l };
            if let Some(n) = src_n {
                let text = if src_left {
                    self.lines_l.get(n - 1)
                } else {
                    self.lines_r.get(n - 1)
                };
                if let Some(t) = text {
                    let idx = out.len();
                    out.push(t.clone());
                    let replaced = take_src && row.kind != Kind::Same;
                    let keep_mark =
                        !replaced && dest_n.is_some_and(|n| old_applied.contains(&(n - 1)));
                    if replaced || keep_mark {
                        new_applied.insert(idx);
                    }
                }
            }
        }
        let unchanged = if to_right {
            self.lines_r == out
        } else {
            self.lines_l == out
        };
        self.sel.clear();
        self.anchor = None;
        self.row_sel = false;
        if unchanged {
            return;
        }
        self.push_history();
        if to_right {
            self.lines_r = out;
            self.applied_r = new_applied;
        } else {
            self.lines_l = out;
            self.applied_l = new_applied;
        }
        self.refresh_buffers();
        self.refresh_dirty();
        self.recompute();
        self.clamp_caret();
        self.clear_text_selection();
        self.last_edit = None;
        self.edit_version = self.edit_version.wrapping_add(1);
    }

    /// Pasa un bloque completo de diferencias.
    pub fn apply_hunk(&mut self, h: usize, to_right: bool) {
        let Some(&(s, e)) = self.hunks.get(h) else {
            return;
        };
        let set: BTreeSet<usize> = (s..e).collect();
        self.apply_rows(&set, to_right);
    }

    /// Pasa solo las líneas seleccionadas.
    pub fn apply_selection(&mut self, to_right: bool) {
        let set = std::mem::take(&mut self.sel);
        self.apply_rows(&set, to_right);
    }

    /// ¿La selección contiene alguna fila con diferencias?
    pub fn selection_has_changes(&self) -> bool {
        self.sel
            .iter()
            .any(|&i| self.rows.get(i).is_some_and(|r| r.kind != Kind::Same))
    }
}
