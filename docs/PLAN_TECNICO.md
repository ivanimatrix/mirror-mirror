# MIRROR MIRROR 0.9.3 — PLAN TÉCNICO DE IMPLEMENTACIÓN

**Objetivo:** consolidar, corregir y ampliar el proyecto existente, manteniendo su arquitectura, funcionalidades y compatibilidad.

## 1. REGLAS GENERALES

Proyecto: Rust 2021, egui/eframe 0.29, Tokio, SQLx 0.9, MySQL/MariaDB, PostgreSQL, SQLite, ssh2, BLAKE3 y demás dependencias actuales.

**Reglas obligatorias:**

1. No reconstruir la aplicación ni reemplazar su arquitectura.
2. No cambiar lenguaje, framework gráfico ni motor de concurrencia.
3. No eliminar funcionalidades existentes.
4. Reutilizar implementaciones actuales; no duplicarlas.
5. No introducir dependencias sin justificación.
6. Mantener compatibilidad Linux, Windows y macOS.
7. No bloquear la interfaz egui.
8. Priorizar streaming, procesamiento por lotes, backpressure y almacenamiento temporal.
9. No alterar datos silenciosamente ni ejecutar operaciones destructivas sin autorización.
10. Evitar `unwrap()`, `expect()` y `unsafe` en producción.
11. Mantener compatibilidad con perfiles y espacios de trabajo existentes.
12. No realizar refactorizaciones masivas ni cambios ajenos a la tarea.

**Método:** inspeccionar → identificar lo existente → implementar → probar → documentar. Si algo ya está correctamente implementado, verificarlo y no reconstruirlo.

Trabajar una fase a la vez. Al finalizar cada fase, presentar resultados y esperar autorización para continuar.

## 2. FASE 0 — AUDITORÍA Y LÍNEA BASE

No modificar código.

1. Inspeccionar estructura, dependencias, módulos, pruebas, CI y distribución.
2. Revisar especialmente:

```text
src/db/
src/db/ui/
src/db/diff/
src/remote/
src/structured_diff.rs
src/workspace.rs
src/scan.rs
Cargo.toml
Cargo.lock
README.md
PACKAGING.md
CHANGELOG.md
```

3. Identificar funcionalidades existentes, duplicaciones, riesgos y problemas.
4. Ejecutar:

```bash
cargo fmt --check
cargo check --locked
cargo test --locked
cargo clippy --locked -- -D warnings
```

**Resultado esperado:** informe de arquitectura, problemas existentes, pruebas, errores previos y propuesta de ejecución. No implementar todavía.

## 3. FASE 1 — SEGURIDAD Y CONFIABILIDAD

### 1.1. Verificación SSH

Archivos principales: `src/remote/sftp.rs`, `src/db/connection.rs`.

- Eliminar aceptación silenciosa de hosts desconocidos.
- Mostrar huella SHA-256 y solicitar confirmación.
- Guardar claves solamente después de aceptar.
- Rechazar claves modificadas.
- No ignorar errores de lectura/escritura de `known_hosts`.
- Compartir una política coherente entre SFTP y Database Compare.
- Implementar confirmación asíncrona sin bloquear egui.

**Aceptación:** primera conexión solicita aprobación; claves conocidas coincidentes funcionan; claves modificadas se rechazan; errores de persistencia se informan.

### 1.2. Persistencia atómica

Archivos principales: `src/workspace.rs`, `src/remote/sftp.rs`, `src/db/ui/apply.rs`.

- Implementar escritura temporal + flush + sincronización cuando corresponda + renombrado.
- Manejar diferencias Windows/Unix.
- Limpiar temporales ante errores.
- Preservar archivos anteriores si falla la escritura.
- Aplicar permisos restrictivos a información sensible.
- Informar errores de persistencia.

**Aceptación:** ninguna interrupción deja configuraciones parcialmente escritas ni destruye archivos anteriores.

### 1.3. FTP seguro

Archivo: `src/remote/ftp.rs`.

- Evaluar soporte real de `suppaftp`.
- Incorporar FTPS explícito y, si es viable, implícito.
- Mantener FTP convencional por compatibilidad.
- Advertir cuando se utilice FTP sin cifrado.
- Validar certificados TLS.
- Diferenciar protocolos en la interfaz.

