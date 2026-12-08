//! Vista única de comparación de archivos (como en Beyond Compare): filas
//! alineadas con números de línea, edición directa en cualquiera de los dos lados
//! y fusión por bloques o líneas seleccionadas, con deshacer/rehacer en memoria.

use crate::analysis::{Eol, FileInfo};
use crate::highlight::{Highlighted, Line};
use crate::icons::{paint_icon, Icon};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Painter, Rect, Sense, Stroke, Ui};
use similar::{capture_diff_slices, Algorithm, DiffOp};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::SystemTime;

const DEFAULT_DIFF_ROW_H: f32 = 19.0;
const GUTTER: f32 = 58.0;
const HISTORY_MAX: usize = 50;
/// Memoria máxima del historial de deshacer/rehacer por vista.
const HISTORY_MAX_BYTES: usize = 64 * 1024 * 1024;
/// Entradas máximas de la caché de resaltado por línea.
const SPAN_CACHE_MAX: usize = 100_000;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Same,
    Changed,
    Removed,
    Added,
}

pub struct Row {
    /// Número de línea (base 1) de cada lado; el texto vive en `lines_l`/`lines_r`.
    pub l: Option<usize>,
    pub r: Option<usize>,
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

fn char_to_byte(s: &str, col: usize) -> usize {
    s.char_indices().nth(col).map_or(s.len(), |(i, _)| i)
}

fn slice_chars(s: &str, a: usize, b: usize) -> String {
    let start = char_to_byte(s, a);
    let end = char_to_byte(s, b);
    s.get(start..end.min(s.len())).unwrap_or("").to_string()
}

/// Ancho en celdas de un carácter (los tabuladores ocupan cuatro).
fn cell_width(c: char) -> usize {
    if c == '\t' { 4 } else { 1 }
}

/// Número de celdas (columnas visuales) de una línea, expandiendo tabuladores.
fn line_cells(s: &str) -> usize {
    s.chars().map(cell_width).sum()
}

/// Columna visual (con tabuladores expandidos) para una columna de caracteres.
fn expanded_col(s: &str, col: usize) -> usize {
    s.chars().take(col).map(cell_width).sum()
}

/// Columna de caracteres (sin expandir) más cercana a una columna visual.
fn original_col(s: &str, xcol: usize) -> usize {
    let mut acc = 0usize;
    for (i, c) in s.chars().enumerate() {
        if acc >= xcol {
            return i;
        }
        acc += cell_width(c);
    }
    s.chars().count()
}

/// Expande tabuladores a cuatro espacios sin copiar si no hay ninguno.
fn expand_tabs(s: &str) -> std::borrow::Cow<'_, str> {
    if s.contains('\t') {
        std::borrow::Cow::Owned(s.replace('\t', "    "))
    } else {
        std::borrow::Cow::Borrowed(s)
    }
}

/// Trabajo de texto con ajuste de líneas, para que el pintado, el cursor y la
/// selección usen exactamente el mismo reparto de líneas visuales.
/// Respeta palabras completas: no parte una palabra por la mitad.
fn wrapped_job(text: &str, font: &FontId, color: Color32, ww: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = ww;
    job.wrap.break_anywhere = false;
    job.append(
        &expand_tabs(text),
        0.0,
        egui::TextFormat {
            font_id: font.clone(),
            color,
            ..Default::default()
        },
    );
    job
}

/// Posición horizontal (en píxeles) de la columna `col` dentro del texto.
fn col_to_x(text: &str, col: usize, cw: f32) -> f32 {
    text.chars().take(col).map(cell_width).sum::<usize>() as f32 * cw
}

/// Columna más cercana a una posición horizontal dentro del texto.
fn x_to_col(text: &str, x: f32, cw: f32) -> usize {
    if x <= 0.0 {
        return 0;
    }
    let mut acc = 0.0;
    for (i, c) in text.chars().enumerate() {
        let w = cell_width(c) as f32 * cw;
        if x < acc + w * 0.5 {
            return i;
        }
        acc += w;
    }
    text.chars().count()
}

fn item_row(it: &Item) -> usize {
    match it {
        Item::Row(i) => *i,
        Item::Gap { start, .. } => *start,
    }
}

