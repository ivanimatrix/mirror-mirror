# Especificación Técnica: Upgrade de Motor y Visualización de Diff

**Objetivo:** Mejorar la claridad, orden visual y precisión de comparación en **Mirror Mirror** mediante:
1. Refinamiento en `diffview` (**Sticky Scope Header**, **Bottom Line Inspector apilado**, atenuación de bloques movidos largos y scroll horizontal sincronizado).
2. Vistas especializadas ordenadas por tipo de formato (**Árbol Semántico ordenado** para JSON/YAML/TOML/XML, **Grilla Tabular** para CSV/TSV, **Modos ópticos Swipe/Onion Skin/Heatmap** para imágenes, y **resincronización/decodificador** en Hex Diff).
3. Selector automático de vista según extensión en `src/tabs/impl_file.rs` con conmutador rápido `[Structured / Table / Visual | Raw Text]`.

**Reglas para el Agente Implementador:**
1. Mantener 100% compatibilidad con `ThemePalette` (`src/ui/theme.rs`) y virtualización `ScrollArea::show_rows`.
2. Ejecutar `cargo check` al finalizar cada fase.
3. No romper firmas públicas usadas por `tabs`, `treeview` o `cli`.

---

## Fase 1: Refinamiento Visual en `diffview` (Sticky Scope, Line Inspector y Movidos)
**Archivos objetivo:** `src/ui/theme.rs`, `src/diffview/mod.rs`, `src/diffview/paint.rs`, `src/diffview/paint_helpers.rs`

### 1.1. Ajustes de Tokens (`src/ui/theme.rs`)
* Atenuar `diff_moved_bg` para evitar saturación en bloques largos:
  * `Dark`: `Color32::from_rgba_unmultiplied(163, 113, 247, 22)`
  * `Light`: `Color32::from_rgba_unmultiplied(130, 80, 223, 20)`
* Añadir `sticky_header_bg`: `bg_chrome` con borde inferior `1.0 px` en `border_strong`.

### 1.2. Sticky Scope Header (`src/diffview/paint_helpers.rs` y `paint.rs`)
* **Propósito:** Mantener visible la firma del bloque contenedor (`fn ...`, `impl ...`, `struct ...`, `class ...`, sección Markdown `# ...`) cuando el usuario hace scroll o colapsa líneas idénticas (`fold_unchanged`).
* **Implementación:**
  * Dada la primera fila visible en el viewport (`first_visible_row`), retroceder en el buffer buscando la línea superior más cercana con menor nivel de indentación que termine en `{`, `:` o comience con `#` / `pub fn` / `fn` / `impl` / `class` / `def`.
  * Si existe y quedó fuera del viewport superior, dibujar una barra fija de `22 px` en la parte superior de cada panel con fondo `palette.sticky_header_bg`, número de línea en `text_muted` y texto en `text_secondary`. Al hacer clic, desplazar el scroll hacia esa línea.

### 1.3. Inspector de Línea Seleccionada Apilado (`src/diffview/paint.rs`)
* **Propósito:** Comparar carácter por carácter líneas largas modificadas sin depender del scroll horizontal.
* **Implementación:**
  * Al hacer clic en cualquier fila `Modified` (o navegar con `Next Diff` / `Prev Diff`), almacenar `selected_row: Option<usize>` en el estado de `diffview`.
  * Si `selected_row` apunta a una fila con cambios, renderizar en la parte inferior del `CentralPanel` (justo encima de la Status Bar) un panel compacto de `44 px` dividido en 2 filas monoespaciadas (`22 px` c/u):
    * Fila superior (`L`): fondo `diff_del_bg`, prefijo `- L{num}`, texto completo con palabras borradas en `diff_del_word`.
    * Fila inferior (`R`): fondo `diff_add_bg`, prefijo `+ L{num}`, texto completo con palabras añadidas en `diff_add_word`.
  * Incluir botón `×` a la derecha para cerrar el inspector.

### 1.4. Scroll Horizontal Sincronizado y Bloques Movidos
* Compartir el mismo `horizontal_offset: f32` entre el `ScrollArea` izquierdo y derecho en `SideBySide` cuando `word_wrap == false`.
* En bloques movidos (`is_moved == true`), dibujar una barra vertical continua de `3.0 px` en `diff_moved_stroke` en el margen interior del gutter y mostrar el badge `[Moved ↔ L{peer}]` únicamente en la primera fila del bloque (en lugar de repetirlo en cada línea).

