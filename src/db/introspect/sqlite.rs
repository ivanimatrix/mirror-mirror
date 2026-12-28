//! Introspección de esquemas SQLite (`sqlite_master` + `PRAGMA`).
//!
//! Solo se leen metadatos; la conexión abierta con [`SqliteIntrospector::open`]
//! es de solo lectura. Para pruebas se puede reutilizar un pool ya existente
//! con [`SqliteIntrospector::from_pool`].

use std::collections::BTreeMap;
use std::path::Path;

use async_trait::async_trait;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions, SqliteRow};
use sqlx::{Row, SqlitePool};
use tokio_util::sync::CancellationToken;

use super::SchemaIntrospector;
use crate::db::model::{
    normalize_sql, quote_ident, CanonicalType, CheckConstraint, Column, ColumnMeta, Constraint,
    GeneratedColumn, Index, IndexColumn, IndexOrigin, SchemaMeta, Table, TableExtras, TableKind,
};
use crate::db::{DbEngine, DbError};

/// Introspector de una base de datos SQLite.
pub struct SqliteIntrospector {
    pool: SqlitePool,
}

impl SqliteIntrospector {
    /// Abre un archivo SQLite en modo estrictamente de solo lectura.
    pub async fn open(path: impl AsRef<Path>) -> Result<Self, DbError> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .read_only(true)
            .create_if_missing(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?;
        Ok(Self { pool })
    }

