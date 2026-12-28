//! Generación de sentencias DDL de sincronización.
//!
//! Cubre `CREATE TABLE`, `ALTER TABLE ADD/DROP/MODIFY COLUMN` y
//! `CREATE/DROP INDEX`. SQLite reconstruye la tabla cuando no admite
//! `MODIFY COLUMN`.

use std::collections::{BTreeMap, BTreeSet};

use crate::db::model::{
    normalize_sql, CanonicalType, Column, ColumnMeta, Constraint, DbEngine, Identity, Index,
    SchemaMeta, Table, TableKind,
};
use crate::db::DbError;

use super::{qualified, quote, RiskLevel, ScriptSink};

pub(super) fn write_ddl(
    source: &SchemaMeta,
    target: &SchemaMeta,
    body: &mut dyn ScriptSink,
) -> Result<(), DbError> {
    let engine = target.engine;

    let created_names = source
        .tables
        .values()
        .filter(|table| table.kind == TableKind::Table && !target.tables.contains_key(&table.name))
        .map(|table| table.name.clone())
        .collect::<BTreeSet<_>>();
    let dropped_names = target
        .tables
        .values()
        .filter(|table| table.kind == TableKind::Table && !source.tables.contains_key(&table.name))
        .map(|table| table.name.clone())
        .collect::<BTreeSet<_>>();

    // Vistas: nunca se crean ni eliminan automáticamente.
    for table in target.tables.values() {
        if table.kind == TableKind::View && !source.tables.contains_key(&table.name) {
            body.warn(crate::trf!("La vista '{}' solo existe en el destino; no se elimina automáticamente.", _0 = table.name));
            body.manual(&crate::trf!("Eliminar manualmente la vista '{}' si ya no se necesita.", _0 = table.name));
        }
    }
    for table in source.tables.values() {
        if table.kind == TableKind::View && !target.tables.contains_key(&table.name) {
            body.warn(crate::trf!("La vista '{}' no se crea automáticamente; añádela manualmente.", _0 = table.name));
            body.manual(&crate::trf!("Crear manualmente la vista '{}'.", _0 = table.name));
        }
    }
    for source_table in source.tables.values() {
        if source_table.kind != TableKind::View {
            continue;
        }
        let Some(target_table) = target.tables.get(&source_table.name) else {
            continue;
        };
        if target_table.kind == TableKind::View
            && source_table.definition != target_table.definition
        {
            body.warn(crate::trf!("La vista '{}' difiere entre los lados; actualízala manualmente.", _0 = source_table.name));
            body.manual(&crate::trf!("Actualizar manualmente la vista '{}'.", _0 = source_table.name));
        }
    }

    // 1. Crear tablas nuevas respetando dependencias.
    let (create_order, has_cycle) = create_order(source, &created_names);
    if has_cycle {
        if engine == DbEngine::Sqlite {
            body.warn(
                crate::i18n::tr("Hay un ciclo de claves foráneas entre las tablas nuevas; SQLite las crea en orden determinista.")
                    .to_string(),
            );
        } else {
            body.warn(
                crate::i18n::tr("Hay un ciclo de claves foráneas entre las tablas nuevas; se crean primero sin FK y se añaden después.")
                    .to_string(),
            );
        }
    }
    let defer_constraints = has_cycle && engine != DbEngine::Sqlite;
    for name in &create_order {
        let Some(table) = source.tables.get(name) else {
            continue;
        };
        body.comment(&crate::trf!("-- La tabla '{}' solo existe en el origen y se crea.", _0 = table.name))?;
        body.set_risk(RiskLevel::Safe, &crate::trf!("Crear tabla '{}'", _0 = table.name));
        let create_sql = create_table_sql(
            engine,
            &target.schema,
            &table.name,
            table,
            source.engine,
            !defer_constraints,
            body.warnings_mut(),
        )?;
        body.statement(&create_sql)?;
        body.set_risk(
            RiskLevel::Safe,
            &crate::trf!("Crear índices de la tabla '{}'", _0 = table.name),
        );
        for index in table.indexes.values() {
            if let Some(sql) = create_index_sql(engine, &target.schema, &table.name, index, body) {
                body.statement(&sql)?;
            }
        }
    }
    if defer_constraints {
        for name in &create_order {
            let Some(table) = source.tables.get(name) else {
                continue;
            };
            for constraint in table.constraints.values() {
                body.set_risk(
                    RiskLevel::Safe,
                    &crate::trf!("Añadir clave foránea '{}' a la tabla '{}'", _0 = constraint.name, _1 = table.name),
                );
                let clause = constraint_sql(engine, constraint, body.warnings_mut());
                body.statement(&format!(
                    "ALTER TABLE {} ADD {clause};",
                    qualified(engine, &target.schema, &table.name)
                ))?;
            }
        }
    }

    // 2. Alterar tablas existentes.
    for source_table in source.tables.values() {
        let Some(target_table) = target.tables.get(&source_table.name) else {
            continue;
        };
        if source_table.kind == TableKind::View || target_table.kind == TableKind::View {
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

    // 3. Eliminar tablas sobrantes, primero las dependientes.
    for table in source.tables.values() {
        if table.kind != TableKind::Table || dropped_names.contains(&table.name) {
            continue;
        }
        for constraint in table.constraints.values() {
            if dropped_names.contains(&constraint.referenced_table) {
                body.warn(crate::trf!("La tabla '{}' referencia a '{}', que se eliminará; la clave foránea debe quitarse manualmente antes.", _0 = table.name, _1 = constraint.referenced_table));
                body.manual(&crate::trf!("Eliminar manualmente la clave foránea '{}' de '{}' antes de borrar '{}'.", _0 = constraint.name, _1 = table.name, _2 = constraint.referenced_table));
            }
        }
    }
    let (drop_order, drop_cycle) = drop_order(target, &dropped_names);
    if drop_cycle {
        body.warn(
            crate::i18n::tr("Hay un ciclo de claves foráneas entre las tablas que se eliminan; revisa el orden manualmente.")
                .to_string(),
        );
    }
    for name in drop_order {
        let Some(table) = target.tables.get(&name) else {
            continue;
        };
        body.comment(&crate::trf!("-- La tabla '{}' solo existe en el destino y se elimina.", _0 = table.name))?;
        body.warn(crate::trf!("Se eliminará la tabla '{}' del destino; revisa que no contenga datos necesarios.", _0 = table.name));
        body.set_risk(
            RiskLevel::Destructive,
            &crate::trf!("Eliminar tabla '{}' y todos sus datos", _0 = table.name),
        );
        body.statement(&format!(
            "DROP TABLE IF EXISTS {};",
            qualified(engine, &target.schema, &table.name)
        ))?;
    }

    Ok(())
}

/// Orden de creación: primero las tablas referenciadas.
fn create_order(source: &SchemaMeta, names: &BTreeSet<String>) -> (Vec<String>, bool) {
    fn visit(
        name: &str,
        source: &SchemaMeta,
        names: &BTreeSet<String>,
        state: &mut BTreeMap<String, u8>,
        order: &mut Vec<String>,
        cycle: &mut bool,
    ) {
        match state.get(name).copied().unwrap_or(0) {
            2 => return,
            1 => {
                *cycle = true;
                return;
            }
            _ => {}
        }
        state.insert(name.to_string(), 1);
        if let Some(table) = source.tables.get(name) {
            for constraint in table.constraints.values() {
                let parent = &constraint.referenced_table;
                if parent != name && names.contains(parent) {
                    visit(parent, source, names, state, order, cycle);
                }
            }
        }
        state.insert(name.to_string(), 2);
        order.push(name.to_string());
    }

    let mut state = BTreeMap::new();
    let mut order = Vec::new();
    let mut cycle = false;
    for name in names {
        visit(name, source, names, &mut state, &mut order, &mut cycle);
    }
    (order, cycle)
}

/// Orden de eliminación: primero las tablas que referencian a otras.
fn drop_order(target: &SchemaMeta, names: &BTreeSet<String>) -> (Vec<String>, bool) {
    fn visit(
        name: &str,
        target: &SchemaMeta,
        names: &BTreeSet<String>,
        state: &mut BTreeMap<String, u8>,
        order: &mut Vec<String>,
        cycle: &mut bool,
    ) {
        match state.get(name).copied().unwrap_or(0) {
            2 => return,
            1 => {
                *cycle = true;
                return;
            }
            _ => {}
        }
        state.insert(name.to_string(), 1);
        for other in names {
            if other == name {
                continue;
            }
            let references = target.tables.get(other).is_some_and(|table| {
                table
                    .constraints
                    .values()
                    .any(|constraint| constraint.referenced_table == name)
            });
            if references {
                visit(other, target, names, state, order, cycle);
            }
        }
        state.insert(name.to_string(), 2);
        order.push(name.to_string());
    }

    let mut state = BTreeMap::new();
    let mut order = Vec::new();
    let mut cycle = false;
    for name in names {
        visit(name, target, names, &mut state, &mut order, &mut cycle);
    }
    (order, cycle)
}

fn alter_table_sql(
    engine: DbEngine,
    target_schema: &str,
    source_engine: DbEngine,
    source: &Table,
    target: &Table,
    body: &mut dyn ScriptSink,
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
            (column_changed(source_column, target_column)
                || source.extras.column_meta.get(&source_column.name)
                    != target.extras.column_meta.get(&target_column.name))
            .then_some((source_column, target_column))
        })
        .collect::<Vec<_>>();

    let primary_key_changed = primary_key_columns(source)
        .iter()
        .map(|column| column.name.as_str())
        .ne(primary_key_columns(target)
            .iter()
            .map(|column| column.name.as_str()));
    let constraints_changed = source.constraints != target.constraints;
    let checks_changed = source.extras.checks != target.extras.checks;
    let removed_column_indexed = target.indexes.values().any(|index| {
        index
            .columns
            .iter()
            .filter_map(|column| column.column_name())
            .any(|column| removed_names.contains(column))
    });

    if engine == DbEngine::Sqlite
        && (!modified.is_empty()
            || primary_key_changed
            || constraints_changed
            || checks_changed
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
            .filter_map(|column| column.column_name())
            .any(|column| removed_names.contains(column));
        if uses_removed {
            body.set_risk(
                RiskLevel::PotentiallyDestructive,
                &crate::trf!("Eliminar índice '{}' de '{}'", _0 = index.name, _1 = source.name),
            );
            body.statement(&drop_index_sql(engine, target_schema, &source.name, index))?;
            dropped_indexes.insert(name.clone());
        }
    }

    for column in removed {
        body.set_risk(
            RiskLevel::Destructive,
            &crate::trf!("Eliminar columna '{}' de '{}'", _0 = column.name, _1 = source.name),
        );
        body.statement(&format!(
            "ALTER TABLE {target_table} DROP COLUMN {};",
            quote(engine, &column.name)
        ))?;
    }

    for column in &added {
        if !column.nullable && column.default.is_none() {
            body.warn(crate::trf!("La columna '{}' es NOT NULL y no tiene DEFAULT; añadirla a una tabla con datos puede fallar.", _0 = column.name));
        }
        let meta = source.extras.column_meta.get(&column.name);
        let risk = if column.nullable || column.default.is_some() {
            RiskLevel::Safe
        } else {
            RiskLevel::PotentiallyDestructive
        };
        body.set_risk(
            risk,
            &crate::trf!("Añadir columna '{}' a '{}'", _0 = column.name, _1 = source.name),
        );
        let definition =
            column_definition(engine, column, source_engine, meta, body.warnings_mut());
        body.statement(&format!(
            "ALTER TABLE {target_table} ADD COLUMN {definition};"
        ))?;
    }

    for (source_column, target_column) in &modified {
        let meta = source.extras.column_meta.get(&source_column.name);
        if engine == DbEngine::Postgres
            && meta != target.extras.column_meta.get(&target_column.name)
        {
            body.warn(crate::trf!("La columna '{}' cambió identidad, generación, collation u ON UPDATE; PostgreSQL requiere una migración manual para esos atributos.", _0 = source_column.name));
            body.manual(&crate::trf!("Migrar manualmente identidad/generación/collation de la columna '{}'.", _0 = source_column.name));
        }
        body.set_risk(
            RiskLevel::PotentiallyDestructive,
            &crate::trf!("Modificar columna '{}' de '{}'", _0 = source_column.name, _1 = source.name),
        );
        for statement in modify_column_sqls(
            engine,
            &target_table,
            source_engine,
            source_column,
            target_column,
            meta,
            body.warnings_mut(),
        ) {
            body.statement(&statement)?;
        }
    }

    if primary_key_changed {
        body.warn(crate::trf!("La clave primaria de '{}' cambió; ajústala manualmente en el destino.", _0 = source.name));
        body.manual(&crate::trf!("Cambiar manualmente la clave primaria de '{}'.", _0 = source.name));
    }
    if constraints_changed {
        body.warn(crate::trf!("Las restricciones de clave foránea de '{}' cambiaron; revísalas manualmente.", _0 = source.name));
        body.manual(&crate::trf!("Revisar manualmente las claves foráneas de '{}'.", _0 = source.name));
    }
    if checks_changed {
        body.warn(crate::trf!("Las restricciones CHECK de '{}' cambiaron; ajústalas manualmente en el destino.", _0 = source.name));
        body.manual(&crate::trf!("Actualizar manualmente las restricciones CHECK de '{}'.", _0 = source.name));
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
    )?;

    Ok(())
}

