//! Introspección de esquemas PostgreSQL (`information_schema` + `pg_catalog`).

use std::collections::BTreeMap;

use async_trait::async_trait;
use sqlx::{PgPool, Row};
use tokio_util::sync::CancellationToken;

use super::SchemaIntrospector;
use crate::db::model::{
    normalize_sql, CanonicalType, Column, Constraint, Index, SchemaMeta, Table, TableKind,
};
use crate::db::{DbEngine, DbError};

/// Introspector de una base de datos PostgreSQL.
pub struct PostgresIntrospector {
    pool: PgPool,
}

impl PostgresIntrospector {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    async fn table(&self, schema: &str, table: &str) -> Result<Table, DbError> {
        let primary_key = self.primary_key(schema, table).await?;
        let mut columns = self.columns(schema, table).await?;
        for column in &mut columns {
            if let Some(position) = primary_key.get(&column.name) {
                column.primary_key_position = *position;
            }
        }

        Ok(Table {
            name: table.to_string(),
            kind: TableKind::Table,
            columns,
            indexes: self.indexes(schema, table).await?,
            constraints: self.constraints(schema, table).await?,
            definition: None,
        })
    }

    async fn columns(&self, schema: &str, table: &str) -> Result<Vec<Column>, DbError> {
        let rows = sqlx::query(
            "SELECT column_name::text AS column_name, \
                    ordinal_position::int AS ordinal_position, \
                    data_type::text AS data_type, \
                    udt_name::text AS udt_name, \
                    is_nullable::text AS is_nullable, \
                    column_default, \
                    character_maximum_length::int AS character_maximum_length, \
                    numeric_precision::int AS numeric_precision, \
                    numeric_scale::int AS numeric_scale \
             FROM information_schema.columns \
             WHERE table_schema = $1 AND table_name = $2 \
             ORDER BY ordinal_position",
        )
        .bind(schema)
        .bind(table)
        .fetch_all(&self.pool)
        .await?;

        let mut columns = Vec::with_capacity(rows.len());
        for row in rows {
            let name: String = row.try_get("column_name")?;
            let ordinal: i32 = row.try_get("ordinal_position")?;
            let data_type: String = row.try_get("data_type")?;
            let udt_name: String = row.try_get("udt_name")?;
            let is_nullable: String = row.try_get("is_nullable")?;
            let default: Option<String> = row.try_get("column_default")?;
            let char_max: Option<i32> = row.try_get("character_maximum_length")?;
            let precision: Option<i32> = row.try_get("numeric_precision")?;
            let scale: Option<i32> = row.try_get("numeric_scale")?;

            columns.push(Column {
                name,
                ordinal: ordinal.max(0) as u32,
                data_type: canonical_type(&data_type, &udt_name, char_max, precision, scale),
                nullable: is_nullable.eq_ignore_ascii_case("YES"),
                default: default.map(|value| normalize_sql(&value)),
                primary_key_position: 0,
            });
        }
        Ok(columns)
    }

