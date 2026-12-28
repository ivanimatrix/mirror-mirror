//! Introspección de esquemas MySQL 5.6+, MySQL 8 y MariaDB
//! (`information_schema`).

use std::collections::BTreeMap;

use async_trait::async_trait;
use sqlx::{MySqlPool, Row};
use tokio_util::sync::CancellationToken;

use super::SchemaIntrospector;
use crate::db::model::{
    normalize_sql, CanonicalType, CheckConstraint, Column, ColumnMeta, Constraint, GeneratedColumn,
    Index, IndexColumn, IndexOrigin, SchemaMeta, Table, TableExtras, TableKind,
};
use crate::db::{DbEngine, DbError};

/// Introspector de una base de datos MySQL o MariaDB.
pub struct MySqlIntrospector {
    pool: MySqlPool,
    /// Normaliza equivalencias entre motores (`TINYINT(1)` ↔ `BOOLEAN`) e
    /// ignora nombres de índices únicos autogenerados.
    cross_engine: bool,
}

impl MySqlIntrospector {
    /// Crea el introspector con el modo cross-engine activado.
    pub fn new(pool: MySqlPool) -> Self {
        Self {
            pool,
            cross_engine: true,
        }
    }

    /// Crea el introspector indicando si el modo cross-engine está activo.
    pub fn with_cross_engine(pool: MySqlPool, cross_engine: bool) -> Self {
        Self { pool, cross_engine }
    }

    pub fn pool(&self) -> &MySqlPool {
        &self.pool
    }

    async fn table(&self, schema: &str, table: &str) -> Result<Table, DbError> {
        let primary_key = self.primary_key(schema, table).await?;
        let (mut columns, column_meta) = self.columns(schema, table).await?;
        for column in &mut columns {
            if let Some(position) = primary_key.get(&column.name) {
                column.primary_key_position = *position;
            }
        }
        let (indexes, mut unverified) = self.indexes(schema, table).await?;
        let (checks, check_notes) = self.checks(schema, table).await?;
        unverified.extend(check_notes);
        let mut raw_fingerprint = None;
        if !unverified.is_empty() {
            if let Some(raw) = self.show_create_table(schema, table).await? {
                // Se descartan las opciones posteriores al cierre de la
                // definición (por ejemplo AUTO_INCREMENT=123), que no son
                // parte del esquema lógico.
                let definition = raw
                    .rfind(')')
                    .and_then(|close| raw.get(..=close))
                    .unwrap_or(raw.as_str());
                raw_fingerprint = Some(fingerprint_sql(definition));
            }
        }

        Ok(Table {
            name: table.to_string(),
            kind: TableKind::Table,
            columns,
            indexes,
            constraints: self.constraints(schema, table).await?,
            extras: TableExtras {
                column_meta,
                checks,
                unverified: unverified.drain(..).collect(),
                raw_fingerprint,
                ..TableExtras::default()
            },
            definition: None,
        })
    }

