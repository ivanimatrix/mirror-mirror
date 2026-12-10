//! Construcción del plan de comparación y selección de la clave de ordenamiento.

use std::collections::BTreeMap;

use crate::db::model::{CanonicalType, Column, Table, TableKind};
use crate::db::DbError;

use super::{
    BlobMode, DataDiffOptions, DataDiffPlan, DiffColumn, DiffMode, FilterCondition, FilterValue,
    KeyColumn, KeylessMode, ResolvedFilter,
};

/// Construye el plan de comparación a partir de los metadatos de ambas tablas.
///
/// Proyecta la intersección de columnas, informa las columnas excluidas y
/// elige la clave de ordenamiento: `PRIMARY KEY`, después la primera clave
/// `UNIQUE` con columnas `NOT NULL` en ambos lados, luego la clave manual y,
/// si no hay ninguna, modo checksum.
pub fn build_plan(
    left_schema: &str,
    left_table: &Table,
    right_schema: &str,
    right_table: &Table,
    options: DataDiffOptions,
) -> Result<DataDiffPlan, DbError> {
    if left_table.kind != TableKind::Table || right_table.kind != TableKind::Table {
        return Err(DbError::DataDiff(
            "el data diff solo compara tablas, no vistas".into(),
        ));
    }

    let options = options.sanitized();
    let left_columns: BTreeMap<&str, &Column> = left_table
        .columns
        .iter()
        .map(|column| (column.name.as_str(), column))
        .collect();
    let right_columns: BTreeMap<&str, &Column> = right_table
        .columns
        .iter()
        .map(|column| (column.name.as_str(), column))
        .collect();

    let mut left_sorted: Vec<&Column> = left_table.columns.iter().collect();
    left_sorted.sort_by_key(|column| column.ordinal);

    let mut columns = Vec::new();
    let mut excluded_left = Vec::new();
    let mut excluded_blobs = Vec::new();
    let mut excluded_columns = Vec::new();
    for left_column in left_sorted {
        match right_columns.get(left_column.name.as_str()) {
            Some(right_column) => {
                let is_blob = matches!(left_column.data_type, CanonicalType::Blob)
                    || matches!(right_column.data_type, CanonicalType::Blob);
                if options.blob_mode == BlobMode::Exclude && is_blob {
                    excluded_blobs.push(left_column.name.clone());
                } else if options
                    .excluded_columns
                    .iter()
                    .any(|name| name == &left_column.name)
                {
                    excluded_columns.push(left_column.name.clone());
                } else {
                    columns.push(DiffColumn {
                        name: left_column.name.clone(),
                        left_type: left_column.data_type.clone(),
                        right_type: right_column.data_type.clone(),
                    });
                }
            }
            None => excluded_left.push(left_column.name.clone()),
        }
    }

    let mut excluded_right = right_table
        .columns
        .iter()
        .filter(|column| !left_columns.contains_key(column.name.as_str()))
        .map(|column| column.name.clone())
        .collect::<Vec<_>>();
    excluded_left.sort();
    excluded_right.sort();
    excluded_blobs.sort();

    if columns.is_empty() {
        return Err(DbError::DataDiff(format!(
            "las tablas '{}' y '{}' no comparten columnas",
            left_table.name, right_table.name
        )));
    }
    if columns.len() > usize::from(u16::MAX) {
        return Err(DbError::DataDiff(
            "la tabla tiene demasiadas columnas para el diff".into(),
        ));
    }

    // Prioridad de la especificación: PRIMARY KEY, después UNIQUE NOT NULL y,
    // por último, la clave elegida manualmente. Si ninguna es utilizable se
    // recurre al modo checksum.
    let key_names = match auto_key(
        left_table,
        right_table,
        &left_columns,
        &right_columns,
        &options.excluded_columns,
    ) {
        Some(candidate) => candidate,
        None => match options.key_columns.clone() {
            Some(key) if !key.is_empty() => {
                if let Some(excluded) = key
                    .iter()
                    .find(|name| options.excluded_columns.contains(name))
                {
                    return Err(DbError::DataDiff(format!(
                        "la clave manual '{excluded}' está excluida de la comparación"
                    )));
                }
                key
            }
            _ => Vec::new(),
        },
    };

    let key = key_names
        .iter()
        .map(|name| {
            let left_column = left_columns.get(name.as_str()).ok_or_else(|| {
                DbError::DataDiff(format!(
                    "la columna de clave '{name}' no existe a la izquierda"
                ))
            })?;
            let right_column = right_columns.get(name.as_str()).ok_or_else(|| {
                DbError::DataDiff(format!(
                    "la columna de clave '{name}' no existe a la derecha"
                ))
            })?;
            validate_key_type(&left_column.data_type, name)?;
            validate_key_type(&right_column.data_type, name)?;
            let left_family = key_family(&left_column.data_type);
            let right_family = key_family(&right_column.data_type);
            if left_family != right_family {
                return Err(DbError::DataDiff(format!(
                    "la columna de clave '{name}' tiene tipos incompatibles entre los dos lados ({} vs {})",
                    left_column.data_type.canonical_name(),
                    right_column.data_type.canonical_name()
                )));
            }
            Ok(KeyColumn {
                name: name.clone(),
                left_type: left_column.data_type.clone(),
                right_type: right_column.data_type.clone(),
                nullable: left_column.nullable || right_column.nullable,
            })
        })
        .collect::<Result<Vec<_>, DbError>>()?;

    let mode = if key.is_empty() {
        match options.keyless_mode {
            KeylessMode::Exact => DiffMode::Exact,
            KeylessMode::Checksum => DiffMode::Checksum,
        }
    } else {
        DiffMode::Merge
    };

    let left_filters = options
        .left_filters
        .iter()
        .map(|filter| resolve_filter(filter, &left_columns, "izquierda"))
        .collect::<Result<Vec<_>, _>>()?;
    let right_filters = options
        .right_filters
        .iter()
        .map(|filter| resolve_filter(filter, &right_columns, "derecha"))
        .collect::<Result<Vec<_>, _>>()?;

    Ok(DataDiffPlan {
        left_schema: left_schema.to_string(),
        right_schema: right_schema.to_string(),
        left_table: left_table.name.clone(),
        right_table: right_table.name.clone(),
        columns,
        key,
        excluded_left,
        excluded_right,
        excluded_blobs,
        excluded_columns,
        left_filters,
        right_filters,
        mode,
        options,
    })
}

