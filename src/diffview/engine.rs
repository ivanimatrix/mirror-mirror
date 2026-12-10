use super::{
    line_cells, Caret, DiffView, Item, Kind, Row, Search, Snap, HISTORY_MAX, HISTORY_MAX_BYTES,
};
use similar::{capture_diff_slices, Algorithm, DiffOp};
use std::collections::{BTreeSet, HashMap};

impl DiffView {
    pub fn with_note(note: String) -> Self {
        Self {
            lines_l: vec![],
            lines_r: vec![],
            rows: vec![],
            hunks: vec![],
            added: 0,
            removed: 0,
            note: Some(note),
            editable: false,
            buf_l: String::new(),
            buf_r: String::new(),
            caret: Caret::default(),
            last_edit: None,
            edit_version: 0,
            focus_editor: false,
            typing_time: f64::NEG_INFINITY,
            typing_side: true,
            typing_line: 0,
            saved_buf_l: String::new(),
            saved_buf_r: String::new(),
            lines_stale_l: false,
            lines_stale_r: false,
            saved_eol_l: "\n",
            saved_eol_r: "\n",
            saved_trail_l: true,
            saved_trail_r: true,
            eol_l: "\n",
            eol_r: "\n",
            trail_l: true,
            trail_r: true,
            dirty_l: false,
            dirty_r: false,
            exists_l: false,
            exists_r: false,
            info_l: None,
            info_r: None,
            highlight: true,
            syntax_l: None,
            syntax_r: None,
            spans_l: vec![],
            spans_r: vec![],
            span_cache: HashMap::new(),
            sel: BTreeSet::new(),
            anchor: None,
            row_sel: false,
            applied_l: BTreeSet::new(),
            applied_r: BTreeSet::new(),
            show_all: true,
            context: 3,
            wrap: false,
            h_off: 0.0,
            max_cells_l: 0,
            max_cells_r: 0,
            wrap_cache: None,
            items: vec![],
            expanded: vec![],
            search_l: Search::default(),
            search_r: Search::default(),
            focus_left: true,
            goto_mark: None,
            nav_row: None,
            scroll_to: None,
            caret_scroll: None,
            view_first: 0,
            view_len: 0,
            dragging: false,
            text_drag: false,
            history: vec![],
            future: vec![],
            semantic: false,
            semantic_backup: None,
        }
    }

    pub fn from_texts(a: &str, b: &str, has_l: bool, has_r: bool, editable: bool) -> Self {
        let eol = |t: &str| if t.contains("\r\n") { "\r\n" } else { "\n" };
        let (mut eol_l, mut eol_r) = (eol(a), eol(b));
        let (mut trail_l, mut trail_r) = (a.ends_with('\n'), b.ends_with('\n'));
        // Si un lado no existe, el archivo nuevo hereda el estilo del otro.
        if !has_r {
            eol_r = eol_l;
            trail_r = trail_l;
        }
        if !has_l {
            eol_l = eol_r;
            trail_l = trail_r;
        }
        let mut d = Self::with_note(String::new());
        d.note = None;
        d.lines_l = Self::lines_of(a);
        d.lines_r = Self::lines_of(b);
        d.editable = editable;
        d.eol_l = eol_l;
        d.eol_r = eol_r;
        d.trail_l = trail_l;
        d.trail_r = trail_r;
        d.exists_l = has_l;
        d.exists_r = has_r;
        d.refresh_buffers();
        // Referencia inicial: lo recién cargado. Cualquier edición posterior se considera cambio.
        d.saved_buf_l = d.buf_l.clone();
        d.saved_buf_r = d.buf_r.clone();
        d.saved_eol_l = eol_l;
        d.saved_eol_r = eol_r;
        d.saved_trail_l = trail_l;
        d.saved_trail_r = trail_r;
        d.recompute();
        d
    }

    /// Divide el texto en líneas; un archivo vacío conserva una línea vacía editable.
    pub(super) fn lines_of(text: &str) -> Vec<String> {
        if text.is_empty() {
            vec![String::new()]
        } else {
            text.lines().map(String::from).collect()
        }
    }