    async fn columns(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<(Vec<Column>, BTreeMap<String, ColumnMeta>), DbError> {
        let rows = sqlx::query(
            "SELECT column_name AS column_name, \
                    CAST(ordinal_position AS SIGNED) AS ordinal_position, \
                    data_type AS data_type, column_type AS column_type, \
                    is_nullable AS is_nullable, column_default AS column_default, \
                    CAST(character_maximum_length AS SIGNED) AS character_maximum_length, \
                    CAST(numeric_precision AS SIGNED) AS numeric_precision, \
                    CAST(numeric_scale AS SIGNED) AS numeric_scale, \
                    extra AS extra, generation_expression AS generation_expression, \
                    collation_name AS collation_name \
             FROM information_schema.columns \
             WHERE table_schema = ? AND table_name = ? \
             ORDER BY ordinal_position",
        )
        .bind(schema)
        .bind(table)
        .fetch_all(&self.pool)
        .await?;

        let mut columns = Vec::with_capacity(rows.len());
        let mut meta = BTreeMap::new();
        for row in rows {
            let name: String = row.try_get("column_name")?;
            let ordinal: i64 = row.try_get("ordinal_position")?;
            let data_type: String = row.try_get("data_type")?;
            let column_type: String = row.try_get("column_type")?;
            let is_nullable: String = row.try_get("is_nullable")?;
            let default: Option<String> = row.try_get("column_default")?;
            let char_max: Option<i64> = row.try_get("character_maximum_length")?;
            let precision: Option<i64> = row.try_get("numeric_precision")?;
            let scale: Option<i64> = row.try_get("numeric_scale")?;
            let extra: String = row.try_get("extra")?;
            let generation_expression: Option<String> = row.try_get("generation_expression")?;
            let collation: Option<String> = row.try_get("collation_name")?;

            let extra_lower = extra.to_ascii_lowercase();
            let mut column_meta = ColumnMeta {
                auto_increment: extra_lower.contains("auto_increment"),
                collation,
                ..ColumnMeta::default()
            };
            if let Some(position) = extra_lower.find("on update ") {
                column_meta.on_update = Some(normalize_sql(extra[position + 10..].trim()));
            }
            if let Some(expression) = generation_expression.filter(|value| !value.is_empty()) {
                column_meta.generated = Some(GeneratedColumn {
                    expression: normalize_sql(&expression),
                    stored: extra_lower.contains("stored"),
                });
            }
            if !column_meta.is_empty() {
                meta.insert(name.clone(), column_meta);
            }

            columns.push(Column {
                name,
                ordinal: to_u32(ordinal),
                data_type: canonical_type(
                    &data_type,
                    &column_type,
                    char_max.map(to_u32),
                    precision.map(to_u32),
                    scale.map(to_u32),
                    self.cross_engine,
                ),
                nullable: is_nullable.eq_ignore_ascii_case("YES"),
                default: default.map(|value| normalize_sql(&value)),
                primary_key_position: 0,
            });
        }
        Ok((columns, meta))
    }

    async fn primary_key(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<BTreeMap<String, u32>, DbError> {
        let rows = sqlx::query(
            "SELECT kcu.column_name AS column_name, \
                    CAST(kcu.ordinal_position AS SIGNED) AS ordinal_position \
             FROM information_schema.table_constraints tc \
             JOIN information_schema.key_column_usage kcu \
               ON kcu.constraint_name = tc.constraint_name \
              AND kcu.constraint_schema = tc.constraint_schema \
              AND kcu.table_name = tc.table_name \
             WHERE tc.constraint_type = 'PRIMARY KEY' \
               AND tc.table_schema = ? AND tc.table_name = ? \
             ORDER BY kcu.ordinal_position",
        )
        .bind(schema)
        .bind(table)
        .fetch_all(&self.pool)
        .await?;

        let mut positions = BTreeMap::new();
        for row in rows {
            let name: String = row.try_get("column_name")?;
            let position: i64 = row.try_get("ordinal_position")?;
            positions.insert(name, to_u32(position));
        }
        Ok(positions)
    }

    async fn indexes(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<(BTreeMap<String, Index>, Vec<String>), DbError> {
        // `expression` solo existe en MySQL 8.0.13+ y algunas versiones de
        // MariaDB. Si la consulta falla por esa columna, se reintenta sin ella
        // y se marca la limitación para no fingir que se verificó.
        let full = sqlx::query(
            "SELECT index_name AS index_name, \
                    CAST(non_unique AS SIGNED) AS non_unique, \
                    CAST(seq_in_index AS SIGNED) AS seq_in_index, \
                    column_name AS column_name, expression AS expression, \
                    index_type AS index_type, collation AS collation, \
                    CAST(sub_part AS SIGNED) AS sub_part \
             FROM information_schema.statistics \
             WHERE table_schema = ? AND table_name = ? \
             ORDER BY index_name, seq_in_index",
        )
        .bind(schema)
        .bind(table)
        .fetch_all(&self.pool)
        .await;

        let (rows, mut unverified) = match full {
            Ok(rows) => (rows, Vec::new()),
            Err(_) => {
                let rows = sqlx::query(
                    "SELECT index_name AS index_name, \
                            CAST(non_unique AS SIGNED) AS non_unique, \
                            CAST(seq_in_index AS SIGNED) AS seq_in_index, \
                            column_name AS column_name, \
                            index_type AS index_type, collation AS collation, \
                            CAST(sub_part AS SIGNED) AS sub_part \
                     FROM information_schema.statistics \
                     WHERE table_schema = ? AND table_name = ? \
                     ORDER BY index_name, seq_in_index",
                )
                .bind(schema)
                .bind(table)
                .fetch_all(&self.pool)
                .await?;
                (
                    rows,
                    vec![crate::i18n::tr("expresiones de índices (servidor sin information_schema.statistics.expression)")
                        .to_string()],
                )
            }
        };

        let mut raw: BTreeMap<String, Index> = BTreeMap::new();
        for row in rows {
            let index_name: String = row.try_get("index_name")?;
            if index_name == "PRIMARY" {
                continue;
            }
            let non_unique: i64 = row.try_get("non_unique")?;
            let unique = non_unique == 0;
            let column: Option<String> = row.try_get("column_name")?;
            let expression: Option<String> = row.try_get("expression").ok().flatten();
            let index_type: String = row.try_get("index_type")?;
            let collation: Option<String> = row.try_get("collation")?;
            let sub_part: Option<i64> = row.try_get("sub_part")?;
            let sequence: i64 = row.try_get("seq_in_index")?;

            let item = match (column, expression) {
                (Some(column), _) => IndexColumn {
                    name: Some(column),
                    expression: None,
                    descending: collation.as_deref() == Some("D"),
                    nulls_first: None,
                    prefix_length: sub_part.map(to_u32),
                },
                (None, Some(expression)) => IndexColumn {
                    name: None,
                    expression: Some(normalize_sql(&expression)),
                    descending: collation.as_deref() == Some("D"),
                    nulls_first: None,
                    prefix_length: None,
                },
                (None, None) => {
                    unverified.push(crate::trf!("expresión del índice '{index_name}'", index_name = index_name));
                    IndexColumn {
                        name: None,
                        expression: Some(format!("<expr#{sequence}>")),
                        descending: false,
                        nulls_first: None,
                        prefix_length: None,
                    }
                }
            };

            let index = raw.entry(index_name.clone()).or_insert_with(|| Index {
                name: index_name,
                unique,
                columns: Vec::new(),
                predicate: None,
                method: Some(index_type.to_ascii_lowercase()),
                include: Vec::new(),
                origin: IndexOrigin::Index,
            });
            index.columns.push(item);
        }

        let mut indexes = BTreeMap::new();
        for (_, mut index) in raw {
            if self.cross_engine && index.unique {
                // Los índices únicos suelen ser autogenerados por una
                // restricción UNIQUE; su nombre es cosmético entre motores.
                let names = index
                    .columns
                    .iter()
                    .map(|column| {
                        column
                            .column_name()
                            .map(str::to_string)
                            .unwrap_or_else(|| "expr".to_string())
                    })
                    .collect::<Vec<_>>();
                index.name = format!("uq_{}", names.join("_"));
            }
            indexes.insert(index.name.clone(), index);
        }
        Ok((indexes, unverified))
    }

    async fn show_create_table(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<Option<String>, DbError> {
        let sql = format!(
            "SHOW CREATE TABLE {}.{}",
            quote_mysql_ident(schema),
            quote_mysql_ident(table)
        );
        let row = sqlx::query(sqlx::AssertSqlSafe(sql))
            .fetch_optional(&self.pool)
            .await?;
        Ok(match row {
            Some(row) => Some(row.try_get::<String, _>(1)?),
            None => None,
        })
    }

    async fn checks(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<(BTreeMap<String, CheckConstraint>, Vec<String>), DbError> {
        let rows = sqlx::query(
            "SELECT cc.constraint_name AS constraint_name, \
                    cc.check_clause AS check_clause \
             FROM information_schema.check_constraints cc \
             JOIN information_schema.table_constraints tc \
               ON tc.constraint_name = cc.constraint_name \
              AND tc.constraint_schema = cc.constraint_schema \
             WHERE tc.table_schema = ? AND tc.table_name = ? \
               AND tc.constraint_type = 'CHECK' \
             ORDER BY cc.constraint_name",
        )
        .bind(schema)
        .bind(table)
        .fetch_all(&self.pool)
        .await;

        let rows = match rows {
            Ok(rows) => rows,
            // MySQL 5.7 no expone `information_schema.check_constraints`.
            Err(error) if is_missing_checks_table(&error) => {
                return Ok((
                    BTreeMap::new(),
                    vec![
                        crate::i18n::tr("restricciones CHECK (servidor sin information_schema.check_constraints)")
                            .to_string(),
                    ],
                ))
            }
            Err(error) => return Err(error.into()),
        };

        let mut checks = BTreeMap::new();
        for row in rows {
            let name: String = row.try_get("constraint_name")?;
            let expression: String = row.try_get("check_clause")?;
            checks.insert(
                name.clone(),
                CheckConstraint {
                    name,
                    expression: normalize_sql(&expression),
                    enforced: true,
                },
            );
        }
        Ok((checks, Vec::new()))
    }

    async fn constraints(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<BTreeMap<String, Constraint>, DbError> {
        let actions = self.referential_actions(schema, table).await?;
        let rows = sqlx::query(
            "SELECT constraint_name AS constraint_name, \
                    column_name AS column_name, \
                    referenced_table_name AS referenced_table_name, \
                    referenced_column_name AS referenced_column_name, \
                    ordinal_position AS ordinal_position \
             FROM information_schema.key_column_usage \
             WHERE table_schema = ? AND table_name = ? \
               AND referenced_table_name IS NOT NULL \
             ORDER BY constraint_name, ordinal_position",
        )
        .bind(schema)
        .bind(table)
        .fetch_all(&self.pool)
        .await?;

        let mut constraints: BTreeMap<String, Constraint> = BTreeMap::new();
        for row in rows {
            let name: String = row.try_get("constraint_name")?;
            let column: String = row.try_get("column_name")?;
            let referenced_table: String = row.try_get("referenced_table_name")?;
            let referenced_column: String = row.try_get("referenced_column_name")?;
            let (on_update, on_delete) = actions.get(&name).cloned().unwrap_or((None, None));

            let constraint = constraints
                .entry(name.clone())
                .or_insert_with(|| Constraint {
                    name: name.clone(),
                    columns: Vec::new(),
                    referenced_table: referenced_table.clone(),
                    referenced_columns: Vec::new(),
                    on_delete: None,
                    on_update: None,
                    match_type: None,
                    deferrable: false,
                    initially_deferred: false,
                });
            constraint.columns.push(column);
            constraint.referenced_columns.push(referenced_column);
            constraint.on_update = on_update;
            constraint.on_delete = on_delete;
        }
        Ok(constraints)
    }

    async fn referential_actions(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<BTreeMap<String, (Option<String>, Option<String>)>, DbError> {
        let rows = sqlx::query(
            "SELECT constraint_name AS constraint_name, \
                    update_rule AS update_rule, delete_rule AS delete_rule \
             FROM information_schema.referential_constraints \
             WHERE constraint_schema = ? AND table_name = ?",
        )
        .bind(schema)
        .bind(table)
        .fetch_all(&self.pool)
        .await?;

        let mut actions = BTreeMap::new();
        for row in rows {
            let name: String = row.try_get("constraint_name")?;
            let update: String = row.try_get("update_rule")?;
            let delete: String = row.try_get("delete_rule")?;
            actions.insert(name, (action_name(&update), action_name(&delete)));
        }
        Ok(actions)
    }

    async fn view_definitions(&self, schema: &str) -> Result<BTreeMap<String, String>, DbError> {
        let rows = sqlx::query(
            "SELECT table_name AS table_name, \
                    view_definition AS view_definition \
             FROM information_schema.views \
             WHERE table_schema = ? \
             ORDER BY table_name",
        )
        .bind(schema)
        .fetch_all(&self.pool)
        .await?;

        let mut definitions = BTreeMap::new();
        for row in rows {
            let name: String = row.try_get("table_name")?;
            let definition: Option<String> = row.try_get("view_definition")?;
            if let Some(definition) = definition {
                definitions.insert(name, definition);
            }
        }
        Ok(definitions)
    }
}

#[async_trait]
impl SchemaIntrospector for MySqlIntrospector {
    async fn list_schemas(&self) -> Result<Vec<String>, DbError> {
        let rows = sqlx::query(
            "SELECT schema_name AS schema_name \
             FROM information_schema.schemata \
             WHERE schema_name NOT IN \
                   ('information_schema', 'mysql', 'performance_schema', 'sys') \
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
            "SELECT table_name AS table_name, table_type AS table_type \
             FROM information_schema.tables \
             WHERE table_schema = ? \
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
                    extras: TableExtras::default(),
                    definition: views.get(&name).cloned(),
                }
            } else {
                self.table(schema, &name).await?
            };
            tables.insert(name, table);
        }

        Ok(SchemaMeta {
            engine: DbEngine::MySql,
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

fn to_u32(value: i64) -> u32 {
    value.clamp(0, i64::from(u32::MAX)) as u32
}

fn action_name(rule: &str) -> Option<String> {
    if rule.eq_ignore_ascii_case("NO ACTION") || rule.trim().is_empty() {
        None
    } else {
        Some(rule.trim().to_ascii_uppercase())
    }
}

/// Normaliza un tipo de MySQL/MariaDB a [`CanonicalType`].
///
/// `cross_engine` activa las equivalencias cosméticas entre motores:
/// `TINYINT(1)` y `BIT(1)` se consideran `BOOLEAN`.
pub fn canonical_type(
    data_type: &str,
    column_type: &str,
    char_max: Option<u32>,
    precision: Option<u32>,
    scale: Option<u32>,
    cross_engine: bool,
) -> CanonicalType {
    let data_type = data_type.trim().to_ascii_lowercase();
    let raw_type = column_type.trim();

    let unsigned = is_unsigned(raw_type);
    match data_type.as_str() {
        "tinyint" => {
            if unsigned {
                CanonicalType::UnsignedInt8
            } else if cross_engine && display_width(raw_type) == Some(1) {
                CanonicalType::Boolean
            } else {
                CanonicalType::Int8
            }
        }
        "smallint" => {
            if unsigned {
                CanonicalType::UnsignedInt16
            } else {
                CanonicalType::Int16
            }
        }
        "mediumint" | "int" | "integer" => {
            if unsigned {
                CanonicalType::UnsignedInt32
            } else {
                CanonicalType::Int32
            }
        }
        "bigint" => {
            if unsigned {
                CanonicalType::UnsignedInt64
            } else {
                CanonicalType::Int64
            }
        }
        "decimal" | "numeric" => CanonicalType::Decimal { precision, scale },
        "float" => CanonicalType::Float32,
        "double" | "real" => CanonicalType::Float64,
        "bit" => {
            if cross_engine && display_width(raw_type) == Some(1) {
                CanonicalType::Boolean
            } else {
                CanonicalType::Unknown(raw_type.to_string())
            }
        }
        "boolean" | "bool" => CanonicalType::Boolean,
        "char" | "varchar" => CanonicalType::Varchar(char_max),
        "tinytext" | "text" | "mediumtext" | "longtext" => CanonicalType::Text,
        "binary" | "varbinary" | "tinyblob" | "blob" | "mediumblob" | "longblob" => {
            CanonicalType::Blob
        }
        "date" => CanonicalType::Date,
        "time" => CanonicalType::Time,
        "datetime" => CanonicalType::Timestamp,
        "timestamp" => CanonicalType::TimestampUtc,
        "year" => CanonicalType::Int16,
        "json" => CanonicalType::Json,
        "uuid" => CanonicalType::Uuid,
        _ => CanonicalType::Unknown(raw_type.to_string()),
    }
}

fn is_missing_checks_table(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::Database(database) => {
            database.code().as_deref() == Some("1109")
                || database
                    .message()
                    .to_ascii_lowercase()
                    .contains("check_constraints")
        }
        _ => false,
    }
}

fn quote_mysql_ident(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

fn fingerprint_sql(sql: &str) -> String {
    blake3::hash(normalize_sql(sql).as_bytes())
        .to_hex()
        .to_string()
        .chars()
        .take(16)
        .collect()
}

fn is_unsigned(column_type: &str) -> bool {
    column_type.to_ascii_lowercase().contains("unsigned")
}

/// Ancho de presentación de un tipo como `INT(11)` o `TINYINT(1)`.
fn display_width(column_type: &str) -> Option<u32> {
    let open = column_type.find('(')?;
    let close = column_type[open + 1..].find(')')? + open + 1;
    column_type[open + 1..close].trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normaliza_tipos_de_mysql_56_y_8() {
        assert_eq!(
            canonical_type("tinyint", "tinyint(1)", None, None, None, true),
            CanonicalType::Boolean
        );
        assert_eq!(
            canonical_type("tinyint", "tinyint(1)", None, None, None, false),
            CanonicalType::Int8
        );
        assert_eq!(
            canonical_type("tinyint", "tinyint(4)", None, None, None, true),
            CanonicalType::Int8
        );
        assert_eq!(
            canonical_type("int", "int(11)", None, None, None, false),
            CanonicalType::Int32
        );
        assert_eq!(
            canonical_type("bigint", "bigint(20) unsigned", None, None, None, false),
            CanonicalType::UnsignedInt64
        );
        assert_eq!(
            canonical_type("int", "int(11) unsigned", None, None, None, false),
            CanonicalType::UnsignedInt32
        );
        assert_eq!(
            canonical_type("timestamp", "timestamp", None, None, None, false),
            CanonicalType::TimestampUtc
        );
        assert_eq!(
            canonical_type("datetime", "datetime", None, None, None, false),
            CanonicalType::Timestamp
        );
        assert_eq!(
            canonical_type("varchar", "varchar(255)", Some(255), None, None, false),
            CanonicalType::Varchar(Some(255))
        );
        assert_eq!(
            canonical_type("text", "text", Some(65535), None, None, false),
            CanonicalType::Text
        );
        assert_eq!(
            canonical_type("decimal", "decimal(10,2)", None, Some(10), Some(2), false),
            CanonicalType::Decimal {
                precision: Some(10),
                scale: Some(2),
            }
        );

        assert_eq!(
            canonical_type("json", "json", None, None, None, false),
            CanonicalType::Json
        );
        assert_eq!(
            canonical_type("bit", "bit(1)", None, None, None, true),
            CanonicalType::Boolean
        );
        assert_eq!(
            canonical_type("enum", "enum('a','b')", None, None, None, false),
            CanonicalType::Unknown("enum('a','b')".to_string())
        );
    }

    #[test]
    fn traduce_las_acciones_referenciales() {
        assert_eq!(action_name("CASCADE").as_deref(), Some("CASCADE"));
        assert_eq!(action_name("SET NULL").as_deref(), Some("SET NULL"));
        assert_eq!(action_name("NO ACTION"), None);
    }
}