fn auto_key(
    left_table: &Table,
    right_table: &Table,
    left_columns: &BTreeMap<&str, &Column>,
    right_columns: &BTreeMap<&str, &Column>,
    excluded_columns: &[String],
) -> Option<Vec<String>> {
    let mut candidates = Vec::new();
    for table in [left_table, right_table] {
        if let Some(primary) = primary_key_columns(table) {
            candidates.push(primary);
        }
        candidates.extend(unique_key_candidates(table));
    }

    candidates.into_iter().find(|candidate| {
        key_candidate_ok(
            candidate,
            left_table,
            right_table,
            left_columns,
            right_columns,
            excluded_columns,
        )
    })
}

/// Comprueba que una candidata sirve para el merge-join en ambos lados:
/// existe en las dos tablas, no admite `NULL`, tiene un tipo comparable y es
/// realmente única a izquierda y derecha (si no, el merge detectaría duplicados
/// como [`DbError::SortOrderViolation`]).
fn key_candidate_ok(
    candidate: &[String],
    left_table: &Table,
    right_table: &Table,
    left_columns: &BTreeMap<&str, &Column>,
    right_columns: &BTreeMap<&str, &Column>,
    excluded_columns: &[String],
) -> bool {
    !candidate.is_empty()
        && !candidate.iter().any(|name| excluded_columns.contains(name))
        && is_unique_on(left_table, candidate)
        && is_unique_on(right_table, candidate)
        && candidate.iter().all(|name| {
            let Some(left) = left_columns.get(name.as_str()) else {
                return false;
            };
            let Some(right) = right_columns.get(name.as_str()) else {
                return false;
            };
            !left.nullable
                && !right.nullable
                && validate_key_type(&left.data_type, name).is_ok()
                && validate_key_type(&right.data_type, name).is_ok()
                && key_family(&left.data_type) == key_family(&right.data_type)
        })
}

