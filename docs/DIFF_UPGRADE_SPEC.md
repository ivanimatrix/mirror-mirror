# Especificación Técnica: Upgrade de Motor y Visualización de Diff

**Objetivo:** Actualizar el motor de comparación de archivos de **Mirror Mirror** a **Histogram Diff (`imara-diff`)** con detección de bloques movidos y alineación intra-hunk, e incorporar en `diffview` los modos **Unified View**, **Code Folding** (colapso de contexto idéntico), **conectores de código movido** y **visualización de espacios en blanco**, manteniendo 60+ FPS mediante virtualización con `egui::ScrollArea::show_rows`.

**Reglas para el Agente Implementador:**
1. Mantener compatibilidad con las firmas públicas de `diffview` usadas por `tabs`, `treeview`, `edit` y `apply`.
2. Ejecutar `cargo check` y `cargo test --lib diffview` al finalizar cada fase.
3. No modificar lógica de sincronización de carpetas o base de datos.

---

## Fase 1: Motor Histogram Diff (`imara-diff`) + Detección de Bloques Movidos

**Archivos objetivo:** `Cargo.toml`, `src/diffview/mod.rs`, `src/diffview/engine.rs`

### 1.1. Dependencia (`Cargo.toml`)
* Añadir bajo `[dependencies]`:
  ```toml
  imara-diff = "0.1"
  ```
* Conservar `similar` únicamente si otros módulos (`src/structured_diff.rs`, `src/db/`) dependen de él.

### 1.2. Estado y Estructuras (`src/diffview/mod.rs`)
* Definir el enum de modo de visualización:
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
  pub enum DiffViewMode {
      SideBySide,
      Unified,
  }
  ```
* Añadir al estado de la vista de diff (`DiffTabState` / `FileDiffState`):
  * `pub view_mode: DiffViewMode` (valor por defecto: `DiffViewMode::SideBySide`)
  * `pub fold_unchanged: bool` (valor por defecto: `false`)
  * `pub fold_context: usize` (valor por defecto: `3`)
  * `pub expanded_folds: std::collections::HashSet<usize>`
  * `pub show_whitespace: bool` (valor por defecto: `false`)
  * `pub detect_moved: bool` (valor por defecto: `true`)
* Añadir metadatos de movimiento a las filas/hunks (`DiffRow` / `DiffHunk`):
  * `pub moved_peer_line: Option<usize>` (número de línea 1-based del bloque equivalente en el archivo opuesto).
  * `pub is_moved: bool`

### 1.3. Algoritmo en `src/diffview/engine.rs`
1. **Cálculo base con `imara-diff`:**
   * Construir `let input = imara_diff::InternedInput::new(left_text, right_text);`
   * Ejecutar `imara_diff::diff(imara_diff::Algorithm::Histogram, &input, |before, after| { ... });`
2. **Alineación intra-hunk (Fuzzy Line Matching):**
   * Cuando un hunk tenga tanto líneas eliminadas (`before`) como insertadas (`after`):
     * Calcular similitud normalizada por caracteres entre pares de líneas `(l_idx, r_idx)`.
     * Emparejar líneas con similitud $\ge 0.55$ en orden creciente como filas `Modified` (conservando el resaltado intra-línea por palabras/caracteres).
     * Dejar las líneas sin par como `Deleted` (con fila fantasma `None` a la derecha) o `Inserted` (con fila fantasma `None` a la izquierda).
3. **Detección de Bloques Movidos (`detect_moved == true`):**
   * Recolectar todos los bloques contiguos puros de `Deleted` con longitud $\ge 3$ líneas no vacías y todos los bloques puros de `Inserted` con longitud $\ge 3$ líneas no vacías.
   * Calcular un hash (`DefaultHasher` / `FxHasher`) sobre las líneas normalizadas con `.trim()` de cada bloque.
   * Cuando un bloque eliminado y un bloque insertado tengan exactamente el mismo hash y longitud (emparejamiento único 1:1):
     * Marcar todas sus filas con `is_moved = true`.
     * Asignar `moved_peer_line = Some(target_start_line)` en el origen y `moved_peer_line = Some(source_start_line)` en el destino.

---

## Fase 2: UI Avanzada en `diffview` (`Unified`, `Code Folding`, `Moved`, `Whitespace`)

**Archivos objetivo:** `src/ui/theme.rs`, `src/diffview/paint.rs`, `src/diffview/paint_helpers.rs`, `src/diffview/paint_events.rs`

### 2.1. Tokens Semánticos (`src/ui/theme.rs`)
Añadir los siguientes campos a `ThemePalette` y sus valores en `from_mode`:
* `pub diff_moved_bg: Color32`:
  * `Dark`: `Color32::from_rgba_unmultiplied(163, 113, 247, 40)`
  * `Light`: `Color32::from_rgba_unmultiplied(130, 80, 223, 32)`
* `pub diff_moved_stroke: Color32`:
  * `Dark`: `Color32::from_rgb(163, 113, 247)` (`#A371F7`)
  * `Light`: `Color32::from_rgb(130, 80, 223)` (`#8250DF`)
* `pub whitespace_glyph: Color32`:
  * Ambos: `text_muted.linear_multiply(0.55)`

