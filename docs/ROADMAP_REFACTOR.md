# PLAN MAESTRO DE REFACTORIZACIÓN Y EVOLUCIÓN: `mirror-mirror`

> **Instrucciones para el Agente Ejecutor:**  
> Este documento define la hoja de ruta técnica para refactorizar deuda técnica, blindar el rendimiento y agregar nuevas funcionalidades a `mirror-mirror`.  
> **Reglas estrictas:**
> 1. Ejecuta **una sola fase a la vez**. No pases a la siguiente fase sin haber ejecutado `cargo check` y `cargo test` sin errores.
> 2. **Cero Panics:** Prohibido introducir `.unwrap()` o `.expect()` en código de producción.
> 3. **Límite de tamaño por archivo:** Ningún archivo `.rs` nuevo o refactorizado debe superar las **600–800 líneas (~25–30 KB)**. Si un módulo crece más, divídelo en submódulos cohesivos.
> 4. **UI No Bloqueante y RAM $O(1)$:** Mantener toda operación de red, disco y SQL fuera del hilo de renderizado `eframe` mediante canales acotados y *streaming*.

---

## FASE 1: SUITE DE PRUEBAS DE INTEGRACIÓN Y REGRESIÓN (`tests/`)
*Objetivo: Crear una red de seguridad antes de dividir los archivos monolíticos.*

1. Crear el directorio `tests/` en la raíz del proyecto con los siguientes archivos:
   - `tests/file_scan_diff.rs`: Pruebas de comparación de directorios temporales (`tempfile`), detección de cambios binarios/texto, finales de línea (`CRLF` vs `LF`) y manejo de permisos/symlinks.
   - `tests/db_schema_data_diff.rs`: Pruebas con bases SQLite temporales verificando:
     - Diferencias de columnas, tipos e índices (`schema_diff`).
     - Comparación de 50.000 filas en *streaming* verificando exactitud de `LeftOnly`, `RightOnly` y `Modified` (`data_diff`).
     - Generación de scripts SQL (`sync_gen`) y verificación de que aplican limpiamente sobre la base destino.
2. **Criterio de aceptación:** `cargo test` pasa al 100%.

---

## FASE 2: DESPIECE DE ARCHIVOS MONOLÍTICOS ("GOD FILES")
*Objetivo: Reducir archivos de 85–340 KB a módulos pequeños (< 30 KB) para mejorar tiempos de compilación y evitar degradación de contexto en ediciones futuras.*

### 2.1. Despiece de `src/main.rs` (~340 KB)
Extraer la lógica fuera de `main.rs` dejando únicamente el arranque de `eframe::run_native` y la configuración inicial:
```text
src/app/
├── mod.rs          # Struct principal `MirrorApp` e implementación de `eframe::App`
├── state.rs        # Estado global, configuración activa, selección y mensajes de estado
├── menu.rs         # Barra de menú superior, barra de herramientas y atajos de teclado
├── actions.rs      # Despachador de comandos (abrir carpetas, lanzar scans, exportar reportes)
└── worker_bus.rs   # Gestión de canales (`mpsc`/`crossbeam`) entre hilos de fondo y la UI
```

### 2.2. Despiece de `src/db/ui/mod.rs` (~140 KB)
Dividir la interfaz de bases de datos en componentes independientes:
```text
src/db/ui/
├── mod.rs          # Coordinador de vista DB (orquesta paneles y estado de pestaña DB)
├── conn_modal.rs   # (Ya existente - revisar que no tenga lógica de negocio acoplada)
├── db_tree.rs      # Árbol izquierdo de esquemas, tablas, vistas e índices con badges de estado
├── toolbar.rs      # Controles de filtro, dirección de sincronización y acciones rápidas
├── schema_view.rs  # (Ya existente - visor DDL lado a lado)
├── data_grid.rs    # (Ya existente - grilla virtualizada de filas)
└── sync_preview.rs # Modal/panel de vista previa del script SQL generado con resaltado y exportación
```

### 2.3. Despiece de `src/db/diff/sync_gen.rs` (~99 KB) y `src/diffview.rs` (~128 KB)
1. En `src/db/diff/sync_gen/`:
   - `mod.rs`: Trait `SqlDialectGenerator` y orquestador de lotes transaccionales (`BEGIN; ... COMMIT;`).
   - `postgres.rs`, `mysql.rs`, `sqlite.rs`: Implementaciones específicas de escape de identificadores, tipos y sintaxis `ALTER`/`INSERT`/`UPDATE`.
2. En `src/diffview/`:
   - Separar el cálculo/preparación de líneas de diff (`engine.rs`), el renderizado lado a lado (`side_by_side.rs`), la vista unificada (`unified.rs`) y la barra de búsqueda/navegación entre diferencias (`search.rs`).