    /// Reutiliza un pool existente (útil en pruebas con bases en memoria).
    pub fn from_pool(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Pool subyacente, expuesto para que las fases posteriores puedan
    /// compartir la conexión de introspección.
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Metadatos de una tabla concreta.
    async fn introspect_table(
        &self,
        schema: &str,
        table: &str,
        cancel: &CancellationToken,
    ) -> Result<Table, DbError> {
        let schema_ident = quote_ident(schema);
        let table_literal = quote_sql_string(table);

        let raw_sql = self.raw_table_sql(schema, table).await?.unwrap_or_default();
        let (columns, generated_hidden) = self.columns(&schema_ident, &table_literal).await?;
        check_cancel(cancel)?;
        let (indexes, index_unverified) = self
            .indexes(&schema_ident, &table_literal, &raw_sql, &columns)
            .await?;
        check_cancel(cancel)?;
        let constraints = self.constraints(&schema_ident, &table_literal).await?;
        let mut extras = parse_table_extras(&raw_sql, &columns);
        for name in generated_hidden {
            let parsed = extras
                .column_meta
                .get(&name)
                .is_some_and(|meta| meta.generated.is_some());
            if !parsed {
                extras
                    .unverified
                    .insert(crate::trf!("expresión de la columna generada '{name}'", name = name));
            }
        }
        extras.unverified.extend(index_unverified);
        if !extras.unverified.is_empty() && !raw_sql.is_empty() {
            extras.raw_fingerprint = Some(raw_fingerprint(&raw_sql));
        }

        Ok(Table {
            name: table.to_string(),
            kind: TableKind::Table,
            columns,
            indexes,
            constraints,
            extras,
            definition: None,
        })
    }

    /// DDL original de una tabla (`sqlite_master.sql`).
    async fn raw_table_sql(&self, schema: &str, table: &str) -> Result<Option<String>, DbError> {
        let schema_ident = quote_ident(schema);
        let sql = format!(
            "SELECT sql FROM {schema_ident}.sqlite_master              WHERE type = 'table' AND name = ?"
        );
        let row = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(table)
            .fetch_optional(&self.pool)
            .await?;
        Ok(match row {
            Some(row) => row.try_get::<Option<String>, _>("sql")?,
            None => None,
        })
    }

    /// Columnas de la tabla, en su orden original.
    ///
    /// Se usa `table_xinfo` para no perder columnas generadas (`hidden` 2/3).
    async fn columns(
        &self,
        schema_ident: &str,
        table_literal: &str,
    ) -> Result<(Vec<Column>, Vec<String>), DbError> {
        let sql = format!("PRAGMA {schema_ident}.table_xinfo({table_literal})");
        let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .fetch_all(&self.pool)
            .await?;

        let mut columns = Vec::with_capacity(rows.len());
        let mut generated_hidden = Vec::new();
        for row in rows {
            let cid: i64 = row.try_get("cid")?;
            let name: String = row.try_get("name")?;
            let declared: String = row.try_get("type")?;
            let notnull: i64 = row.try_get("notnull")?;
            let default: Option<String> = row.try_get("dflt_value")?;
            let pk: i64 = row.try_get("pk")?;
            let hidden: i64 = row.try_get("hidden").unwrap_or(0);
            // Las columnas ocultas de tablas virtuales no forman parte del
            // modelo lógico y se omiten. Las generadas (2/3) sí se conservan.
            if hidden == 1 {
                continue;
            }
            if hidden == 2 || hidden == 3 {
                generated_hidden.push(name.clone());
            }

            columns.push(Column {
                name,
                ordinal: cid.max(0) as u32,
                data_type: canonical_type(&declared),
                // `INTEGER PRIMARY KEY` es un alias de rowid: `notnull` vale 0
                // pero la columna nunca acepta NULL.
                nullable: notnull == 0 && pk == 0,
                default: default.map(|value| normalize_sql(&value)),
                primary_key_position: pk.max(0) as u32,
            });
        }
        Ok((columns, generated_hidden))
    }

    /// Índices de la tabla, incluidos los generados por restricciones `UNIQUE`.
    async fn indexes(
        &self,
        schema_ident: &str,
        table_literal: &str,
        _raw_sql: &str,
        columns: &[Column],
    ) -> Result<(BTreeMap<String, Index>, Vec<String>), DbError> {
        let sql = format!("PRAGMA {schema_ident}.index_list({table_literal})");
        let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .fetch_all(&self.pool)
            .await?;

        let mut indexes = BTreeMap::new();
        let mut unverified = Vec::new();
        for row in rows {
            let index_name: String = row.try_get("name")?;
            let unique: i64 = row.try_get("unique")?;
            let origin: String = row.try_get("origin")?;
            let partial: i64 = row.try_get("partial")?;

            // La PRIMARY KEY ya se representa con `primary_key_position` en
            // cada columna; su índice automático no aporta información nueva.
            if origin == "pk" {
                continue;
            }

            let is_unique_constraint = origin == "u" || index_name.starts_with("sqlite_autoindex_");
            let raw = self.raw_index_sql(schema_ident, &index_name).await?;
            let parsed = raw
                .as_deref()
                .and_then(|sql| parse_index_definition(sql, columns));

            let (index_columns, predicate) = match parsed {
                Some((columns, predicate)) => (columns, predicate),
                None => {
                    let names = self.index_columns(schema_ident, &index_name).await?;
                    // Los índices automáticos de UNIQUE no tienen `sql` en
                    // sqlite_master: sus columnas ya vienen del PRAGMA y no
                    // hay expresión ni WHERE que perder.
                    if !(is_unique_constraint && raw.is_none()) {
                        unverified.push(crate::trf!("definición del índice '{index_name}'", index_name = index_name));
                    }
                    (names.into_iter().map(IndexColumn::column).collect(), None)
                }
            };
            if partial != 0 && predicate.is_none() {
                unverified.push(crate::trf!("cláusula WHERE del índice '{index_name}'", index_name = index_name));
            }

            // Los índices automáticos de UNIQUE tienen nombres generados por
            // el motor. Se usa un nombre canónico basado en sus columnas para
            // que dos bases equivalentes produzcan el mismo DDL.
            let name = if is_unique_constraint {
                let names = index_columns
                    .iter()
                    .map(|column| {
                        column
                            .column_name()
                            .map(str::to_string)
                            .unwrap_or_else(|| "expr".to_string())
                    })
                    .collect::<Vec<_>>();
                format!("uq_{}", names.join("_"))
            } else {
                index_name
            };

            indexes.insert(
                name.clone(),
                Index {
                    name,
                    unique: unique != 0,
                    columns: index_columns,
                    predicate,
                    method: None,
                    include: Vec::new(),
                    origin: if is_unique_constraint {
                        IndexOrigin::UniqueConstraint
                    } else {
                        IndexOrigin::Index
                    },
                },
            );
        }
        Ok((indexes, unverified))
    }

    /// DDL original de un índice (`sqlite_master.sql`).
    async fn raw_index_sql(
        &self,
        schema_ident: &str,
        index_name: &str,
    ) -> Result<Option<String>, DbError> {
        let sql = format!(
            "SELECT sql FROM {schema_ident}.sqlite_master WHERE type = 'index' AND name = ?"
        );
        let row = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(index_name)
            .fetch_optional(&self.pool)
            .await?;
        Ok(match row {
            Some(row) => row.try_get::<Option<String>, _>("sql")?,
            None => None,
        })
    }

    /// Columnas de un índice, en el orden declarado.
    async fn index_columns(
        &self,
        schema_ident: &str,
        index_name: &str,
    ) -> Result<Vec<String>, DbError> {
        let index_literal = quote_sql_string(index_name);
        let sql = format!("PRAGMA {schema_ident}.index_info({index_literal})");
        let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .fetch_all(&self.pool)
            .await?;

        let mut entries: Vec<(i64, String)> = Vec::with_capacity(rows.len());
        for row in rows {
            let seqno: i64 = row.try_get("seqno")?;
            let name: Option<String> = row.try_get("name")?;
            // Índices por expresión: SQLite no expone el nombre de columna.
            let name = name.unwrap_or_else(|| format!("<expr#{seqno}>"));
            entries.push((seqno, name));
        }
        entries.sort_by_key(|(seqno, _)| *seqno);
        Ok(entries.into_iter().map(|(_, name)| name).collect())
    }

    /// Claves foráneas de la tabla.
    async fn constraints(
        &self,
        schema_ident: &str,
        table_literal: &str,
    ) -> Result<BTreeMap<String, Constraint>, DbError> {
        let sql = format!("PRAGMA {schema_ident}.foreign_key_list({table_literal})");
        let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .fetch_all(&self.pool)
            .await?;

        let mut raw: Vec<ForeignKeyRow> = Vec::with_capacity(rows.len());
        for row in rows {
            raw.push(ForeignKeyRow {
                id: row.try_get("id")?,
                seq: row.try_get("seq")?,
                referenced_table: row.try_get("table")?,
                from: row.try_get("from")?,
                to: row.try_get("to")?,
                on_update: row.try_get("on_update")?,
                on_delete: row.try_get("on_delete")?,
            });
        }
        raw.sort_by_key(|row| (row.id, row.seq));

        let mut constraints = BTreeMap::new();
        for row in raw {
            let name = format!("fk_{}_{}_{}", row.id, row.from, row.referenced_table);
            let entry = constraints
                .entry(name.clone())
                .or_insert_with(|| Constraint {
                    name,
                    columns: Vec::new(),
                    referenced_table: row.referenced_table.clone(),
                    referenced_columns: Vec::new(),
                    on_delete: None,
                    on_update: None,
                    match_type: None,
                    deferrable: false,
                    initially_deferred: false,
                });
            entry.columns.push(row.from);
            if let Some(referenced) = row.to {
                entry.referenced_columns.push(referenced);
            }
            if let Some(action) = row.on_delete {
                entry.on_delete = Some(action);
            }
            if let Some(action) = row.on_update {
                entry.on_update = Some(action);
            }
        }
        Ok(constraints)
    }
}

#[async_trait]
impl SchemaIntrospector for SqliteIntrospector {
    async fn list_schemas(&self) -> Result<Vec<String>, DbError> {
        let rows = sqlx::query("PRAGMA database_list")
            .fetch_all(&self.pool)
            .await?;
        let mut schemas = Vec::with_capacity(rows.len());
        for row in rows {
            let name: Option<String> = row.try_get("name")?;
            if let Some(name) = name.filter(|name| !name.is_empty()) {
                schemas.push(name);
            }
        }
        if schemas.is_empty() {
            schemas.push("main".to_string());
        }
        Ok(schemas)
    }

