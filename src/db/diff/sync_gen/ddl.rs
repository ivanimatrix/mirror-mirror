//! Generación de sentencias DDL de sincronización.
//!
//! Cubre `CREATE TABLE`, `ALTER TABLE ADD/DROP/MODIFY COLUMN` y
//! `CREATE/DROP INDEX`. SQLite reconstruye la tabla cuando no admite
//! `MODIFY COLUMN`.

use std::collections::{BTreeMap, BTreeSet};

use crate::db::model::{
    normalize_sql, CanonicalType, Column, Constraint, DbEngine, Index, SchemaMeta, Table, TableKind,
};
use crate::db::DbError;

use super::{qualified, quote, Body};

pub(super) fn write_ddl(
    source: &SchemaMeta,
    target: &SchemaMeta,
    body: &mut Body,
) -> Result<(), DbError> {
    let engine = target.engine;

    // Tablas que solo existen en el destino: se eliminan (en orden inverso
    // para reducir problemas de dependencias).
    let only_target = target
        .tables
        .keys()
        .filter(|name| !source.tables.contains_key(*name))
        .collect::<Vec<_>>();
    for name in only_target.iter().rev() {
        let Some(table) = target.tables.get(*name) else {
            continue;
        };
        if table.kind == TableKind::View {
            body.warn(format!(
                "La vista '{}' solo existe en el destino; no se elimina automáticamente.",
                table.name
            ));
            continue;
        }
        body.comment(&format!(
            "-- La tabla '{}' solo existe en el destino y se elimina.",
            table.name
        ));
        body.warn(format!(
            "Se eliminará la tabla '{}' del destino; revisa que no contenga datos necesarios.",
            table.name
        ));
        body.statement(format!(
            "DROP TABLE IF EXISTS {};",
            qualified(engine, &target.schema, &table.name)
        ));
    }

    // Tablas que solo existen en el origen: se crean.
    for table in source.tables.values() {
        if target.tables.contains_key(&table.name) {
            continue;
        }
        if table.kind == TableKind::View {
            body.warn(format!(
                "La vista '{}' no se crea automáticamente; añádela manualmente.",
                table.name
            ));
            continue;
        }
        body.comment(&format!(
            "-- La tabla '{}' solo existe en el origen y se crea.",
            table.name
        ));
        let create_sql = create_table_sql(
            engine,
            &target.schema,
            &table.name,
            table,
            source.engine,
            &mut body.warnings,
        )?;
        body.statement(create_sql);
        for index in table.indexes.values() {
            if let Some(sql) = create_index_sql(engine, &target.schema, &table.name, index, body) {
                body.statement(sql);
            }
        }
    }

    // Tablas presentes en ambos lados: se alteran.
    for source_table in source.tables.values() {
        let Some(target_table) = target.tables.get(&source_table.name) else {
            continue;
        };
        if source_table.kind == TableKind::View || target_table.kind == TableKind::View {
            if source_table.definition != target_table.definition {
                body.warn(format!(
                    "La vista '{}' difiere entre los lados; actualízala manualmente.",
                    source_table.name
                ));
            }
            continue;
        }
        alter_table_sql(
            engine,
            &target.schema,
            source.engine,
            source_table,
            target_table,
            body,
        )?;
    }

    Ok(())
}