    async fn primary_key(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<BTreeMap<String, u32>, DbError> {
        let rows = sqlx::query(
            "SELECT kcu.column_name::text AS column_name, \
                    kcu.ordinal_position::int AS ordinal_position \
             FROM information_schema.table_constraints tc \
             JOIN information_schema.key_column_usage kcu \
               ON kcu.constraint_name = tc.constraint_name \
              AND kcu.constraint_schema = tc.constraint_schema \
              AND kcu.table_schema = tc.table_schema \
              AND kcu.table_name = tc.table_name \
             WHERE tc.constraint_type = 'PRIMARY KEY' \
               AND tc.table_schema = $1 AND tc.table_name = $2 \
             ORDER BY kcu.ordinal_position",
        )
        .bind(schema)
        .bind(table)
        .fetch_all(&self.pool)
        .await?;

        let mut positions = BTreeMap::new();
        for row in rows {
            let name: String = row.try_get("column_name")?;
            let position: i32 = row.try_get("ordinal_position")?;
            positions.insert(name, position.max(0) as u32);
        }
        Ok(positions)
    }

    async fn indexes(&self, schema: &str, table: &str) -> Result<BTreeMap<String, Index>, DbError> {
        let rows = sqlx::query(
            "SELECT ic.relname::text AS index_name, \
                    i.indisunique AS is_unique, \
                    (i.indpred IS NOT NULL) AS is_partial, \
                    a.attname::text AS column_name, \
                    k.ord::bigint AS ord \
             FROM pg_index i \
             JOIN pg_class tc ON tc.oid = i.indrelid \
             JOIN pg_namespace n ON n.oid = tc.relnamespace \
             JOIN pg_class ic ON ic.oid = i.indexrelid \
             CROSS JOIN LATERAL unnest(i.indkey::smallint[]) WITH ORDINALITY AS k(attnum, ord) \
             LEFT JOIN pg_attribute a ON a.attrelid = tc.oid AND a.attnum = k.attnum \
             WHERE n.nspname = $1 AND tc.relname = $2 AND NOT i.indisprimary \
             ORDER BY ic.relname, k.ord",
        )
        .bind(schema)
        .bind(table)
        .fetch_all(&self.pool)
        .await?;

        let mut indexes = BTreeMap::new();
        for row in rows {
            let name: String = row.try_get("index_name")?;
            let unique: bool = row.try_get("is_unique")?;
            let partial: bool = row.try_get("is_partial")?;
            let column: Option<String> = row.try_get("column_name")?;
            let ord: i64 = row.try_get("ord")?;

            let index = indexes.entry(name.clone()).or_insert_with(|| Index {
                name: name.clone(),
                unique,
                columns: Vec::new(),
                partial,
            });
            index
                .columns
                .push(column.unwrap_or_else(|| format!("<expr#{ord}>")));
        }
        Ok(indexes)
    }

    async fn constraints(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<BTreeMap<String, Constraint>, DbError> {
        let rows = sqlx::query(
            "SELECT con.conname::text AS constraint_name, \
                    a.attname::text AS column_name, \
                    af.attname::text AS referenced_column, \
                    rc.relname::text AS referenced_table, \
                    con.confdeltype::text AS on_delete, \
                    con.confupdtype::text AS on_update, \
                    k.ord::bigint AS ord \
             FROM pg_constraint con \
             JOIN pg_class tc ON tc.oid = con.conrelid \
             JOIN pg_namespace n ON n.oid = tc.relnamespace \
             JOIN pg_class rc ON rc.oid = con.confrelid \
             CROSS JOIN LATERAL unnest(con.conkey, con.confkey) \
                  WITH ORDINALITY AS k(attnum, refattnum, ord) \
             JOIN pg_attribute a ON a.attrelid = tc.oid AND a.attnum = k.attnum \
             LEFT JOIN pg_attribute af ON af.attrelid = rc.oid AND af.attnum = k.refattnum \
             WHERE con.contype = 'f' AND n.nspname = $1 AND tc.relname = $2 \
             ORDER BY con.conname, k.ord",
        )
        .bind(schema)
        .bind(table)
        .fetch_all(&self.pool)
        .await?;

        let mut constraints: BTreeMap<String, Constraint> = BTreeMap::new();
        for row in rows {
            let name: String = row.try_get("constraint_name")?;
            let column: String = row.try_get("column_name")?;
            let referenced_column: String = row.try_get("referenced_column")?;
            let referenced_table: String = row.try_get("referenced_table")?;
            let on_delete: String = row.try_get("on_delete")?;
            let on_update: String = row.try_get("on_update")?;

            let constraint = constraints
                .entry(name.clone())
                .or_insert_with(|| Constraint {
                    name: name.clone(),
                    columns: Vec::new(),
                    referenced_table: referenced_table.clone(),
                    referenced_columns: Vec::new(),
                    on_delete: None,
                    on_update: None,
                });
            constraint.columns.push(column);
            constraint.referenced_columns.push(referenced_column);
            constraint.on_delete = action_name(&on_delete);
            constraint.on_update = action_name(&on_update);
        }
        Ok(constraints)
    }

    async fn view_definitions(&self, schema: &str) -> Result<BTreeMap<String, String>, DbError> {
        let rows = sqlx::query(
            "SELECT c.relname::text AS view_name, \
                    pg_get_viewdef(c.oid, true) AS definition \
             FROM pg_class c \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind IN ('v', 'm') \
             ORDER BY c.relname",
        )
        .bind(schema)
        .fetch_all(&self.pool)
        .await?;

        let mut definitions = BTreeMap::new();
        for row in rows {
            let name: String = row.try_get("view_name")?;
            let definition: String = row.try_get("definition")?;
            definitions.insert(name, definition);
        }
        Ok(definitions)
    }
}

#[async_trait]
impl SchemaIntrospector for PostgresIntrospector {
    async fn list_schemas(&self) -> Result<Vec<String>, DbError> {
        let rows = sqlx::query(
            "SELECT schema_name::text AS schema_name \
             FROM information_schema.schemata \
             WHERE schema_name NOT IN ('pg_catalog', 'information_schema') \
               AND schema_name NOT LIKE 'pg_%' \
             ORDER BY schema_name",
        )
        .fetch_all(&self.pool)
        .await?;

        let mut schemas = Vec::with_capacity(rows.len());
        for row in rows {
            schemas.push(row.try_get::<String, _>("schema_name")?);
        }
        Ok(schemas)
    }

    async fn introspect_schema(
        &self,
        schema: &str,
        cancel: &CancellationToken,
    ) -> Result<SchemaMeta, DbError> {
        check_cancel(cancel)?;
        let views = self.view_definitions(schema).await?;
        let rows = sqlx::query(
            "SELECT table_name::text AS table_name, table_type::text AS table_type \
             FROM information_schema.tables \
             WHERE table_schema = $1 \
             ORDER BY table_name",
        )
        .bind(schema)
        .fetch_all(&self.pool)
        .await?;

        let mut tables = BTreeMap::new();
        for row in rows {
            check_cancel(cancel)?;
            let name: String = row.try_get("table_name")?;
            let table_type: String = row.try_get("table_type")?;
            let is_view = table_type.to_ascii_uppercase().contains("VIEW");
            let table = if is_view {
                Table {
                    name: name.clone(),
                    kind: TableKind::View,
                    columns: Vec::new(),
                    indexes: BTreeMap::new(),
                    constraints: BTreeMap::new(),
                    definition: views.get(&name).cloned(),
                }
            } else {
                self.table(schema, &name).await?
            };
            tables.insert(name, table);
        }

        // Las vistas materializadas no aparecen en information_schema.tables;
        // se listan desde pg_class para no perder sus definiciones.
        let matviews = sqlx::query(
            "SELECT c.relname::text AS view_name \
             FROM pg_class c \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind = 'm' \
             ORDER BY c.relname",
        )
        .bind(schema)
        .fetch_all(&self.pool)
        .await?;
        for row in matviews {
            check_cancel(cancel)?;
            let name: String = row.try_get("view_name")?;
            if tables.contains_key(&name) {
                continue;
            }
            let definition = views.get(&name).cloned();
            tables.insert(
                name.clone(),
                Table {
                    name,
                    kind: TableKind::View,
                    columns: Vec::new(),
                    indexes: BTreeMap::new(),
                    constraints: BTreeMap::new(),
                    definition,
                },
            );
        }

        Ok(SchemaMeta {
            engine: DbEngine::Postgres,
            schema: schema.to_string(),
            tables,
        })
    }
}

fn check_cancel(cancel: &CancellationToken) -> Result<(), DbError> {
    if cancel.is_cancelled() {
        Err(DbError::Cancelled)
    } else {
        Ok(())
    }
}

fn action_name(code: &str) -> Option<String> {
    match code.trim() {
        "r" => Some("RESTRICT".to_string()),
        "c" => Some("CASCADE".to_string()),
        "n" => Some("SET NULL".to_string()),
        "d" => Some("SET DEFAULT".to_string()),
        // 'a' (NO ACTION) y los valores vacíos se omiten del DDL canónico.
        _ => None,
    }
}

/// Normaliza un tipo de PostgreSQL a [`CanonicalType`].
pub fn canonical_type(
    data_type: &str,
    udt_name: &str,
    char_max: Option<i32>,
    precision: Option<i32>,
    scale: Option<i32>,
) -> CanonicalType {
    let data_type = data_type.trim().to_ascii_lowercase();
    let udt_name = udt_name.trim().to_ascii_lowercase();

    match data_type.as_str() {
        "smallint" => CanonicalType::Int16,
        "integer" => CanonicalType::Int32,
        "bigint" => CanonicalType::Int64,
        "smallserial" => CanonicalType::Int16,
        "serial" => CanonicalType::Int32,
        "bigserial" => CanonicalType::Int64,
        "numeric" | "decimal" => CanonicalType::Decimal {
            precision: precision.map(|value| value.max(0) as u32),
            scale: scale.map(|value| value.max(0) as u32),
        },
        "real" => CanonicalType::Float32,
        "double precision" => CanonicalType::Float64,
        "boolean" => CanonicalType::Boolean,
        "character varying" => CanonicalType::Varchar(char_max.map(|value| value.max(0) as u32)),
        "character" => CanonicalType::Varchar(char_max.map(|value| value.max(0) as u32)),
        "text" => CanonicalType::Text,
        "bytea" => CanonicalType::Blob,
        "date" => CanonicalType::Date,
        "time without time zone" | "time with time zone" => CanonicalType::Time,
        "timestamp without time zone" | "timestamp with time zone" => CanonicalType::TimestampUtc,
        "json" | "jsonb" => CanonicalType::Json,
        "uuid" => CanonicalType::Uuid,
        "user-defined" => match udt_name.as_str() {
            "citext" => CanonicalType::Text,
            "uuid" => CanonicalType::Uuid,
            "json" | "jsonb" => CanonicalType::Json,
            _ => CanonicalType::Unknown(udt_name.to_ascii_uppercase()),
        },
        "array" => CanonicalType::Unknown("ARRAY".to_string()),
        other => CanonicalType::Unknown(other.to_ascii_uppercase()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normaliza_tipos_de_postgres() {
        assert_eq!(
            canonical_type("smallint", "int2", None, None, None),
            CanonicalType::Int16
        );
        assert_eq!(
            canonical_type("integer", "int4", None, None, None),
            CanonicalType::Int32
        );
        assert_eq!(
            canonical_type("bigint", "int8", None, None, None),
            CanonicalType::Int64
        );
        assert_eq!(
            canonical_type("boolean", "bool", None, None, None),
            CanonicalType::Boolean
        );
        assert_eq!(
            canonical_type("character varying", "varchar", Some(255), None, None),
            CanonicalType::Varchar(Some(255))
        );
        assert_eq!(
            canonical_type("character varying", "varchar", None, None, None),
            CanonicalType::Varchar(None)
        );
        assert_eq!(
            canonical_type("numeric", "numeric", None, Some(10), Some(2)),
            CanonicalType::Decimal {
                precision: Some(10),
                scale: Some(2),
            }
        );
        assert_eq!(
            canonical_type("double precision", "float8", None, None, None),
            CanonicalType::Float64
        );
        assert_eq!(
            canonical_type("timestamp with time zone", "timestamptz", None, None, None),
            CanonicalType::TimestampUtc
        );
        assert_eq!(
            canonical_type("timestamp without time zone", "timestamp", None, None, None),
            CanonicalType::TimestampUtc
        );
        assert_eq!(
            canonical_type("USER-DEFINED", "citext", None, None, None),
            CanonicalType::Text
        );
        assert_eq!(
            canonical_type("USER-DEFINED", "mi_tipo", None, None, None),
            CanonicalType::Unknown("MI_TIPO".to_string())
        );
    }

    #[test]
    fn traduce_las_acciones_referenciales() {
        assert_eq!(action_name("c").as_deref(), Some("CASCADE"));
        assert_eq!(action_name("n").as_deref(), Some("SET NULL"));
        assert_eq!(action_name("d").as_deref(), Some("SET DEFAULT"));
        assert_eq!(action_name("r").as_deref(), Some("RESTRICT"));
        assert_eq!(action_name("a"), None);
    }
}