**Aceptación:** FTP existente sigue funcionando; FTPS valida certificados; no se deshabilita TLS para facilitar conexiones. Si no es viable, documentar la limitación antes de cambiar dependencias.

### 1.4. Cancelación SQL

Archivos: `src/db/connection.rs`, `src/db/ui/apply.rs`, estado/UI correspondiente.

- Incorporar cancelación cooperativa a `execute_raw()` y `execute_dry_run()`.
- Permitir cancelar espera de conexión y ejecución entre sentencias.
- Investigar cancelación de consultas en curso por motor.
- Agregar timeouts configurables.
- Distinguir cancelación previa, durante y posterior a una operación.
- Informar cambios parciales y no afirmar rollback sin verificarlo.
- Liberar recursos correctamente.

**Aceptación:** UI no bloqueada, cancelación informada correctamente y estado real de las modificaciones reflejado.

## 4. FASE 2 — MEMORIA Y RENDIMIENTO

### 2.1. Almacenamiento temporal de Data Diff

Archivos principales: `src/db/ui/data_grid.rs`, `src/db/diff/data_diff/`, `src/db/ui/`.

**Problema:** `DataGridState.rows: Vec<RowDiff>` acumula todas las diferencias. La virtualización no evita el consumo de RAM.

Implementar almacenamiento temporal SQLite por sesión:

```text
Data Diff Engine
      ↓
Canal acotado
      ↓
SQLite temporal
      ↓
Grilla virtualizada y paginada
```

Requisitos:
- Inserciones por lotes.
- Consultas por rangos/páginas.
- Filtros por tipo de diferencia.
- Contadores por categoría.
- Recuperación de detalles y valores originales.
- Conservación de claves y datos necesarios para DML.
- Limpieza al cancelar/cerrar.
- No guardar credenciales.

Eliminar la dependencia de cargar todos los `RowDiff` en RAM.

**Aceptación:** comparar hasta 1 millón de diferencias cuando el entorno lo permita, sin crecimiento lineal de RAM; grilla, filtros, contadores y detalles correctos.

Medir RAM máxima, tiempo de comparación, inserción, apertura de grilla y tamaño temporal con 10k, 100k, 250k y 1M de diferencias.

### 2.2. Generación SQL incremental

Archivos: `src/db/diff/sync_gen/`, `src/db/ui/apply.rs`.

- Ampliar `DmlScriptBuilder` para escribir mediante `std::io::Write` o interfaz equivalente.
- Consumir diferencias desde el almacenamiento temporal por lotes.
- Soportar archivo temporal, archivo definitivo y buffer limitado.
- Evitar `String` gigantescos.
- Adaptar ScriptViewer para leer bloques/líneas bajo demanda.
- Evitar almacenar rangos de millones de líneas.
- Mantener resaltado, guardado y copia cuando sea razonable.

**Aceptación:** generar y guardar scripts grandes sin cargar todos los resultados ni el SQL completo en RAM; orden y contenido idénticos.

### 2.3. BLOB grandes

Archivo: `src/db/diff/data_diff/decode.rs`.

- Evitar materializar BLOB completos antes de calcular hashes.
- Evaluar lectura fragmentada según capacidades de cada driver.
- Agregar opciones: excluir, comparar tamaño, comparar hash o contenido completo.
- No presentar BLOB excluidos como idénticos.
- Informar claramente los BLOB omitidos en sincronización.
- Diseñar transferencia eficiente para una etapa posterior.

**Aceptación:** memoria controlada, comparación explícita y ninguna sincronización que aparente transferir BLOB omitidos.

## 5. FASE 3 — PRECISIÓN DE DATABASE COMPARE

### 3.1. Modelo canónico

Archivo: `src/db/model.rs`; introspectores MySQL, PostgreSQL y SQLite.

Ampliar el modelo para representar correctamente:

- Enteros signed/unsigned.
- AUTO_INCREMENT e identidades.
- Timestamp con/sin zona horaria.
- Collation.
- Columnas generadas.
- Índices funcionales y parciales, expresiones, WHERE, orden, método e INCLUDE.
- CHECK, UNIQUE, PRIMARY KEY y FOREIGN KEY.
- Acciones referenciales y propiedades específicas disponibles.

No interpretar información desconocida como igualdad. No perder semántica de tipos. No generar conversiones que excedan la capacidad del destino.

**Aceptación:** introspectores consistentes, diferencias incompatibles identificadas y pruebas de normalización por motor.