fn alter_table_sql(
    engine: DbEngine,
    target_schema: &str,
    source_engine: DbEngine,
    source: &Table,
    target: &Table,
    body: &mut Body,
) -> Result<(), DbError> {
    let source_columns = sorted_columns(source);
    let target_names = target
        .columns
        .iter()
        .map(|column| column.name.as_str())
        .collect::<Vec<_>>();

    let added = source_columns
        .iter()
        .copied()
        .filter(|column| !target_names.contains(&column.name.as_str()))
        .collect::<Vec<_>>();
    let removed_names = target
        .columns
        .iter()
        .filter(|column| !source.columns.iter().any(|c| c.name == column.name))
        .map(|column| column.name.as_str())
        .collect::<BTreeSet<_>>();
    let removed = target
        .columns
        .iter()
        .filter(|column| removed_names.contains(column.name.as_str()))
        .collect::<Vec<_>>();
    let modified = source_columns
        .iter()
        .copied()
        .filter_map(|source_column| {
            let target_column = target
                .columns
                .iter()
                .find(|c| c.name == source_column.name)?;
            column_changed(source_column, target_column).then_some((source_column, target_column))
        })
        .collect::<Vec<_>>();

    let primary_key_changed = primary_key_columns(source)
        .iter()
        .map(|column| column.name.as_str())
        .ne(primary_key_columns(target)
            .iter()
            .map(|column| column.name.as_str()));
    let constraints_changed = source.constraints != target.constraints;
    let removed_column_indexed = target.indexes.values().any(|index| {
        index
            .columns
            .iter()
            .any(|column| removed_names.contains(column.as_str()))
    });

    if engine == DbEngine::Sqlite
        && (!modified.is_empty()
            || primary_key_changed
            || constraints_changed
            || removed_column_indexed)
    {
        rebuild_sqlite_table(target_schema, source_engine, source, target, body)?;
        return Ok(());
    }

    let target_table = qualified(engine, target_schema, &source.name);

    // En PostgreSQL y MySQL hay que soltar los índices que usan una columna
    // eliminada antes de borrarla. En SQLite ese caso fuerza una reconstrucción.
    let mut dropped_indexes = BTreeSet::new();
    for (name, index) in &target.indexes {
        let uses_removed = index
            .columns
            .iter()
            .any(|column| removed_names.contains(column.as_str()));
        if uses_removed {
            body.statement(drop_index_sql(engine, target_schema, &source.name, index));
            dropped_indexes.insert(name.clone());
        }
    }

    for column in removed {
        body.statement(format!(
            "ALTER TABLE {target_table} DROP COLUMN {};",
            quote(engine, &column.name)
        ));
    }

    for column in &added {
        if !column.nullable && column.default.is_none() {
            body.warn(format!(
                "La columna '{}' es NOT NULL y no tiene DEFAULT; añadirla a una tabla con datos puede fallar.",
                column.name
            ));
        }
        let definition = column_definition(engine, column, source_engine, &mut body.warnings);
        body.statement(format!(
            "ALTER TABLE {target_table} ADD COLUMN {definition};"
        ));
    }

    for (source_column, target_column) in &modified {
        for statement in modify_column_sqls(
            engine,
            &target_table,
            source_engine,
            source_column,
            target_column,
            &mut body.warnings,
        ) {
            body.statement(statement);
        }
    }

    if primary_key_changed {
        body.warn(format!(
            "La clave primaria de '{}' cambió; ajústala manualmente en el destino.",
            source.name
        ));
    }
    if constraints_changed {
        body.warn(format!(
            "Las restricciones de clave foránea de '{}' cambiaron; revísalas manualmente.",
            source.name
        ));
    }

    let remaining_target_indexes = target
        .indexes
        .iter()
        .filter(|(name, _)| !dropped_indexes.contains(*name))
        .map(|(name, index)| (name.clone(), index.clone()))
        .collect::<BTreeMap<_, _>>();

    sync_indexes(
        engine,
        target_schema,
        &source.name,
        &source.indexes,
        &remaining_target_indexes,
        body,
    );

    Ok(())
}

fn modify_column_sqls(
    engine: DbEngine,
    target_table: &str,
    source_engine: DbEngine,
    source: &Column,
    target: &Column,
    warnings: &mut Vec<String>,
) -> Vec<String> {
    match engine {
        DbEngine::MySql => vec![format!(
            "ALTER TABLE {target_table} MODIFY COLUMN {};",
            column_definition(engine, source, source_engine, warnings)
        )],
        DbEngine::Postgres => {
            let mut statements = Vec::new();
            let column = quote(engine, &source.name);
            if source.data_type != target.data_type {
                statements.push(format!(
                    "ALTER TABLE {target_table} ALTER COLUMN {column} TYPE {};",
                    sql_type(engine, &source.data_type)
                ));
            }
            if source.nullable != target.nullable {
                let action = if source.nullable {
                    "DROP NOT NULL"
                } else {
                    "SET NOT NULL"
                };
                statements.push(format!(
                    "ALTER TABLE {target_table} ALTER COLUMN {column} {action};"
                ));
            }
            if normalized_default(source) != normalized_default(target) {
                if source_engine == engine {
                    match &source.default {
                        Some(default) => statements.push(format!(
                            "ALTER TABLE {target_table} ALTER COLUMN {column} SET DEFAULT {};",
                            normalize_sql(default)
                        )),
                        None => statements.push(format!(
                            "ALTER TABLE {target_table} ALTER COLUMN {column} DROP DEFAULT;"
                        )),
                    }
                } else {
                    warnings.push(format!(
                        "Se omitió el cambio de DEFAULT de la columna '{}': proviene de {} y el destino es {}.",
                        source.name,
                        source_engine.name(),
                        engine.name()
                    ));
                }
            }
            statements
        }
        DbEngine::Sqlite => Vec::new(),
    }
}

