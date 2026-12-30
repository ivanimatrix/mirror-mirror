//! Vista única de comparación de archivos (como en Beyond Compare): filas
//! alineadas con números de línea, edición directa en cualquiera de los dos lados
//! y fusión por bloques o líneas seleccionadas, con deshacer/rehacer en memoria.

use crate::analysis::{Encoding, FileInfo};
use crate::highlight::Line;
use eframe::egui::{self, Color32, FontId};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

const DEFAULT_DIFF_ROW_H: f32 = 19.0;
const HISTORY_MAX: usize = 50;
/// Memoria máxima del historial de deshacer/rehacer por vista.
const HISTORY_MAX_BYTES: usize = 64 * 1024 * 1024;
/// Entradas máximas de la caché de resaltado por línea.
const SPAN_CACHE_MAX: usize = 100_000;

/// Segmentos intralínea cacheados para un par de líneas.
type IntraCache =
    HashMap<(u64, u64), (Arc<Vec<intraline::DiffSpan>>, Arc<Vec<intraline::DiffSpan>>)>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DiffViewMode {
    #[default]
    SideBySide,
    Unified,
    /// Una sola columna compacta: solo diferencias, con contexto plegable.
    Inline,
}

/// Estrategia de comparación de líneas. La selección del algoritmo está
/// desacoplada del alineamiento de bloques modificados y de la presentación.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DiffAlgorithm {
    /// Predeterminado: rápido y con diffs legibles (imara-diff).
    #[default]
    Histogram,
    /// Alternativa general de diff mínimo (imara-diff).
    Myers,
    /// Anclajes en líneas únicas: útil en refactorizaciones y bloques reordenados.
    Patience,
}

impl DiffAlgorithm {
    pub fn label(self) -> &'static str {
        match self {
            Self::Histogram => "Histogram",
            Self::Myers => "Myers",
            Self::Patience => "Patience",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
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
    /// Número de línea (base 1) del bloque equivalente en el archivo opuesto.
    pub moved_peer_line: Option<usize>,
    /// La fila forma parte de un bloque que se ha movido de sitio.
    pub is_moved: bool,
    /// El movimiento se detectó por similitud (no exacto): es ambiguo y no
    /// debe tratarse como seguro.
    pub moved_fuzzy: bool,
}

/// Elemento visible de la lista: una fila, o un tramo de filas iguales ocultas.
#[derive(Clone, Copy)]
pub enum Item {
    Row(usize),
    /// Filas `[start, end)` iguales que no se muestran (modo «Solo diferencias»).
    Gap {
        start: usize,
        end: usize,
    },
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
    if c == '\t' {
        4
    } else {
        1
    }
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
    /// Pares de rangos (izquierdo, derecho) de cada bloque movido detectado.
    pub(in crate::diffview) moved_pairs: Vec<moved::MovedPair>,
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
    /// Codificación actual con la que se guardará cada lado.
    pub encoding_l: Encoding,
    pub encoding_r: Encoding,
    /// Codificación con la que se cargó/guardó cada lado por última vez.
    saved_encoding_l: Encoding,
    saved_encoding_r: Encoding,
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
    /// Disposición de la vista: dos paneles o una única columna unificada.
    pub view_mode: DiffViewMode,
    /// Colapsar los tramos largos de líneas idénticas.
    pub fold_unchanged: bool,
    /// Líneas de contexto que se conservan visibles en cada extremo de un pliegue.
    pub fold_context: usize,
    /// Pliegues que el usuario ha expandido explícitamente.
    pub expanded_folds: HashSet<usize>,
    /// Mostrar glifos para espacios y tabulaciones.
    pub show_whitespace: bool,
    /// Detectar bloques de líneas movidos de sitio.
    pub detect_moved: bool,
    /// Algoritmo de comparación de líneas (no afecta al alineamiento interno).
    pub algorithm: DiffAlgorithm,
    /// Caché de segmentos intralínea por par de contenidos (bajo demanda).
    intra_cache: std::cell::RefCell<IntraCache>,
    /// Comparación de fondo en curso (archivos grandes).
    pending_diff: Option<engine::PendingDiff>,
    /// Señal de cancelación de la comparación de fondo actual.
    diff_cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Generación de comparación: descarta resultados obsoletos.
    diff_gen: u64,
    /// Desplazamiento horizontal compartido por ambos paneles (en píxeles).
    pub h_off: f32,
    /// Mayor número de celdas por línea de cada lado (para el ancho del desplazamiento horizontal).
    max_cells_l: usize,
    max_cells_r: usize,
    /// Sumas acumuladas de alturas para el ajuste de líneas:
    /// (versión, ancho, prefijos). `prefijos[i]` = altura de las primeras `i` filas.
    wrap_cache: Option<(u64, u32, Arc<Vec<f32>>)>,
    /// Caché de alturas equivalente para la vista de columna única (Unified/Inline).
    col_wrap_cache: Option<(u64, u32, Arc<Vec<f32>>)>,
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
    /// Diff semántico: muestra la forma canónica de JSON, YAML, TOML o CSV.
    pub semantic: bool,
    /// Contenido original que se restaura al desactivar el modo semántico.
    semantic_backup: Option<SemanticBackup>,
    /// Comparación estructural por nodos (JSON/YAML/TOML/XML), de solo lectura.
    pub structural: bool,
    /// Árbol de diferencias estructurales calculado para el modo por nodos.
    pub struct_diff: Option<Arc<crate::structured_tree::NodeDiff>>,
    /// Comparación tabular de CSV/TSV, de solo lectura.
    pub csv_table: bool,
    /// Tablas CSV parseadas (para recalcular con otra clave sin reparsear).
    csv_data: Option<(crate::csv_table::CsvTable, crate::csv_table::CsvTable)>,
    /// Resultado de la comparación tabular con la clave actual.
    pub csv_diff: Option<Arc<crate::csv_table::CsvDiff>>,
    /// Columnas clave elegidas para alinear los registros CSV.
    pub csv_keys: Vec<usize>,
    /// Botones de fusión por bloque dibujados en el último fotograma (pruebas).
    #[cfg(test)]
    pub dbg_merge_buttons: Vec<(eframe::egui::Rect, usize, bool)>,
    /// El último fotograma dibujó la vista alineada (pruebas de solo lectura).
    #[cfg(test)]
    pub dbg_painted: bool,
}

struct SemanticBackup {
    lines_l: Vec<String>,
    lines_r: Vec<String>,
}

impl DiffView {
    /// Bloques movidos detectados, contando solo los de origen (el bloque
    /// eliminado en la izquierda que reaparece en la derecha).
    pub fn moved_block_count(&self) -> usize {
        let mut count = 0usize;
        let mut prev = false;
        for row in &self.rows {
            let source =
                row.is_moved && row.moved_peer_line.is_some() && row.l.is_some() && row.r.is_none();
            if source && !prev {
                count += 1;
            }
            prev = source;
        }
        count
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

mod align;
mod apply;
mod edit;
mod engine;
mod file;
mod intraline;
mod moved;
mod paint;
mod paint_events;
mod paint_helpers;
mod paint_struct;
mod search;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub use self::paint::paint_diff;
pub use self::paint::paint_diff_with_font;
