# Especificación Técnica de Rediseño UI — Mirror Mirror (`egui` / `eframe`)

**Objetivo:** Migrar la interfaz gráfica de **Mirror Mirror** hacia una arquitectura de **estilo IDE moderno** (inspirado en Zed / VS Code / Sublime Merge), con soporte nativo para **temas duales (`Dark` y `Light`)**, **densidad `Balanced`** (con soporte para `Compact` y `Comfortable`) y renderizado de alto rendimiento utilizando únicamente primitivas nativas de `egui` (`Painter`, `ScrollArea::show_rows`, `Visuals`, `Spacing`).

**Regla de Oro para el Agente Implementador:**
1. **No romper la lógica de negocio ni las firmas públicas de dominio** (`scan`, `diffview::engine`, `db::diff`, `remote`, `vault`).
2. **Cero dependencias gráficas externas nuevas:** Todo debe construirse con `eframe::egui` (v0.31+) y `syntect` ya presentes en `Cargo.toml`.
3. **Compilación incremental:** Tras completar cada fase, ejecutar `cargo check` y `cargo test` antes de pasar a la siguiente.

---

## 1. Inventario Completo de Vistas y Componentes del Proyecto

El rediseño cubre el **100% de las superficies visuales** detectadas en `src/`:

| Categoría | Vista / Componente | Archivos Fuente Responsables |
| :--- | :--- | :--- |
| **Sistema Base** | Tokens de Color, Tipografía, Densidad y Temas | `src/ui/theme.rs` *(nuevo)*, `src/app/fonts.rs`, `src/highlight.rs`, `src/icons.rs` |
| **Chrome Principal** | Barra de Pestañas, Menú, Toolbar de Filtros y Status Bar | `src/tabs/impl_bar.rs`, `src/tabs/render.rs`, `src/app/menu.rs`, `src/app/status.rs`, `src/app/helpers_ui.rs` |
| **Vista 1: Carpetas** | Árbol Unificado Lateral + Tabla Comparativa Side-by-Side | `src/treeview/impl_panes.rs`, `src/treeview/helpers.rs`, `src/app/folders/mod.rs`, `src/app/folders/rows.rs` |
| **Vista 2: Archivos** | Editor Diff Side-by-Side, Canal Bézier de Merge y Minimapa | `src/diffview/paint.rs`, `src/diffview/paint_helpers.rs`, `src/diffview/paint_events.rs`, `src/diffview/edit.rs` |
| **Vista 2B: Especiales** | Visor Diff Binario/Hex, Imágenes y Estructurado (JSON/YAML) | `src/hex_diff.rs`, `src/image_diff.rs`, `src/structured_diff.rs`, `src/structured_extra.rs` |
| **Vista 3: Bases de Datos** | Árbol de Objetos DB, Schema DDL Diff, Data Grid y Script SQL | `src/db/ui/mod.rs`, `src/db/ui/schema_view.rs`, `src/db/ui/data_grid.rs`, `src/db/ui/script_view.rs`, `src/db/ui/manager.rs` |
| **Modales de Sesión** | Conexiones Remotas (SFTP/FTP/Git), Browser Remoto y DB Conn | `src/sites/impl_site_window.rs`, `src/sites/impl_session_window.rs`, `src/app/remote_browse.rs`, `src/db/ui/conn_modal.rs` |
| **Modales de Acción** | Plan de Sincronización, Búsqueda Global y Aplicar DB | `src/app/sync_window.rs`, `src/app/search_window.rs`, `src/db/ui/apply.rs` |
| **Modales de Sistema** | Preferencias, Bóveda (Vault), Workspaces, Ayuda y Actualizaciones | `src/preferences/impl_window.rs`, `src/app/vault_window.rs`, `src/app/workspaces.rs`, `src/help.rs`, `src/update/ui.rs` |

---

## 2. Fase 1: Sistema de Diseño y Tokens Semánticos (`src/ui/theme.rs`)

### 2.1. Crear módulo `src/ui/mod.rs` y `src/ui/theme.rs`
Registrar `pub mod ui;` en `src/lib.rs` y `src/main.rs`. Implementar la estructura centralizada de diseño:

```rust
use eframe::egui::{self, Color32, CornerRadius, FontId, Shadow, Stroke, TextStyle, Vec2, Visuals};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ThemeMode {
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DensityMode {
    Compact,
    Balanced,
    Comfortable,
}

#[derive(Clone, Copy, Debug)]
pub struct DensityMetrics {
    pub font_body: f32,
    pub font_code: f32,
    pub font_small: f32,
    pub row_height: f32,
    pub code_line_height: f32,
    pub tab_bar_height: f32,
    pub toolbar_height: f32,
    pub status_bar_height: f32,
    pub item_spacing: Vec2,
    pub button_padding: Vec2,
    pub indent: f32,
}

impl DensityMetrics {
    pub fn from_mode(mode: DensityMode) -> Self {
        match mode {
            DensityMode::Compact => Self {
                font_body: 12.0,
                font_code: 12.0,
                font_small: 10.5,
                row_height: 20.0,
                code_line_height: 17.0,
                tab_bar_height: 28.0,
                toolbar_height: 32.0,
                status_bar_height: 22.0,
                item_spacing: Vec2::new(6.0, 2.0),
                button_padding: Vec2::new(8.0, 2.5),
                indent: 14.0,
            },
            DensityMode::Balanced => Self {
                font_body: 13.0,
                font_code: 13.0,
                font_small: 11.5,
                row_height: 24.0,
                code_line_height: 19.0,
                tab_bar_height: 32.0,
                toolbar_height: 36.0,
                status_bar_height: 24.0,
                item_spacing: Vec2::new(8.0, 4.0),
                button_padding: Vec2::new(10.0, 4.0),
                indent: 16.0,
            },
            DensityMode::Comfortable => Self {
                font_body: 14.0,
                font_code: 14.0,
                font_small: 12.0,
                row_height: 28.0,
                code_line_height: 21.0,
                tab_bar_height: 36.0,
                toolbar_height: 40.0,
                status_bar_height: 26.0,
                item_spacing: Vec2::new(10.0, 6.0),
                button_padding: Vec2::new(12.0, 6.0),
                indent: 18.0,
            },
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ThemePalette {
    // Superficies
    pub bg_base: Color32,
    pub bg_chrome: Color32,
    pub bg_elevated: Color32,
    pub bg_modal: Color32,
    // Bordes
    pub border_subtle: Color32,
    pub border_strong: Color32,
    // Tipografía
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    // Acentos
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_text: Color32,
    // Semántica Diff
    pub diff_add_bg: Color32,
    pub diff_add_word: Color32,
    pub diff_add_fg: Color32,
    pub diff_del_bg: Color32,
    pub diff_del_word: Color32,
    pub diff_del_fg: Color32,
    pub diff_mod_bg: Color32,
    pub diff_mod_word: Color32,
    pub diff_mod_fg: Color32,
    pub diff_empty_hatch: Color32,
}

impl ThemePalette {
    pub fn from_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self {
                bg_base: Color32::from_rgb(22, 22, 30),         // #16161E
                bg_chrome: Color32::from_rgb(31, 31, 40),       // #1F1F28
                bg_elevated: Color32::from_rgb(41, 42, 55),     // #292A37
                bg_modal: Color32::from_rgb(26, 27, 38),        // #1A1B26
                border_subtle: Color32::from_rgb(46, 48, 62),   // #2E303E
                border_strong: Color32::from_rgb(65, 72, 104),  // #414868
                text_primary: Color32::from_rgb(226, 228, 237), // #E2E4ED
                text_secondary: Color32::from_rgb(169, 177, 214),// #A9B1D6
                text_muted: Color32::from_rgb(126, 130, 153),   // #7E8299
                accent: Color32::from_rgb(122, 162, 247),       // #7AA2F7
                accent_hover: Color32::from_rgb(137, 180, 250), // #89B4FA
                accent_text: Color32::from_rgb(22, 22, 30),
                diff_add_bg: Color32::from_rgba_unmultiplied(46, 160, 67, 42),
                diff_add_word: Color32::from_rgba_unmultiplied(46, 160, 67, 95),
                diff_add_fg: Color32::from_rgb(63, 185, 80),
                diff_del_bg: Color32::from_rgba_unmultiplied(248, 81, 73, 42),
                diff_del_word: Color32::from_rgba_unmultiplied(248, 81, 73, 95),
                diff_del_fg: Color32::from_rgb(248, 81, 73),
                diff_mod_bg: Color32::from_rgba_unmultiplied(210, 153, 34, 38),
                diff_mod_word: Color32::from_rgba_unmultiplied(210, 153, 34, 90),
                diff_mod_fg: Color32::from_rgb(227, 179, 65),
                diff_empty_hatch: Color32::from_rgba_unmultiplied(126, 130, 153, 25),
            },
            ThemeMode::Light => Self {
                bg_base: Color32::WHITE,                        // #FFFFFF
                bg_chrome: Color32::from_rgb(244, 245, 247),    // #F4F5F7
                bg_elevated: Color32::from_rgb(232, 234, 237),  // #E8EAED
                bg_modal: Color32::WHITE,
                border_subtle: Color32::from_rgb(208, 215, 222),// #D0D7DE
                border_strong: Color32::from_rgb(175, 184, 193),// #AFB8C1
                text_primary: Color32::from_rgb(31, 35, 40),    // #1F2328
                text_secondary: Color32::from_rgb(66, 74, 83),  // #424A53
                text_muted: Color32::from_rgb(101, 109, 118),   // #656D76
                accent: Color32::from_rgb(9, 105, 218),         // #0969DA
                accent_hover: Color32::from_rgb(5, 80, 174),    // #0550AE
                accent_text: Color32::WHITE,
                diff_add_bg: Color32::from_rgba_unmultiplied(46, 160, 67, 36),
                diff_add_word: Color32::from_rgba_unmultiplied(46, 160, 67, 82),
                diff_add_fg: Color32::from_rgb(26, 127, 55),
                diff_del_bg: Color32::from_rgba_unmultiplied(248, 81, 73, 36),
                diff_del_word: Color32::from_rgba_unmultiplied(248, 81, 73, 82),
                diff_del_fg: Color32::from_rgb(207, 34, 46),
                diff_mod_bg: Color32::from_rgba_unmultiplied(210, 153, 34, 40),
                diff_mod_word: Color32::from_rgba_unmultiplied(210, 153, 34, 85),
                diff_mod_fg: Color32::from_rgb(154, 103, 0),
                diff_empty_hatch: Color32::from_rgba_unmultiplied(101, 109, 118, 22),
            },
        }
    }

    pub fn apply(&self, ctx: &egui::Context, mode: ThemeMode, density: DensityMetrics) {
        let mut style = (*ctx.style()).clone();

        style.spacing.item_spacing = density.item_spacing;
        style.spacing.button_padding = density.button_padding;
        style.spacing.indent = density.indent;
        style.spacing.scroll.floating = false;
        style.spacing.scroll.bar_width = 10.0;

        style.text_styles.insert(TextStyle::Body, FontId::proportional(density.font_body));
        style.text_styles.insert(TextStyle::Button, FontId::proportional(density.font_body));
        style.text_styles.insert(TextStyle::Monospace, FontId::monospace(density.font_code));
        style.text_styles.insert(TextStyle::Small, FontId::proportional(density.font_small));

        let mut visuals = match mode {
            ThemeMode::Dark => Visuals::dark(),
            ThemeMode::Light => Visuals::light(),
        };

        visuals.panel_fill = self.bg_base;
        visuals.window_fill = self.bg_modal;
        visuals.extreme_bg_color = self.bg_base;
        visuals.faint_bg_color = self.bg_chrome;
        visuals.selection.bg_fill = self.accent.linear_multiply(0.30);
        visuals.selection.stroke = Stroke::new(1.0, self.accent);
        visuals.window_stroke = Stroke::new(1.0, self.border_subtle);
        visuals.window_corner_radius = CornerRadius::same(6);
        visuals.window_shadow = Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(if mode == ThemeMode::Dark { 140 } else { 45 }),
        };

        let r4 = CornerRadius::same(4);
        visuals.widgets.noninteractive.bg_fill = self.bg_chrome;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, self.border_subtle);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, self.text_primary);
        visuals.widgets.noninteractive.corner_radius = r4;

        visuals.widgets.inactive.bg_fill = self.bg_chrome;
        visuals.widgets.inactive.weak_bg_fill = self.bg_chrome;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, self.border_subtle);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, self.text_primary);
        visuals.widgets.inactive.corner_radius = r4;

        visuals.widgets.hovered.bg_fill = self.bg_elevated;
        visuals.widgets.hovered.weak_bg_fill = self.bg_elevated;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, self.accent);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, self.text_primary);
        visuals.widgets.hovered.corner_radius = r4;

        visuals.widgets.active.bg_fill = self.accent.linear_multiply(0.25);
        visuals.widgets.active.bg_stroke = Stroke::new(1.0, self.accent);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0, self.text_primary);
        visuals.widgets.active.corner_radius = r4;

        style.visuals = visuals;
        ctx.set_style(style);
    }
}
```