fn rebuild_sqlite_table(
    schema: &str,
    source_engine: DbEngine,
    source: &Table,
    target: &Table,
    body: &mut Body,
) -> Result<(), DbError> {
    let temp_name = format!("{}__sync_new", source.name);
    body.comment(&format!(
        "-- Reconstrucción de '{}': SQLite no admite MODIFY COLUMN.",
        source.name
    ));
    body.warn(format!(
        "La tabla '{}' se reconstruye para aplicar cambios de tipo, clave primaria o restricciones.",
        source.name
    ));

    let create_sql = create_table_sql(
        DbEngine::Sqlite,
        schema,
        &temp_name,
        source,
        source_engine,
        &mut body.warnings,
    )?;
    body.statement(create_sql);

    let common = sorted_columns(source)
        .into_iter()
        .filter(|column| target.columns.iter().any(|c| c.name == column.name))
        .collect::<Vec<_>>();
    if common.is_empty() {
        body.warn(format!(
            "La tabla '{}' no tiene columnas en común con el destino; no se copiarán datos.",
            source.name
        ));
    } else {
        let columns = common
            .iter()
            .map(|column| quote(DbEngine::Sqlite, &column.name))
            .collect::<Vec<_>>()
            .join(", ");
        body.statement(format!(
            "INSERT INTO {} ({columns}) SELECT {columns} FROM {};",
            qualified(DbEngine::Sqlite, schema, &temp_name),
            qualified(DbEngine::Sqlite, schema, &source.name)
        ));
    }

    body.statement(format!(
        "DROP TABLE {};",
        qualified(DbEngine::Sqlite, schema, &source.name)
    ));
    body.statement(format!(
        "ALTER TABLE {} RENAME TO {};",
        quote(DbEngine::Sqlite, &temp_name),
        quote(DbEngine::Sqlite, &source.name)
    ));

    for index in source.indexes.values() {
        if let Some(sql) = create_index_sql(DbEngine::Sqlite, schema, &source.name, index, body) {
            body.statement(sql);
        }
    }

    Ok(())
}

fn sync_indexes(
    engine: DbEngine,
    schema: &str,
    table: &str,
    source: &BTreeMap<String, Index>,
    target: &BTreeMap<String, Index>,
    body: &mut Body,
) {
    for (name, target_index) in target {
        let unchanged = source
            .get(name)
            .is_some_and(|source_index| source_index == target_index);
        if !unchanged {
            body.statement(drop_index_sql(engine, schema, table, target_index));
        }
    }
    for (name, source_index) in source {
        let unchanged = target
            .get(name)
            .is_some_and(|target_index| target_index == source_index);
        if !unchanged {
            if let Some(sql) = create_index_sql(engine, schema, table, source_index, body) {
                body.statement(sql);
            }
        }
    }
}

fn create_table_sql(
    engine: DbEngine,
    schema: &str,
    name: &str,
    table: &Table,
    source_engine: DbEngine,
    warnings: &mut Vec<String>,
) -> Result<String, DbError> {
    if table.kind == TableKind::View {
        return Err(DbError::SyncGen(format!(
            "no se puede generar un CREATE TABLE para la vista '{}'",
            table.name
        )));
    }

    let mut lines = Vec::new();
    for column in sorted_columns(table) {
        lines.push(format!(
            "    {}",
            column_definition(engine, column, source_engine, warnings)
        ));
    }

    let primary_key = primary_key_columns(table);
    if !primary_key.is_empty() {
        let columns = primary_key
            .iter()
            .map(|column| quote(engine, &column.name))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!("    PRIMARY KEY ({columns})"));
    }

    for constraint in table.constraints.values() {
        lines.push(format!("    {}", constraint_sql(engine, constraint)));
    }

    if lines.is_empty() {
        return Err(DbError::SyncGen(format!(
            "la tabla '{}' no tiene columnas",
            table.name
        )));
    }

    Ok(format!(
        "CREATE TABLE {} (\n{}\n);",
        qualified(engine, schema, name),
        lines.join(",\n")
    ))
}