### 3.2. Fidelidad de literales SQL

Archivo: `src/db/diff/sync_gen/literals.rs`.

Revisar NUL, backslashes, comillas, NaN, Infinity, decimales, binarios, fechas, timestamps, Unicode y `NO_BACKSLASH_ESCAPES`.

- No eliminar ni sustituir valores silenciosamente.
- No convertir valores no representables en NULL.
- Usar parámetros tipados para ejecución directa cuando corresponda.
- Aplicar escapes específicos del motor al exportar SQL.
- Devolver error o advertencia bloqueante ante valores no representables.

**Aceptación:** valores exactos, explícitamente no representables o excluidos por el usuario. Nunca alterados silenciosamente.

### 3.3. Checksum y comparación exacta

Archivo: `src/db/diff/data_diff/checksum.rs`.

Diferenciar:

- Checksum: probabilístico, memoria constante.
- Modo exacto: comparación de multiconjuntos, incluyendo duplicados, sin clave primaria.

Implementar modo exacto mediante ordenamiento externo o SQLite temporal, sin cargar toda la tabla en RAM.

La interfaz debe indicar qué modalidad se utilizó. Nunca presentar coincidencia de checksum como demostración matemática de igualdad.

**Aceptación:** duplicados correctamente tratados, modo exacto sin pérdida de filas y pruebas con tablas sin PK.

## 6. FASE 4 — SINCRONIZACIÓN SEGURA DE BASES DE DATOS

### 4.1. Clasificación de riesgos

Archivos: `src/db/diff/sync_gen/ddl.rs`, `src/db/ui/apply.rs`.

Clasificar operaciones según su riesgo real:

- No destructivas.
- Potencialmente destructivas.
- Destructivas.
- No soportadas automáticamente.

Identificar cambios de tipo, eliminación de columnas/tablas/índices/restricciones y modificaciones de claves.

Agregar controles explícitos para operaciones destructivas, desactivados por defecto.

Antes de aplicar, mostrar origen, destino, dirección, objetos, cantidad de operaciones, advertencias y limitaciones transaccionales.

**Aceptación:** ninguna operación destructiva se ejecuta sin autorización; vista previa idéntica al plan ejecutado.

### 4.2. Planificador DDL

Archivo: `src/db/diff/sync_gen/ddl.rs`.

- Construir grafo de dependencias por claves foráneas y objetos relacionados.
- Ordenar creación de tablas independientes y dependientes.
- Crear índices y restricciones en orden válido.
- Resolver dependencias circulares según capacidades del motor.
- Ordenar modificaciones y eliminaciones.
- No asumir que todos los motores admiten la misma estrategia.

**Aceptación:** pruebas con tablas independientes, dependencias encadenadas, ciclos y eliminaciones relacionadas.

### 4.3. Transacciones y estados parciales

Archivos: `src/db/connection.rs`, `src/db/ui/apply.rs`.

Distinguir estados: no iniciado, ejecutando, completado, cancelado, parcialmente aplicado, fallido y revertido (solo si se verificó).

Considerar commits implícitos DDL de MySQL/MariaDB. Informar sentencia fallida, operaciones completadas y limitaciones sin exponer secretos.

**Aceptación:** la UI nunca informa éxito o rollback cuando no corresponde.

## 7. FASE 5 — FUNCIONALIDADES DATABASE COMPARE

### 5.1. Filtros avanzados

Archivos: `src/db/diff/data_diff/plan.rs`, `src/db/ui/data_grid.rs`.

Agregar:
- Selección/exclusión de columnas.
- Clave manual.
- WHERE independiente por lado.
- Selección/exclusión de tablas.
- Exclusión de BLOB.
- Opciones de espacios finales.
- Reglas por tabla.

Aplicar filtros en el servidor cuando sea posible. Usar parámetros SQL; no concatenar entradas del usuario.

**Aceptación:** filtros correctos, independientes por lado y sin descargar filas excluidas innecesariamente.

### 5.2. SELECT vs SELECT

Comparar resultados de consultas independientes en ambos motores.

Incluir:
- Consultas por lado.
- Parámetros.
- Selección de clave.
- Comparación exacta/checksum.
- Diferencias por fila.
- Exportación.
- Cancelación.

Usar conexiones de lectura. No permitir operaciones de modificación. No validar seguridad comprobando únicamente si el texto comienza por SELECT.