### 2.2. Sincronización con `src/highlight.rs` y `src/preferences/`
* En `src/highlight.rs`: Mapear `ThemeMode::Dark` a `"base16-ocean.dark"` y `ThemeMode::Light` a `"InspiredGitHub"`. Invalidar la caché de `LayoutJob` cuando cambie `ThemeMode` o `DensityMode`.
* En `src/preferences/mod.rs` y `src/preferences/impl_window.rs`: Persistir `theme_mode: ThemeMode` y `density_mode: DensityMode` en la configuración del usuario.

---

## 3. Fase 2: Chrome del IDE (Tab Bar, Toolbar y Status Bar)

### 3.1. Barra de Pestañas (`src/tabs/impl_bar.rs` y `src/tabs/render.rs`)
* **Contenedor:** `egui::TopBottomPanel::top("ide_tab_bar").exact_height(density.tab_bar_height)` con fondo `palette.bg_chrome` y borde inferior `1.0 px` en `palette.border_subtle`.
* **Estilo de cada pestaña:**
  * Pestaña activa: Fondo `palette.bg_base`, borde superior de `2.0 px` en `palette.accent`, texto en `palette.text_primary`, icono de tipo de sesión (`Folder`, `File`, `Git`, `Database`) + botón cerrar `×` al hacer hover o estar activa.
  * Pestaña inactiva: Fondo `palette.bg_chrome`, texto en `palette.text_muted`, separador vertical derecho de `1.0 px` en `palette.border_subtle`.
  * Botón `+` al final de las pestañas para abrir una nueva sesión.