### 2.4. Auditoría de Memoria en `src/db/diff/data_diff.rs` (~87 KB)
- Verificar que no existan acumulaciones no acotadas (`Vec::new()` creciendo con todas las filas de la tabla).
- Confirmar que los `BLOB` mayores a 64 KB usen hash incremental `blake3` sin retener el buffer completo en memoria, y que los canales hacia `ui` tengan capacidad máxima acotada (`mpsc::channel(32)`) para aplicar *backpressure* TCP.

- **Criterio de aceptación:** `src/main.rs` < 15 KB; ningún archivo en `src/` > 35 KB; `cargo check` y `cargo test` sin errores.

---

## FASE 3: UNIFICACIÓN DE PERFILES Y GESTIÓN DE CREDENCIALES
*Objetivo: Eliminar duplicación entre `src/profiles.rs`, `src/sites.rs` y `src/db/profile.rs`.*

1. Crear `src/vault/` (o consolidar en `src/profiles.rs`):
   - `SecretStore`: Wrapper único sobre el crate `keyring` con manejo homogéneo de errores y fallback seguro si el daemon de secretos del SO no está disponible.
   - `ConnectionProfile`: Enum unificado (`LocalPath`, `Sftp`, `Ftp`, `GitRepo`, `Database`) con metadatos comunes (nombre, grupo/carpeta, color/etiqueta, última conexión).
2. Migrar `sites.rs` y `db/profile.rs` para delegar el almacenamiento de contraseñas y claves privadas exclusivamente a `SecretStore`.
3. **Criterio de aceptación:** Guardar, editar y eliminar conexiones SSH/FTP y de Bases de Datos desde un único gestor de credenciales sin secretos en texto plano en disco.

---

## FASE 4: DIFF SEMÁNTICO PARA ARCHIVOS ESTRUCTURADOS (JSON, YAML, TOML, CSV)
*Objetivo: Evitar falsos positivos por desorden de claves o formato antes de ejecutar el diff de texto.*

1. Crear `src/structured_diff.rs` (activable mediante un toggle `"Diff Semántico"` en la barra de `diffview`):
   - **JSON / YAML / TOML:** Parsear a árbol de valores (`serde_json::Value` / `serde_yaml` / `toml`), ordenar recursivamente las claves de todos los objetos/mapas alfabéticamente y re-serializar con indentación canónica de 2 espacios antes de pasarlo a `similar`.
   - **CSV / TSV:** Detectar delimitador, alinear columnas por encabezado (si difiere el orden de columnas entre izquierda y derecha, reordenarlas según el esquema izquierdo) y formatear en columnas alineadas.
2. **Criterio de aceptación:** Dos archivos JSON con las mismas claves en distinto orden se reportan como idénticos en modo semántico, y diferentes en modo texto crudo.

---

## FASE 5: WORKSPACES (SESIONES GUARDADAS)
*Objetivo: Permitir guardar y restaurar auditorías completas de múltiples pestañas con un clic.*

1. Crear `src/workspace.rs`:
   - Estructura `WorkspaceFile` serializable en JSON/TOML (`.mmws`) que almacena:
     - Lista de pestañas abiertas (`tabs.rs`), indicando tipo (carpetas, archivos, Git o BD), rutas o IDs de perfil (`ConnectionProfile`), filtros activos y modo de comparación.
   - Integrar en `src/app/menu.rs` las opciones: `Archivo -> Guardar Workspace...`, `Abrir Workspace...` y lista de `Workspaces Recientes`.
2. **Criterio de aceptación:** Cerrar `mirror-mirror`, abrir un archivo `.mmws` y restaurar automáticamente todas las pestañas y conexiones configuradas.

---

## FASE 6: MODO CLI / HEADLESS PARA AUTOMATIZACIÓN Y CI/CD
*Objetivo: Exponer el motor de comparación (archivos y bases de datos) por línea de comandos usando `src/lib.rs`.*

1. Añadir `clap` (con feature `derive`) en `Cargo.toml`.
2. En `src/main.rs`, detectar argumentos CLI antes de inicializar `eframe`:
   - `mirror-mirror diff <IZQ> <DER> [--semantic] [--format text|json|html] [--output reporte.html]`
   - `mirror-mirror db-diff --left <PERFIL_O_URI> --right <PERFIL_O_URI> [--schema-only] [--export-sql patch.sql]`
3. Códigos de salida estándar:
   - `0`: Sin diferencias.
   - `1`: Diferencias detectadas (útil para pipelines CI/CD).
   - `2`: Error de ejecución o conexión.
4. **Criterio de aceptación:** Ejecutar `mirror-mirror db-diff` en terminal sin servidor gráfico (`DISPLAY` vacío) generando un parche `.sql` válido.