fn column_definition(
    engine: DbEngine,
    column: &Column,
    source_engine: DbEngine,
    warnings: &mut Vec<String>,
) -> String {
    let mut definition = format!(
        "{} {}",
        quote(engine, &column.name),
        sql_type(engine, &column.data_type)
    );
    if !column.nullable {
        definition.push_str(" NOT NULL");
    }
    if let Some(default) = &column.default {
        if source_engine == engine {
            definition.push_str(" DEFAULT ");
            definition.push_str(&normalize_sql(default));
        } else {
            warnings.push(format!(
                "Se omitió el DEFAULT de la columna '{}': proviene de {} y el destino es {}.",
                column.name,
                source_engine.name(),
                engine.name()
            ));
        }
    }
    definition
}

fn constraint_sql(engine: DbEngine, constraint: &Constraint) -> String {
    let columns = constraint
        .columns
        .iter()
        .map(|column| quote(engine, column))
        .collect::<Vec<_>>()
        .join(", ");
    let mut sql = format!(
        "CONSTRAINT {} FOREIGN KEY ({columns}) REFERENCES {}",
        quote(engine, &constraint.name),
        quote(engine, &constraint.referenced_table)
    );
    if !constraint.referenced_columns.is_empty() {
        let referenced = constraint
            .referenced_columns
            .iter()
            .map(|column| quote(engine, column))
            .collect::<Vec<_>>()
            .join(", ");
        sql.push_str(&format!(" ({referenced})"));
    }
    if let Some(action) = &constraint.on_delete {
        if !action.eq_ignore_ascii_case("NO ACTION") {
            sql.push_str(" ON DELETE ");
            sql.push_str(&normalize_sql(action));
        }
    }
    if let Some(action) = &constraint.on_update {
        if !action.eq_ignore_ascii_case("NO ACTION") {
            sql.push_str(" ON UPDATE ");
            sql.push_str(&normalize_sql(action));
        }
    }
    sql
}

fn create_index_sql(
    engine: DbEngine,
    schema: &str,
    table: &str,
    index: &Index,
    body: &mut Body,
) -> Option<String> {
    if index.partial {
        body.warn(format!(
            "El índice parcial '{}' de '{}' no se puede recrear: falta la expresión WHERE.",
            index.name, table
        ));
        return None;
    }
    if index.columns.is_empty() {
        body.warn(format!(
            "El índice '{}' de '{}' no tiene columnas y se omite.",
            index.name, table
        ));
        return None;
    }
    let unique = if index.unique { "UNIQUE " } else { "" };
    let columns = index
        .columns
        .iter()
        .map(|column| quote(engine, column))
        .collect::<Vec<_>>()
        .join(", ");
    // SQLite no acepta `ON esquema.tabla` en CREATE INDEX: el esquema, si
    // procede, se aplica al nombre del índice y la tabla va sin cualificar.
    let (index_name, table_name) = match engine {
        DbEngine::Sqlite => {
            let index_name = if schema.trim().is_empty() || schema == "main" {
                quote(engine, &index.name)
            } else {
                format!("{}.{}", quote(engine, schema), quote(engine, &index.name))
            };
            (index_name, quote(engine, table))
        }
        DbEngine::Postgres | DbEngine::MySql => {
            (quote(engine, &index.name), qualified(engine, schema, table))
        }
    };
    Some(format!(
        "CREATE {unique}INDEX {index_name} ON {table_name} ({columns});"
    ))
}

fn drop_index_sql(engine: DbEngine, schema: &str, table: &str, index: &Index) -> String {
    match engine {
        DbEngine::MySql => format!(
            "DROP INDEX {} ON {};",
            quote(engine, &index.name),
            qualified(engine, schema, table)
        ),
        DbEngine::Postgres => {
            if schema.trim().is_empty() {
                format!("DROP INDEX IF EXISTS {};", quote(engine, &index.name))
            } else {
                format!(
                    "DROP INDEX IF EXISTS {}.{};",
                    quote(engine, schema),
                    quote(engine, &index.name)
                )
            }
        }
        DbEngine::Sqlite => {
            let name = if schema.trim().is_empty() || schema == "main" {
                quote(engine, &index.name)
            } else {
                format!("{}.{}", quote(engine, schema), quote(engine, &index.name))
            };
            format!("DROP INDEX IF EXISTS {name};")
        }
    }
}

fn sorted_columns(table: &Table) -> Vec<&Column> {
    let mut columns = table.columns.iter().collect::<Vec<_>>();
    columns.sort_by_key(|column| column.ordinal);
    columns
}