* **Controles globales a la derecha de la Tab Bar:**
  * Segmented toggle `[🌙 Dark | ☀ Light]` que alterna `ThemeMode` al instante.
  * Selector compacto `ComboBox` para `DensityMode` (`Compact` / `Balanced` / `Comfortable`).
  * Botón icono `⚙` (abre `preferences/impl_window.rs`) y `?` (abre `help.rs`).

### 3.2. Barra de Herramientas Contextual (`src/app/menu.rs` y `src/app/helpers_ui.rs`)
* **Contenedor:** `egui::TopBottomPanel::top("ide_toolbar").exact_height(density.toolbar_height)` con fondo `palette.bg_base` y borde inferior `1.0 px` en `palette.border_subtle`.
* **Botones tipo *Pill* para filtros:** Helper reutilizable `ui_filter_pill(ui, palette, label, count, active)`:
  * Si `active == true`: relleno `palette.accent.linear_multiply(0.18)`, borde `1.0 px` `palette.accent`, texto `palette.accent`.
  * Si `active == false`: relleno `palette.bg_chrome`, borde `1.0 px` `palette.border_subtle`, texto `palette.text_secondary`.
* **Botón de Acción Primaria:** Helper `ui_primary_button(ui, palette, label)`: relleno sólido `palette.accent`, texto `palette.accent_text`, `CornerRadius::same(4)`.

### 3.3. Barra de Estado Inferior (`src/app/status.rs`)
* **Contenedor:** `egui::TopBottomPanel::bottom("ide_status_bar").exact_height(density.status_bar_height)` con fondo `palette.bg_chrome` y borde superior `1.0 px` en `palette.border_subtle`.
* **Distribución horizontal (`Layout::left_to_right` + `right_to_left`):**
  * **Izquierda:** Estado de operación actual (ej. `Scanning completed in 412ms` o `Line 131, Col 9`), separadores `|` en `palette.border_strong`, y contadores coloreados (`+8` en `diff_add_fg`, `-4` en `diff_del_fg`, `≠2` en `diff_mod_fg`).
  * **Derecha:** Estado de conexión (`SSH: connected` / `DB: PostgreSQL` con punto verde `diff_add_fg`), encoding (`UTF-8`), fin de línea (`LF`/`CRLF`), lenguaje (`Rust`), y etiqueta de densidad/tema actual.

---

## 4. Fase 3: Vista 1 — Comparación de Carpetas y Árbol Unificado

**Archivos:** `src/treeview/impl_panes.rs`, `src/treeview/helpers.rs`, `src/app/folders/mod.rs`, `src/app/folders/rows.rs`.

