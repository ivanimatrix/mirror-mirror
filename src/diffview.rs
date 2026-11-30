//! Vista de diferencias de un archivo con fusión por bloques y por líneas
//! seleccionadas (como en Beyond Compare), con deshacer/rehacer en memoria.

use crate::analysis::{Eol, FileInfo};
use crate::highlight::{Highlighted, Line};
use crate::icons::{paint_icon, Icon};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Painter, Rect, Sense, Stroke, Ui};
use similar::{capture_diff_slices, Algorithm, DiffOp};
use std::collections::{BTreeSet, HashMap};
use std::time::SystemTime;

const DIFF_ROW_H: f32 = 19.0;
const GUTTER: f32 = 58.0;
const HISTORY_MAX: usize = 50;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Same,
    Changed,
    Removed,
    Added,
}

pub struct Row {
    pub l: Option<(usize, String)>,
    pub r: Option<(usize, String)>,
    pub kind: Kind,
}

/// Elemento visible de la lista: una fila, o un tramo de filas iguales ocultas.
#[derive(Clone, Copy)]
pub enum Item {
    Row(usize),
    /// Filas `[start, end)` iguales que no se muestran (modo «Solo diferencias»).
    Gap { start: usize, end: usize },
}

/// Búsqueda de texto e «Ir a línea» de un lado.
#[derive(Default)]
pub struct Search {
    pub open: bool,
    pub query: String,
    /// Distinguir mayúsculas y minúsculas.
    pub case: bool,
    /// Filas (de `rows`) donde hay coincidencias.
    pub matches: Vec<usize>,
    pub cur: Option<usize>,
    /// Dar el foco al campo de texto en el próximo dibujo.
    pub focus: bool,
    pub goto_open: bool,
    pub goto_text: String,
    pub goto_err: Option<String>,
    pub goto_focus: bool,
}

fn item_row(it: &Item) -> usize {
    match it {
        Item::Row(i) => *i,
        Item::Gap { start, .. } => *start,
    }
}

/// Estado del contenido antes de una fusión (para deshacer/rehacer).
struct Snap {
    lines_l: Vec<String>,
    lines_r: Vec<String>,
    dirty_l: bool,
    dirty_r: bool,
    applied_l: BTreeSet<usize>,
    applied_r: BTreeSet<usize>,
    eol_l: &'static str,
    eol_r: &'static str,
    trail_l: bool,
    trail_r: bool,
}