fn is_unique_on(table: &Table, candidate: &[String]) -> bool {
    primary_key_columns(table).is_some_and(|primary| same_column_set(&primary, candidate))
        || unique_key_candidates(table)
            .iter()
            .any(|unique| same_column_set(unique, candidate))
}

fn same_column_set(left: &[String], right: &[String]) -> bool {
    left.len() == right.len() && left.iter().all(|name| right.contains(name))
}

fn primary_key_columns(table: &Table) -> Option<Vec<String>> {
    let mut columns = table
        .columns
        .iter()
        .filter(|column| column.is_primary_key())
        .collect::<Vec<_>>();
    if columns.is_empty() {
        return None;
    }
    columns.sort_by_key(|column| column.primary_key_position);
    Some(
        columns
            .into_iter()
            .map(|column| column.name.clone())
            .collect(),
    )
}

fn unique_key_candidates(table: &Table) -> Vec<Vec<String>> {
    let mut candidates = table
        .indexes
        .values()
        .filter(|index| index.unique && !index.is_partial() && !index.columns.is_empty())
        .filter(|index| {
            index.columns.iter().all(|item| {
                let Some(name) = item.column_name() else {
                    // Una expresión no sirve como clave canónica de merge.
                    return false;
                };
                table
                    .columns
                    .iter()
                    .find(|column| column.name == name)
                    .is_some_and(|column| !column.nullable)
            })
        })
        .map(|index| {
            index
                .column_names()
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    candidates.sort();
    candidates.dedup();
    candidates
}

/// Familia de ordenación: dos tipos de la misma familia producen el mismo
/// orden en SQL y en [`CanonicalValue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyFamily {
    Boolean,
    Integer,
    Decimal,
    Text,
    Temporal,
}

fn key_family(data_type: &CanonicalType) -> Option<KeyFamily> {
    match data_type {
        CanonicalType::Boolean => Some(KeyFamily::Boolean),
        CanonicalType::Int8
        | CanonicalType::Int16
        | CanonicalType::Int32
        | CanonicalType::Int64
        | CanonicalType::UnsignedInt8
        | CanonicalType::UnsignedInt16
        | CanonicalType::UnsignedInt32
        | CanonicalType::UnsignedInt64 => Some(KeyFamily::Integer),
        CanonicalType::Decimal { .. } => Some(KeyFamily::Decimal),
        CanonicalType::Varchar(_) | CanonicalType::Text | CanonicalType::Uuid => {
            Some(KeyFamily::Text)
        }
        CanonicalType::Date
        | CanonicalType::Time
        | CanonicalType::Timestamp
        | CanonicalType::TimestampUtc => Some(KeyFamily::Temporal),
        CanonicalType::Float32
        | CanonicalType::Float64
        | CanonicalType::Blob
        | CanonicalType::Json
        | CanonicalType::Unknown(_) => None,
    }
}

fn resolve_filter(
    filter: &FilterCondition,
    columns: &BTreeMap<&str, &Column>,
    side: &str,
) -> Result<ResolvedFilter, DbError> {
    let column = columns
        .get(filter.column.as_str())
        .or_else(|| {
            columns
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(&filter.column))
                .map(|(_, column)| column)
        })
        .ok_or_else(|| {
            DbError::DataDiff(format!(
                "la columna de filtro '{}' no existe en el lado {side}",
                filter.column
            ))
        })?;
    let value = if filter.operator.needs_value() {
        let raw = filter.value.as_deref().unwrap_or("");
        Some(parse_filter_value(&column.data_type, raw, &column.name)?)
    } else {
        None
    };
    Ok(ResolvedFilter {
        column: column.name.clone(),
        operator: filter.operator,
        value,
    })
}

