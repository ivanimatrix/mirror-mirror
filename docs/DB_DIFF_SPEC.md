# PLAN MAESTRO DE ARQUITECTURA E IMPLEMENTACIÓN: MÓDULO `db_diff` PARA `mirror-mirror`

> **Instrucciones para el Agente Ejecutor:**  
> Este documento constituye la especificación única y autoritativa para implementar el módulo de comparación de bases de datos (`Schema Diff` + `Data Diff` + `SQL Sync Generator`) en `mirror-mirror`.  
> Lee todo el documento antes de modificar archivos. Ejecuta la implementación estrictamente por fases, validando compilación (`cargo check`) y pruebas (`cargo test`) al concluir cada fase.

---

## 1. CONTEXTO DEL PROYECTO Y RESTRICCIONES DE INGENIERÍA

### 1.1. Stack Actual de `mirror-mirror`
- **Lenguaje:** Rust (2021 edition)
- **UI:** `eframe` / `egui` (renderizado inmediato a 60 FPS; prohibido bloquear el hilo principal)
- **Crates existentes relevantes:** `similar` (diff de texto), `syntect` (resaltado de sintaxis), `ssh2` (sesiones SSH), `keyring` (almacenamiento seguro de credenciales en el SO), `rfd` (diálogos nativos de archivo).

### 1.2. Invariantes Arquitectónicas (Obligatorias)
1. **Memoria Constante ($O(1)$) en Data Diff:** Prohibido cargar tablas completas en RAM (`Vec<Row>`). La comparación de registros debe operar mediante *streaming* asíncrono (`futures::Stream`) usando un algoritmo **Two-Pointer Sorted Merge-Join** con *backpressure* de red.
2. **UI 100% No Bloqueante:** Toda operación de I/O, túnel SSH, introspección y *diff* debe ejecutarse en un runtime `tokio` en segundo plano, enviando actualizaciones incrementales a `eframe` mediante canales acotados (`tokio::sync::mpsc` / `crossbeam_channel`) y llamando a `ctx.request_repaint()`.
3. **Virtualización Estricta en UI:** La grilla de resultados de filas solo renderiza las ~30–50 filas visibles en pantalla (`egui_extras::TableBuilder::body().rows(...)`).
4. **Seguridad por Defecto:**
   - Todas las sesiones de lectura deben forzar transacciones de solo lectura (`SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY` en PostgreSQL; `SET SESSION TRANSACTION READ ONLY` en MySQL; `PRAGMA query_only = ON` en SQLite).
   - Ninguna contraseña o clave privada se persiste en texto plano en archivos de configuración; usar exclusivamente el crate `keyring`.
5. **Cero Panics en Runtime:** Prohibido `.unwrap()` y `.expect()` en código de producción. Toda falla debe propagarse mediante `Result<T, DbError>`.
6. **Cancelación Cooperativa:** Toda tarea de introspección o comparación debe aceptar un `CancellationToken` (`tokio_util::sync::CancellationToken`) para abortar de inmediato y liberar sockets.

---

## 2. ACTUALIZACIÓN DE DEPENDENCIAS (`Cargo.toml`)

Añadir o verificar las siguientes dependencias en `Cargo.toml` (manteniendo compatibilidad con compilación cruzada Linux/Windows/macOS):

```toml
[dependencies]
# Motor SQL asíncrono unificado (PostgreSQL, MySQL 5.6+/8/MariaDB, SQLite)
sqlx = { version = "0.9", features = [
    "runtime-tokio",
    "tls-rustls",
    "postgres",
    "mysql",
    "sqlite",
    "chrono",
    "bigdecimal",
    "uuid",
    "json"
] }
tokio = { version = "1", features = ["rt-multi-thread", "sync", "net", "io-util", "macros", "time"] }
tokio-util = { version = "0.7", features = ["sync"] }
futures = "0.3"
blake3 = "1.8"
thiserror = "2.0"
serde = { version = "1.0", features = ["derive"] }
chrono = { version = "0.4", features = ["serde"] }
bigdecimal = "0.4"
egui_extras = "0.31" # Ajustar versión exacta para que coincida con `eframe` en Cargo.toml
```

---

## 3. ESTRUCTURA DE DIRECTORIOS (`src/db/`)

Crear una jerarquía modular completamente desacoplada de la capa visual:

```text
src/db/
├── mod.rs                  # Fachada pública, re-exports y orquestador de sesiones
├── error.rs                # Enum `DbError` (thiserror) con contexto accionable
├── model.rs                # AST normalizado (Catalog, Schema, Table, Column, Index, Constraint, CanonicalValue)
├── profile.rs              # Perfiles de conexión serializables (sin secretos) + integración con `keyring`
├── connection.rs           # Pool manager, enforcement READ ONLY y Túnel SSH Local Port Forwarding (`ssh2`)
├── introspect/
│   ├── mod.rs              # Trait `SchemaIntrospector` y fábrica según motor
│   ├── postgres.rs         # Introspección PostgreSQL (`information_schema` + `pg_catalog`)
│   ├── mysql.rs            # Introspección MySQL 5.6+ / 8 / MariaDB (`information_schema`)
│   └── sqlite.rs           # Introspección SQLite (`sqlite_master` + `PRAGMA`)
├── diff/
│   ├── mod.rs              # Tipos de resultado (`SchemaDiffResult`, `RowDiff`, `CellDiff`, `DiffStats`)
│   ├── schema_diff.rs      # Comparación estructural AST + generador de DDL canónico para `similar`
│   ├── data_diff.rs        # Motor streaming Two-Pointer Merge-Join + hashing incremental `blake3`
│   └── sync_gen.rs         # Generador de scripts SQL de sincronización (DDL + DML transaccional)
└── ui/
    ├── mod.rs              # Integración con el árbol principal y paneles de `mirror-mirror`
    ├── conn_modal.rs       # Diálogo de configuración de conexión y prueba de enlace
    ├── schema_view.rs      # Visor lado a lado de DDL canónico usando `similar` + `syntect`
    └── data_grid.rs        # Grilla virtualizada paginada de diferencias de filas/celdas
```

---

## 4. ESPECIFICACIÓN DETALLADA DE COMPONENTES Y ALGORITMOS

### 4.1. Manejo de Errores (`src/db/error.rs`)
```rust
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("Error de conexión a base de datos: {0}")]
    Connection(String),
    #[error("Error de túnel SSH ({host}:{port}): {reason}")]
    SshTunnel { host: String, port: u16, reason: String },
    #[error("Error de almacén de credenciales: {0}")]
    Keyring(String),
    #[error("Error de consulta SQL: {0}")]
    Sql(#[from] sqlx::Error),
    #[error("La tabla '{table}' no posee Primary Key ni clave única seleccionada")]
    MissingPrimaryKey { table: String },
    #[error("Ordenamiento inconsistente detectado en '{table}' (posible diferencia de collation en PK de texto)")]
    SortOrderViolation { table: String },
    #[error("Operación cancelada por el usuario")]
    Cancelled,
}
```

### 4.2. Modelo Canónico y Normalización (`src/db/model.rs`)
Para evitar falsos positivos entre motores o versiones distintas (ej. MySQL `INT(11)` vs `INT`, o `DECIMAL` `10.50` vs `10.5`):

```rust
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub enum DbEngine {
    Postgres,
    MySql,
    Sqlite,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CanonicalType {
    Int8,
    Int16,
    Int32,
    Int64,
    Decimal { precision: Option<u32>, scale: Option<u32> },
    Float32,
    Float64,
    Boolean,
    Varchar(Option<u32>),
    Text,
    Blob,
    Date,
    Time,
    TimestampUtc,
    Json,
    Uuid,
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CanonicalValue {
    Null,
    Bool(bool),
    Int(i128),
    /// Normalizado con `.normalized()` para que 10.50 == 10.5
    Decimal(bigdecimal::BigDecimal),
    /// Bits canónicos IEEE-754: `-0.0` normalizado a `+0.0` (0u64); `NaN` normalizado a un único patrón de bits
    FloatBits(u64),
    Text(Box<str>),
    Bytes(Box<[u8]>),
    /// Para BLOBs > 64 KB: evita saturar RAM almacenando solo tamaño y hash BLAKE3
    LargeBlob { byte_len: u64, hash: [u8; 32] },
    /// Microsegundos desde UNIX_EPOCH en UTC
    TimestampMicros(i64),
}
```

**Reglas de Normalización de Valores:**
1. **`NULL == NULL`:** En comparación de datos, dos valores `CanonicalValue::Null` son estrictamente iguales (`true`), a diferencia de la lógica trivaluada de SQL.
2. **Punto Flotante:** Convertir `f64` mediante:
   ```rust
   pub fn normalize_f64(v: f64) -> u64 {
       if v.is_nan() { 0x7ff8_0000_0000_0000 }
       else if v == 0.0 { 0 }
       else { v.to_bits() }
   }
   ```