### 4.1. Barra de Rutas Dual y Filtros
* Dos campos de ruta simétricos separados por un botón central `⇄` (intercambiar izquierda/derecha):
  * Botones de historial `[←]` `[→]` `[↻]`, `TextEdit` de ruta monoespaciada con fondo `palette.bg_chrome` y botón `Browse...` (local o SFTP/FTP).
* Debajo (o integrado en la toolbar): Pills de filtro `All (N)`, `Different (N)`, `Left Only (N)`, `Right Only (N)`, `Conflict (N)`, caja de búsqueda `TextEdit` con icono de lupa y botón primario `⚡ Sync Plan...` a la derecha.

### 4.2. Panel Lateral: Árbol de Trabajo (`SidePanel::left`)
* Ancho por defecto `250.0 px`, redimensionable, colapsable desde la toolbar.
* Fondo `palette.bg_chrome`, borde derecho `1.0 px` en `palette.border_subtle`.
* Cada nodo renderiza:
  * Flecha de expansión (`▸` / `▾`) si es directorio.
  * Icono de carpeta/archivo (`src/icons.rs`).
  * Nombre del archivo en `text_primary` (si tiene cambios) o `text_muted` (si es idéntico).
  * **Insignia de estado alineada a la derecha:** Rectángulo redondeado de `18x16 px` pintado con `Painter` (`[M]` en `diff_mod_bg`/`diff_mod_fg`, `[+]` en `diff_add_bg`/`diff_add_fg`, `[-]` en `diff_del_bg`/`diff_del_fg`, `[≠]` en `diff_del_fg`).

### 4.3. Tabla Comparativa Central Virtualizada (`src/app/folders/rows.rs`)
* **Renderizado obligatorio con `ScrollArea::vertical().show_rows(ui, density.row_height, total_rows, ...)`** para mantener 60+ FPS con decenas de miles de archivos.
* **Columnas:**
  1. `File Tree / Path` (Izquierda, expandible)
  2. `Size` (alineado a la derecha, `text_muted`)
  3. `Modified Date` (`text_muted`)
  4. `Status Badge` (`M`, `+`, `-`, `=`)
  5. **Canal de Acción Rápida (`48 px`):** Botones compactos que aparecen al hacer hover o selección en la fila (`→` copiar a derecha, `←` copiar a izquierda, `⇄` abrir diff de archivo).
  6. `Size` (Derecha)
  7. `Modified Date` (Derecha)
  8. `Path Right`
* **Interacción:** Doble clic sobre una fila de archivo abre una nueva pestaña en Vista 2 (`diffview`).

---

## 5. Fase 4: Vista 2 — Comparación y Edición de Archivos (`diffview`)

**Archivos:** `src/diffview/paint.rs`, `src/diffview/paint_helpers.rs`, `src/diffview/paint_events.rs`, `src/diffview/edit.rs`, `src/diffview/apply.rs`.

### 5.1. Toolbar Específica de Archivo
* Navegación: `[↑ Prev Diff]` `[↓ Next Diff]` + contador `14 Diffs: 8+, 4-, 2≠`.
* Búsqueda en archivo: Input `Find in files...` conectado a `src/diffview/search.rs` con botones `‹` `›`.
* Acciones de merge: `[Merge All Left → Right]`, `[Merge Selection]`, toggle `[Edit Mode: Both / Read-Only]`, `[Word Wrap]`, `[Ignore Whitespace]`, `[Recompare]`.

### 5.2. Cabeceras de Panel Dual (`26 px` de altura)
* Fondo `palette.bg_chrome`, borde inferior `1.0 px` `palette.border_subtle`.
* Izquierda: Ruta del archivo + badge `[Modified]` (si `dirty == true`) + `[Read/Write]`. Derecha de la cabecera: `UTF-8 | LF | Rust`.

### 5.3. Editores Sincronizados + Canal Central Bézier de Merge (`28 px`)
Dividir el `CentralPanel` horizontalmente en: `[Editor Izquierdo] | [Canal Bézier 28px] | [Editor Derecho] | [Minimapa 12px]`.