/// Límites (en caracteres) de la palabra que está en la columna `col`.
fn word_bounds(text: &str, col: usize) -> (usize, usize) {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    if len == 0 {
        return (0, 0);
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let c = col.min(len.saturating_sub(1));
    if col >= len || !is_word(chars[c]) {
        // Sin palabra: se elige el carácter bajo el cursor.
        return (c, (c + 1).min(len));
    }
    let mut start = c;
    while start > 0 && is_word(chars[start - 1]) {
        start -= 1;
    }
    let mut end = c;
    while end < len && is_word(chars[end]) {
        end += 1;
    }
    (start, end)
}

/// Posición del cursor de edición dentro de la vista alineada.
#[derive(Clone, Copy, Debug)]
pub struct Caret {
    pub left: bool,
    /// Línea base 0 del archivo de ese lado.
    pub line: usize,
    /// Columna en caracteres (no bytes).
    pub col: usize,
    pub anchor_line: usize,
    pub anchor_col: usize,
    /// Columna que se intenta conservar al subir o bajar.
    pub preferred_col: Option<usize>,
}

impl Default for Caret {
    fn default() -> Self {
        Self {
            left: true,
            line: 0,
            col: 0,
            anchor_line: 0,
            anchor_col: 0,
            preferred_col: None,
        }
    }
}

/// Estado del contenido antes de una fusión (para deshacer/rehacer).
struct Snap {
    lines_l: Vec<String>,
    lines_r: Vec<String>,
    applied_l: BTreeSet<usize>,
    applied_r: BTreeSet<usize>,
    eol_l: &'static str,
    eol_r: &'static str,
    trail_l: bool,
    trail_r: bool,
    /// Peso aproximado en bytes, para limitar la memoria del historial.
    bytes: usize,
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
    /// Texto que se edita en cada lado (se sincroniza con `lines_l`/`lines_r`).
    pub buf_l: String,
    pub buf_r: String,
    /// Cursor de edición de la vista alineada (el mismo editor para ver y escribir).
    pub caret: Caret,
    /// Momento de la última edición de texto, para recalcular las diferencias al pausar.
    pub last_edit: Option<f64>,
    /// Sube con cada cambio de contenido; la pestaña lo usa para refrescar el resaltado.
    pub edit_version: u64,
    /// Dar el foco al editor en el próximo dibujo (tras «Ir a línea» o navegar).
    pub focus_editor: bool,
    /// Control de la ráfaga de escritura para agrupar el deshacer.
    typing_time: f64,
    typing_side: bool,
    typing_line: usize,
    /// Texto de referencia (cargado o guardado) para saber si hay cambios pendientes.
    /// Comparar cadenas es mucho más rápido que comparar línea a línea en cada tecla.
    saved_buf_l: String,
    saved_buf_r: String,
    /// Las líneas de edición están desfasadas respecto al buffer (hay que materializarlas).
    lines_stale_l: bool,
    lines_stale_r: bool,
    saved_eol_l: &'static str,
    saved_eol_r: &'static str,
    saved_trail_l: bool,
    saved_trail_r: bool,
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
    /// Mostrar la selección como filas completas (no como selección de texto).
    pub row_sel: bool,
    /// Líneas (base 0) que se pasaron desde el otro lado: se marcan para ver el resultado.
    pub applied_l: BTreeSet<usize>,
    pub applied_r: BTreeSet<usize>,
    /// Mostrar todo el código, o solo las diferencias con `context` líneas alrededor.
    pub show_all: bool,
    pub context: usize,
    /// Ajustar las líneas largas al ancho del panel (word wrap).
    pub wrap: bool,
    /// Desplazamiento horizontal compartido por ambos paneles (en píxeles).
    pub h_off: f32,
    /// Mayor número de celdas por línea de cada lado (para el ancho del desplazamiento horizontal).
    max_cells_l: usize,
    max_cells_r: usize,
    /// Sumas acumuladas de alturas para el ajuste de líneas:
    /// (versión, ancho, prefijos). `prefijos[i]` = altura de las primeras `i` filas.
    wrap_cache: Option<(u64, u32, Arc<Vec<f32>>)>,
    /// Lo que se dibuja: filas y tramos ocultos.
    pub items: Vec<Item>,
    expanded: Vec<(usize, usize)>,
    /// Fila de inicio de la última diferencia a la que se navegó.
    pub nav_row: Option<usize>,
    /// Fila a la que hay que desplazar la vista en el próximo dibujo (navegación).
    pub scroll_to: Option<usize>,
    /// Fila del cursor que quedó fuera de la vista y hay que mostrar.
    caret_scroll: Option<usize>,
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
    /// El arrastre actual selecciona texto (no filas completas).
    text_drag: bool,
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
    fn lines_of(text: &str) -> Vec<String> {
        if text.is_empty() {
            vec![String::new()]
        } else {
            text.lines().map(String::from).collect()
        }
    }

    /// Escribe el texto de un lado reutilizando el buffer (evita reservar en cada tecla).
    fn write_text_of(lines: &[String], trail: bool, out: &mut String) {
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
    fn refresh_buffers(&mut self) {
        Self::write_text_of(&self.lines_l, self.trail_l, &mut self.buf_l);
        Self::write_text_of(&self.lines_r, self.trail_r, &mut self.buf_r);
        self.lines_stale_l = false;
        self.lines_stale_r = false;
    }

    /// Materializa las líneas desde el buffer de edición si quedaron desfasadas.
    fn sync_lines(&mut self, left: bool) {
        let stale = if left { self.lines_stale_l } else { self.lines_stale_r };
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
    fn sync_lines_all(&mut self) {
        self.sync_lines(true);
        self.sync_lines(false);
    }

    /// Recalcula si hay cambios pendientes comparando con lo cargado/guardado.
    /// Compara el texto completo (rápido) en vez de línea a línea en cada tecla.
    fn refresh_dirty(&mut self) {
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
        self.max_cells_l = self.lines_l.iter().map(|s| line_cells(s)).max().unwrap_or(0);
        self.max_cells_r = self.lines_r.iter().map(|s| line_cells(s)).max().unwrap_or(0);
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
            let lines = if left { &self.lines_l } else { &self.lines_r };
            for (i, row) in self.rows.iter().enumerate() {
                let line = if left { row.l } else { row.r };
                if let Some(n) = line {
                    if let Some(t) = lines.get(n - 1) {
                        let hit = if case { t.contains(&needle) } else { t.to_lowercase().contains(&needle) };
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
            return Err("El archivo está vacío".into());
        }
        if n == 0 || n > total {
            return Err(format!("La línea debe estar entre 1 y {total}"));
        }
        let row = self.rows.iter().position(|r| {
            let l = if left { r.l } else { r.r };
            l == Some(n)
        });
        let Some(row) = row else {
            return Err("No se encontró la línea".into());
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

    /// Invalida las alturas cacheadas del ajuste de líneas. Se usa al cambiar
    /// la fuente o el tamaño de la vista de archivos.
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
            for k in s.saturating_sub(ctx)..(e + ctx).min(n) {
                keep[k] = true;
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
                    let keep_mark = !replaced && dest_n.is_some_and(|n| old_applied.contains(&(n - 1)));
                    if replaced || keep_mark {
                        new_applied.insert(idx);
                    }
                }
            }
        }
        let unchanged = if to_right { self.lines_r == out } else { self.lines_l == out };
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

    /// Si el cursor quedó fuera de la parte visible, pide desplazar la vista hasta él.
    fn ensure_caret_visible(&mut self) {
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
            if best.map_or(true, |(d, _)| dist < d) {
                best = Some((dist, i));
            }
        }
        best.map(|(_, i)| i)
    }

    // ───────────── Edición dentro de la vista alineada ─────────────

    fn line_len(&self, left: bool, line: usize) -> usize {
        let lines = if left { &self.lines_l } else { &self.lines_r };
        lines.get(line).map_or(0, |s| s.chars().count())
    }

    /// Ajusta el cursor y el ancla a líneas y columnas existentes.
    pub fn clamp_caret(&mut self) {
        let left = self.caret.left;
        let n = if left { self.lines_l.len() } else { self.lines_r.len() };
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

    fn selection_bounds(&self) -> Option<(usize, usize, usize, usize)> {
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

    fn clear_text_selection(&mut self) {
        self.caret.anchor_line = self.caret.line;
        self.caret.anchor_col = self.caret.col;
    }

    /// Texto seleccionado del lado del cursor.
    pub fn selected_text(&self) -> Option<String> {
        let (l1, c1, l2, c2) = self.selection_bounds()?;
        let lines = if self.caret.left { &self.lines_l } else { &self.lines_r };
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
            let lines = if left { &mut self.lines_l } else { &mut self.lines_r };
            if l1 == l2 {
                let s = lines.get(l1)?.clone();
                lines[l1] = format!("{}{}", slice_chars(&s, 0, c1), slice_chars(&s, c2, usize::MAX));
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
            let spans = if left { &mut self.spans_l } else { &mut self.spans_r };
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
        if !self.editable {
            return;
        }
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        if text.is_empty() {
            return;
        }
        self.clamp_caret();
        let left = self.caret.left;
        let mut structural = self.selection_bounds().is_some_and(|(l1, _, l2, _)| l1 != l2);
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
            let lines = if left { &mut self.lines_l } else { &mut self.lines_r };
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
        if !self.editable {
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
                let lines = if left { &mut self.lines_l } else { &mut self.lines_r };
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
                let lines = if left { &mut self.lines_l } else { &mut self.lines_r };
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
        if !self.editable {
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
                let lines = if left { &mut self.lines_l } else { &mut self.lines_r };
                if let Some(s) = lines.get_mut(line) {
                    let a = char_to_byte(s, col);
                    let b = char_to_byte(s, col + 1);
                    s.replace_range(a..b, "");
                }
            }
        } else {
            let count = if left { self.lines_l.len() } else { self.lines_r.len() };
            if line + 1 >= count {
                return;
            }
            self.push_edit_history(left, now);
            {
                let lines = if left { &mut self.lines_l } else { &mut self.lines_r };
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
        if !self.editable {
            return;
        }
        // No se puede ampliar una selección cambiando de archivo.
        let extend = extend && self.caret.left == left;
        self.caret.left = left;
        self.focus_left = left;
        let n = if left { self.lines_l.len() } else { self.lines_r.len() };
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
        let n = if left { self.lines_l.len() } else { self.lines_r.len() };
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
        if !extend {
            if self.selection_bounds().is_some() {
                self.collapse_to(delta > 0);
                return;
            }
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
            let count = if self.caret.left { self.lines_l.len() } else { self.lines_r.len() };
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
        let n = if left { self.lines_l.len() } else { self.lines_r.len() };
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
        let n = if left { self.lines_l.len() } else { self.lines_r.len() };
        let line = if start { 0 } else { n.saturating_sub(1) };
        let col = if start { 0 } else { self.line_len(left, line) };
        self.set_caret_pos(line, col, extend);
        self.caret.preferred_col = None;
    }

    fn line_edge(&mut self, start: bool, extend: bool) {
        let col = if start { 0 } else { self.line_len(self.caret.left, self.caret.line) };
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
        let text: Vec<char> = lines.get(line).map(|s| s.chars().collect()).unwrap_or_default();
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
            let lines = if self.caret.left { &self.lines_l } else { &self.lines_r };
            lines.get(self.caret.line).cloned().unwrap_or_default()
        });
        ui.ctx().copy_text(text);
    }

    fn cut_selection(&mut self, ui: &Ui, now: f64) {
        if self.selection_bounds().is_none() {
            return;
        }
        self.copy_selection(ui);
        let left = self.caret.left;
        let (l1, _, l2, _) = self.selection_bounds().unwrap();
        self.push_edit_history(left, now);
        self.delete_selection_raw();
        self.after_edit(left, l1 != l2, now);
    }

    /// Procesa teclado y portapapeles cuando el editor tiene el foco.
    pub fn handle_editor_keys(&mut self, ui: &Ui, focused: bool) {
        if !focused || !self.editable {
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
                egui::Event::Key { key, pressed: true, modifiers, .. } => {
                    // Alt+Flecha y otras combinaciones son atajos globales de la pestaña.
                    if modifiers.alt {
                        continue;
                    }
                    let shift = modifiers.shift;
                    let handled = if modifiers.command {
                        match key {
                            egui::Key::A => { self.select_all(); true }
                            egui::Key::C => { self.copy_selection(ui); true }
                            egui::Key::X => { self.cut_selection(ui, now); true }
                            egui::Key::Home => { self.doc_edge(true, shift); true }
                            egui::Key::End => { self.doc_edge(false, shift); true }
                            egui::Key::ArrowLeft => { self.word_h(false, shift); true }
                            egui::Key::ArrowRight => { self.word_h(true, shift); true }
                            egui::Key::ArrowUp => { self.paragraph_v(true, shift); true }
                            egui::Key::ArrowDown => { self.paragraph_v(false, shift); true }
                            _ => false,
                        }
                    } else {
                        match key {
                            egui::Key::ArrowLeft => { self.move_h(-1, shift); true }
                            egui::Key::ArrowRight => { self.move_h(1, shift); true }
                            egui::Key::ArrowUp => { self.move_v(-1, shift); true }
                            egui::Key::ArrowDown => { self.move_v(1, shift); true }
                            egui::Key::Home => { self.line_edge(true, shift); true }
                            egui::Key::End => { self.line_edge(false, shift); true }
                            egui::Key::PageUp => {
                                self.move_v(-(self.view_len.max(5) as isize), shift);
                                true
                            }
                            egui::Key::PageDown => {
                                self.move_v(self.view_len.max(5) as isize, shift);
                                true
                            }
                            egui::Key::Backspace => { self.backspace(now); true }
                            egui::Key::Delete => { self.delete_forward(now); true }
                            egui::Key::Enter => { self.insert_text("\n", now); true }
                            egui::Key::Tab => { self.insert_text("\t", now); true }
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

    /// Recalcula las diferencias tras una pausa al escribir.
    pub fn refresh_diff(&mut self) {
        self.recompute();
        self.last_edit = None;
    }

    // ───────────── Deshacer / rehacer en memoria ─────────────

    fn snap(&self) -> Snap {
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
    fn trim_history(&mut self) {
        let over = |v: &[Snap]| -> bool {
            v.len() > HISTORY_MAX
                || v.iter().map(|s| s.bytes).sum::<usize>() > HISTORY_MAX_BYTES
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
        if let Some(prev) = self.history.pop() {
            let cur = self.snap();
            self.future.push(cur);
            self.trim_history();
            self.restore(prev);
        }
    }

    pub fn redo(&mut self) {
        if let Some(next) = self.future.pop() {
            let cur = self.snap();
            self.history.push(cur);
            self.trim_history();
            self.restore(next);
        }
    }

    /// Se guardó un lado: ya no hay cambios pendientes en él.
    pub fn mark_saved(&mut self, left: bool) {
        self.sync_lines_all();
        if left {
            self.saved_buf_l = self.buf_l.clone();
            self.saved_eol_l = self.eol_l;
            self.saved_trail_l = self.trail_l;
            self.exists_l = true;
        } else {
            self.saved_buf_r = self.buf_r.clone();
            self.saved_eol_r = self.eol_r;
            self.saved_trail_r = self.trail_r;
            self.exists_r = true;
        }
        self.refresh_dirty();
        // Lo guardado se deshace desde el historial de guardados, no desde aquí.
        self.history.clear();
        self.future.clear();
        self.typing_time = f64::NEG_INFINITY;

        // Los metadatos pasan a reflejar lo que se escribió.
        let len = self.bytes(left).len() as u64;
        let (n, eol, trail) = if left {
            (self.lines_l.len(), self.eol_l, self.trail_l)
        } else {
            (self.lines_r.len(), self.eol_r, self.trail_r)
        };
        let has_eol = n > 1 || (n == 1 && trail);
        let new_eol = if has_eol { Eol::from_style(eol) } else { Eol::Sin };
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

    /// Sustituye el contenido de un lado con lo que hay ahora en disco.
    /// El otro lado conserva sus ediciones y su estado «sin guardar».
    pub fn reload_side(
        &mut self,
        left: bool,
        text: &str,
        exists: bool,
        info: Option<FileInfo>,
        utf8: bool,
    ) {
        self.sync_lines_all();
        let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let trail = text.ends_with('\n');
        let lines = Self::lines_of(text);
        if left {
            self.lines_l = lines;
            self.eol_l = eol;
            self.trail_l = trail;
            self.saved_eol_l = eol;
            self.saved_trail_l = trail;
            self.exists_l = exists;
            self.info_l = info;
            self.applied_l.clear();
        } else {
            self.lines_r = lines;
            self.eol_r = eol;
            self.trail_r = trail;
            self.saved_eol_r = eol;
            self.saved_trail_r = trail;
            self.exists_r = exists;
            self.info_r = info;
            self.applied_r.clear();
        }
        if !utf8 {
            self.editable = false;
        }
        self.refresh_buffers();
        // Solo el lado recargado pasa a ser la nueva referencia sin cambios.
        if left {
            self.saved_buf_l = self.buf_l.clone();
        } else {
            self.saved_buf_r = self.buf_r.clone();
        }
        self.refresh_dirty();
        self.sel.clear();
        self.anchor = None;
        self.nav_row = None;
        self.history.clear();
        self.future.clear();
        self.typing_time = f64::NEG_INFINITY;
        self.edit_version = self.edit_version.wrapping_add(1);
        self.clamp_caret();
        self.recompute();
    }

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
                return Some(Eol::from_style(if left { self.eol_l } else { self.eol_r }));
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
            .map_or(true, |i| i.eol == Eol::from_style(eol) || i.eol == Eol::Sin);
        if cur == eol && uniform {
            return;
        }
        self.push_history();
        if left {
            self.eol_l = eol;
        } else {
            self.eol_r = eol;
        }
        self.refresh_dirty();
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
        } else {
            self.trail_r = on;
        }
        // El salto final es parte del texto que se guarda: se regenera el buffer.
        self.refresh_buffers();
        self.refresh_dirty();
        self.recompute();
        self.edit_version = self.edit_version.wrapping_add(1);
    }

    fn push_history(&mut self) {
        let snap = self.snap();
        self.history.push(snap);
        self.trim_history();
        self.future.clear();
        // La siguiente edición de texto abre una ráfaga nueva de deshacer.
        self.typing_time = f64::NEG_INFINITY;
    }

    // ───────────── Resaltado de sintaxis ─────────────

    /// Guarda los colores calculados al cargar los archivos.
    pub fn set_highlight(&mut self, l: Option<Highlighted>, r: Option<Highlighted>) {
        self.span_cache.clear();
        if let Some(h) = l {
            self.syntax_l = Some(h.syntax);
            for (text, spans) in self.lines_l.iter().zip(h.lines) {
                if self.span_cache.len() >= SPAN_CACHE_MAX {
                    break;
                }
                self.span_cache.insert(text.clone(), spans);
            }
        }
        if let Some(h) = r {
            self.syntax_r = Some(h.syntax);
            for (text, spans) in self.lines_r.iter().zip(h.lines) {
                if self.span_cache.len() >= SPAN_CACHE_MAX {
                    break;
                }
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
        let (buf, eol) = if left {
            (&self.buf_l, self.eol_l)
        } else {
            (&self.buf_r, self.eol_r)
        };
        if eol == "\n" {
            buf.clone().into_bytes()
        } else {
            buf.replace('\n', eol).into_bytes()
        }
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
    /// Clic en el texto: (izquierda, línea, columna, ampliar).
    CaretClick(bool, usize, usize, bool),
    /// Inicio de arrastre de texto: (izquierda, línea, columna).
    CaretStart(bool, usize, usize),
    /// Arrastre de texto: (izquierda, línea, columna).
    CaretMove(bool, usize, usize),
    Over(usize),
    Double(usize),
    Right(usize),
    EndDrag,
    Expand(usize, usize),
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
    let dark = ui.visuals().dark_mode;
    let fg = ui.visuals().text_color();
    let dim = ui.visuals().weak_text_color();
    let acc = if dark { Color32::from_rgb(79, 134, 247) } else { Color32::from_rgb(45, 100, 220) };
    let row_h = (DEFAULT_DIFF_ROW_H + (font.size - 13.0) * 1.5).max(DEFAULT_DIFF_ROW_H);
    let a = if dark { 58 } else { 55 };
    let red = Color32::from_rgba_unmultiplied(255, 80, 80, a);
    let green = Color32::from_rgba_unmultiplied(60, 190, 120, a);
    let empty = Color32::from_rgba_unmultiplied(128, 128, 128, 18);
    let selected = Color32::from_rgba_unmultiplied(79, 134, 247, if dark { 60 } else { 50 });
    let text_sel_bg = Color32::from_rgba_unmultiplied(79, 134, 247, if dark { 90 } else { 70 });
    // La columna de números crece con la fuente para no invadir el texto.
    let gut = if d.editable {
        GUTTER.max(font.size * 3.4)
    } else {
        2.0
    };
    let text_off = if d.editable {
        (gut - 10.0).max(38.0)
    } else {
        48.0
    };
    let focus_id = ui.id().with("diff_editor_focus");
    // Hay que registrar el foco como un widget de este fotograma; si no, egui lo
    // descarta al final del pase y el teclado deja de llegar al editor.
    let editor_rect = ui.available_rect_before_wrap();
    let _focus_slot = ui.interact(editor_rect, focus_id, egui::Sense::focusable_noninteractive());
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
    d.handle_editor_keys(ui, focused);
    // Ancho real de una celda alineada al píxel. `glyph_width` devuelve el avance
    // sin redondear y acumulaba un desfase del cursor a lo largo de la línea.
    let cw = ui.fonts(|f| f.layout_no_wrap("0000".to_owned(), font.clone(), Color32::WHITE).size().x / 4.0);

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
                            Some(t) if !t.is_empty() => ui
                                .fonts(|f| {
                                    f.layout_job(wrapped_job(t, font, Color32::WHITE, ww))
                                })
                                .size()
                                .y,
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
                                p.rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(128, 128, 128, a));
                                p.text(
                                    pos2(ui.clip_rect().center().x, rect.center().y),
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
                            ui.allocate_exact_size(vec2(row_w, h), sense);
                        let p = ui.painter().clone();
                        let w = (rect.width() - gut) / 2.0;
                        let lr = Rect::from_min_size(rect.min, vec2(w, h));
                        let gr = Rect::from_min_size(pos2(rect.min.x + w, rect.min.y), vec2(gut, h));
                        let rr = Rect::from_min_size(pos2(rect.min.x + w + gut, rect.min.y), vec2(w, h));
                        let (lbg, rbg) = match row.kind {
                            Kind::Same => (Color32::TRANSPARENT, Color32::TRANSPARENT),
                            Kind::Changed => (red, green),
                            Kind::Removed => (red, empty),
                            Kind::Added => (empty, green),
                        };
                        let app_l = row.l.is_some_and(|n| dv.applied_l.contains(&(n - 1)));
                        let app_r = row.r.is_some_and(|n| dv.applied_r.contains(&(n - 1)));
                        let sp_l = if dv.highlight {
                            row.l.and_then(|n| dv.spans_l.get(n - 1)).and_then(|o| o.as_ref())
                        } else {
                            None
                        };
                        let sp_r = if dv.highlight {
                            row.r.and_then(|n| dv.spans_r.get(n - 1)).and_then(|o| o.as_ref())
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
                            let Some((l1, c1, l2, c2)) = sel else { continue };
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
                                let galley = p.layout_job(wrapped_job(
                                    text,
                                    font,
                                    Color32::WHITE,
                                    ww,
                                ));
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
                        paint_line(&p, lr, lbg, lno.zip(ltxt), app_l, sp_l, dark, fg, dim, font, text_off, wrap_w, x_off);
                        paint_line(&p, rr, rbg, rno.zip(rtxt), app_r, sp_r, dark, fg, dim, font, text_off, wrap_w, x_off);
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
                                    p.rect_stroke(pane, 0.0, Stroke::new(1.5_f32, Color32::from_rgb(255, 190, 0)));
                                }
                            }
                        }
                        if let Some((side_left, mrow)) = dv.goto_mark {
                            if mrow == i {
                                p.rect_stroke(if side_left { lr } else { rr }, 0.0, Stroke::new(2.0_f32, acc));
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
                        if !dv.editable {
                            continue;
                        }

                        if row.kind != Kind::Same {
                            p.rect_filled(gr, 0.0, Color32::from_rgba_unmultiplied(128, 128, 128, 14));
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
                        let (shift, cmd) = ui.input(|inp| (inp.modifiers.shift, inp.modifiers.command));
                        let on_left = press.map_or(true, |pp| pp.x < rect.center().x);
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
                                    f.layout_job(wrapped_job(
                                        t,
                                        font,
                                        Color32::WHITE,
                                        ww,
                                    ))
                                });
                                let local = vec2(
                                    pos.x - (pane.left() + text_off),
                                    pos.y - (pane.top() + 2.0),
                                );
                                let cur = galley.cursor_from_pos(local);
                                original_col(t, cur.ccursor.index)
                            } else {
                                x_to_col(
                                    t,
                                    pos.x - (pane.left() + text_off) + x_off,
                                    cw,
                                )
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
                            let b_right = Rect::from_min_size(pos2(gr.left() + 3.0, gr.top() + 1.0), vec2(24.0, row_h - 2.0));
                            let b_left = Rect::from_min_size(pos2(gr.left() + 31.0, gr.top() + 1.0), vec2(24.0, row_h - 2.0));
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
        paint_hbar(ui, left_rect, &mut d.h_off, max_off, ui.id().with("hbar_izq"));
        paint_hbar(ui, right_rect, &mut d.h_off, max_off, ui.id().with("hbar_der"));
    }

    d.view_first = seen_first;
    d.view_len = seen_len;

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
    act
}

/// `applied`: la línea se pasó desde el otro lado (se marca en turquesa).
/// `spans`: colores de sintaxis de la línea, si hay.
#[allow(clippy::too_many_arguments)]
fn paint_line(
    p: &Painter,
    r: Rect,
    bg: Color32,
    line: Option<(usize, &str)>,
    applied: bool,
    spans: Option<&Line>,
    dark: bool,
    fg: Color32,
    dim: Color32,
    font: &FontId,
    text_off: f32,
    wrap: Option<f32>,
    x_off: f32,
) {
    p.rect_filled(r, 0.0, bg);
    if applied && line.is_some() {
        p.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(0, 190, 200, 36));
        p.rect_filled(Rect::from_min_size(r.min, vec2(3.0, r.height())), 0.0, Color32::from_rgb(0, 190, 200));
    }
    if let Some((n, s)) = line {
        let num_right = r.left() + text_off - 8.0;
        let (num_pos, num_align) = if wrap.is_some() {
            (pos2(num_right, r.top() + 2.0), Align2::RIGHT_TOP)
        } else {
            (pos2(num_right, r.center().y), Align2::RIGHT_CENTER)
        };
        p.text(num_pos, num_align, n.to_string(), font.clone(), dim);
        let text_x = r.left() + text_off - x_off;
        let clip = Rect::from_min_max(pos2(r.left() + text_off, r.top()), r.right_bottom());
        let pc = p.with_clip_rect(clip);
        if let Some(ww) = wrap {
            let mut job = egui::text::LayoutJob::default();
            job.wrap.max_width = ww;
            job.wrap.break_anywhere = false;
            match spans {
                Some(sp) if !sp.is_empty() => {
                    for span in sp.iter() {
                        let col = if dark { span.dark } else { span.light };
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
                            color: fg,
                            ..Default::default()
                        },
                    );
                }
            }
            let galley = pc.layout_job(job);
            pc.galley(pos2(text_x, r.top() + 2.0), galley, fg);
            return;
        }
        match spans {
            Some(sp) if !sp.is_empty() => {
                let mut x = text_x;
                for span in sp.iter() {
                    let col = if dark { span.dark } else { span.light };
                    let galley = pc.layout_no_wrap(expand_tabs(&span.text).into_owned(), font.clone(), col);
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
                    fg,
                );
            }
        }
    }
}

/// Barra de desplazamiento horizontal propia de un panel. El desplazamiento
/// es compartido, así que mover una barra mueve el texto de ambos paneles.
fn paint_hbar(ui: &mut Ui, rect: Rect, off: &mut f32, max_off: f32, id: egui::Id) {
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
fn wrapped_selection_rects(galley: &egui::Galley, a: usize, b: usize) -> Vec<Rect> {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Cargar y volcar sin editar devuelve exactamente el mismo contenido.
    #[test]
    fn carga_y_volcado_sin_cambios() {
        for text in ["", "a", "a\n", "a\n\n", "\n", "\n\n", "a\r\nb\r\n"] {
            let d = DiffView::from_texts(text, text, true, true, true);
            assert_eq!(String::from_utf8(d.bytes(true)).unwrap(), text);
            assert_eq!(String::from_utf8(d.bytes(false)).unwrap(), text);
            assert!(!d.dirty_l && !d.dirty_r);
        }
    }

    /// La edición directa en la vista alineada actualiza el texto, el cursor y los cambios.
    #[test]
    fn edicion_en_la_vista_alineada() {
        let mut d = DiffView::from_texts("uno\ndos\n", "uno\ndos\n", true, true, true);
        d.set_caret(true, 0, 3, false);
        d.insert_text(" tres", 0.0);
        assert!(d.dirty_l && !d.dirty_r);
        assert_eq!(d.buf_l, "uno tres\ndos\n");
        assert_eq!(d.caret.line, 0);
        assert_eq!(d.caret.col, 8);

        d.refresh_diff();
        assert_eq!(d.total_lines(true), 2);
        assert!(d.removed > 0);
    }

    /// Intro parte la línea y Retroceso al principio la vuelve a unir.
    #[test]
    fn intro_y_retroceso() {
        let mut d = DiffView::from_texts("uno\ndos\n", "uno\ndos\n", true, true, true);
        d.set_caret(true, 0, 3, false);
        d.insert_text("\n", 0.0);
        assert_eq!(d.buf_l, "uno\n\ndos\n");
        assert_eq!(d.caret.line, 1);
        assert_eq!(d.caret.col, 0);
        d.backspace(0.1);
        assert_eq!(d.buf_l, "uno\ndos\n");
        assert_eq!(d.caret.line, 0);
        assert_eq!(d.caret.col, 3);
        assert!(!d.dirty_l);
    }

    /// La selección de texto se puede reemplazar y deshacer.
    #[test]
    fn seleccion_reemplazo_y_deshacer() {
        let mut d = DiffView::from_texts("uno\ndos\n", "uno\ndos\n", true, true, true);
        d.set_caret(true, 0, 0, false);
        d.set_caret(true, 1, 3, true);
        assert_eq!(d.selected_text().as_deref(), Some("uno\ndos"));
        d.insert_text("X", 0.0);
        assert_eq!(d.buf_l, "X\n");
        d.undo();
        assert_eq!(d.buf_l, "uno\ndos\n");
    }

    /// La primera pulsación de una ráfaga ya se puede deshacer.
    #[test]
    fn deshacer_la_primera_tecla() {
        let mut d = DiffView::from_texts("uno\n", "uno\n", true, true, true);
        d.set_caret(true, 0, 0, false);
        d.insert_text("X", 100.0);
        assert_eq!(d.buf_l, "Xuno\n");
        assert!(d.can_undo());
        d.undo();
        assert_eq!(d.buf_l, "uno\n");
    }

    /// El salto de línea final se refleja en el buffer y se puede deshacer.
    #[test]
    fn salto_final_en_el_editor() {
        let mut d = DiffView::from_texts("a", "a", true, true, true);
        d.set_trailing(true, true);
        assert!(d.dirty_l);
        assert_eq!(d.buf_l, "a\n");
        assert_eq!(d.bytes(true), b"a\n");
        d.set_trailing(true, false);
        assert!(!d.dirty_l);
        assert_eq!(d.buf_l, "a");
    }

    /// La vista alineada editable procesa el teclado y repinta sin fallar.
    #[test]
    fn la_vista_editable_responde_al_teclado() {
        let mut d = DiffView::from_texts("uno\ndos\n", "uno\ndos\n", true, true, true);
        let ctx = egui::Context::default();
        let mut first = true;
        let mut run = |d: &mut DiffView, events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))),
                events,
                ..Default::default()
            };
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let focus_id = ui.id().with("diff_editor_focus");
                    if first {
                        ui.memory_mut(|m| m.request_focus(focus_id));
                        first = false;
                    }
                    let _ = paint_diff(ui, d, true, true);
                });
            });
        };
        run(&mut d, vec![egui::Event::Text("X".into())]);
        assert_eq!(d.buf_l, "Xuno\ndos\n");
        assert!(d.dirty_l);
        run(
            &mut d,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }],
        );
        assert_eq!(d.buf_l, "X\nuno\ndos\n");
        run(
            &mut d,
            vec![egui::Event::Key {
                key: egui::Key::Backspace,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }],
        );
        assert_eq!(d.buf_l, "Xuno\ndos\n");
        d.set_caret(false, 1, 3, false);
        run(&mut d, vec![egui::Event::Text("!".into())]);
        assert_eq!(d.buf_r, "uno\ndos!\n");
        assert!(d.dirty_r);
        // La selección de texto y los tramos ocultos también se dibujan sin fallar.
        d.set_caret(true, 0, 1, false);
        d.set_caret(true, 1, 2, true);
        run(&mut d, vec![]);
        d.set_view(false, 1);
        run(&mut d, vec![]);
    }

    /// Columnas con tabuladores y ajuste de líneas en varias filas visuales.
    #[test]
    fn ajuste_de_lineas_y_columnas() {
        assert_eq!(line_cells("\tx"), 5);
        assert_eq!(expanded_col("\tab", 1), 4);
        assert_eq!(original_col("\tab", 4), 1);

        let long = "palabra ".repeat(80);
        let mut d = DiffView::from_texts(
            &format!("{long}\n"),
            &format!("{long}\n"),
            true,
            true,
            true,
        );
        assert!(d.max_cells_l >= 640);
        d.wrap = true;
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = paint_diff(ui, &mut d, true, true);
            });
        });
        let (_, _, hs) = d.wrap_cache.as_ref().expect("sin caché de alturas");
        let primera = hs[1] - hs[0];
        assert!(
            primera > DEFAULT_DIFF_ROW_H * 2.0,
            "la línea larga debe ocupar varias filas visuales: {primera}"
        );
        // Con ajuste activo no queda desplazamiento horizontal.
        d.h_off = 120.0;
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = paint_diff(ui, &mut d, true, true);
            });
        });
        assert_eq!(d.h_off, 0.0, "con word wrap no hay desplazamiento horizontal");

        // Sin ajuste el desplazamiento se limita al ancho real del texto.
        d.wrap = false;
        d.h_off = 1.0e9;
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = paint_diff(ui, &mut d, true, true);
            });
        });
        assert!(d.h_off < 1.0e9 && d.h_off >= 0.0, "desplazamiento sin límite");
    }

    /// El doble clic elige la palabra bajo el cursor.
    #[test]
    fn seleccion_de_palabra() {        assert_eq!(word_bounds("hola mundo", 1), (0, 4));
        assert_eq!(word_bounds("hola mundo", 6), (5, 10));
        assert_eq!(word_bounds("  x_1 +", 3), (2, 5));
        assert_eq!(word_bounds("", 0), (0, 0));
    }

    /// Sobre la barra de pestañas (encima de las filas del diff) no debe
    /// mostrarse el cursor de texto: antes se activaba por mirar solo la X.
    #[test]
    fn el_cursor_sobre_la_barra_no_es_de_texto() {
        let mut d = DiffView::from_texts("uno\ndos\n", "uno\ndos\n", true, true, true);
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
            events: vec![egui::Event::PointerMoved(pos2(200.0, 10.0))],
            ..Default::default()
        };
        let out = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                // Simula la barra de pestañas encima de las filas.
                ui.add_space(40.0);
                let _ = paint_diff(ui, &mut d, true, true);
            });
        });
        assert_ne!(
            out.platform_output.cursor_icon,
            egui::CursorIcon::Text,
            "sobre la barra de pestañas no debe mostrarse el cursor de texto"
        );
    }

    /// La posición del cursor coincide con el ancho real del texto dibujado.
    #[test]
    fn cursor_coincide_con_el_texto() {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |_ui| {});
        });
        let font = FontId::monospace(13.0);
        let (cw, w_abc, w_tab) = ctx.fonts(|f| {
            let cw = f.layout_no_wrap("0000".into(), font.clone(), Color32::WHITE).size().x / 4.0;
            let abc = f.layout_no_wrap("abc".into(), font.clone(), Color32::WHITE).size().x;
            let tab = f.layout_no_wrap("a    b".into(), font.clone(), Color32::WHITE).size().x;
            (cw, abc, tab)
        });
        assert!((col_to_x("abc", 3, cw) - w_abc).abs() < 0.01);
        assert!((col_to_x("a\tb", 3, cw) - w_tab).abs() < 0.01);
    }

    /// Las columnas de texto cuentan tabuladores y caracteres multibyte.
    #[test]
    fn columnas_de_texto() {
        assert_eq!(x_to_col("abc", 0.0, 8.0), 0);
        assert_eq!(x_to_col("abc", 19.0, 8.0), 2);
        assert_eq!(x_to_col("a\tb", 34.0, 8.0), 2);
        assert_eq!(col_to_x("a\tb", 2, 8.0), 40.0);
        assert_eq!(col_to_x("año", 2, 8.0), 16.0);
    }

    /// Ctrl+flechas no mueven el foco a los botones: siguen editando y seleccionando.
    #[test]
    fn ctrl_flechas_conservan_el_foco() {
        let mut d = DiffView::from_texts("uno\ndos\n\ntres\n", "uno\ndos\n\ntres\n", true, true, true);
        let ctx = egui::Context::default();
        let mut first = true;
        let mut run = |d: &mut DiffView, events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))),
                events,
                ..Default::default()
            };
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let focus_id = ui.id().with("diff_editor_focus");
                    if first {
                        ui.memory_mut(|m| m.request_focus(focus_id));
                        first = false;
                    }
                    let _ = paint_diff(ui, d, true, true);
                });
            });
        };
        // Un fotograma para ganar el foco y fijar el filtro de teclado.
        run(&mut d, vec![]);
        let focus_before = ctx.memory(|m| m.focused());
        assert!(focus_before.is_some());
        d.set_caret(true, 1, 3, false);
        run(
            &mut d,
            vec![egui::Event::Key {
                key: egui::Key::ArrowUp,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers { command: true, shift: true, ..Default::default() },
            }],
        );
        assert_eq!(d.selected_text().as_deref(), Some("uno\ndos"));
        assert_eq!(ctx.memory(|m| m.focused()), focus_before);
    }

    #[test]
    fn cursor_de_las_barras_coincide() {
        let text = (0..200)
            .map(|i| format!("linea {i} {}", "x".repeat(100)))
            .collect::<Vec<_>>()
            .join("\n");
        let mut d = DiffView::from_texts(&text, &text, true, true, true);
        let ctx = egui::Context::default();
        let frame = |d: &mut DiffView, events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
                events,
                ..Default::default()
            };
            ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = paint_diff(ui, d, true, true);
                });
            })
        };
        // Barra vertical de egui.
        let out = frame(&mut d, vec![egui::Event::PointerMoved(pos2(796.0, 300.0))]);
        let vertical = out.platform_output.cursor_icon;
        // Barra horizontal propia (abajo, dentro del panel izquierdo).
        let out = frame(&mut d, vec![egui::Event::PointerMoved(pos2(100.0, 592.0))]);
        let horizontal = out.platform_output.cursor_icon;
        assert_eq!(
            horizontal, vertical,
            "el cursor de la barra horizontal debe coincidir con el de la vertical"
        );
    }

    /// El ajuste de líneas mueve palabras completas, sin partir letras.
    #[test]
    fn word_wrap_respeta_palabras_completas() {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            let font = FontId::monospace(13.0);
            let text = "uno dos tres cuatro cinco seis siete ocho nueve diez once doce trece";
            let job = wrapped_job(text, &font, Color32::WHITE, 120.0);
            let galley = ctx.fonts(|f| f.layout_job(job));
            assert!(
                galley.rows.len() > 1,
                "el texto debe ocupar varias líneas"
            );
            let chars: Vec<char> = text.chars().collect();
            let mut idx = 0usize;
            for (ri, row) in galley.rows.iter().enumerate() {
                if ri > 0 {
                    let prev = chars[idx - 1];
                    let first = chars[idx];
                    assert!(
                        prev.is_whitespace() || first.is_whitespace(),
                        "se partió una palabra al inicio de la línea visual {ri}"
                    );
                }
                idx += row.glyphs.len();
            }
        });
    }

    /// Guardar fija el estado actual como referencia.
    #[test]
    fn guardar_limpia_los_cambios() {        let mut d = DiffView::from_texts("a\n", "a\n", true, true, true);
        d.set_caret(false, 0, 1, false);
        d.insert_text("\nb", 0.0);
        assert_eq!(d.buf_r, "a\nb\n");
        assert!(d.dirty_r);
        d.mark_saved(false);
        assert!(!d.dirty_r);
        assert_eq!(d.total_lines(false), 2);
    }
}
