# Database Compare — documentación técnica

Estado real del módulo de comparación de bases de datos de Mirror Mirror
(versión 0.9.5). Sustituye al plan inicial de implementación: describe la
arquitectura y los algoritmos que se ejecutan actualmente.

## 1. Alcance

- Motores: PostgreSQL, MySQL 5.7+/8/MariaDB y SQLite.
- Comparación de esquema y de datos, generación de SQL DDL/DML, aplicación
  controlada, informes y sesiones.
- La comparación de datos nunca carga tablas completas en RAM. La aplicación
  de SQL es siempre explícita y revisable.

## 2. Estructura

```text
src/db/
├── mod.rs                  fachada pública
├── error.rs                DbError
├── model.rs                modelo canónico de esquema y valores
├── profile.rs              perfiles sin secretos + keyring
├── connection.rs           pools, túnel SSH, ejecución y ApplyOutcome
├── sql_script.rs           divisor de sentencias SQL
├── report.rs               informes HTML/CSV/JSON por lotes
├── introspect/
│   ├── postgres.rs
│   ├── mysql.rs
│   └── sqlite.rs
├── diff/
│   ├── schema_diff.rs
│   ├── data_diff/
│   │   ├── mod.rs          tipos, opciones y plan
│   │   ├── plan.rs         proyección, clave y filtros
│   │   ├── stream.rs       merge-join y backpressure
│   │   ├── exact.rs        multiconjunto exacto en SQLite temporal
│   │   ├── checksum.rs     reducción probabilística
│   │   ├── decode.rs       decodificación de filas y BLOB
│   │   ├── codec.rs        codificación binaria de valores
│   │   └── store.rs        almacén temporal de diferencias
│   └── sync_gen/
│       ├── mod.rs          sinks, planes y API pública
│       ├── ddl.rs          planificador DDL y riesgos
│       ├── dml.rs          INSERT/UPDATE/DELETE incremental
│       └── literals.rs     literales por dialecto
└── ui/
    ├── mod.rs
    ├── data.rs             planificación del data diff
    ├── data_grid.rs        grilla paginada
    ├── script_view.rs      visor de script por líneas
    ├── apply.rs            riesgos, dry-run y aplicación
    └── schema_view.rs
```

## 3. Seguridad y credenciales

- Los perfiles se guardan sin contraseñas; los secretos viven en el llavero del
  sistema (`keyring`).
- Los pools de lectura aplican solo lectura y zona horaria UTC:
  - PostgreSQL: `SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY` y
    `SET TIME ZONE 'UTC'`.
  - MySQL/MariaDB: `SET SESSION TRANSACTION READ ONLY` y
    `SET time_zone = '+00:00'`.
  - SQLite: archivo abierto en modo de solo lectura.
- El túnel SSH usa la misma política de verificación de clave de host que SFTP;
  una clave desconocida exige aprobación explícita y una clave distinta se
  rechaza.
- La generación de SQL nunca ejecuta nada. La aplicación requiere confirmación
  y, para operaciones destructivas, una autorización adicional.
- Los informes y almacenes temporales no contienen credenciales.

## 4. Modelo canónico

### 4.1 Tipos

`CanonicalType` incluye enteros signed/unsigned, decimales con precisión y
escala, floats, booleanos, varchar/text, blob, date/time, timestamp con y sin
zona, JSON, UUID y tipos desconocidos conservados con su nombre original.

### 4.2 Valores

`CanonicalValue` normaliza NULL, booleanos, enteros, decimales (`normalized`),
bits IEEE-754 (`-0.0 == 0.0`, un único NaN), texto, bytes, timestamps y BLOB
grandes:

- `LargeBlob { byte_len, hash }`: longitud + BLAKE3.
- `LargeBlobSize { byte_len }`: modo explícito “solo tamaño”, el contenido no
  se comparó.

### 4.3 Metadatos de esquema

- `ColumnMeta`: autoincremento, identidad, columnas generadas, collation y
  `ON UPDATE`.
- `IndexColumn`: columna o expresión, orden, NULLS y prefijo.
- `Index`: único, método, INCLUDE, predicado y origen.
- `TableExtras`: CHECK, nombre de PK, características no verificables y huella
  del DDL original.
- `Constraint`: FK con acciones, `MATCH`, diferibilidad e inicialización.

Las características no verificables se muestran en el DDL canónico
(`-- SIN VERIFICAR: …`) para no declarar igualdad cuando falta información.

## 5. Introspección

- **PostgreSQL**: `information_schema` + `pg_catalog`; identidad, generadas,
  collation, índices con expresión/método/INCLUDE/WHERE, CHECK y FK completas.
- **MySQL/MariaDB**: `information_schema`; unsigned, autoincremento, generadas,
  collation, `ON UPDATE`, CHECK, índice con método/orden/prefijo/expresión.
  - Si el servidor no expone `statistics.expression`, se usa un fallback y se
    marca como no verificado.
  - MySQL 5.7 no tiene `check_constraints`; la carencia se marca y no impide la
    introspección.
- **SQLite**: `sqlite_master`, `table_xinfo`, PRAGMA de índices/FK y un parser
  conservador del DDL para collation, generadas, AUTOINCREMENT y CHECK. Cuando
  una parte no se puede interpretar se añade una huella del DDL original.

## 6. Diff de esquema

Cada tabla se convierte en DDL canónico determinista y se compara con el motor
de texto de la aplicación. El DDL incluye columnas por posición, PK, CHECK,
índices, FK, collations y metadatos avanzados.

## 7. Data diff

### 7.1 Modos

- **Merge**: requiere clave (PK, UNIQUE NOT NULL o clave manual). Consulta ambos
  lados ordenados con collation binaria para claves de texto y hace un
  *two-pointer merge-join* con verificación de monotonicidad.