fn modify_column_sqls(
    engine: DbEngine,
    target_table: &str,
    source_engine: DbEngine,
    source: &Column,
    target: &Column,
    meta: Option<&ColumnMeta>,
    warnings: &mut Vec<String>,
) -> Vec<String> {
    match engine {
        DbEngine::MySql => vec![format!(
            "ALTER TABLE {target_table} MODIFY COLUMN {};",
            column_definition(engine, source, source_engine, meta, warnings)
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
                    warnings.push(crate::trf!("Se omitió el cambio de DEFAULT de la columna '{}': proviene de {} y el destino es {}.", _0 = source.name, _1 = source_engine.name(), _2 = engine.name()));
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
    body: &mut dyn ScriptSink,
) -> Result<(), DbError> {
    let temp_name = format!("{}__sync_new", source.name);
    body.set_risk(
        RiskLevel::PotentiallyDestructive,
        &crate::trf!("Reconstruir la tabla '{}' para aplicar cambios de tipo o restricciones", _0 = source.name),
    );
    body.comment(&crate::trf!("-- Reconstrucción de '{}': SQLite no admite MODIFY COLUMN.", _0 = source.name))?;
    body.warn(crate::trf!("La tabla '{}' se reconstruye para aplicar cambios de tipo, clave primaria o restricciones.", _0 = source.name));

    let create_sql = create_table_sql(
        DbEngine::Sqlite,
        schema,
        &temp_name,
        source,
        source_engine,
        true,
        body.warnings_mut(),
    )?;
    body.statement(&create_sql)?;

    let common = sorted_columns(source)
        .into_iter()
        .filter(|column| target.columns.iter().any(|c| c.name == column.name))
        .collect::<Vec<_>>();
    if common.is_empty() {
        body.warn(crate::trf!("La tabla '{}' no tiene columnas en común con el destino; no se copiarán datos.", _0 = source.name));
    } else {
        let columns = common
            .iter()
            .map(|column| quote(DbEngine::Sqlite, &column.name))
            .collect::<Vec<_>>()
            .join(", ");
        body.statement(&format!(
            "INSERT INTO {} ({columns}) SELECT {columns} FROM {};",
            qualified(DbEngine::Sqlite, schema, &temp_name),
            qualified(DbEngine::Sqlite, schema, &source.name)
        ))?;
    }

    body.statement(&format!(
        "DROP TABLE {};",
        qualified(DbEngine::Sqlite, schema, &source.name)
    ))?;
    body.statement(&format!(
        "ALTER TABLE {} RENAME TO {};",
        quote(DbEngine::Sqlite, &temp_name),
        quote(DbEngine::Sqlite, &source.name)
    ))?;

    for index in source.indexes.values() {
        if let Some(sql) = create_index_sql(DbEngine::Sqlite, schema, &source.name, index, body) {
            body.statement(&sql)?;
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
    body: &mut dyn ScriptSink,
) -> Result<(), DbError> {
    for (name, target_index) in target {
        let unchanged = source
            .get(name)
            .is_some_and(|source_index| source_index == target_index);
        if !unchanged {
            body.set_risk(
                RiskLevel::PotentiallyDestructive,
                &crate::trf!("Eliminar índice '{}' de '{}'", _0 = target_index.name, _1 = table),
            );
            body.statement(&drop_index_sql(engine, schema, table, target_index))?;
        }
    }
    for (name, source_index) in source {
        let unchanged = target
            .get(name)
            .is_some_and(|target_index| target_index == source_index);
        if !unchanged {
            body.set_risk(
                RiskLevel::Safe,
                &crate::trf!("Crear índice '{}' en '{}'", _0 = source_index.name, _1 = table),
            );
            if let Some(sql) = create_index_sql(engine, schema, table, source_index, body) {
                body.statement(&sql)?;
            }
        }
    }
    Ok(())
}

fn create_table_sql(
    engine: DbEngine,
    schema: &str,
    name: &str,
    table: &Table,
    source_engine: DbEngine,
    include_foreign_keys: bool,
    warnings: &mut Vec<String>,
) -> Result<String, DbError> {
    if table.kind == TableKind::View {
        return Err(DbError::SyncGen(crate::trf!("no se puede generar un CREATE TABLE para la vista '{}'", _0 = table.name)));
    }

    let mut lines = Vec::new();
    for column in sorted_columns(table) {
        let meta = table.extras.column_meta.get(&column.name);
        lines.push(format!(
            "    {}",
            column_definition(engine, column, source_engine, meta, warnings)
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

    for check in table.extras.checks.values() {
        let mut line = format!(
            "    CONSTRAINT {} CHECK ({})",
            quote(engine, &check.name),
            normalize_sql(&check.expression)
        );
        if !check.enforced {
            if engine == DbEngine::Postgres {
                line.push_str(" NOT ENFORCED");
            } else {
                warnings.push(crate::trf!("{} no admite CHECK NOT ENFORCED; la restricción '{}' se creará aplicada.", _0 = engine.name(), _1 = check.name));
            }
        }
        lines.push(line);
    }
    if include_foreign_keys {
        for constraint in table.constraints.values() {
            lines.push(format!(
                "    {}",
                constraint_sql(engine, constraint, warnings)
            ));
        }
    }

    if lines.is_empty() {
        return Err(DbError::SyncGen(crate::trf!("la tabla '{}' no tiene columnas", _0 = table.name)));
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
    meta: Option<&ColumnMeta>,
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

    match (engine, &column.data_type) {
        (
            DbEngine::Postgres,
            CanonicalType::UnsignedInt8
            | CanonicalType::UnsignedInt16
            | CanonicalType::UnsignedInt32
            | CanonicalType::UnsignedInt64,
        ) => warnings.push(crate::trf!("La columna '{}' es entera sin signo; PostgreSQL no la soporta y se usará un tipo más amplio con signo.", _0 = column.name)),
        (DbEngine::Sqlite, CanonicalType::UnsignedInt64) => warnings.push(crate::trf!("El entero sin signo de 64 bits de '{}' supera el rango de SQLite (i64); revisa los valores límite.", _0 = column.name)),
        _ => {}
    }

    let generated = meta.and_then(|meta| meta.generated.as_ref());
    if let Some(generated) = generated {
        let mut stored = generated.stored;
        if engine == DbEngine::Postgres && !stored {
            warnings.push(crate::trf!("PostgreSQL no admite columnas generadas VIRTUAL; '{}' se creará STORED.", _0 = column.name));
            stored = true;
        }
        definition.push_str(&format!(
            " GENERATED ALWAYS AS ({}){}",
            normalize_sql(&generated.expression),
            if stored { " STORED" } else { " VIRTUAL" }
        ));
    } else if let Some(default) = &column.default {
        if source_engine == engine {
            definition.push_str(" DEFAULT ");
            definition.push_str(&normalize_sql(default));
        } else {
            warnings.push(crate::trf!("Se omitió el DEFAULT de la columna '{}': proviene de {} y el destino es {}.", _0 = column.name, _1 = source_engine.name(), _2 = engine.name()));
        }
    }

    if let Some(meta) = meta {
        if let Some(collation) = &meta.collation {
            if source_engine == engine {
                definition.push_str(&format!(" COLLATE {}", normalize_sql(collation)));
            } else {
                warnings.push(crate::trf!("Se omitió la collation '{}' de '{}': no es portable de {} a {}.", _0 = collation, _1 = column.name, _2 = source_engine.name(), _3 = engine.name()));
            }
        }
        match (&meta.identity, meta.auto_increment) {
            (Some(identity), _) => match engine {
                DbEngine::Postgres => definition.push_str(match identity {
                    Identity::Always => " GENERATED ALWAYS AS IDENTITY",
                    Identity::ByDefault => " GENERATED BY DEFAULT AS IDENTITY",
                }),
                DbEngine::MySql => definition.push_str(" AUTO_INCREMENT"),
                DbEngine::Sqlite => warnings.push(crate::trf!("SQLite no admite identidad en la columna '{}'; se omitió.", _0 = column.name)),
            },
            (None, true) => match engine {
                DbEngine::MySql => definition.push_str(" AUTO_INCREMENT"),
                DbEngine::Postgres => {
                    definition.push_str(" GENERATED BY DEFAULT AS IDENTITY");
                    warnings.push(crate::trf!("El autoincremento de '{}' se traduce a IDENTITY (BY DEFAULT) en PostgreSQL.", _0 = column.name));
                }
                DbEngine::Sqlite => warnings.push(crate::trf!("SQLite solo admite AUTOINCREMENT en una PRIMARY KEY entera; el autoincremento de '{}' se omitió.", _0 = column.name)),
            },
            (None, false) => {}
        }
        if let Some(on_update) = &meta.on_update {
            if engine == DbEngine::MySql && source_engine == DbEngine::MySql {
                definition.push_str(&format!(" ON UPDATE {}", normalize_sql(on_update)));
            } else {
                warnings.push(crate::trf!("Se omitió ON UPDATE de '{}': no es portable a {}.", _0 = column.name, _1 = engine.name()));
            }
        }
    }
    definition
}

fn constraint_sql(engine: DbEngine, constraint: &Constraint, warnings: &mut Vec<String>) -> String {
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
    if let Some(match_type) = &constraint.match_type {
        if !match_type.eq_ignore_ascii_case("SIMPLE") {
            if engine == DbEngine::Postgres {
                sql.push_str(" MATCH ");
                sql.push_str(&normalize_sql(match_type));
            } else {
                warnings.push(crate::trf!("{} no aplica MATCH {}; la restricción '{}' se creará con el comportamiento por defecto.", _0 = engine.name(), _1 = match_type, _2 = constraint.name));
            }
        }
    }
    if constraint.deferrable {
        if engine == DbEngine::Postgres {
            sql.push_str(" DEFERRABLE");
            if constraint.initially_deferred {
                sql.push_str(" INITIALLY DEFERRED");
            }
        } else {
            warnings.push(crate::trf!("{} no admite restricciones diferibles; '{}' se creará inmediata.", _0 = engine.name(), _1 = constraint.name));
        }
    }
    sql
}

fn create_index_sql(
    engine: DbEngine,
    schema: &str,
    table: &str,
    index: &Index,
    body: &mut dyn ScriptSink,
) -> Option<String> {
    if index.columns.is_empty() {
        body.warn(crate::trf!("El índice '{}' de '{}' no tiene columnas y se omite.", _0 = index.name, _1 = table));
        return None;
    }
    let mut elements = Vec::with_capacity(index.columns.len());
    for column in &index.columns {
        let mut element = match (&column.name, &column.expression) {
            (Some(name), _) => quote(engine, name),
            (None, Some(expression)) => format!("({})", normalize_sql(expression)),
            (None, None) => {
                body.warn(crate::trf!("El índice '{}' de '{}' contiene un elemento desconocido y se omite.", _0 = index.name, _1 = table));
                return None;
            }
        };
        if let Some(length) = column.prefix_length {
            if engine == DbEngine::MySql {
                element.push_str(&format!("({length})"));
            } else {
                body.warn(crate::trf!("El prefijo de longitud {length} del índice '{}' no se puede reproducir en {}.", length = length, _0 = index.name, _1 = engine.name()));
            }
        }
        if column.descending {
            element.push_str(" DESC");
        }
        if let Some(nulls_first) = column.nulls_first {
            let is_default = nulls_first == column.descending;
            match engine {
                DbEngine::Postgres | DbEngine::Sqlite => {
                    if !is_default {
                        element.push_str(if nulls_first {
                            " NULLS FIRST"
                        } else {
                            " NULLS LAST"
                        });
                    }
                }
                DbEngine::MySql => body.warn(crate::trf!("MySQL no admite NULLS FIRST/LAST explícito en el índice '{}'; se ignora el orden de NULL.", _0 = index.name)),
            }
        }
        elements.push(element);
    }

    let mut method = index.method.clone();
    if let Some(value) = &method {
        let compatible = match engine {
            DbEngine::Postgres => true,
            DbEngine::MySql => {
                value.eq_ignore_ascii_case("btree")
                    || value.eq_ignore_ascii_case("hash")
                    || value.eq_ignore_ascii_case("fulltext")
                    || value.eq_ignore_ascii_case("spatial")
            }
            DbEngine::Sqlite => value.eq_ignore_ascii_case("btree"),
        };
        if !compatible {
            body.warn(crate::trf!("El método de índice '{}' de '{}' no es compatible con {}; se omite el método.", _0 = value, _1 = index.name, _2 = engine.name()));
            method = None;
        }
    }

    let predicate = match (&index.predicate, engine) {
        (Some(predicate), DbEngine::Postgres | DbEngine::Sqlite) => Some(normalize_sql(predicate)),
        (Some(_), DbEngine::MySql) => {
            body.warn(crate::trf!("MySQL no admite índices parciales; el índice '{}' se crea completo.", _0 = index.name));
            None
        }
        (None, _) => None,
    };

    let include = if index.include.is_empty() {
        Vec::new()
    } else if engine == DbEngine::Postgres {
        index.include.clone()
    } else {
        body.warn(crate::trf!("{} no admite INCLUDE en índices; se omite la lista del índice '{}'.", _0 = engine.name(), _1 = index.name));
        Vec::new()
    };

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
    let unique = if index.unique { "UNIQUE " } else { "" };
    let columns = elements.join(", ");
    let mut sql = format!("CREATE {unique}INDEX {index_name} ON {table_name}");
    match engine {
        DbEngine::Postgres => {
            if let Some(method) = &method {
                if !method.eq_ignore_ascii_case("btree") {
                    sql.push_str(&format!(" USING {}", normalize_sql(method)));
                }
            }
        }
        DbEngine::MySql | DbEngine::Sqlite => {}
    }
    sql.push_str(&format!(" ({columns})"));
    if !include.is_empty() {
        let include = include
            .iter()
            .map(|column| quote(engine, column))
            .collect::<Vec<_>>()
            .join(", ");
        sql.push_str(&format!(" INCLUDE ({include})"));
    }
    if let Some(predicate) = predicate {
        sql.push_str(&format!(" WHERE {predicate}"));
    }
    if engine == DbEngine::MySql {
        if let Some(method) = &method {
            if !method.eq_ignore_ascii_case("btree") {
                sql.push_str(&format!(" USING {}", normalize_sql(method)));
            }
        }
    }
    sql.push(';');
    Some(sql)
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
            // PostgreSQL no tiene enteros sin signo: se usa el siguiente
            // tamaño que garantiza capacidad y se advierte en la columna.
            CanonicalType::UnsignedInt8 => "SMALLINT".to_string(),
            CanonicalType::UnsignedInt16 => "INTEGER".to_string(),
            CanonicalType::UnsignedInt32 => "BIGINT".to_string(),
            CanonicalType::UnsignedInt64 => "NUMERIC(20)".to_string(),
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
            CanonicalType::Timestamp => "TIMESTAMP".to_string(),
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
            CanonicalType::UnsignedInt8 => "TINYINT UNSIGNED".to_string(),
            CanonicalType::UnsignedInt16 => "SMALLINT UNSIGNED".to_string(),
            CanonicalType::UnsignedInt32 => "INT UNSIGNED".to_string(),
            CanonicalType::UnsignedInt64 => "BIGINT UNSIGNED".to_string(),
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
            CanonicalType::Timestamp => "DATETIME(6)".to_string(),
            CanonicalType::TimestampUtc => "TIMESTAMP(6)".to_string(),
            CanonicalType::Json => "JSON".to_string(),
            CanonicalType::Uuid => "CHAR(36)".to_string(),
            CanonicalType::Unknown(raw) => raw.clone(),
        },
        DbEngine::Sqlite => match data_type {
            CanonicalType::Int8
            | CanonicalType::Int16
            | CanonicalType::Int32
            | CanonicalType::Int64
            | CanonicalType::UnsignedInt8
            | CanonicalType::UnsignedInt16
            | CanonicalType::UnsignedInt32
            | CanonicalType::UnsignedInt64
            | CanonicalType::Boolean => "INTEGER".to_string(),
            CanonicalType::Decimal { .. } => "NUMERIC".to_string(),
            CanonicalType::Float32 | CanonicalType::Float64 => "REAL".to_string(),
            CanonicalType::Varchar(_)
            | CanonicalType::Text
            | CanonicalType::Date
            | CanonicalType::Time
            | CanonicalType::Timestamp
            | CanonicalType::TimestampUtc
            | CanonicalType::Json
            | CanonicalType::Uuid
            | CanonicalType::Unknown(_) => "TEXT".to_string(),
            CanonicalType::Blob => "BLOB".to_string(),
        },
    }
}