fn parse_filter_value(
    data_type: &CanonicalType,
    raw: &str,
    column: &str,
) -> Result<FilterValue, DbError> {
    let error = |expected: &str| {
        DbError::DataDiff(format!(
            "el valor '{raw}' del filtro de '{column}' no es un {expected} válido"
        ))
    };
    Ok(match data_type {
        CanonicalType::Boolean => match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "si" | "sí" => FilterValue::Bool(true),
            "false" | "0" | "no" => FilterValue::Bool(false),
            _ => return Err(error("booleano")),
        },
        CanonicalType::Int8
        | CanonicalType::Int16
        | CanonicalType::Int32
        | CanonicalType::Int64 => FilterValue::Int(raw.trim().parse().map_err(|_| error("entero"))?),
        CanonicalType::UnsignedInt8
        | CanonicalType::UnsignedInt16
        | CanonicalType::UnsignedInt32
        | CanonicalType::UnsignedInt64 => {
            let value: i64 = raw.trim().parse().map_err(|_| error("entero sin signo"))?;
            if value < 0 {
                return Err(error("entero sin signo"));
            }
            FilterValue::Int(value)
        }
        CanonicalType::Decimal { .. } => {
            FilterValue::Decimal(raw.trim().parse().map_err(|_| error("decimal"))?)
        }
        CanonicalType::Float32 | CanonicalType::Float64 => {
            FilterValue::Float(raw.trim().parse().map_err(|_| error("número"))?)
        }
        CanonicalType::Date => FilterValue::Date(
            chrono::NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d")
                .map_err(|_| error("fecha (AAAA-MM-DD)"))?,
        ),
        CanonicalType::Time => FilterValue::Time(
            chrono::NaiveTime::parse_from_str(raw.trim(), "%H:%M:%S%.f")
                .or_else(|_| chrono::NaiveTime::parse_from_str(raw.trim(), "%H:%M:%S"))
                .map_err(|_| error("hora (HH:MM:SS)"))?,
        ),
        CanonicalType::Timestamp | CanonicalType::TimestampUtc => {
            let parsed = chrono::NaiveDateTime::parse_from_str(raw.trim(), "%Y-%m-%d %H:%M:%S%.f")
                .or_else(|_| chrono::NaiveDateTime::parse_from_str(raw.trim(), "%Y-%m-%d %H:%M:%S"))
                .or_else(|_| {
                    chrono::NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d")
                        .map(|date| date.and_hms_opt(0, 0, 0).unwrap_or_default())
                })
                .map_err(|_| error("fecha y hora"))?;
            FilterValue::DateTime(parsed)
        }
        CanonicalType::Uuid => FilterValue::Uuid(
            sqlx::types::Uuid::parse_str(raw.trim()).map_err(|_| error("UUID"))?,
        ),
        CanonicalType::Json => {
            return Err(DbError::DataDiff(format!(
                "los filtros sobre la columna JSON '{column}' no están soportados; usa una consulta personalizada"
            )))
        }
        CanonicalType::Blob | CanonicalType::Unknown(_) => {
            return Err(DbError::DataDiff(format!(
                "los filtros sobre la columna '{column}' ({}) no están soportados",
                data_type.canonical_name()
            )))
        }
        CanonicalType::Varchar(_) | CanonicalType::Text => FilterValue::Text(raw.to_string()),
    })
}

fn validate_key_type(data_type: &CanonicalType, column: &str) -> Result<(), DbError> {
    if matches!(
        data_type,
        CanonicalType::Float32
            | CanonicalType::Float64
            | CanonicalType::Blob
            | CanonicalType::Json
            | CanonicalType::Unknown(_)
    ) {
        return Err(DbError::DataDiff(format!(
            "la columna de clave '{column}' tiene un tipo no soportado para el merge-join: {}",
            data_type.canonical_name()
        )));
    }
    Ok(())
}