### 2.2. Controles en la Toolbar (`src/diffview/paint.rs`)
En la barra superior de la pestaña de archivo, incorporar:
* Selector segmentado: `View: [Side-by-Side | Unified]`
* Toggles tipo *pill*:
  * `Fold Unchanged` (activa/desactiva `state.fold_unchanged`; al desactivar, limpia `expanded_folds`)
  * `Show Whitespace` (activa/desactiva `state.show_whitespace`)
  * `Detect Moved` (activa/desactiva `state.detect_moved` y dispara recálculo si cambia)
* En la barra de estado inferior (`src/app/status.rs`), reflejar: `Engine: imara-diff (Histogram)` y el contador de bloques movidos si $> 0$.

### 2.3. Proyección Virtual para Code Folding (`src/diffview/paint_helpers.rs`)
Definir una proyección ligera de filas visibles antes de renderizar el `ScrollArea`:
```rust
pub enum DisplayRow {
    DiffRow(usize), // Índice en rows reales
    FoldMarker {
        fold_id: usize,
        start_line: usize,
        end_line: usize,
        hidden_count: usize,
    },
}
```
* **Regla de colapso (`fold_unchanged == true`):**
  * Detectar tramos contiguos de filas `Equal` (`!is_moved`) cuya longitud sea mayor a `fold_context * 2 + 2`.
  * Si `fold_id` no está en `expanded_folds`, emitir las primeras `fold_context` filas `Equal`, luego un `DisplayRow::FoldMarker` representando las líneas centrales ocultas, y finalmente las últimas `fold_context` filas `Equal`.
* **Renderizado del `FoldMarker`:**
  * Pintar una franja horizontal de ancho completo con fondo `palette.bg_chrome` y líneas punteadas laterales en `palette.border_subtle`.
  * Centrar el texto `⋯ {hidden_count} identical lines collapsed (lines {start_line}-{end_line}) ⋯` en `palette.text_muted`.
  * Añadir dos botones compactos inline:
    * `[Expand 10 ↑↓]`: expande parcialmente o añade el bloque.
    * `[Show All]`: inserta `fold_id` en `state.expanded_folds`.
* **Virtualización:** Usar `ScrollArea::vertical().show_rows(ui, row_height, display_rows.len(), |ui, range| { ... })` tanto en modo `SideBySide` como en `Unified`.

### 2.4. Renderizado de Modo Unified (`DiffViewMode::Unified`)
Cuando `state.view_mode == DiffViewMode::Unified`:
* Renderizar un único editor de ancho completo con doble columna de números de línea en el gutter izquierdo:
  * Columna `L` (`44 px`): número de línea izquierda (o `-` si es inserción).
  * Columna `R` (`44 px`): número de línea derecha (o `-` si es eliminación).
  * Columna `Sign` (`18 px`): `+` en `diff_add_fg`, `-` en `diff_del_fg`, `⇄` en `diff_moved_stroke`.
* Para filas `Modified` (pares alineados), emitir visualmente primero la línea antigua (`-` con fondo `diff_del_bg` y palabras en `diff_del_word`) y debajo la línea nueva (`+` con fondo `diff_add_bg` y palabras en `diff_add_word`).
* Para bloques con `is_moved == true`, pintar fondo `diff_moved_bg`, borde izquierdo de `2 px` en `diff_moved_stroke` y una etiqueta clicable `[Moved from L{n} ↖]` / `[Moved to L{n} ↘]` que desplaza el scroll hasta `moved_peer_line`.

### 2.5. Conectores de Código Movido y Glifos de Whitespace (`src/diffview/paint.rs`)
* **Conectores Bézier para Bloques Movidos (en `SideBySide`):**
  * En el canal central de `28 px` entre los dos paneles:
    * Si tanto el bloque origen como el destino están dentro del rango visible del viewport, dibujar una banda rellena con `CubicBezierShape` en `palette.diff_moved_bg` y bordes en `palette.diff_moved_stroke` conectando ambos bloques.
    * Si el bloque destino está fuera del viewport actual, mostrar un badge clicable `[Moved to L{n} ↘]` (o `[Moved from L{n} ↖]`) en la cabecera del bloque para saltar directamente a esa línea.
* **Glifos de Espacios en Blanco (`show_whitespace == true`):**
  * Para cada línea visible en el viewport, recorrer los caracteres antes de pintar el texto (o usando el ancho de avance monoespaciado `char_width`):
    * Dibujar un punto centrado (`circle_filled` de radio `1.1 px`) en cada espacio `' '` con color `palette.whitespace_glyph`.
    * Dibujar una flecha horizontal corta (`→`) en cada tabulación `'\t'` con color `palette.whitespace_glyph`.

---

## Plan de Ejecución en 2 Sesiones

1. **Sesión 1 (Fase 1):** Actualizar `Cargo.toml`, `src/diffview/mod.rs` y `src/diffview/engine.rs` -> `cargo check` -> `cargo test --lib diffview`.
2. **Sesión 2 (Fase 2):** Actualizar `src/ui/theme.rs`, `src/diffview/paint.rs`, `src/diffview/paint_helpers.rs` y `src/diffview/paint_events.rs` -> `cargo check` -> `cargo test --lib diffview`.