- **Exact**: para tablas sin clave. Codifica cada fila (hash BLAKE3 + valores) en
  una SQLite temporal privada, la ordena por `(hash, valores)` y hace un merge
  de multiconjuntos. Los duplicados se conservan y las filas modificadas
  aparecen como una fila sobrante por lado.
- **Checksum**: reducción probabilística de memoria constante (recuento, XOR y
  suma de hashes). La interfaz lo presenta como probabilístico: una coincidencia
  no demuestra igualdad.

### 7.2 Memoria y backpressure

El motor mantiene solo la fila actual de cada lado y un búfer de `chunk_size`.
El canal Tokio es acotado, por lo que la lectura de red se suspende cuando el
consumidor no drena. En modo exacto, el almacenamiento es disco; solo vive en
RAM la fila actual y el búfer de salida.

### 7.3 Almacén de resultados

La UI no conserva `Vec<RowDiff>`: cada lote se escribe en una SQLite temporal
privada (`0700`, WAL, `synchronous=OFF`). La grilla consulta páginas de 256
filas y los filtros/counters usan índices. El directorio se elimina al cancelar,
cerrar la vista o destruir el estado.

### 7.4 Filtros y columnas

- Columnas comunes incluidas/excluidas.
- Filtros independientes por lado: columna, operador y valor. El valor se
  convierte al tipo real y se envía como parámetro SQL; nunca se concatena.
- `trim_trailing_spaces` opcional.
- Consultas `SELECT` independientes por lado, ejecutadas en solo lectura.
- Reglas por tabla guardadas en la sesión.

### 7.5 BLOB

`BlobMode`:

- `Hash` (por defecto): BLOB pequeños completos; grandes por longitud + BLAKE3.
- `Size`: BLOB grandes por longitud y marcados como “solo tamaño”.
- `Full`: contenido completo, con el coste de memoria correspondiente.
- `Exclude`: columnas BLOB fuera de la proyección, el diff y el DML.

Los BLOB no transferibles se omiten en el DML con comentario y advertencia.

## 8. Generación SQL

### 8.1 Escritura incremental

`ScriptSink` permite escribir en memoria (`Body`) o directamente en un archivo
(`FileSink`). `DmlScriptBuilder` consume diferencias por lotes desde el almacén
temporal. El visor lee el archivo por líneas bajo demanda y guarda un índice de
offsets en otro temporal; el script completo no se mantiene en RAM.

### 8.2 Literales

- NUL no se elimina: se convierte en error en PostgreSQL/SQLite y en binario
  UTF-8 explícito en MySQL.
- MySQL usa `CONVERT(X'…' USING utf8mb4)` cuando hay barras invertidas o
  controles, para ser correcto con `NO_BACKSLASH_ESCAPES`.
- NaN/Infinity: PostgreSQL emite sus literales; MySQL/SQLite devuelven error.
- Bytea usa `decode('hex','hex')`; MySQL/SQLite usan `X'…'`.
- Timestamps naive y con zona se distinguen; valores fuera de rango devuelven
  error en lugar de convertirse en NULL.
- Floats `f32` se formatean como `f32` para no introducir dígitos ajenos.

### 8.3 DDL, riesgo y aplicación

`plan_ddl` ordena la creación por dependencias FK y la eliminación de forma
inversa. En ciclos, PostgreSQL/MySQL crean las tablas sin FK y las añaden con
`ALTER TABLE`; SQLite usa orden determinista.

Cada operación se clasifica como no destructiva, potencialmente destructiva,
destructiva o no soportada automáticamente. La UI muestra origen, destino,
dirección, sentencias, riesgos y advertencias; las destructivas exigen una
casilla adicional. La vista previa y la ejecución usan el mismo plan.

`ApplyOutcome` informa estado, sentencias ejecutadas, sentencia fallida, detalle,
rollback verificado y commits implícitos. En MySQL nunca se afirma rollback tras
DDL. El esquema se refresca también tras un fallo.

## 9. Informes y sesiones

- Informes HTML/CSV/JSON leen el almacén por lotes (`report.rs`), incluyen
  metadatos/opciones/advertencias y se escriben de forma atómica.
- Los workspaces guardan perfiles, esquemas, tabla, reglas por tabla, dirección
  y resumen de resultados recientes. Nunca guardan contraseñas ni filas.

## 10. Pruebas y CI

- Pruebas unitarias por motor de normalización y por algoritmo.
- Integración SQLite completa (esquema, datos, 250k filas, BLOB, cancelación).
- `tests/db_integration.rs` contra PostgreSQL/MySQL/MariaDB reales cuando
  existen `MIRROR_TEST_PG_URL`, `MIRROR_TEST_MYSQL_URL`,
  `MIRROR_TEST_MARIADB_URL`.
- Benchmarks reproducibles en `docs/PERFORMANCE.md`.
- CI: formato, check/test/clippy en Linux/Windows/macOS, integración SQL con
  PostgreSQL 16, MySQL 8, MariaDB 10.11 y un job adicional con MySQL 5.7.

## 11. Limitaciones conocidas

- La comparación es de una tabla seleccionada por ejecución; no hay batch de
  todas las tablas desde la UI.
- Las consultas personalizadas no ofrecen binding de parámetros posicionales en
  la UI; los filtros estructurados sí.
- La aplicación de SQL es por script; no se usan parámetros tipados para el DML.
- El modo exacto consume disco proporcional a las filas.
- MySQL con DDL puede dejar cambios parciales aunque el resultado se informe.
- La detección de renombrados remotos está limitada por el tamaño máximo de
  lectura usado para el hash.