**Aceptación:** comparar consultas sobre tablas distintas y detectar filas adicionales, faltantes y modificadas sin bloquear la UI.

### 5.3. Sesiones

Guardar:
- Perfiles izquierdo/derecho.
- Esquemas y tablas.
- Filtros.
- Opciones.
- Dirección preferida.
- Resultados recientes cuando sea razonable.

Integrar con workspace. Nunca guardar contraseñas en texto plano.

### 5.4. Informes

Exportar HTML, CSV y JSON con fecha, motores, esquemas, tablas, estadísticas, diferencias, advertencias y opciones utilizadas.

Generar desde almacenamiento temporal, sin cargar todos los resultados en RAM.

## 8. FASE 6 — COMPARADOR DE ARCHIVOS Y CARPETAS

### 6.1. Comparación hexadecimal

Nuevo módulo independiente `src/hex_diff/`.

Implementar vista hexadecimal/ASCII, offsets, bloques diferentes, navegación, tamaños y lectura por bloques.

No desarrollar un editor hexadecimal completo.

**Aceptación:** archivos pequeños/grandes, diferencias en cualquier posición, tamaños distintos y RAM acotada.

### 6.2. Comparación visual de imágenes

Nuevo módulo `src/image_diff/`.

Implementar:
- Vista lado a lado.
- Zoom sincronizado.
- Ajuste de escala.
- Superposición y transparencia.
- Diferencias por píxel.
- Mapa de diferencias.
- Dimensiones y metadatos.

Reutilizar `image` si es suficiente. Controlar memoria al decodificar imágenes grandes.

**Aceptación:** PNG, JPEG y otros formatos soportados justificadamente; dimensiones distintas, transparencia e interfaz fluida.

### 6.3. Comparación semántica adicional

Archivo: `src/structured_diff.rs`.

Ya existe JSON, YAML, TOML, CSV y TSV. Ampliar con comparadores independientes para:

1. XML.
2. INI.
3. Properties.
4. Markdown estructural.
5. SQL estructural.
6. HTML/DOM, si es viable.

Mantener vista textual como alternativa. No perder orden cuando sea significativo ni ocultar errores de parseo.

**Aceptación:** detección correcta, diferencias estructurales y compatibilidad con comparador actual.

### 6.4. Renombrados y movimientos

Detectar mediante tamaño y hash completo; similitud solo como modalidad secundaria.

Diferenciar:
- Nuevo.
- Eliminado.
- Renombrado.
- Movido.
- Movido y modificado.

No considerar renombrado únicamente por coincidencia de tamaño.

**Aceptación:** pruebas de renombrados, movimientos, modificaciones, duplicados y falsos candidatos.

### 6.5. Simulación de sincronización

Mostrar antes de ejecutar:
- Copias.
- Reemplazos.
- Eliminaciones.
- Renombrados.
- Conflictos.
- Tamaño total.
- Espacio estimado.
- Exclusiones y errores previsibles.

Permitir seleccionar operaciones. La simulación no modifica archivos.

**Aceptación:** plan fiel a la ejecución, exclusiones respetadas, eliminaciones autorizadas y cancelación segura.

## 9. FASE 7 — REFACTORIZACIÓN SELECTIVA

Solo después de estabilizar las fases críticas.

Revisar:
- `src/db/connection.rs`.
- `src/db/ui/`.
- `src/db/diff/`.
- `scan.rs`.
- `diffview.rs`.
- `treeview.rs`.
- `remote.rs`.
- `tabs.rs`.
- `main.rs`.

Separar responsabilidades únicamente cuando exista acoplamiento o complejidad real. No dividir archivos solo por cantidad de líneas. No reescribir `main.rs` masivamente.

**Aceptación:** menor acoplamiento, responsabilidades claras, sin duplicaciones ni regresiones y sin abstracciones innecesarias.

## 10. FASE 8 — PRUEBAS, RENDIMIENTO Y CI

### 8.1. Integración SQL

Agregar pruebas con servicios reales:
- SQLite.
- PostgreSQL.
- MySQL.
- MariaDB.

Cubrir introspección, tipos, claves, índices, restricciones, DDL, DML, BLOB, transacciones, cancelación y errores.

Incluir versiones representativas de MySQL, especialmente las antiguas que se declaran compatibles.

### 8.2. Rendimiento