    /// Escribe el texto de un lado reutilizando el buffer (evita reservar en cada tecla).
    pub(super) fn write_text_of(lines: &[String], trail: bool, out: &mut String) {
        out.clear();
        let mut len = 0usize;
        for line in lines {
            len += line.len() + 1;
        }
        out.reserve(len + usize::from(trail));
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(line);
        }
        if trail && !lines.is_empty() {
            out.push('\n');
        }
    }

    /// Regenera los buffers de edición desde el contenido actual.
    pub(super) fn refresh_buffers(&mut self) {
        Self::write_text_of(&self.lines_l, self.trail_l, &mut self.buf_l);
        Self::write_text_of(&self.lines_r, self.trail_r, &mut self.buf_r);
        self.lines_stale_l = false;
        self.lines_stale_r = false;
    }

    /// Materializa las líneas desde el buffer de edición si quedaron desfasadas.
    fn sync_lines(&mut self, left: bool) {
        let stale = if left {
            self.lines_stale_l
        } else {
            self.lines_stale_r
        };
        if !stale {
            return;
        }
        let buf = if left { &self.buf_l } else { &self.buf_r };
        let trail = if left { self.trail_l } else { self.trail_r };
        let lines: Vec<String> = if buf.is_empty() {
            vec![String::new()]
        } else {
            let mut v: Vec<String> = buf.split('\n').map(String::from).collect();
            if trail {
                v.pop();
            }
            v
        };
        if left {
            self.lines_l = lines;
            self.lines_stale_l = false;
        } else {
            self.lines_r = lines;
            self.lines_stale_r = false;
        }
    }

    /// Materializa las líneas de los dos lados.
    pub(super) fn sync_lines_all(&mut self) {
        self.sync_lines(true);
        self.sync_lines(false);
    }

    /// Recalcula si hay cambios pendientes comparando con lo cargado/guardado.
    /// Compara el texto completo (rápido) en vez de línea a línea en cada tecla.
    pub(super) fn refresh_dirty(&mut self) {
        self.dirty_l = self.buf_l != self.saved_buf_l
            || self.eol_l != self.saved_eol_l
            || self.trail_l != self.saved_trail_l;
        self.dirty_r = self.buf_r != self.saved_buf_r
            || self.eol_r != self.saved_eol_r
            || self.trail_r != self.saved_trail_r;
    }

    /// Recalcula filas y bloques a partir del contenido actual de ambos lados.
    pub fn recompute(&mut self) {
        self.sync_lines_all();
        let (rows, added, removed) = {
            let al: Vec<&str> = self.lines_l.iter().map(|s| s.as_str()).collect();
            let bl: Vec<&str> = self.lines_r.iter().map(|s| s.as_str()).collect();
            let ops = capture_diff_slices(Algorithm::Myers, &al[..], &bl[..]);
            let mut rows = Vec::new();
            let (mut added, mut removed) = (0usize, 0usize);
            let left = |i: usize| Some(i + 1);
            let right = |i: usize| Some(i + 1);

            for op in ops {
                match op {
                    DiffOp::Equal {
                        old_index,
                        new_index,
                        len,
                    } => {
                        for i in 0..len {
                            rows.push(Row {
                                l: left(old_index + i),
                                r: right(new_index + i),
                                kind: Kind::Same,
                            });
                        }
                    }
                    DiffOp::Delete {
                        old_index, old_len, ..
                    } => {
                        for i in 0..old_len {
                            removed += 1;
                            rows.push(Row {
                                l: left(old_index + i),
                                r: None,
                                kind: Kind::Removed,
                            });
                        }
                    }
                    DiffOp::Insert {
                        new_index, new_len, ..
                    } => {
                        for i in 0..new_len {
                            added += 1;
                            rows.push(Row {
                                l: None,
                                r: right(new_index + i),
                                kind: Kind::Added,
                            });
                        }
                    }
                    DiffOp::Replace {
                        old_index,
                        old_len,
                        new_index,
                        new_len,
                    } => {
                        for i in 0..old_len.max(new_len) {
                            let l = if i < old_len {
                                removed += 1;
                                left(old_index + i)
                            } else {
                                None
                            };
                            let r = if i < new_len {
                                added += 1;
                                right(new_index + i)
                            } else {
                                None
                            };
                            rows.push(Row {
                                l,
                                r,
                                kind: Kind::Changed,
                            });
                        }
                    }
                }
            }
            (rows, added, removed)
        };

        let mut hunks = Vec::new();
        let mut start: Option<usize> = None;
        for (i, r) in rows.iter().enumerate() {
            match (r.kind != Kind::Same, start) {
                (true, None) => start = Some(i),
                (false, Some(s)) => {
                    hunks.push((s, i));
                    start = None;
                }
                _ => {}
            }
        }
        if let Some(s) = start {
            hunks.push((s, rows.len()));
        }
        self.rows = rows;
        self.hunks = hunks;
        self.added = added;
        self.removed = removed;
        self.max_cells_l = self
            .lines_l
            .iter()
            .map(|s| line_cells(s))
            .max()
            .unwrap_or(0);
        self.max_cells_r = self
            .lines_r
            .iter()
            .map(|s| line_cells(s))
            .max()
            .unwrap_or(0);
        self.wrap_cache = None;
        self.expanded.clear();
        self.rebuild_view();
        self.rebuild_spans();
        self.goto_mark = None;
        if !self.search_l.query.is_empty() {
            self.run_search(true, true);
        }
        if !self.search_r.query.is_empty() {
            self.run_search(false, true);
        }
    }

    pub fn invalidate_layout(&mut self) {
        self.wrap_cache = None;
    }

    /// Calcula qué filas se dibujan. En «Solo diferencias» se conservan las filas con
    /// diferencias, las líneas que se acaban de pasar (para ver el resultado) y
    /// `context` líneas alrededor; el resto se agrupa en tramos ocultos.
    pub fn rebuild_view(&mut self) {
        self.wrap_cache = None;
        let n = self.rows.len();
        if self.show_all {
            self.items = (0..n).map(Item::Row).collect();
            return;
        }
        let ctx = self.context;
        let mut keep = vec![false; n];
        let mark = |keep: &mut Vec<bool>, s: usize, e: usize| {
            let start = s.saturating_sub(ctx);
            let end = (e + ctx).min(n);
            if start < end {
                for flag in &mut keep[start..end] {
                    *flag = true;
                }
            }
        };
        for &(s, e) in &self.hunks {
            mark(&mut keep, s, e);
        }
        for (i, row) in self.rows.iter().enumerate() {
            let applied = row.l.is_some_and(|x| self.applied_l.contains(&(x - 1)))
                || row.r.is_some_and(|x| self.applied_r.contains(&(x - 1)));
            if applied {
                mark(&mut keep, i, i + 1);
            }
        }
        for &(s, e) in &self.expanded {
            let end = e.min(n);
            if s < end {
                for flag in &mut keep[s..end] {
                    *flag = true;
                }
            }
        }
        let mut items = Vec::new();
        let mut k = 0;
        while k < n {
            if keep[k] {
                items.push(Item::Row(k));
                k += 1;
            } else {
                let start = k;
                while k < n && !keep[k] {
                    k += 1;
                }
                items.push(Item::Gap { start, end: k });
            }
        }
        self.items = items;
    }

    /// Recalcula las diferencias tras una pausa al escribir.
    pub fn refresh_diff(&mut self) {
        self.recompute();
        self.last_edit = None;
    }

    pub(super) fn snap(&self) -> Snap {
        let bytes = self.lines_l.iter().map(|s| s.len() + 24).sum::<usize>()
            + self.lines_r.iter().map(|s| s.len() + 24).sum::<usize>();
        Snap {
            lines_l: self.lines_l.clone(),
            lines_r: self.lines_r.clone(),
            applied_l: self.applied_l.clone(),
            applied_r: self.applied_r.clone(),
            eol_l: self.eol_l,
            eol_r: self.eol_r,
            trail_l: self.trail_l,
            trail_r: self.trail_r,
            bytes,
        }
    }

    /// Limita el historial por número de pasos y por memoria total: con
    /// archivos grandes, 50 instantáneas completas serían cientos de MB.
    pub(super) fn trim_history(&mut self) {
        let over = |v: &[Snap]| -> bool {
            v.len() > HISTORY_MAX || v.iter().map(|s| s.bytes).sum::<usize>() > HISTORY_MAX_BYTES
        };
        while self.history.len() > 1 && over(&self.history) {
            self.history.remove(0);
        }
        while self.future.len() > 1 && over(&self.future) {
            self.future.remove(0);
        }
    }

    fn restore(&mut self, s: Snap) {
        self.lines_l = s.lines_l;
        self.lines_r = s.lines_r;
        self.applied_l = s.applied_l;
        self.applied_r = s.applied_r;
        self.eol_l = s.eol_l;
        self.eol_r = s.eol_r;
        self.trail_l = s.trail_l;
        self.trail_r = s.trail_r;
        self.sel.clear();
        self.anchor = None;
        self.row_sel = false;
        self.refresh_buffers();
        self.refresh_dirty();
        self.recompute();
        self.last_edit = None;
        self.edit_version = self.edit_version.wrapping_add(1);
        self.typing_time = f64::NEG_INFINITY;
        self.clamp_caret();
        self.caret.anchor_line = self.caret.line;
        self.caret.anchor_col = self.caret.col;
    }

    pub fn can_undo(&self) -> bool {
        !self.history.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    pub fn undo(&mut self) {
        if self.semantic {
            return;
        }
        if let Some(prev) = self.history.pop() {
            let cur = self.snap();
            self.future.push(cur);
            self.trim_history();
            self.restore(prev);
        }
    }

    pub fn redo(&mut self) {
        if self.semantic {
            return;
        }
        if let Some(next) = self.future.pop() {
            let cur = self.snap();
            self.history.push(cur);
            self.trim_history();
            self.restore(next);
        }
    }
}