3. **Decimales:** Invocar `decimal.normalized()` antes de almacenar o hashear.
4. **Cadenas y Espacios:** Conservar espacios por defecto, con opción configurable `trim_trailing_spaces: bool` para compatibilidad `CHAR(N)` vs `VARCHAR(N)`.

### 4.3. Túnel SSH y Conexión Segura (`src/db/connection.rs`)
1. **Túnel SSH (`SshTunnelGuard`):**
   - Si el perfil activa `ssh_tunnel`, abrir sesión `ssh2::Session` en un hilo dedicado (`std::thread::spawn` porque `ssh2` es síncrono/bloqueante).
   - Autenticar usando clave privada (`userauth_pubkey_file`) o contraseña obtenida desde `keyring`.
   - Enlazar `std::net::TcpListener::bind("127.0.0.1:0")` para obtener un puerto local libre asignado por el SO.
   - Reenviar bidireccionalmente el stream TCP local hacia `session.channel_direct_tcpip(&db_host, db_port, None)`.
   - Implementar `Drop` en `SshTunnelGuard` para cerrar el listener y los canales SSH al destruir el pool.
2. **Pool `sqlx` y Modo Solo Lectura:**
   - Configurar `after_connect` en `PgPoolOptions` / `MySqlPoolOptions` / `SqlitePoolOptions`:
     - **Postgres:** `SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY; SET TIME ZONE 'UTC';`
     - **MySQL:** `SET SESSION TRANSACTION READ ONLY; SET time_zone = '+00:00';`
     - **SQLite:** `PRAGMA query_only = ON;`
   - Limitar `max_connections(4)` por lado (1 conexión para introspección/esquema y hasta 3 para *streams* paralelos de tablas distintas).

### 4.4. Introspección de Esquemas (`src/db/introspect/`)
Definir el trait unificado:
```rust
#[async_trait::async_trait]
pub trait SchemaIntrospector: Send + Sync {
    async fn list_schemas(&self) -> Result<Vec<String>, DbError>;
    async fn introspect_schema(&self, schema: &str, cancel: &CancellationToken) -> Result<SchemaMeta, DbError>;
}
```
**Detalles críticos por motor:**
- **MySQL (Compatibilidad 5.6, 8.0 y MariaDB):**
  - Consultar `information_schema.TABLES`, `information_schema.COLUMNS` (usando `ORDINAL_POSITION`, `DATA_TYPE`, `COLUMN_TYPE`, `IS_NULLABLE`, `COLUMN_DEFAULT`, `EXTRA`), `information_schema.STATISTICS` (agrupando por `INDEX_NAME` ordenado por `SEQ_IN_INDEX`) y `information_schema.KEY_COLUMN_USAGE`.
  - Normalizar `TINYINT(1)` a `CanonicalType::Boolean` cuando el modo de compatibilidad cross-engine esté activo.
- **PostgreSQL:**
  - Consultar `information_schema.tables`, `information_schema.columns`, `pg_catalog.pg_index` + `pg_catalog.pg_class` + `pg_catalog.pg_attribute` para extraer índices exactos (incluyendo parciales/únicos) y claves primarias/foráneas.
- **SQLite:**
  - Consultar `SELECT name, type FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%'`.
  - Ejecutar `PRAGMA table_info("...")`, `PRAGMA index_list("...")`, `PRAGMA index_info("...")` y `PRAGMA foreign_key_list("...")`.

### 4.5. Algoritmo de Schema Diff (`src/db/diff/schema_diff.rs`)
1. Ejecutar introspección de Izquierda y Derecha concurrentemente mediante `tokio::try_join!`.
2. Almacenar tablas, columnas, índices y restricciones en `BTreeMap<String, T>` para garantizar ordenamiento determinista.
3. Generar para cada tabla un **DDL Canónico Normalizado** (ordenando índices y restricciones alfabéticamente, y columnas por `ordinal_position` o alfabéticamente según preferencia del usuario):
   ```sql
   -- Tabla: usuarios
   CREATE TABLE usuarios (
       id INT64 NOT NULL,
       email VARCHAR(255) NOT NULL,
       activo BOOLEAN NOT NULL DEFAULT true,
       PRIMARY KEY (id),
       UNIQUE INDEX idx_usuarios_email (email)
   );
   ```
4. Pasar ambos textos DDL al motor existente de `mirror-mirror` (`similar::TextDiff`) para obtener diferencias línea por línea y palabra por palabra.

### 4.6. Algoritmo de Data Diff en Streaming (`src/db/diff/data_diff.rs`) — Núcleo de Alto Rendimiento