Medir tiempo, RAM máxima, CPU, temporales y respuesta UI.

**Archivos:** árboles pequeños y grandes, cientos de miles de archivos, archivos grandes y remotos.

**Bases de datos:** 10k, 100k, 250k y 1M de filas, muchas columnas, BLOB y grandes cantidades de diferencias.

Las mediciones deben ser reproducibles.

### 8.3. Multiplataforma

Validar Linux, Windows y macOS, especialmente rutas, permisos, persistencia atómica, keyring, SSH, FTP/FTPS y temporales.

### 8.4. CI

Agregar workflow para pushes y Pull Requests:

```bash
cargo fmt --check
cargo check --locked
cargo test --locked
cargo clippy --locked -- -D warnings
```

Pruebas SQL de integración en job independiente.

**Aceptación:** CI detecta errores antes de releases y no depende innecesariamente de servicios externos para las comprobaciones básicas.

## 11. FASE 9 — DOCUMENTACIÓN Y DISTRIBUCIÓN

Actualizar:

- `README.md`: describir archivos, carpetas, Git, conexiones remotas, comparación semántica, Database Compare, CLI, sincronización, requisitos e instalación.
- `docs/DB_DIFF_SPEC.md`: convertirlo en documentación técnica del estado real, arquitectura, modelo, algoritmos, checksum, temporales, SQL, limitaciones y seguridad.
- `Cargo.toml`: actualizar descripciones y metadatos del producto.
- `PACKAGING.md`: requisitos, dependencias, características y limitaciones por plataforma.
- `CHANGELOG.md`: funcionalidades, correcciones, cambios incompatibles y seguridad.

No cambiar identificadores ni versiones sin justificación.

**Aceptación:** documentación consistente con el código y distribución.

## 12. FUERA DE ALCANCE POR AHORA

No implementar durante este plan:
- Migraciones automáticas completas entre motores diferentes.
- Sincronización bidireccional automática de bases de datos.
- Sistema interno de plugins.
- Reemplazo de egui, SQLx o Tokio.
- Reescritura del motor.
- Editor SQL completo.
- Editor hexadecimal completo.
- Editor de imágenes.
- Sincronización automática sin vista previa.

## 13. ORDEN OBLIGATORIO

| Fase | Trabajo |
|---|---|
| 0 | Auditoría |
| 1 | Seguridad y confiabilidad |
| 2 | Memoria y rendimiento |
| 3 | Precisión de Database Compare |
| 4 | Sincronización segura |
| 5 | Funcionalidades Database Compare |
| 6 | Comparador de archivos |
| 7 | Refactorización |
| 8 | Pruebas y CI |
| 9 | Documentación |

Las pruebas deben acompañar todas las fases. No comenzar las fases 5 y 6 antes de completar las fases 1 a 4.

## 14. INFORME OBLIGATORIO POR FASE

Entregar un resumen con:

1. Estado: completada, parcial, bloqueada o no implementada.
2. Problemas resueltos.
3. Solución técnica.
4. Archivos modificados.
5. Compatibilidad Linux/Windows/macOS y motores SQL.
6. Pruebas ejecutadas y resultados.
7. Pruebas no ejecutadas y motivo.
8. Mediciones de rendimiento cuando correspondan.
9. Limitaciones pendientes.
10. Próximo paso.

Nunca afirmar que se compiló o probó algo sin haberlo ejecutado.

## 15. INSTRUCCIÓN INICIAL AL AGENTE

Actúa como ingeniero senior especializado en Rust, egui, Tokio, SQLx, seguridad y aplicaciones multiplataforma.

Trabaja exclusivamente sobre el repositorio existente.

**Comienza únicamente por la FASE 0.**

No modifiques código todavía. Inspecciona el proyecto, identifica qué tareas ya están resueltas, cuáles están pendientes y cuáles requieren corrección.

Entrega el informe de línea base y espera autorización.

Después implementa una fase por vez, respetando todas las condiciones de aceptación. Si una funcionalidad ya existe correctamente, no la reconstruyas: verifica su comportamiento y continúa.

Si encuentras un problema arquitectónico que requiera cambiar decisiones importantes, detente y explica el motivo antes de modificarlo.

**Prioridad absoluta: seguridad, exactitud, eficiencia de memoria, estabilidad y compatibilidad, antes que cantidad de funcionalidades.**