* **Gutter de Números de Línea (`52 px`):** Fondo `palette.bg_chrome`, número de línea alineado a la derecha en `palette.text_muted`, y marcador de signo (`+`, `-`, `!`) en el borde interior.
* **Líneas Vacías (Padding de Alineación):** Cuando un bloque existe en un lado y no en el otro, dibujar un patrón diagonal sutil (`diff_empty_hatch`) con borde punteado para mantener la alineación visual perfecta sin insertar líneas falsas en el buffer.
* **Resaltado Intra-línea:** Pintar primero el rectángulo de fila completa (`diff_add_bg` / `diff_del_bg` / `diff_mod_bg`) y encima los rectángulos de tokens/palabras modificadas (`diff_add_word` / `diff_del_word` / `diff_mod_word`) antes de dibujar el `LayoutJob` de `syntect`.
* **Canal Central de Merge (`egui::Painter`):**
  * Para cada hunk visible en el viewport, calcular las coordenadas `Y` superior e inferior en ambos lados (`left_top..left_bot` y `right_top..right_bot`).
  * Dibujar una forma cerrada rellena con `CubicBezierShape` conectando ambos lados con el color semántico del hunk (`alpha = 35`) y bordes superior/inferior con trazo de `1.2 px`.
  * En el centro vertical del hunk dentro del canal de `28 px`, dibujar botones interactivos circulares/cuadrados (`20x20 px`) con flechas `→` y `←`. Al hacer clic, invocar `diffview::apply` para copiar ese hunk al lado opuesto.

### 5.4. Minimapa / Overview Scrollbar (`12 px` a la derecha)
* Pintar sobre un `Rect` fijo de `12 px` de ancho a la derecha del scroll vertical:
  * Fondo `palette.bg_chrome`, borde izquierdo `1.0 px` `palette.border_subtle`.
  * Para cada hunk del documento completo, calcular `y_norm = hunk.start_line as f32 / total_lines as f32` y dibujar una barra horizontal de `2.0 px` mínimo de alto en `diff_add_fg`, `diff_del_fg` o `diff_mod_fg`.
  * Dibujar un rectángulo semitransparente indicando la ventana visible actual (`viewport_rect`); permitir clic y arrastre para hacer scroll rápido.

### 5.5. Vistas Especializadas (`hex_diff.rs`, `image_diff.rs`, `structured_diff.rs`)
* **`hex_diff.rs`:** Aplicar `ThemePalette` a la tabla de offsets (`text_muted`), bytes hexadecimales (`Monospace`) y vista ASCII, resaltando bytes distintos con `diff_mod_bg` y `diff_mod_fg`.
* **`image_diff.rs`:** Toolbar con modos `[Side-by-Side | Onion Skin (Opacity Slider) | Pixel Diff Highlight]`, fondo tipo tablero de ajedrez sutil (`bg_chrome` / `bg_elevated`) para transparencias y panel inferior de metadatos (resolución, formato, peso, % de píxeles distintos).
* **`structured_diff.rs` / `structured_extra.rs`:** Reutilizar el árbol con insignias de Vista 1 para nodos JSON/YAML/TOML/XML, mostrando clave, valor izquierdo, valor derecho y tipo de cambio.

---

## 6. Fase 5: Vista 3 — Comparación de Bases de Datos (`src/db/ui/`)

**Archivos:** `src/db/ui/mod.rs`, `src/db/ui/schema_view.rs`, `src/db/ui/data_grid.rs`, `src/db/ui/script_view.rs`, `src/db/ui/manager.rs`.

### 6.1. Toolbar de Sesión DB
* Selectores de conexión izquierda y derecha (`Production (PostgreSQL)` `⇄` `Staging (PostgreSQL)`), botones `[Test Connections]`, `[Refresh Diff]`.
* Segmented control de modo: `[Schema Diff (N)]` `[Data Diff (N)]`.
* Botones a la derecha: `[Generate Sync Script ⚡]` (secundario) y `[Apply Changes...]` (primario `accent`).

### 6.2. Árbol de Objetos de Base de Datos (`SidePanel::left`)
* Agrupado por categorías colapsables: `Tables`, `Views`, `Indexes`, `Functions / Triggers`.
* Cada objeto muestra icono de tabla/vista y estado: `[Modified - Schema & Data]`, `[Modified - Data only]`, `[Added Left]`, `[Added Right]`, `[Identical]`.