---

## Fase 2: Vistas Especializadas Ordenadas por Formato + Auto-Selector
**Archivos objetivo:** `src/tabs/impl_file.rs`, `src/structured_diff.rs`, `src/structured_extra.rs`, `src/image_diff.rs`, `src/hex_diff.rs`

### 2.1. Auto-Selector de Modo por Extensión (`src/tabs/impl_file.rs`)
* Añadir un selector de vista en la barra superior de la pestaña de archivo cuando el formato lo soporte:
  * `.json`, `.yaml`, `.yml`, `.toml`, `.xml` $\rightarrow$ Modo por defecto: **`Structured Tree`** (con toggle `[Tree View | Text Diff]`).
  * `.csv`, `.tsv` $\rightarrow$ Modo por defecto: **`Data Table`** (con toggle `[Table View | Text Diff]`).
  * `.png`, `.jpg`, `.jpeg`, `.webp`, `.gif`, `.bmp`, `.svg` $\rightarrow$ **`Image Inspector`**.
  * Binarios detectados (`analysis.rs`) $\rightarrow$ **`Hex Diff`**.

### 2.2. Árbol Semántico Ordenado (`src/structured_diff.rs`)
* **Normalización previa:** Ordenar alfabéticamente las claves de objetos/mapas antes de comparar para evitar falsos positivos por reordenamiento de propiedades.
* **Presentación en tabla-árbol (`egui::ScrollArea::show_rows`):**
  * Columnas: `Key / Path` (indentado con flechas `▸`/`▾`) | `Left Value` | `Right Value` | `Change Badge` (`Added`, `Removed`, `Modified`, `Type Changed`).
  * Toggle en toolbar: `[Show All Keys | Only Differences]`.

### 2.3. Grilla Tabular para CSV/TSV (`src/structured_extra.rs`)
* Detectar automáticamente la primera fila como cabecera (`Header`) y la primera columna única (o índice de fila) como clave de alineación.
* Renderizar con `ScrollArea::show_rows`:
  * Fila de encabezados congelada en `bg_chrome`.
  * Resaltar únicamente la **celda** modificada con `diff_mod_bg` y mostrar `valor_izq → valor_der` en el tooltip al hacer hover.
  * Toggle en toolbar: `[All Rows | Changed Rows Only]`.

### 2.4. Modos Ópticos en Imágenes (`src/image_diff.rs`)
* Añadir selector segmentado en toolbar: `[Side-by-Side | Curtain Swipe | Onion Skin | Pixel Heatmap]`:
  * **Curtain Swipe:** Renderizar ambas imágenes superpuestas en el mismo rectángulo con una línea vertical arrastrable (`x_split`) pintada con `Painter` (`accent` de `2px` + manija central `⇄`). A la izquierda de `x_split` se recorta (`clip_rect`) la imagen izquierda; a la derecha, la imagen derecha.
  * **Onion Skin:** Superponer la imagen derecha sobre la izquierda usando `Image::tint(Color32::from_white_alpha((opacity * 255.0) as u8))` controlado por un `Slider` de `0%` a `100%`.
  * **Pixel Heatmap:** Pintar los píxeles diferentes en magenta brillante (`#FF2A85`) sobre una versión en escala de grises atenuada de la imagen base.

### 2.5. Decodificador e Índice de Bloques en Binarios (`src/hex_diff.rs`)
* Añadir barra superior con navegación `[← Prev Diff Byte | Next Diff Byte →]` y contador de bytes modificados.
* Añadir barra lateral derecha compacta (`200 px`) que decodifique los bytes a partir del offset seleccionado bajo el cursor en: `u8`, `i16/u16 (LE/BE)`, `i32/u32 (LE/BE)`, `f32/f64` y `UTF-8`.

---

## Plan de Ejecución en 2 Sesiones
1. **Sesión 1 (Fase 1):** `src/ui/theme.rs`, `src/diffview/mod.rs`, `src/diffview/paint.rs`, `src/diffview/paint_helpers.rs` $\rightarrow$ `cargo check` $\rightarrow$ `git commit`.
2. **Sesión 2 (Fase 2):** `src/tabs/impl_file.rs`, `src/structured_diff.rs`, `src/structured_extra.rs`, `src/image_diff.rs`, `src/hex_diff.rs` $\rightarrow$ `cargo check` $\rightarrow$ `cargo test` $\rightarrow$ `git commit`.