#### Paso 1: Determinación de Clave de Ordenamiento (`MatchKey`)
- Prioridad 1: `PRIMARY KEY` de la tabla.
- Prioridad 2: Primera restricción `UNIQUE` con columnas `NOT NULL`.
- Prioridad 3: Columnas clave seleccionadas manualmente por el usuario.
- Fallback (sin clave única): Modo **Checksum Rápido** (`COUNT(*)` + reducción `XOR` de hashes `blake3` fila por fila) para determinar igualdad exacta en una sola pasada sin ordenar.

#### Paso 2: Prevención de Desincronización por Collation en PKs de Texto
Si alguna columna de `MatchKey` es de tipo texto (`Varchar`/`Text`) y los motores o collations difieren (ej. MySQL `utf8mb4_general_ci` vs Postgres `en_US.UTF-8`), forzar ordenamiento binario en SQL:
- **PostgreSQL:** `ORDER BY col COLLATE "C" ASC`
- **MySQL:** `ORDER BY BINARY col ASC`
- **SQLite:** `ORDER BY col COLLATE BINARY ASC`

#### Paso 3: Streaming Cursorizado + Hashing BLAKE3 + Two-Pointer Merge-Join
1. Abrir dos *streams* independientes:
   - `left_stream = sqlx::query(&left_sql).fetch(&mut left_conn)`
   - `right_stream = sqlx::query(&right_sql).fetch(&mut right_conn)`
2. Por cada fila entrante, construir `StreamRow`:
   ```rust
   struct StreamRow {
       pk: Box<[CanonicalValue]>,
       values: Box<[CanonicalValue]>,
       row_hash: [u8; 32], // BLAKE3 de todos los `CanonicalValue` de la fila
   }
   ```
3. **Bucle Principal (Two-Pointer Merge-Join):**
   - Mantener exactamente **1 fila en memoria por lado** (`curr_left: Option<StreamRow>`, `curr_right: Option<StreamRow>`).
   - Verificar invariante de monotonicidad: si `next_row.pk <= prev_row.pk`, abortar inmediatamente con `DbError::SortOrderViolation`.
   - Comparar `curr_left.pk.cmp(&curr_right.pk)`:
     - `Ordering::Less`: Emitir `RowDiff::LeftOnly(curr_left)` al canal `tx`. Consumir siguiente fila de `left_stream`.
     - `Ordering::Greater`: Emitir `RowDiff::RightOnly(curr_right)` al canal `tx`. Consumir siguiente fila de `right_stream`.
     - `Ordering::Equal`:
       - Si `curr_left.row_hash == curr_right.row_hash`: Incrementar contador `identical_rows += 1`. Descartar ambas filas de RAM y avanzar ambos streams.
       - Si `curr_left.row_hash != curr_right.row_hash`: Comparar columna por columna (`0..cols.len()`) para identificar índices modificados (`BitVec` o `Vec<u16>`), emitir `RowDiff::Modified { pk, left, right, diff_cols }` y avanzar ambos streams.
4. **Backpressure:**
   - Enviar resultados agrupados en chunks (`Vec<RowDiff>` de máx. 256 elementos) a través de `tokio::sync::mpsc::Sender` con capacidad `32`. Si el canal se llena (ej. el usuario pausó o la UI va más lenta), `.send().await` suspende la lectura de sockets TCP automáticamente, manteniendo el consumo de RAM acotado.

### 4.7. Generador de Scripts SQL de Sincronización (`src/db/diff/sync_gen.rs`)
- **Dirección configurable:** `LeftToRight` o `RightToLeft`.
- **Seguridad:**
  - Nunca ejecutar SQL de escritura automáticamente. Generar un buffer de texto SQL dentro de un bloque transaccional (`BEGIN; ... COMMIT;`), escapando identificadores según el dialecto destino (`"ident"` en Postgres/SQLite, `` `ident` `` en MySQL) y usando literales SQL seguros.
  - Agrupar `INSERT` en lotes de 500 filas (`INSERT INTO t (...) VALUES (...), (...);`) para máximo rendimiento.
  - Omitir columnas marcadas como `LargeBlob` (placeholder truncado) advirtiendo al usuario en comentarios SQL (`-- OMITIDO: BLOB > 64KB en pk=...`).
  - Mostrar el script en el visor con resaltado SQL (`syntect`) con botones para **Copiar al portapapeles** o **Guardar como `.sql`**.

---

## 5. CASOS BORDE Y ESCENARIOS ESPECIALES (CHECKLIST OBLIGATORIO)