### 6.3. Paneles Divididos de Esquema y Datos (`CentralPanel`)
* **Panel Superior (`schema_view.rs`):** Comparación DDL side-by-side (`CREATE TABLE ...`) con resaltado de líneas añadida/eliminada (`-` / `+`) usando `ThemePalette` y sintaxis SQL.
* **Panel Inferior con Pestañas Internas:**
  1. `Schema DDL Diff` (vista expandida de columnas, tipos, nullability, defaults y foreign keys en tabla comparativa).
  2. `Data Diff Grid` (`data_grid.rs`): Tabla virtualizada por clave primaria (`PK`):
     * Columnas: `Status` (`M`, `+`, `-`, `=`), `PK`, pares de columnas `Left: col` / `Right: col` (o vista unificada con diff en celda), y columna fija derecha `Actions` con botones `[→ Sync Right]`, `[← Sync Left]`, `[→ Delete Right]`.
     * Celdas modificadas pintadas con `diff_mod_bg`; filas nuevas con `diff_add_bg`; filas borradas con `diff_del_bg`; valores `NULL` renderizados en cursiva `text_muted`.
  3. `Sync Script (SQL)` (`script_view.rs`): Visor SQL con sintaxis resaltada, contador de sentencias DDL/DML y botones `[Copy SQL]`, `[Export .sql]`, `[Execute Script]`.

---

## 7. Fase 6: Ventanas Modales y Diálogos (`egui::Window`)

Todos los modales deben compartir una función envoltorio común `show_ide_modal(ctx, palette, id, title, default_size, add_contents)` que garantice:
* Fondo `palette.bg_modal`, borde `1.0 px` `palette.border_strong`, `CornerRadius::same(6)`.
* Cabecera unificada de `34 px` con icono, título en negrita (`text_primary`), borde inferior `border_subtle` y botón cerrar `×` alineado a la derecha.
* Pie de modal (`footer`) de `42 px` con fondo `palette.bg_chrome`, borde superior `border_subtle`, botones secundarios a la izquierda/centro y botón de acción principal (`accent`) a la derecha.

### 7.1. Modal: Plan de Sincronización (`src/app/sync_window.rs`)
* **Fila de Tarjetas KPI (5 tarjetas horizontales iguales):**
  * `Total Actions` (`text_primary`), `Copy Right` (`diff_add_fg`), `Copy Left` (`accent`), `Delete` (`diff_del_fg`), `Conflict` (`diff_mod_fg`), `Skip / Identical` (`text_muted`).
  * Cada tarjeta usa fondo `palette.bg_chrome`, borde `1.0 px` `palette.border_subtle`, `CornerRadius::same(4)` y padding `10 px`.
* **Tabla de Acciones Virtualizada:**
  * Columnas: `Checkbox`, `Operation`, `File / Resource`, `Source (Local)`, `Direction` (`→`, `←`, `⇄`, `×`), `Target (Remote)`, `Conflict Status`.
  * En filas con conflicto, renderizar un `ComboBox` interactivo `Resolve ⏷` con opciones: `Use Local (Overwrite Target)`, `Use Remote`, `Interactive Merge`, `Skip`.
* **Opciones de Seguridad y Pie:**
  * Checkboxes: `[Dry Run (Simulation only)]`, `[Backup modified files before overwrite]`, `[Stop on first error]`, `[Delete orphaned files on target]`.
  * Botones: `[Cancel]`, `[Export Shell Script / Diff Patch]`, `[⚡ Execute N Actions]` (primario).

### 7.2. Modal: Gestor de Conexiones Remotas y Sitios (`src/sites/impl_site_window.rs`, `impl_session_window.rs`, `src/app/remote_browse.rs`)
* **Layout de 2 columnas:**
  * Izquierda (`220 px`): Lista de sitios guardados agrupados por protocolo (`SFTP`, `FTP/FTPS`, `Git`, `Local`) con búsqueda rápida y botón `+ New Site`.
  * Derecha: Formulario estructurado en secciones (`Host & Port`, `Authentication` con enlace directo al Vault, `SSH Tunnel / Proxy`, `Default Paths`) + botón `[Test Connection]` con feedback visual inline (spinner + badge verde/rojo).
* **`remote_browse.rs`:** Explorador de archivos remotos con breadcrumbs clicables, tabla de archivos (`Name`, `Size`, `Permissions`, `Modified`) y botón `[Select Directory]`.

### 7.3. Modal: Conexión a Base de Datos (`src/db/ui/conn_modal.rs`)
* Selector de motor con tarjetas o segmented control: `[PostgreSQL]`, `[MySQL / MariaDB]`, `[SQLite]`.
* Campos dinámicos según motor (Host, Port, Database, User, Password desde Vault, SSL Mode, o File Picker para SQLite) + selector de perfil guardado (`src/db/profile.rs`) + botón `[Test Connection]`.