    async fn introspect_schema(
        &self,
        schema: &str,
        cancel: &CancellationToken,
    ) -> Result<SchemaMeta, DbError> {
        check_cancel(cancel)?;
        let schema_ident = quote_ident(schema);
        let sql = format!(
            "SELECT name, type, sql FROM {schema_ident}.sqlite_master \
             WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' \
             ORDER BY name"
        );
        let rows: Vec<SqliteRow> = sqlx::query(sqlx::AssertSqlSafe(sql))
            .fetch_all(&self.pool)
            .await?;

        let mut tables = BTreeMap::new();
        for row in rows {
            check_cancel(cancel)?;
            let name: String = row.try_get("name")?;
            let kind: String = row.try_get("type")?;
            let definition: Option<String> = row.try_get("sql")?;

            let table = if kind == "view" {
                Table {
                    name: name.clone(),
                    kind: TableKind::View,
                    columns: Vec::new(),
                    indexes: BTreeMap::new(),
                    constraints: BTreeMap::new(),
                    extras: TableExtras::default(),
                    definition,
                }
            } else {
                self.introspect_table(schema, &name, cancel).await?
            };
            tables.insert(name, table);
        }

        Ok(SchemaMeta {
            engine: DbEngine::Sqlite,
            schema: schema.to_string(),
            tables,
        })
    }
}

/// Fila intermedia de `PRAGMA foreign_key_list`.
struct ForeignKeyRow {
    id: i64,
    seq: i64,
    referenced_table: String,
    from: String,
    to: Option<String>,
    on_update: Option<String>,
    on_delete: Option<String>,
}

fn check_cancel(cancel: &CancellationToken) -> Result<(), DbError> {
    if cancel.is_cancelled() {
        Err(DbError::Cancelled)
    } else {
        Ok(())
    }
}

/// Convierte un nombre en literal SQL entre comillas simples.
fn quote_sql_string(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Normaliza el tipo declarado en SQLite a [`CanonicalType`].
///
/// Se ignoran los tamaños de enteros (`INT(11)` == `INT`) y los espacios de
/// los argumentos (`DECIMAL(10, 2)`). Los tipos no reconocidos se conservan en
/// mayúsculas para que el DDL siga siendo determinista.
pub fn canonical_type(declared: &str) -> CanonicalType {
    let trimmed = declared.trim();
    if trimmed.is_empty() {
        // Una columna sin tipo declarado tiene afinidad BLOB en SQLite.
        return CanonicalType::Blob;
    }

    let (base, args) = split_type(trimmed);
    let upper = base.trim().to_ascii_uppercase();
    let args: Vec<u32> = args
        .iter()
        .filter_map(|arg| arg.trim().parse::<u32>().ok())
        .collect();

    match upper.as_str() {
        "TINYINT" => CanonicalType::Int8,
        "SMALLINT" | "INT2" => CanonicalType::Int16,
        "MEDIUMINT" | "INT" | "INT4" => CanonicalType::Int32,
        "INTEGER" | "BIGINT" | "INT8" => CanonicalType::Int64,
        "UNSIGNED BIG INT" => CanonicalType::UnsignedInt64,
        "DECIMAL" | "NUMERIC" | "NUMBER" => CanonicalType::Decimal {
            precision: args.first().copied(),
            scale: args.get(1).copied(),
        },
        "FLOAT32" => CanonicalType::Float32,
        "REAL" | "DOUBLE" | "DOUBLE PRECISION" | "FLOAT" => CanonicalType::Float64,
        "BOOLEAN" | "BOOL" => CanonicalType::Boolean,
        "VARCHAR" | "NVARCHAR" | "CHARACTER VARYING" | "NATIVE CHARACTER VARYING" => {
            CanonicalType::Varchar(args.first().copied())
        }
        "CHAR" | "CHARACTER" | "NCHAR" | "NATIVE CHARACTER" => {
            CanonicalType::Varchar(args.first().copied())
        }
        "TEXT" | "CLOB" | "STRING" => CanonicalType::Text,
        "BLOB" => CanonicalType::Blob,
        "DATE" => CanonicalType::Date,
        "TIME" => CanonicalType::Time,
        "DATETIME" | "TIMESTAMP" => CanonicalType::TimestampUtc,
        "JSON" | "JSONB" => CanonicalType::Json,
        "UUID" | "GUID" => CanonicalType::Uuid,
        _ => CanonicalType::Unknown(upper),
    }
}

/// Separa `TIPO(arg1, arg2)` en su nombre base y sus argumentos.
fn split_type(declared: &str) -> (&str, Vec<&str>) {
    let Some(open) = declared.find('(') else {
        return (declared, Vec::new());
    };
    let Some(close) = declared.rfind(')') else {
        return (declared, Vec::new());
    };
    if close <= open {
        return (declared, Vec::new());
    }
    let base = &declared[..open];
    let args = declared[open + 1..close]
        .split(',')
        .map(str::trim)
        .filter(|arg| !arg.is_empty())
        .collect();
    (base, args)
}

fn raw_fingerprint(sql: &str) -> String {
    blake3::hash(normalize_sql(sql).as_bytes())
        .to_hex()
        .to_string()
        .chars()
        .take(16)
        .collect()
}

/// Extrae metadatos avanzados del DDL original de SQLite.
fn parse_table_extras(raw_sql: &str, columns: &[Column]) -> TableExtras {
    let mut extras = TableExtras::default();
    let Some(open) = first_unquoted(raw_sql, b'(') else {
        extras
            .unverified
            .insert(crate::i18n::tr("DDL original de la tabla").to_string());
        return extras;
    };
    let Some((body, _)) = parenthesized(&raw_sql[open..], 0) else {
        extras
            .unverified
            .insert(crate::i18n::tr("DDL original de la tabla").to_string());
        return extras;
    };

    // Opciones que el PRAGMA no expone y que cambiarían la semántica.
    for (keyword, feature) in [
        ("DEFERRABLE", crate::i18n::tr("opciones diferibles de claves foráneas")),
        ("MATCH", crate::i18n::tr("MATCH de claves foráneas")),
        ("CONFLICT", crate::i18n::tr("cláusulas ON CONFLICT")),
    ] {
        if keyword_position(body, keyword).is_some() {
            extras.unverified.insert(feature.to_string());
        }
    }
    let trailing = raw_sql
        .rsplit_once(')')
        .map(|(_, tail)| tail.to_ascii_uppercase())
        .unwrap_or_default();
    if trailing.contains("WITHOUT ROWID") {
        extras.unverified.insert("WITHOUT ROWID".to_string());
    }
    if trailing.split_whitespace().any(|word| word == "STRICT") {
        extras.unverified.insert(crate::i18n::tr("tabla STRICT").to_string());
    }

    let mut check_index = 0usize;
    for definition in split_top_level(body, ',') {
        let mut definition = definition.trim();
        if definition.is_empty() {
            continue;
        }
        let constraint_name = strip_constraint_keyword(&mut definition);
        let upper_start = definition
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_uppercase();
        if upper_start == "CHECK" {
            if let Some(expression) = keyword_parenthesized(definition, "CHECK") {
                let name = constraint_name
                    .clone()
                    .unwrap_or_else(|| format!("check_{check_index}"));
                check_index += 1;
                extras.checks.insert(
                    name.clone(),
                    CheckConstraint {
                        name,
                        expression: normalize_sql(expression),
                        enforced: true,
                    },
                );
            } else {
                extras
                    .unverified
                    .insert(crate::i18n::tr("restricción CHECK de la tabla").to_string());
            }
            continue;
        }
        if upper_start == "PRIMARY" || upper_start == "UNIQUE" || upper_start == "FOREIGN" {
            if upper_start == "PRIMARY" {
                extras.primary_key_name = constraint_name;
            }
            continue;
        }

        // Definición de columna.
        let Some((name, _rest)) = take_identifier(definition) else {
            extras
                .unverified
                .insert(crate::i18n::tr("definición de columna no interpretada").to_string());
            continue;
        };
        let Some(column) = columns.iter().find(|column| column.name == name) else {
            continue;
        };
        let meta = parse_column_meta(definition, &column.name);
        if !meta.is_empty() {
            extras.column_meta.insert(column.name.clone(), meta);
        }
        if is_check_constraint(definition) {
            if let Some(expression) = keyword_parenthesized(definition, "CHECK") {
                let name = constraint_name.clone().unwrap_or_else(|| {
                    let name = format!("check_{}_{check_index}", column.name);
                    check_index += 1;
                    name
                });
                extras.checks.insert(
                    name.clone(),
                    CheckConstraint {
                        name,
                        expression: normalize_sql(expression),
                        enforced: true,
                    },
                );
            } else {
                extras
                    .unverified
                    .insert(crate::i18n::tr("restricción CHECK de columna").to_string());
            }
        }
    }
    extras
}

fn is_check_constraint(definition: &str) -> bool {
    keyword_position(definition, "CHECK").is_some()
}

fn strip_constraint_keyword(definition: &mut &str) -> Option<String> {
    let position = keyword_position(definition, "CONSTRAINT")?;
    if position != 0 && !definition[..position].trim().is_empty() {
        return None;
    }
    let rest = &definition[position + "CONSTRAINT".len()..];
    let (name, tail) = take_identifier(rest.trim_start())?;
    *definition = tail.trim_start();
    Some(name)
}

fn parse_column_meta(definition: &str, column: &str) -> ColumnMeta {
    let mut meta = ColumnMeta::default();
    if keyword_position(definition, "AUTOINCREMENT").is_some() {
        meta.auto_increment = true;
    }
    if let Some(position) = keyword_position(definition, "COLLATE") {
        let rest = &definition[position + "COLLATE".len()..];
        if let Some((name, _)) = take_identifier(rest.trim_start()) {
            meta.collation = Some(name);
        }
    }

    let generated_position =
        keyword_position(definition, "GENERATED").or_else(|| keyword_position(definition, "AS"));
    if let Some(position) = generated_position {
        let rest = &definition[position..];
        if let Some(as_position) = keyword_position(rest, "AS") {
            let after_as = rest[as_position + 2..].trim_start();
            if after_as.starts_with('(') {
                if let Some((expression, tail)) = parenthesized(after_as, 0) {
                    let upper = tail.to_ascii_uppercase();
                    let stored = upper.trim_start().starts_with("STORED");
                    meta.generated = Some(GeneratedColumn {
                        expression: normalize_sql(expression),
                        stored,
                    });
                }
            }
        }
    }
    let _ = column;
    meta
}

/// Divide por `separator` sin entrar en paréntesis ni comillas.
fn split_top_level(text: &str, separator: char) -> Vec<&str> {
    let bytes = text.as_bytes();
    let separator = separator as u8;
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    let mut depth = 0i32;
    while index < bytes.len() {
        match bytes[index] {
            b'\'' | b'"' | b'`' => {
                let quote = bytes[index];
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == quote {
                        if index + 1 < bytes.len() && bytes[index + 1] == quote {
                            index += 2;
                            continue;
                        }
                        index += 1;
                        break;
                    }
                    index += 1;
                }
            }
            b'[' => {
                index += 1;
                while index < bytes.len() && bytes[index] != b']' {
                    index += 1;
                }
                index = (index + 1).min(bytes.len());
            }
            b'(' => {
                depth += 1;
                index += 1;
            }
            b')' => {
                depth -= 1;
                index += 1;
            }
            byte if byte == separator && depth == 0 => {
                out.push(text[start..index].trim());
                index += 1;
                start = index;
            }
            _ => index += 1,
        }
    }
    if start < text.len() {
        out.push(text[start..].trim());
    }
    out
}

/// Devuelve el contenido del paréntesis que empieza en `open` y el resto.
fn parenthesized(text: &str, open: usize) -> Option<(&str, &str)> {
    let bytes = text.as_bytes();
    if bytes.get(open) != Some(&b'(') {
        return None;
    }
    let mut depth = 0i32;
    let mut index = open;
    while index < bytes.len() {
        match bytes[index] {
            b'\'' | b'"' | b'`' => {
                let quote = bytes[index];
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == quote {
                        if index + 1 < bytes.len() && bytes[index + 1] == quote {
                            index += 2;
                            continue;
                        }
                        index += 1;
                        break;
                    }
                    index += 1;
                }
            }
            b'[' => {
                index += 1;
                while index < bytes.len() && bytes[index] != b']' {
                    index += 1;
                }
                index = (index + 1).min(bytes.len());
            }
            b'(' => {
                depth += 1;
                index += 1;
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&text[open + 1..index], &text[index + 1..]));
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    None
}

fn keyword_parenthesized<'a>(text: &'a str, keyword: &str) -> Option<&'a str> {
    let position = keyword_position(text, keyword)?;
    let rest = &text[position + keyword.len()..];
    let open = first_unquoted(rest, b'(')?;
    parenthesized(rest, open).map(|(inside, _)| inside)
}

