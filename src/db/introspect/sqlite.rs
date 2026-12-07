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
    normalize_sql, quote_ident, CanonicalType, Column, Constraint, Index, SchemaMeta, Table,
    TableKind,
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

        let columns = self.columns(&schema_ident, &table_literal).await?;
        check_cancel(cancel)?;
        let indexes = self.indexes(&schema_ident, &table_literal).await?;
        check_cancel(cancel)?;
        let constraints = self.constraints(&schema_ident, &table_literal).await?;

        Ok(Table {
            name: table.to_string(),
            kind: TableKind::Table,
            columns,
            indexes,
            constraints,
            definition: None,
        })
    }

    /// Columnas de la tabla, en su orden original.
    async fn columns(
        &self,
        schema_ident: &str,
        table_literal: &str,
    ) -> Result<Vec<Column>, DbError> {
        let sql = format!("PRAGMA {schema_ident}.table_info({table_literal})");
        let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .fetch_all(&self.pool)
            .await?;

        let mut columns = Vec::with_capacity(rows.len());
        for row in rows {
            let cid: i64 = row.try_get("cid")?;
            let name: String = row.try_get("name")?;
            let declared: String = row.try_get("type")?;
            let notnull: i64 = row.try_get("notnull")?;
            let default: Option<String> = row.try_get("dflt_value")?;
            let pk: i64 = row.try_get("pk")?;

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
        Ok(columns)
    }

    /// Índices de la tabla, incluidos los generados por restricciones `UNIQUE`.
    async fn indexes(
        &self,
        schema_ident: &str,
        table_literal: &str,
    ) -> Result<BTreeMap<String, Index>, DbError> {
        let sql = format!("PRAGMA {schema_ident}.index_list({table_literal})");
        let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .fetch_all(&self.pool)
            .await?;

        let mut indexes = BTreeMap::new();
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

            let columns = self.index_columns(schema_ident, &index_name).await?;

            // Los índices automáticos de UNIQUE tienen nombres generados por
            // el motor. Se usa un nombre canónico basado en sus columnas para
            // que dos bases equivalentes produzcan el mismo DDL.
            let name = if origin == "u" || index_name.starts_with("sqlite_autoindex_") {
                format!("uq_{}", columns.join("_"))
            } else {
                index_name
            };

            indexes.insert(
                name.clone(),
                Index {
                    name,
                    unique: unique != 0,
                    columns,
                    partial: partial != 0,
                },
            );
        }
        Ok(indexes)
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
        "INTEGER" | "BIGINT" | "INT8" | "UNSIGNED BIG INT" => CanonicalType::Int64,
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