fn primary_key_columns(table: &Table) -> Vec<&Column> {
    let mut columns = table
        .columns
        .iter()
        .filter(|column| column.is_primary_key())
        .collect::<Vec<_>>();
    columns.sort_by_key(|column| column.primary_key_position);
    columns
}

fn column_changed(source: &Column, target: &Column) -> bool {
    source.data_type != target.data_type
        || source.nullable != target.nullable
        || normalized_default(source) != normalized_default(target)
}

fn normalized_default(column: &Column) -> Option<String> {
    column.default.as_deref().map(normalize_sql)
}

fn sql_type(engine: DbEngine, data_type: &CanonicalType) -> String {
    match engine {
        DbEngine::Postgres => match data_type {
            CanonicalType::Int8 | CanonicalType::Int16 => "SMALLINT".to_string(),
            CanonicalType::Int32 => "INTEGER".to_string(),
            CanonicalType::Int64 => "BIGINT".to_string(),
            CanonicalType::Decimal {
                precision: Some(precision),
                scale: Some(scale),
            } => format!("NUMERIC({precision},{scale})"),
            CanonicalType::Decimal {
                precision: Some(precision),
                scale: None,
            } => format!("NUMERIC({precision})"),
            CanonicalType::Decimal { .. } => "NUMERIC".to_string(),
            CanonicalType::Float32 => "REAL".to_string(),
            CanonicalType::Float64 => "DOUBLE PRECISION".to_string(),
            CanonicalType::Boolean => "BOOLEAN".to_string(),
            CanonicalType::Varchar(Some(length)) => format!("VARCHAR({length})"),
            CanonicalType::Varchar(None) => "VARCHAR".to_string(),
            CanonicalType::Text => "TEXT".to_string(),
            CanonicalType::Blob => "BYTEA".to_string(),
            CanonicalType::Date => "DATE".to_string(),
            CanonicalType::Time => "TIME".to_string(),
            CanonicalType::TimestampUtc => "TIMESTAMPTZ".to_string(),
            CanonicalType::Json => "JSONB".to_string(),
            CanonicalType::Uuid => "UUID".to_string(),
            CanonicalType::Unknown(raw) => raw.clone(),
        },
        DbEngine::MySql => match data_type {
            CanonicalType::Int8 => "TINYINT".to_string(),
            CanonicalType::Int16 => "SMALLINT".to_string(),
            CanonicalType::Int32 => "INT".to_string(),
            CanonicalType::Int64 => "BIGINT".to_string(),
            CanonicalType::Decimal {
                precision: Some(precision),
                scale: Some(scale),
            } => format!("DECIMAL({precision},{scale})"),
            CanonicalType::Decimal {
                precision: Some(precision),
                scale: None,
            } => format!("DECIMAL({precision})"),
            CanonicalType::Decimal { .. } => "DECIMAL".to_string(),
            CanonicalType::Float32 => "FLOAT".to_string(),
            CanonicalType::Float64 => "DOUBLE".to_string(),
            CanonicalType::Boolean => "BOOLEAN".to_string(),
            CanonicalType::Varchar(Some(length)) => format!("VARCHAR({length})"),
            CanonicalType::Varchar(None) => "VARCHAR(255)".to_string(),
            CanonicalType::Text => "TEXT".to_string(),
            CanonicalType::Blob => "BLOB".to_string(),
            CanonicalType::Date => "DATE".to_string(),
            CanonicalType::Time => "TIME(6)".to_string(),
            CanonicalType::TimestampUtc => "DATETIME(6)".to_string(),
            CanonicalType::Json => "JSON".to_string(),
            CanonicalType::Uuid => "CHAR(36)".to_string(),
            CanonicalType::Unknown(raw) => raw.clone(),
        },
        DbEngine::Sqlite => match data_type {
            CanonicalType::Int8
            | CanonicalType::Int16
            | CanonicalType::Int32
            | CanonicalType::Int64
            | CanonicalType::Boolean => "INTEGER".to_string(),
            CanonicalType::Decimal { .. } => "NUMERIC".to_string(),
            CanonicalType::Float32 | CanonicalType::Float64 => "REAL".to_string(),
            CanonicalType::Varchar(_)
            | CanonicalType::Text
            | CanonicalType::Date
            | CanonicalType::Time
            | CanonicalType::TimestampUtc
            | CanonicalType::Json
            | CanonicalType::Uuid
            | CanonicalType::Unknown(_) => "TEXT".to_string(),
            CanonicalType::Blob => "BLOB".to_string(),
        },
    }
}