### 7.4. Modal: Búsqueda Global (`src/app/search_window.rs`)
* Barra superior con input de búsqueda, toggles `[Aa Match Case]`, `[.* Regex]`, `[W Whole Word]` y filtro de ruta/extensión.
* Lista virtualizada de resultados agrupados por archivo con línea, columna y fragmento de texto resaltado en `accent` / `diff_mod_bg`. Clic abre la pestaña y salta a la línea exacta.

### 7.5. Modales de Configuración, Seguridad y Utilidades
* **Preferencias (`src/preferences/impl_window.rs`):** Pestañas laterales (`Appearance & Theme`, `Diff Engine`, `Fonts & Editor`, `Files & Filters`, `Shortcuts`). Incluye previsualización en vivo de `ThemeMode` y `DensityMode`.
* **Bóveda de Secretos (`src/app/vault_window.rs`):** Pantalla de desbloqueo con contraseña maestra (icono de candado, input oculto con botón mostrar/ocultar) y tabla de credenciales almacenadas (`Name`, `Type`, `Last Used`, `Copy / Edit / Delete`).
* **Workspaces (`src/app/workspaces.rs`):** Tarjetas o lista de espacios de trabajo guardados mostrando pares de rutas/DBs incluidos, fecha de último acceso y botones `[Open Workspace]`, `[Save Current As...]`.
* **Confirmación de Aplicación DB (`src/db/ui/apply.rs`):** Resumen de advertencia (`diff_mod_bg`), vista previa del script SQL transaccional (`BEGIN; ... COMMIT;`), checkbox de confirmación explícita y barra de progreso en tiempo real durante la ejecución.
* **Ayuda y Actualizaciones (`src/help.rs`, `src/update/ui.rs`):** Guía de atajos de teclado organizada en tabla de 2 columnas (`Action` | `Shortcut Badge` en `bg_elevated` con borde `border_strong`) y modal de notas de versión con barra de descarga.

---

## 8. Plan de Ejecución Paso a Paso para el Agente de IA

Ejecutar estrictamente en este orden, verificando `cargo check` al finalizar cada paso:

1. **Paso 1 (Fundación):** Crear `src/ui/mod.rs` y `src/ui/theme.rs` con `ThemeMode`, `DensityMode`, `DensityMetrics` y `ThemePalette`. Conectarlo en `src/app/state.rs`, `src/app/app_impl.rs` y `src/highlight.rs`.
2. **Paso 2 (Chrome IDE):** Refactorizar `src/tabs/impl_bar.rs`, `src/tabs/render.rs`, `src/app/menu.rs` y `src/app/status.rs` usando los tokens de `ThemePalette` y los helpers `ui_filter_pill` / `ui_primary_button`.
3. **Paso 3 (Vista Carpetas):** Actualizar `src/treeview/impl_panes.rs` y `src/app/folders/rows.rs` con el panel lateral unificado, insignias pintadas con `Painter` y tabla virtualizada `show_rows`.
4. **Paso 4 (Vista Archivos):** Actualizar `src/diffview/paint.rs` y `src/diffview/paint_helpers.rs` añadiendo el canal central de merge con `CubicBezierShape`, botones de hunk hover y el minimapa scrollbar derecho de `12 px`. Actualizar también `hex_diff.rs`, `image_diff.rs` y `structured_diff.rs`.
5. **Paso 5 (Vista DB):** Actualizar `src/db/ui/mod.rs`, `schema_view.rs`, `data_grid.rs` y `script_view.rs` aplicando `ThemePalette` y el layout dividido con árbol de objetos lateral.
6. **Paso 6 (Modales):** Crear el helper `show_ide_modal` en `src/app/helpers_ui.rs` y migrar `sync_window.rs`, `conn_modal.rs`, `impl_site_window.rs`, `remote_browse.rs`, `search_window.rs`, `vault_window.rs`, `workspaces.rs`, `apply.rs`, `preferences/impl_window.rs`, `help.rs` y `update/ui.rs`.
7. **Paso 7 (Verificación Final):** Ejecutar `cargo test` completo (incluyendo `src/app/tests/ui.rs`, `src/diffview/tests.rs` y `src/db/ui/tests.rs`) y corregir cualquier warning de compilación.