/// Posición del primer carácter `target` fuera de comillas e identificadores.
fn first_unquoted(text: &str, target: u8) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            quote @ (b'\'' | b'"' | b'`') => {
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == quote {
                        if index + 1 < bytes.len() && bytes[index + 1] == quote {
                            index += 2;
                            continue;
                        }
                        index += 1;
                        break;
                    }
                    index += 1;
                }
            }
            b'[' => {
                index += 1;
                while index < bytes.len() && bytes[index] != b']' {
                    index += 1;
                }
                index = (index + 1).min(bytes.len());
            }
            byte if byte == target => return Some(index),
            _ => index += 1,
        }
    }
    None
}

/// Posición de una palabra clave fuera de comillas y paréntesis.
fn keyword_position(text: &str, keyword: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let keyword = keyword.as_bytes();
    let mut index = 0usize;
    let mut depth = 0i32;
    while index < bytes.len() {
        match bytes[index] {
            b'\'' | b'"' | b'`' => {
                let quote = bytes[index];
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == quote {
                        if index + 1 < bytes.len() && bytes[index + 1] == quote {
                            index += 2;
                            continue;
                        }
                        index += 1;
                        break;
                    }
                    index += 1;
                }
            }
            b'[' => {
                index += 1;
                while index < bytes.len() && bytes[index] != b']' {
                    index += 1;
                }
                index = (index + 1).min(bytes.len());
            }
            b'(' => {
                depth += 1;
                index += 1;
            }
            b')' => {
                depth -= 1;
                index += 1;
            }
            _ if depth == 0 && index + keyword.len() <= bytes.len() => {
                let candidate = &bytes[index..index + keyword.len()];
                if candidate.eq_ignore_ascii_case(keyword)
                    && (index == 0 || !is_identifier_byte(bytes[index - 1]))
                    && (index + keyword.len() == bytes.len()
                        || !is_identifier_byte(bytes[index + keyword.len()]))
                {
                    return Some(index);
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    None
}

fn is_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$'
}

/// Toma un identificador (comillado o desnudo) y devuelve el resto.
fn take_identifier(text: &str) -> Option<(String, &str)> {
    let text = text.trim_start();
    let bytes = text.as_bytes();
    let first = *bytes.first()?;
    match first {
        b'"' | b'`' | b'\'' => {
            let quote = first;
            let mut index = 1usize;
            let mut name = String::new();
            while index < bytes.len() {
                if bytes[index] == quote {
                    if index + 1 < bytes.len() && bytes[index + 1] == quote {
                        name.push(quote as char);
                        index += 2;
                        continue;
                    }
                    return Some((name, &text[index + 1..]));
                }
                name.push(bytes[index] as char);
                index += 1;
            }
            None
        }
        b'[' => {
            let close = text.find(']')?;
            Some((text[1..close].to_string(), &text[close + 1..]))
        }
        _ => {
            let end = text
                .find(|character: char| !is_identifier_byte(character as u8))
                .unwrap_or(text.len());
            if end == 0 {
                None
            } else {
                Some((text[..end].to_string(), &text[end..]))
            }
        }
    }
}

/// Interpreta la definición de un índice de SQLite.
fn parse_index_definition(
    sql: &str,
    columns: &[Column],
) -> Option<(Vec<IndexColumn>, Option<String>)> {
    let on_position = keyword_position(sql, "ON")?;
    let rest = &sql[on_position + 2..];
    let open = first_unquoted(rest, b'(')?;
    let (body, tail) = parenthesized(rest, open)?;
    let mut parsed = Vec::new();
    for element in split_top_level(body, ',') {
        parsed.push(parse_index_element(element, columns));
    }
    let predicate = keyword_position(tail, "WHERE")
        .map(|position| normalize_sql(tail[position + 5..].trim().trim_end_matches(';')));
    Some((parsed, predicate))
}

fn parse_index_element(element: &str, columns: &[Column]) -> IndexColumn {
    let mut text = element.trim();
    let mut nulls_first = None;
    if let Some(position) = keyword_position(text, "NULLS") {
        let rest = text[position + 5..].trim_start().to_ascii_uppercase();
        if rest.starts_with("FIRST") {
            nulls_first = Some(true);
        } else if rest.starts_with("LAST") {
            nulls_first = Some(false);
        }
        text = text[..position].trim_end();
    }
    let mut descending = false;
    if let Some(position) = keyword_position(text, "DESC") {
        if text[position + 4..].trim().is_empty() {
            descending = true;
            text = text[..position].trim_end();
        }
    } else if let Some(position) = keyword_position(text, "ASC") {
        if text[position + 3..].trim().is_empty() {
            text = text[..position].trim_end();
        }
    }
    let has_collation = keyword_position(text, "COLLATE").is_some();
    if !has_collation {
        if let Some((name, tail)) = take_identifier(text) {
            if tail.trim().is_empty() {
                if let Some(column) = columns
                    .iter()
                    .find(|column| column.name.eq_ignore_ascii_case(&name))
                {
                    return IndexColumn {
                        name: Some(column.name.clone()),
                        expression: None,
                        descending,
                        nulls_first,
                        prefix_length: None,
                    };
                }
            }
        }
    }
    IndexColumn {
        name: None,
        expression: Some(normalize_sql(text)),
        descending,
        nulls_first,
        prefix_length: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normaliza_tipos_declarados() {
        assert_eq!(canonical_type("INT(11)"), CanonicalType::Int32);
        assert_eq!(canonical_type("INTEGER"), CanonicalType::Int64);
        assert_eq!(
            canonical_type("VARCHAR(255)"),
            CanonicalType::Varchar(Some(255))
        );
        assert_eq!(
            canonical_type("DECIMAL(10, 2)"),
            CanonicalType::Decimal {
                precision: Some(10),
                scale: Some(2),
            }
        );
        assert_eq!(
            canonical_type("decimal (12)"),
            CanonicalType::Decimal {
                precision: Some(12),
                scale: None,
            }
        );
        assert_eq!(canonical_type("TINYINT(1)"), CanonicalType::Int8);
        assert_eq!(canonical_type("BOOLEAN"), CanonicalType::Boolean);
        assert_eq!(canonical_type("DATETIME"), CanonicalType::TimestampUtc);
        assert_eq!(canonical_type(""), CanonicalType::Blob);
        assert_eq!(
            canonical_type("GEOMETRY"),
            CanonicalType::Unknown("GEOMETRY".to_string())
        );
    }
}
