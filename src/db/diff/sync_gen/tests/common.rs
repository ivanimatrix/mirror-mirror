use std::collections::BTreeMap;

use crate::db::diff::data_diff::{
    hash_values, DataDiffOptions, DataDiffPlan, DiffColumn, DiffMode, KeyColumn, StreamRow,
};
use crate::db::model::{
    CanonicalType, CanonicalValue, Column, Constraint, DbEngine, Index, IndexColumn, IndexOrigin,
    SchemaMeta, Table, TableExtras, TableKind,
};

pub(super) fn col(
    name: &str,
    ordinal: u32,
    data_type: CanonicalType,
    nullable: bool,
    primary_key_position: u32,
    default: Option<&str>,
) -> Column {
    Column {
        name: name.to_string(),
        ordinal,
        data_type,
        nullable,
        default: default.map(str::to_string),
        primary_key_position,
    }
}

pub(super) fn table(
    name: &str,
    columns: Vec<Column>,
    indexes: Vec<Index>,
    constraints: Vec<Constraint>,
) -> Table {
    Table {
        name: name.to_string(),
        kind: TableKind::Table,
        columns,
        indexes: indexes
            .into_iter()
            .map(|index| (index.name.clone(), index))
            .collect(),
        constraints: constraints
            .into_iter()
            .map(|constraint| (constraint.name.clone(), constraint))
            .collect(),
        extras: TableExtras::default(),
        definition: None,
    }
}

pub(super) fn schema(engine: DbEngine, schema_name: &str, tables: Vec<Table>) -> SchemaMeta {
    SchemaMeta {
        engine,
        schema: schema_name.to_string(),
        tables: tables
            .into_iter()
            .map(|table| (table.name.clone(), table))
            .collect(),
    }
}

pub(super) fn empty_schema(engine: DbEngine, schema_name: &str) -> SchemaMeta {
    SchemaMeta {
        engine,
        schema: schema_name.to_string(),
        tables: BTreeMap::new(),
    }
}

pub(super) fn users_schema(engine: DbEngine, schema_name: &str) -> SchemaMeta {
    schema(
        engine,
        schema_name,
        vec![table(
            "users",
            vec![
                col("id", 1, CanonicalType::Int64, false, 1, None),
                col(
                    "email",
                    2,
                    CanonicalType::Varchar(Some(255)),
                    false,
                    0,
                    None,
                ),
                col("active", 3, CanonicalType::Boolean, false, 0, Some("true")),
                col("created", 4, CanonicalType::TimestampUtc, true, 0, None),
            ],
            vec![Index {
                name: "ux_users_email".to_string(),
                unique: true,
                columns: vec![IndexColumn::column("email")],
                predicate: None,
                method: None,
                include: Vec::new(),
                origin: IndexOrigin::Index,
            }],
            Vec::new(),
        )],
    )
}

pub(super) fn users_plan() -> DataDiffPlan {
    DataDiffPlan {
        left_schema: "main".to_string(),
        right_schema: "main".to_string(),
        left_table: "users".to_string(),
        right_table: "users".to_string(),
        columns: vec![
            DiffColumn {
                name: "id".to_string(),
                left_type: CanonicalType::Int64,
                right_type: CanonicalType::Int64,
            },
            DiffColumn {
                name: "name".to_string(),
                left_type: CanonicalType::Text,
                right_type: CanonicalType::Text,
            },
            DiffColumn {
                name: "active".to_string(),
                left_type: CanonicalType::Boolean,
                right_type: CanonicalType::Boolean,
            },
            DiffColumn {
                name: "created".to_string(),
                left_type: CanonicalType::TimestampUtc,
                right_type: CanonicalType::TimestampUtc,
            },
        ],
        key: vec![KeyColumn {
            name: "id".to_string(),
            left_type: CanonicalType::Int64,
            right_type: CanonicalType::Int64,
            nullable: false,
        }],
        excluded_left: Vec::new(),
        excluded_right: Vec::new(),
        excluded_blobs: Vec::new(),
        excluded_columns: Vec::new(),
        left_filters: Vec::new(),
        right_filters: Vec::new(),
        mode: DiffMode::Merge,
        options: DataDiffOptions::default(),
    }
}

pub(super) fn row(pk: Vec<CanonicalValue>, values: Vec<CanonicalValue>) -> StreamRow {
    let row_hash = hash_values(&values);
    StreamRow {
        pk: pk.into_boxed_slice(),
        values: values.into_boxed_slice(),
        row_hash,
    }
}

pub(super) fn users_row(id: i128, name: &str, active: bool, created: i64) -> StreamRow {
    row(
        vec![CanonicalValue::Int(id)],
        vec![
            CanonicalValue::Int(id),
            CanonicalValue::Text(name.into()),
            CanonicalValue::Bool(active),
            CanonicalValue::TimestampMicros(created),
        ],
    )
}

pub(super) fn ts() -> i64 {
    use chrono::TimeZone;
    chrono::Utc
        .with_ymd_and_hms(2024, 1, 2, 3, 4, 5)
        .single()
        .expect("fecha de prueba")
        .timestamp_micros()
        + 123_456
}