pub struct DiffView {
    /// Contenido actual (con las fusiones aplicadas) de cada lado.
    pub lines_l: Vec<String>,
    pub lines_r: Vec<String>,
    pub rows: Vec<Row>,
    /// Bloques de diferencias: rango de filas `[inicio, fin)`.
    pub hunks: Vec<(usize, usize)>,
    pub added: usize,
    pub removed: usize,
    /// Mensaje si no hay vista de texto (binario, muy grande, error…).
    pub note: Option<String>,
    /// `false` si el archivo no es UTF-8 válido: se puede ver pero no editar.
    pub editable: bool,
    pub eol_l: &'static str,
    pub eol_r: &'static str,
    pub trail_l: bool,
    pub trail_r: bool,
    pub dirty_l: bool,
    pub dirty_r: bool,
    /// El archivo existe actualmente en cada lado (cambia al guardar o deshacer).
    pub exists_l: bool,
    pub exists_r: bool,
    /// Metadatos y análisis de cada archivo tal como se leyó.
    pub info_l: Option<FileInfo>,
    pub info_r: Option<FileInfo>,
    /// Resaltado de sintaxis: activado, lenguaje detectado y colores por línea.
    pub highlight: bool,
    pub syntax_l: Option<String>,
    pub syntax_r: Option<String>,
    pub spans_l: Vec<Option<Line>>,
    pub spans_r: Vec<Option<Line>>,
    span_cache: HashMap<String, Line>,
    /// Filas seleccionadas.
    pub sel: BTreeSet<usize>,
    pub anchor: Option<usize>,
    /// Líneas (base 0) que se pasaron desde el otro lado: se marcan para ver el resultado.
    pub applied_l: BTreeSet<usize>,
    pub applied_r: BTreeSet<usize>,
    /// Mostrar todo el código, o solo las diferencias con `context` líneas alrededor.
    pub show_all: bool,
    pub context: usize,
    /// Lo que se dibuja: filas y tramos ocultos.
    pub items: Vec<Item>,
    expanded: Vec<(usize, usize)>,
    /// Fila de inicio de la última diferencia a la que se navegó.
    pub nav_row: Option<usize>,
    /// Fila a la que hay que desplazar la vista en el próximo dibujo.
    pub scroll_to: Option<usize>,
    /// Búsqueda y «Ir a línea» de cada lado.
    pub search_l: Search,
    pub search_r: Search,
    /// Último lado en el que se hizo clic (a él se aplican Ctrl+F, Ctrl+G y F3).
    pub focus_left: bool,
    /// Línea a la que se acaba de saltar: (lado izquierdo?, fila).
    pub goto_mark: Option<(bool, usize)>,
    /// Elementos visibles ahora (primero y cantidad), para navegar desde donde está el usuario.
    view_first: usize,
    view_len: usize,
    dragging: bool,
    history: Vec<Snap>,
    future: Vec<Snap>,
}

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
            applied_l: BTreeSet::new(),
            applied_r: BTreeSet::new(),
            show_all: true,
            context: 3,
            items: vec![],
            expanded: vec![],
            search_l: Search::default(),
            search_r: Search::default(),
            focus_left: true,
            goto_mark: None,
            nav_row: None,
            scroll_to: None,
            view_first: 0,
            view_len: 0,
            dragging: false,
            history: vec![],
            future: vec![],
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
        d.lines_l = a.lines().map(String::from).collect();
        d.lines_r = b.lines().map(String::from).collect();
        d.editable = editable;
        d.eol_l = eol_l;
        d.eol_r = eol_r;
        d.trail_l = trail_l;
        d.trail_r = trail_r;
        d.exists_l = has_l;
        d.exists_r = has_r;
        d.recompute();
        d
    }

    /// Recalcula filas y bloques a partir del contenido actual de ambos lados.
    pub fn recompute(&mut self) {
        let (rows, added, removed) = {
            let al: Vec<&str> = self.lines_l.iter().map(|s| s.as_str()).collect();
            let bl: Vec<&str> = self.lines_r.iter().map(|s| s.as_str()).collect();
            let ops = capture_diff_slices(Algorithm::Myers, &al[..], &bl[..]);
            let mut rows = Vec::new();
            let (mut added, mut removed) = (0usize, 0usize);
            let left = |i: usize| Some((i + 1, al[i].to_string()));
            let right = |i: usize| Some((i + 1, bl[i].to_string()));

            for op in ops {
                match op {
                    DiffOp::Equal { old_index, new_index, len } => {
                        for i in 0..len {
                            rows.push(Row {
                                l: left(old_index + i),
                                r: right(new_index + i),
                                kind: Kind::Same,
                            });
                        }
                    }
                    DiffOp::Delete { old_index, old_len, .. } => {
                        for i in 0..old_len {
                            removed += 1;
                            rows.push(Row { l: left(old_index + i), r: None, kind: Kind::Removed });
                        }
                    }
                    DiffOp::Insert { new_index, new_len, .. } => {
                        for i in 0..new_len {
                            added += 1;
                            rows.push(Row { l: None, r: right(new_index + i), kind: Kind::Added });
                        }
                    }
                    DiffOp::Replace { old_index, old_len, new_index, new_len } => {
                        for i in 0..old_len.max(new_len) {
                            let l = if i < old_len { removed += 1; left(old_index + i) } else { None };
                            let r = if i < new_len { added += 1; right(new_index + i) } else { None };
                            rows.push(Row { l, r, kind: Kind::Changed });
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

    // ───────────── Búsqueda e «Ir a línea» ─────────────

    pub fn search(&self, left: bool) -> &Search {
        if left { &self.search_l } else { &self.search_r }
    }

    pub fn search_mut(&mut self, left: bool) -> &mut Search {
        if left { &mut self.search_l } else { &mut self.search_r }
    }

    pub fn total_lines(&self, left: bool) -> usize {
        if left { self.lines_l.len() } else { self.lines_r.len() }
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
            for (i, row) in self.rows.iter().enumerate() {
                let line = if left { &row.l } else { &row.r };
                if let Some((_, t)) = line {
                    let hit = if case { t.contains(&needle) } else { t.to_lowercase().contains(&needle) };
                    if hit {
                        matches.push(i);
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
            return Err("El archivo está vacío".into());
        }
        if n == 0 || n > total {
            return Err(format!("La línea debe estar entre 1 y {total}"));
        }
        let row = self.rows.iter().position(|r| {
            let l = if left { &r.l } else { &r.r };
            l.as_ref().is_some_and(|(k, _)| *k == n)
        });
        let Some(row) = row else {
            return Err("No se encontró la línea".into());
        };
        self.goto_mark = Some((left, row));
        self.focus_left = left;
        self.reveal_row(row);
        self.scroll_to = Some(row);
        Ok(())
    }

    /// En «Solo diferencias», si la fila está en un tramo oculto, lo despliega.
    fn reveal_row(&mut self, row: usize) {
        if self.show_all {
            return;
        }
        let it = self.item_of_row(row);
        if matches!(self.items.get(it), Some(Item::Gap { .. })) {
            self.expanded.push((row.saturating_sub(3), (row + 4).min(self.rows.len())));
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
    fn item_of_row(&self, row: usize) -> usize {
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
        (self.items.get(self.view_first).map(item_row).unwrap_or(0), false)
    }

    fn go_hunk(&mut self, idx: usize) {
        let start = self.hunks[idx].0;
        self.nav_row = Some(start);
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

    /// Calcula qué filas se dibujan. En «Solo diferencias» se conservan las filas con
    /// diferencias, las líneas que se acaban de pasar (para ver el resultado) y
    /// `context` líneas alrededor; el resto se agrupa en tramos ocultos.
    pub fn rebuild_view(&mut self) {
        let n = self.rows.len();
        if self.show_all {
            self.items = (0..n).map(Item::Row).collect();
            return;
        }
        let ctx = self.context;
        let mut keep = vec![false; n];
        let mark = |keep: &mut Vec<bool>, s: usize, e: usize| {
            for k in s.saturating_sub(ctx)..(e + ctx).min(n) {
                keep[k] = true;
            }
        };
        for &(s, e) in &self.hunks {
            mark(&mut keep, s, e);
        }
        for (i, row) in self.rows.iter().enumerate() {
            let applied = row.l.as_ref().is_some_and(|(x, _)| self.applied_l.contains(&(x - 1)))
                || row.r.as_ref().is_some_and(|(x, _)| self.applied_r.contains(&(x - 1)));
            if applied {
                mark(&mut keep, i, i + 1);
            }
        }
        for &(s, e) in &self.expanded {
            for k in s..e.min(n) {
                keep[k] = true;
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

    // ───────────── Fusión ─────────────

    /// Pasa las filas `chosen` de un lado al otro (`to_right`: izquierda → derecha).
    ///
    /// En las filas elegidas el destino toma las líneas del origen (si el origen no
    /// tiene línea ahí, la del destino desaparece); las demás filas no cambian.
    /// Las líneas pasadas quedan marcadas para poder ver el resultado.
    pub fn apply_rows(&mut self, chosen: &BTreeSet<usize>, to_right: bool) {
        let old_applied = if to_right { &self.applied_r } else { &self.applied_l };
        let mut out: Vec<String> = Vec::new();
        let mut new_applied: BTreeSet<usize> = BTreeSet::new();
        for (i, row) in self.rows.iter().enumerate() {
            let take_src = chosen.contains(&i);
            let src = match (to_right, take_src) {
                (true, true) | (false, false) => &row.l,
                (true, false) | (false, true) => &row.r,
            };
            let dest_n = if to_right { row.r.as_ref() } else { row.l.as_ref() }.map(|(n, _)| *n);
            if let Some((_, t)) = src {
                let idx = out.len();
                out.push(t.clone());
                let replaced = take_src && row.kind != Kind::Same;
                let keep_mark = !replaced && dest_n.is_some_and(|n| old_applied.contains(&(n - 1)));
                if replaced || keep_mark {
                    new_applied.insert(idx);
                }
            }
        }
        let unchanged = if to_right { self.lines_r == out } else { self.lines_l == out };
        self.sel.clear();
        self.anchor = None;
        if unchanged {
            return;
        }
        let snap = self.snap();
        self.history.push(snap);
        if self.history.len() > HISTORY_MAX {
            self.history.remove(0);
        }
        self.future.clear();
        if to_right {
            self.lines_r = out;
            self.dirty_r = true;
            self.applied_r = new_applied;
        } else {
            self.lines_l = out;
            self.dirty_l = true;
            self.applied_l = new_applied;
        }
        self.recompute();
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

    // ───────────── Deshacer / rehacer en memoria ─────────────

    fn snap(&self) -> Snap {
        Snap {
            lines_l: self.lines_l.clone(),
            lines_r: self.lines_r.clone(),
            dirty_l: self.dirty_l,
            dirty_r: self.dirty_r,
            applied_l: self.applied_l.clone(),
            applied_r: self.applied_r.clone(),
            eol_l: self.eol_l,
            eol_r: self.eol_r,
            trail_l: self.trail_l,
            trail_r: self.trail_r,
        }
    }

    fn restore(&mut self, s: Snap) {
        self.lines_l = s.lines_l;
        self.lines_r = s.lines_r;
        self.dirty_l = s.dirty_l;
        self.dirty_r = s.dirty_r;
        self.applied_l = s.applied_l;
        self.applied_r = s.applied_r;
        self.eol_l = s.eol_l;
        self.eol_r = s.eol_r;
        self.trail_l = s.trail_l;
        self.trail_r = s.trail_r;
        self.sel.clear();
        self.anchor = None;
        self.recompute();
    }

    pub fn can_undo(&self) -> bool {
        !self.history.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    pub fn undo(&mut self) {
        if let Some(prev) = self.history.pop() {
            let cur = self.snap();
            self.future.push(cur);
            self.restore(prev);
        }
    }

    pub fn redo(&mut self) {
        if let Some(next) = self.future.pop() {
            let cur = self.snap();
            self.history.push(cur);
            self.restore(next);
        }
    }

    /// Se guardó un lado: ya no hay cambios pendientes en él.
    pub fn mark_saved(&mut self, left: bool) {
        if left {
            self.dirty_l = false;
            self.exists_l = true;
        } else {
            self.dirty_r = false;
            self.exists_r = true;
        }
        // Lo guardado se deshace desde el historial de guardados, no desde aquí.
        self.history.clear();
        self.future.clear();

        // Los metadatos pasan a reflejar lo que se escribió.
        let len = self.bytes(left).len() as u64;
        let (n, eol, trail) = if left {
            (self.lines_l.len(), self.eol_l, self.trail_l)
        } else {
            (self.lines_r.len(), self.eol_r, self.trail_r)
        };
        let has_eol = n > 1 || (n == 1 && trail);
        let new_eol = if has_eol { Eol::from_str(eol) } else { Eol::Sin };
        let now = SystemTime::now();
        let slot = if left { &mut self.info_l } else { &mut self.info_r };
        match slot.as_mut() {
            Some(i) => {
                i.eol = new_eol;
                i.final_newline = trail && n > 0;
                i.stat.size = len;
                i.stat.modified = Some(now);
                i.lines = n;
            }
            None => {
                *slot = Some(FileInfo {
                    stat: crate::analysis::FileStat { size: len, modified: Some(now), mode: None },
                    eol: new_eol,
                    final_newline: trail && n > 0,
                    bom: false,
                    utf8: true,
                    lines: n,
                });
            }
        }
    }

    // ───────────── Metadatos y saltos de línea ─────────────

    pub fn info(&self, left: bool) -> Option<&FileInfo> {
        if left { self.info_l.as_ref() } else { self.info_r.as_ref() }
    }

    pub fn dirty(&self, left: bool) -> bool {
        if left { self.dirty_l } else { self.dirty_r }
    }

    /// Estilo de saltos de línea que tiene (o tendrá al guardar) el lado indicado.
    pub fn eol_now(&self, left: bool) -> Option<Eol> {
        let info = self.info(left)?;
        if self.dirty(left) {
            let n = if left { self.lines_l.len() } else { self.lines_r.len() };
            let trail = if left { self.trail_l } else { self.trail_r };
            if n > 1 || (n == 1 && trail) {
                return Some(Eol::from_str(if left { self.eol_l } else { self.eol_r }));
            }
            return Some(Eol::Sin);
        }
        Some(info.eol)
    }

    /// ¿Termina con salto de línea (ahora, o al guardar)?
    pub fn final_newline_now(&self, left: bool) -> Option<bool> {
        let info = self.info(left)?;
        if self.dirty(left) {
            Some(if left { self.trail_l } else { self.trail_r })
        } else {
            Some(info.final_newline)
        }
    }

    /// Qué metadatos difieren entre los dos archivos (vacío si falta alguno de los dos).
    pub fn meta_diffs(&self) -> Vec<&'static str> {
        let (Some(a), Some(b)) = (&self.info_l, &self.info_r) else {
            return vec![];
        };
        let mut out = vec![];
        if let (Some(x), Some(y)) = (self.eol_now(true), self.eol_now(false)) {
            if x.class() != y.class() {
                out.push("saltos de línea");
            }
        }
        if let (Some(x), Some(y)) = (self.final_newline_now(true), self.final_newline_now(false)) {
            if x != y {
                out.push("salto de línea final");
            }
        }
        if a.utf8 != b.utf8 || a.bom != b.bom {
            out.push("codificación");
        }
        if a.stat.size != b.stat.size {
            out.push("tamaño");
        }
        if let (Some(x), Some(y)) = (a.stat.mode, b.stat.mode) {
            if x != y {
                out.push("permisos");
            }
        }
        if let (Some(x), Some(y)) = (a.stat.modified, b.stat.modified) {
            if x != y {
                out.push("fecha de modificación");
            }
        }
        out
    }

    /// Convierte el lado indicado a otro estilo de saltos de línea (se aplica al guardar).
    pub fn set_eol(&mut self, left: bool, eol: &'static str) {
        let cur = if left { self.eol_l } else { self.eol_r };
        let uniform = self
            .info(left)
            .map_or(true, |i| i.eol == Eol::from_str(eol) || i.eol == Eol::Sin);
        if cur == eol && uniform {
            return;
        }
        self.push_history();
        if left {
            self.eol_l = eol;
            self.dirty_l = true;
        } else {
            self.eol_r = eol;
            self.dirty_r = true;
        }
    }

    /// Pone o quita el salto de línea del final del archivo (se aplica al guardar).
    pub fn set_trailing(&mut self, left: bool, on: bool) {
        let cur = if left { self.trail_l } else { self.trail_r };
        if cur == on {
            return;
        }
        self.push_history();
        if left {
            self.trail_l = on;
            self.dirty_l = true;
        } else {
            self.trail_r = on;
            self.dirty_r = true;
        }
    }

    fn push_history(&mut self) {
        let snap = self.snap();
        self.history.push(snap);
        if self.history.len() > HISTORY_MAX {
            self.history.remove(0);
        }
        self.future.clear();
    }

    // ───────────── Resaltado de sintaxis ─────────────

    /// Guarda los colores calculados al cargar los archivos.
    pub fn set_highlight(&mut self, l: Option<Highlighted>, r: Option<Highlighted>) {
        self.span_cache.clear();
        if let Some(h) = l {
            self.syntax_l = Some(h.syntax);
            for (text, spans) in self.lines_l.iter().zip(h.lines) {
                self.span_cache.insert(text.clone(), spans);
            }
        }
        if let Some(h) = r {
            self.syntax_r = Some(h.syntax);
            for (text, spans) in self.lines_r.iter().zip(h.lines) {
                self.span_cache.insert(text.clone(), spans);
            }
        }
        self.rebuild_spans();
    }

    /// Asocia a cada línea actual los colores de esa misma línea (sin volver a analizar:
    /// las líneas que pasan de un lado a otro conservan su resaltado).
    fn rebuild_spans(&mut self) {
        if self.span_cache.is_empty() {
            self.spans_l.clear();
            self.spans_r.clear();
            return;
        }
        self.spans_l = self.lines_l.iter().map(|t| self.span_cache.get(t).cloned()).collect();
        self.spans_r = self.lines_r.iter().map(|t| self.span_cache.get(t).cloned()).collect();
    }

    /// Contenido del lado indicado listo para escribir en disco.
    pub fn bytes(&self, left: bool) -> Vec<u8> {
        let (lines, eol, trail) = if left {
            (&self.lines_l, self.eol_l, self.trail_l)
        } else {
            (&self.lines_r, self.eol_r, self.trail_r)
        };
        let mut s = lines.join(eol);
        if trail && !lines.is_empty() {
            s.push_str(eol);
        }
        s.into_bytes()
    }
}

// ───────────────────────────── Dibujo e interacción ─────────────────────────────

#[derive(Default)]
pub struct DiffAction {
    /// Flecha de un bloque pulsada: (bloque, a_la_derecha).
    pub hunk: Option<(usize, bool)>,
    /// «Pasar selección» elegido en el menú contextual (a_la_derecha).
    pub apply_sel: Option<bool>,
}

enum Ev {
    Click(usize, bool, bool, bool),
    DragStart(usize, bool),
    Over(usize),
    Double(usize),
    Right(usize),
    EndDrag,
    Expand(usize, usize),
}

/// Dibuja las dos columnas y gestiona la selección de líneas
/// (clic, Mayús+clic, Ctrl+clic, arrastre, doble clic = bloque entero).
pub fn paint_diff(ui: &mut Ui, d: &mut DiffView, can_l: bool, can_r: bool) -> DiffAction {
    let dark = ui.visuals().dark_mode;
    let fg = ui.visuals().text_color();
    let dim = ui.visuals().weak_text_color();
    let acc = if dark { Color32::from_rgb(79, 134, 247) } else { Color32::from_rgb(45, 100, 220) };
    let font = FontId::monospace(13.0);
    let a = if dark { 58 } else { 55 };
    let red = Color32::from_rgba_unmultiplied(255, 80, 80, a);
    let green = Color32::from_rgba_unmultiplied(60, 190, 120, a);
    let empty = Color32::from_rgba_unmultiplied(128, 128, 128, 18);
    let selected = Color32::from_rgba_unmultiplied(79, 134, 247, if dark { 60 } else { 50 });
    let gut = if d.editable { GUTTER } else { 2.0 };

    let mut act = DiffAction::default();
    let mut evs: Vec<Ev> = Vec::new();
    let down = ui.input(|i| i.pointer.primary_down());

    // Desplazamiento pedido (ir a una diferencia): se deja la fila con 2 líneas de margen arriba.
    let scroll_off = d
        .scroll_to
        .take()
        .map(|row| d.item_of_row(row).saturating_sub(2) as f32 * DIFF_ROW_H);
    let cur_hunk = d.current_hunk().map(|h| d.hunks[h]);
    let (mut seen_first, mut seen_len) = (d.view_first, d.view_len);

    {
        let dv: &DiffView = &*d;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut area = egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .drag_to_scroll(false); // arrastrar selecciona líneas, no desplaza
            if let Some(off) = scroll_off {
                area = area.vertical_scroll_offset(off);
            }
            area.show_rows(ui, DIFF_ROW_H, dv.items.len(), |ui, range| {
                    seen_first = range.start;
                    seen_len = range.end.saturating_sub(range.start);
                    for vi in range {
                        let i = match dv.items[vi] {
                            Item::Row(i) => i,
                            Item::Gap { start, end } => {
                                let (rect, resp) =
                                    ui.allocate_exact_size(vec2(ui.available_width(), DIFF_ROW_H), Sense::click());
                                let p = ui.painter().clone();
                                let a = if resp.hovered() { 44 } else { 24 };
                                p.rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(128, 128, 128, a));
                                p.text(
                                    rect.center(),
                                    Align2::CENTER_CENTER,
                                    format!("···  {} líneas iguales (clic para mostrarlas)  ···", end - start),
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
                        let sense = if dv.editable { Sense::click_and_drag() } else { Sense::hover() };
                        let (rect, resp) =
                            ui.allocate_exact_size(vec2(ui.available_width(), DIFF_ROW_H), sense);
                        let p = ui.painter().clone();
                        let w = (rect.width() - gut) / 2.0;
                        let lr = Rect::from_min_size(rect.min, vec2(w, DIFF_ROW_H));
                        let gr = Rect::from_min_size(pos2(rect.min.x + w, rect.min.y), vec2(gut, DIFF_ROW_H));
                        let rr = Rect::from_min_size(pos2(rect.min.x + w + gut, rect.min.y), vec2(w, DIFF_ROW_H));
                        let (lbg, rbg) = match row.kind {
                            Kind::Same => (Color32::TRANSPARENT, Color32::TRANSPARENT),
                            Kind::Changed => (red, green),
                            Kind::Removed => (red, empty),
                            Kind::Added => (empty, green),
                        };
                        let app_l = row.l.as_ref().is_some_and(|(n, _)| dv.applied_l.contains(&(n - 1)));
                        let app_r = row.r.as_ref().is_some_and(|(n, _)| dv.applied_r.contains(&(n - 1)));
                        let sp_l = if dv.highlight {
                            row.l.as_ref().and_then(|(n, _)| dv.spans_l.get(n - 1)).and_then(|o| o.as_ref())
                        } else {
                            None
                        };
                        let sp_r = if dv.highlight {
                            row.r.as_ref().and_then(|(n, _)| dv.spans_r.get(n - 1)).and_then(|o| o.as_ref())
                        } else {
                            None
                        };
                        paint_line(&p, lr, lbg, &row.l, app_l, sp_l, dark, fg, dim, &font);
                        paint_line(&p, rr, rbg, &row.r, app_r, sp_r, dark, fg, dim, &font);
                        // Coincidencias de la búsqueda (amarillo) y línea a la que se saltó (contorno)
                        let found = |s: &Search, row: usize| -> (bool, bool) {
                            if !s.open || s.query.is_empty() {
                                return (false, false);
                            }
                            let hit = s.matches.binary_search(&row).is_ok();
                            let cur = s.cur.and_then(|c| s.matches.get(c)).is_some_and(|&r| r == row);
                            (hit, cur)
                        };
                        for (pane, search) in [(lr, &dv.search_l), (rr, &dv.search_r)] {
                            let (hit, cur) = found(search, i);
                            if hit {
                                let a = if cur { 150 } else { 70 };
                                p.rect_filled(pane, 0.0, Color32::from_rgba_unmultiplied(255, 205, 0, a));
                                if cur {
                                    p.rect_stroke(pane, 0.0, Stroke::new(1.5, Color32::from_rgb(255, 190, 0)));
                                }
                            }
                        }
                        if let Some((side_left, mrow)) = dv.goto_mark {
                            if mrow == i {
                                p.rect_stroke(if side_left { lr } else { rr }, 0.0, Stroke::new(2.0, acc));
                            }
                        }
                        if let Some((s, e)) = cur_hunk {
                            if i >= s && i < e {
                                // Contorno de la diferencia actual
                                let c = Color32::from_rgb(240, 160, 40);
                                let h = rect.height();
                                p.rect_filled(Rect::from_min_size(rect.min, vec2(2.0, h)), 0.0, c);
                                p.rect_filled(Rect::from_min_size(pos2(rect.right() - 2.0, rect.top()), vec2(2.0, h)), 0.0, c);
                                if i == s {
                                    p.rect_filled(Rect::from_min_size(rect.min, vec2(rect.width(), 2.0)), 0.0, c);
                                }
                                if i + 1 == e {
                                    p.rect_filled(Rect::from_min_size(pos2(rect.left(), rect.bottom() - 2.0), vec2(rect.width(), 2.0)), 0.0, c);
                                }
                            }
                        }
                        if dv.sel.contains(&i) {
                            p.rect_filled(rect, 0.0, selected);
                        }
                        if !dv.editable {
                            continue;
                        }

                        if row.kind != Kind::Same {
                            p.rect_filled(gr, 0.0, Color32::from_rgba_unmultiplied(128, 128, 128, 14));
                        }

                        // Selección de líneas
                        // ¿El clic fue en el panel izquierdo o en el derecho?
                        let on_left = resp.interact_pointer_pos().map_or(true, |pp| pp.x < rect.center().x);
                        if resp.drag_started() {
                            evs.push(Ev::DragStart(i, on_left));
                        } else if resp.clicked() {
                            let (shift, cmd) = ui.input(|inp| (inp.modifiers.shift, inp.modifiers.command));
                            evs.push(Ev::Click(i, shift, cmd, on_left));
                        }
                        if resp.double_clicked() {
                            evs.push(Ev::Double(i));
                        }
                        if resp.secondary_clicked() {
                            evs.push(Ev::Right(i));
                        }
                        if dv.dragging && down && ui.rect_contains_pointer(rect) {
                            evs.push(Ev::Over(i));
                        }
                        resp.context_menu(|ui| {
                            let has = dv.selection_has_changes();
                            if ui
                                .add_enabled(has && can_r, egui::Button::new("Pasar selección a la derecha"))
                                .clicked()
                            {
                                act.apply_sel = Some(true);
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(has && can_l, egui::Button::new("Pasar selección a la izquierda"))
                                .clicked()
                            {
                                act.apply_sel = Some(false);
                                ui.close_menu();
                            }
                        });

                        // Flechas para pasar el bloque completo
                        if let Ok(h) = dv.hunks.binary_search_by_key(&i, |h| h.0) {
                            let b_right = Rect::from_min_size(pos2(gr.left() + 3.0, gr.top() + 1.0), vec2(24.0, DIFF_ROW_H - 2.0));
                            let b_left = Rect::from_min_size(pos2(gr.left() + 31.0, gr.top() + 1.0), vec2(24.0, DIFF_ROW_H - 2.0));
                            let btns = [
                                (b_right, Icon::ArrowR, true, can_r, "Pasar este bloque a la derecha"),
                                (b_left, Icon::ArrowL, false, can_l, "Pasar este bloque a la izquierda"),
                            ];
                            for (r, glyph, to_right, enabled, tip) in btns {
                                let sense = if enabled { Sense::click() } else { Sense::hover() };
                                let bresp = ui.interact(r, ui.id().with(("hunk", i, to_right)), sense);
                                let hot = enabled && bresp.hovered();
                                let fill = if hot {
                                    acc
                                } else {
                                    Color32::from_rgba_unmultiplied(128, 128, 128, if enabled { 60 } else { 20 })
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
                });
        });
        if dv.dragging && !down {
            evs.push(Ev::EndDrag);
        }
    }

    d.view_first = seen_first;
    d.view_len = seen_len;

    // Aplica los eventos de selección ya fuera del cierre de dibujo.
    for ev in evs {
        match ev {
            Ev::Click(i, shift, cmd, on_left) => {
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
                d.focus_left = on_left;
                d.goto_mark = None;
                d.sel.clear();
                d.sel.insert(i);
                d.anchor = Some(i);
                d.dragging = true;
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
                if let Some(&(s, e)) = d.hunks.iter().find(|h| i >= h.0 && i < h.1) {
                    d.sel.clear();
                    for k in s..e {
                        d.sel.insert(k);
                    }
                    d.anchor = Some(s);
                }
            }
            Ev::Right(i) => {
                if !d.sel.contains(&i) {
                    d.sel.clear();
                    d.sel.insert(i);
                    d.anchor = Some(i);
                }
            }
            Ev::EndDrag => d.dragging = false,
            Ev::Expand(s, e) => {
                d.expanded.push((s, e));
                d.rebuild_view();
            }
        }
    }
    act
}

/// `applied`: la línea se pasó desde el otro lado (se marca en turquesa).
/// `spans`: colores de sintaxis de la línea, si hay.
#[allow(clippy::too_many_arguments)]
fn paint_line(
    p: &Painter,
    r: Rect,
    bg: Color32,
    line: &Option<(usize, String)>,
    applied: bool,
    spans: Option<&Line>,
    dark: bool,
    fg: Color32,
    dim: Color32,
    font: &FontId,
) {
    p.rect_filled(r, 0.0, bg);
    if applied && line.is_some() {
        p.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(0, 190, 200, 36));
        p.rect_filled(Rect::from_min_size(r.min, vec2(3.0, r.height())), 0.0, Color32::from_rgb(0, 190, 200));
    }
    if let Some((n, s)) = line {
        let cy = r.center().y;
        p.text(pos2(r.left() + 40.0, cy), Align2::RIGHT_CENTER, n.to_string(), font.clone(), dim);
        let clip = Rect::from_min_max(pos2(r.left() + 48.0, r.top()), r.right_bottom());
        let pc = p.with_clip_rect(clip);
        match spans {
            Some(sp) if !sp.is_empty() => {
                let mut x = r.left() + 48.0;
                for span in sp.iter() {
                    let col = if dark { span.dark } else { span.light };
                    let galley = pc.layout_no_wrap(span.text.replace('\t', "    "), font.clone(), col);
                    let w = galley.size().x;
                    let h = galley.size().y;
                    pc.galley(pos2(x, cy - h / 2.0), galley, col);
                    x += w;
                    if x > r.right() {
                        break;
                    }
                }
            }
            _ => {
                pc.text(
                    pos2(r.left() + 48.0, cy),
                    Align2::LEFT_CENTER,
                    s.replace('\t', "    "),
                    font.clone(),
                    fg,
                );
            }
        }
    }
}