El agente debe verificar e implementar soporte explícito para:
- [ ] **Tablas vacías** en uno o ambos lados (`0` filas -> transición inmediata a `LeftOnly`/`RightOnly` para el resto del stream opuesto).
- [ ] **Claves primarias compuestas** (`PRIMARY KEY (tenant_id, user_id)` -> comparación lexicográfica de tuplas `Box<[CanonicalValue]>`).
- [ ] **Tipos `BLOB` / `BYTEA` pesados:** Si el tamaño en bytes supera `65_536` bytes, calcular el hash BLAKE3 por streaming y almacenar `CanonicalValue::LargeBlob`, evitando congelar la UI al renderizar celdas.
- [ ] **Columnas nuevas o eliminadas entre tablas comparadas:** El *Data Diff* debe proyectar únicamente la **intersección de columnas** presentes en ambas tablas, reportando en la cabecera las columnas excluidas por existir solo en un lado.
- [ ] **Modo Cross-Engine (ej. MySQL -> PostgreSQL):** Ignorar diferencias cosméticas de nombres de índices autogenerados y mapear equivalencias (`TINYINT(1)` <-> `BOOLEAN`, `DATETIME` <-> `TIMESTAMP`).
- [ ] **Timeouts de red y reconexión limpia:** Timeout configurable de conexión (default 10s) y liberación explícita del túnel SSH al cerrar la pestaña o cancelar.

---

## 6. HOJA DE RUTA DE EJECUCIÓN POR FASES

### Fase 1: Modelos, Errores, Introspectores y Diff de Esquema (SQLite)
1. Crear `src/db/error.rs`, `src/db/model.rs`, `src/db/introspect/mod.rs` y `src/db/introspect/sqlite.rs`.
2. Implementar `src/db/diff/schema_diff.rs` con generación de DDL canónico.
3. **Verificación:** Escribir tests unitarios en `src/db/diff/schema_diff.rs` comparando dos bases SQLite en memoria con tablas iguales, tablas faltantes, columnas alteradas e índices distintos. Ejecutar `cargo test --lib db::`.

### Fase 2: Conectores PostgreSQL, MySQL 5.6+ y Túnel SSH
1. Implementar `src/db/profile.rs` con persistencia de secretos en `keyring`.
2. Implementar `src/db/connection.rs` con `SshTunnelGuard` (`ssh2`) y pools `sqlx` en modo `READ ONLY`.
3. Implementar `src/db/introspect/postgres.rs` y `src/db/introspect/mysql.rs`.
4. **Verificación:** Compilar sin warnings (`cargo check`) y añadir tests unitarios de normalización de tipos MySQL 5.6/8 y PostgreSQL.

### Fase 3: Motor de Data Diff en Streaming (`Two-Pointer Merge-Join`)
1. Implementar `src/db/diff/data_diff.rs` con cursor asíncrono, hashing `blake3`, verificación de monotonicidad y canal con *backpressure*.
2. **Verificación:** Crear test de integración/benchmark con dos bases SQLite de **250.000 filas** cada una (con inserciones, eliminaciones y modificaciones dispersas) verificando exactitud del 100% de las diferencias y consumo de RAM constante.

### Fase 4: Generador de SQL de Sincronización (`sync_gen.rs`)
1. Implementar generación de DDL (`CREATE TABLE`, `ALTER TABLE ADD/DROP/MODIFY COLUMN`, `CREATE/DROP INDEX`) y DML (`INSERT` por lotes, `UPDATE`, `DELETE`) para Postgres, MySQL y SQLite.
2. **Verificación:** Tests unitarios verificando sintaxis SQL generada y escape correcto de comillas simples, valores `NULL`, booleanos y fechas UTC.

### Fase 5: Integración en UI (`eframe` / `egui`)
1. Crear `src/db/ui/conn_modal.rs` (selector de motor, credenciales, botón "Probar Conexión", toggle de túnel SSH).
2. Integrar nodos virtuales de BD en el árbol principal de `mirror-mirror`.
3. Crear `src/db/ui/schema_view.rs` (reutilizando el componente visual de diff de texto con `similar` + `syntect`).
4. Crear `src/db/ui/data_grid.rs` usando `egui_extras::TableBuilder` con filas de altura fija (`row_height`) y virtualización estricta, filtros (`Todas`, `Solo Izquierda`, `Solo Derecha`, `Modificadas`) y botón `"Generar Script SQL"`.
5. **Verificación:** Compilación completa (`cargo build --release`), prueba manual de fluidez a 60 FPS durante un *scan* activo y validación de cancelación instantánea.
