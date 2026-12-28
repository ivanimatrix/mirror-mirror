//! Decodificación de filas SQLx a valores canónicos.
//!
//! Los BLOB que superan el umbral se reducen a `LargeBlob { byte_len, hash }`
//! en cuanto se decodifican; el búfer completo no se conserva en la fila.

use bigdecimal::BigDecimal;
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Timelike, Utc};
use sqlx::mysql::MySqlRow;
use sqlx::postgres::PgRow;
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, TypeInfo, ValueRef};

use crate::db::model::{normalize_f64, CanonicalType, CanonicalValue};
use crate::db::DbError;

use super::{BlobMode, DataDiffOptions};

fn canonical_text(value: String) -> CanonicalValue {
    CanonicalValue::Text(value.into_boxed_str())
}

fn canonical_blob(value: Vec<u8>, options: &DataDiffOptions) -> CanonicalValue {
    let byte_len = value.len() as u64;
    let summarize = byte_len > options.blob_threshold as u64;
    match options.blob_mode {
        // El contenido completo se conserva; el usuario aceptó el coste.
        BlobMode::Full | BlobMode::Exclude => CanonicalValue::Bytes(value.into_boxed_slice()),
        BlobMode::Size if summarize => {
            // No se calcula ningún hash: dos BLOB del mismo tamaño se
            // consideran iguales. La variante propia hace visible en la grilla
            // y en el script que el contenido no se comparó.
            CanonicalValue::LargeBlobSize { byte_len }
        }
        BlobMode::Hash if summarize => {
            // Auditoría 2.4: SQLx ya materializa el blob para poder decodificarlo,
            // pero la fila canónica solo conserva longitud y digest (40 bytes); el
            // Vec se libera al terminar. Se usa la API incremental de BLAKE3 para
            // no crear una copia adicional del búfer.
            let mut hasher = blake3::Hasher::new();
            hasher.update(&value);
            let hash = *hasher.finalize().as_bytes();
            CanonicalValue::LargeBlob { byte_len, hash }
        }
        _ => CanonicalValue::Bytes(value.into_boxed_slice()),
    }
}

fn canonical_decimal(value: BigDecimal) -> CanonicalValue {
    CanonicalValue::Decimal(value.normalized())
}

fn canonical_float(value: f64) -> CanonicalValue {
    CanonicalValue::FloatBits(normalize_f64(value))
}

fn canonical_date(value: NaiveDate) -> CanonicalValue {
    CanonicalValue::TimestampMicros(value.and_time(NaiveTime::MIN).and_utc().timestamp_micros())
}

fn canonical_time(value: NaiveTime) -> CanonicalValue {
    let micros = i64::from(value.num_seconds_from_midnight()) * 1_000_000
        + i64::from(value.nanosecond() / 1_000);
    CanonicalValue::TimestampMicros(micros)
}

fn canonical_datetime(value: NaiveDateTime) -> CanonicalValue {
    CanonicalValue::TimestampMicros(value.and_utc().timestamp_micros())
}

fn canonical_json(value: serde_json::Value) -> CanonicalValue {
    CanonicalValue::Text(sort_json(&value).to_string().into_boxed_str())
}

fn sort_json(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut keys = map.keys().collect::<Vec<_>>();
            keys.sort();
            let mut sorted = serde_json::Map::new();
            for key in keys {
                if let Some(value) = map.get(key.as_str()) {
                    sorted.insert(key.clone(), sort_json(value));
                }
            }
            serde_json::Value::Object(sorted)
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(sort_json).collect())
        }
        other => other.clone(),
    }
}

fn decimal_from_f64(value: f64) -> Result<BigDecimal, DbError> {
    value.to_string().parse::<BigDecimal>().map_err(|error| {
        DbError::DataDiff(crate::trf!("no se pudo convertir {value} a decimal: {error}", value = value, error = error))
    })
}

pub(super) fn decode_postgres_row(
    row: &PgRow,
    types: &[CanonicalType],
    options: &DataDiffOptions,
) -> Result<Vec<CanonicalValue>, DbError> {
    let mut values = Vec::with_capacity(types.len());
    for (index, hint) in types.iter().enumerate() {
        values.push(decode_postgres_value(row, index, hint, options)?);
    }
    Ok(values)
}

fn decode_postgres_value(
    row: &PgRow,
    index: usize,
    hint: &CanonicalType,
    options: &DataDiffOptions,
) -> Result<CanonicalValue, DbError> {
    let (is_null, name) = {
        let raw = row.try_get_raw(index)?;
        (raw.is_null(), raw.type_info().name().to_ascii_uppercase())
    };
    if is_null {
        return Ok(CanonicalValue::Null);
    }

    match name.as_str() {
        "BOOL" => Ok(CanonicalValue::Bool(row.try_get(index)?)),
        "INT2" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<i16, _>(index)?,
        ))),
        "INT4" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<i32, _>(index)?,
        ))),
        "INT8" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<i64, _>(index)?,
        ))),
        "FLOAT4" => Ok(canonical_float(f64::from(row.try_get::<f32, _>(index)?))),
        "FLOAT8" => Ok(canonical_float(row.try_get::<f64, _>(index)?)),
        "NUMERIC" => Ok(canonical_decimal(row.try_get::<BigDecimal, _>(index)?)),
        "TEXT" | "VARCHAR" | "BPCHAR" | "NAME" | "CITEXT" => {
            Ok(canonical_text(row.try_get::<String, _>(index)?))
        }
        "BYTEA" => Ok(canonical_blob(row.try_get::<Vec<u8>, _>(index)?, options)),
        "DATE" => Ok(canonical_date(row.try_get::<NaiveDate, _>(index)?)),
        "TIME" => Ok(canonical_time(row.try_get::<NaiveTime, _>(index)?)),
        "TIMESTAMP" => Ok(canonical_datetime(row.try_get::<NaiveDateTime, _>(index)?)),
        "TIMESTAMPTZ" => Ok(CanonicalValue::TimestampMicros(
            row.try_get::<DateTime<Utc>, _>(index)?.timestamp_micros(),
        )),
        "UUID" => Ok(CanonicalValue::Text(
            row.try_get::<sqlx::types::Uuid, _>(index)?
                .to_string()
                .into_boxed_str(),
        )),
        "JSON" | "JSONB" => Ok(canonical_json(row.try_get::<serde_json::Value, _>(index)?)),
        _ => decode_postgres_fallback(row, index, hint, options),
    }
}

fn decode_postgres_fallback(
    row: &PgRow,
    index: usize,
    hint: &CanonicalType,
    options: &DataDiffOptions,
) -> Result<CanonicalValue, DbError> {
    if let Ok(Some(value)) = row.try_get::<Option<String>, _>(index) {
        return Ok(canonical_text(value));
    }
    if let Ok(Some(value)) = row.try_get::<Option<Vec<u8>>, _>(index) {
        return Ok(canonical_blob(value, options));
    }
    if let Ok(Some(value)) = row.try_get::<Option<i64>, _>(index) {
        return Ok(CanonicalValue::Int(i128::from(value)));
    }
    if let Ok(Some(value)) = row.try_get::<Option<f64>, _>(index) {
        return Ok(canonical_float(value));
    }
    if let Ok(Some(value)) = row.try_get::<Option<bool>, _>(index) {
        return Ok(CanonicalValue::Bool(value));
    }
    match hint {
        CanonicalType::Json => {
            if let Ok(Some(value)) = row.try_get::<Option<serde_json::Value>, _>(index) {
                return Ok(canonical_json(value));
            }
        }
        CanonicalType::Uuid => {
            if let Ok(Some(value)) = row.try_get::<Option<sqlx::types::Uuid>, _>(index) {
                return Ok(CanonicalValue::Text(value.to_string().into_boxed_str()));
            }
        }
        CanonicalType::Decimal { .. } => {
            if let Ok(Some(value)) = row.try_get::<Option<BigDecimal>, _>(index) {
                return Ok(canonical_decimal(value));
            }
        }
        CanonicalType::Date => {
            if let Ok(Some(value)) = row.try_get::<Option<NaiveDate>, _>(index) {
                return Ok(canonical_date(value));
            }
        }
        CanonicalType::Time => {
            if let Ok(Some(value)) = row.try_get::<Option<NaiveTime>, _>(index) {
                return Ok(canonical_time(value));
            }
        }
        CanonicalType::Timestamp | CanonicalType::TimestampUtc => {
            if let Ok(Some(value)) = row.try_get::<Option<NaiveDateTime>, _>(index) {
                return Ok(canonical_datetime(value));
            }
            if let Ok(Some(value)) = row.try_get::<Option<DateTime<Utc>>, _>(index) {
                return Ok(CanonicalValue::TimestampMicros(value.timestamp_micros()));
            }
        }
        _ => {}
    }
    Err(DbError::DataDiff(crate::trf!("no se pudo decodificar el valor de la columna índice {index} (tipo PostgreSQL no soportado)", index = index)))
}

pub(super) fn decode_mysql_row(
    row: &MySqlRow,
    types: &[CanonicalType],
    options: &DataDiffOptions,
) -> Result<Vec<CanonicalValue>, DbError> {
    let mut values = Vec::with_capacity(types.len());
    for (index, hint) in types.iter().enumerate() {
        values.push(decode_mysql_value(row, index, hint, options)?);
    }
    Ok(values)
}

fn decode_mysql_value(
    row: &MySqlRow,
    index: usize,
    hint: &CanonicalType,
    options: &DataDiffOptions,
) -> Result<CanonicalValue, DbError> {
    let (is_null, name) = {
        let raw = row.try_get_raw(index)?;
        (raw.is_null(), raw.type_info().name().to_ascii_uppercase())
    };
    if is_null {
        return Ok(CanonicalValue::Null);
    }

    match name.as_str() {
        "BOOLEAN" => Ok(CanonicalValue::Bool(row.try_get(index)?)),
        "TINYINT" => {
            let value: i8 = row.try_get(index)?;
            if matches!(hint, CanonicalType::Boolean) {
                Ok(CanonicalValue::Bool(value != 0))
            } else {
                Ok(CanonicalValue::Int(i128::from(value)))
            }
        }
        "TINYINT UNSIGNED" => {
            let value: u8 = row.try_get(index)?;
            if matches!(hint, CanonicalType::Boolean) {
                Ok(CanonicalValue::Bool(value != 0))
            } else {
                Ok(CanonicalValue::Int(i128::from(value)))
            }
        }
        "SMALLINT" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<i16, _>(index)?,
        ))),
        "SMALLINT UNSIGNED" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<u16, _>(index)?,
        ))),
        "MEDIUMINT" | "INT" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<i32, _>(index)?,
        ))),
        "MEDIUMINT UNSIGNED" | "INT UNSIGNED" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<u32, _>(index)?,
        ))),
        "BIGINT" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<i64, _>(index)?,
        ))),
        "BIGINT UNSIGNED" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<u64, _>(index)?,
        ))),
        "YEAR" => Ok(CanonicalValue::Int(i128::from(
            row.try_get::<u16, _>(index)?,
        ))),
        "FLOAT" => Ok(canonical_float(f64::from(row.try_get::<f32, _>(index)?))),
        "DOUBLE" => Ok(canonical_float(row.try_get::<f64, _>(index)?)),
        "DECIMAL" => Ok(canonical_decimal(row.try_get::<BigDecimal, _>(index)?)),
        "VARCHAR" | "CHAR" | "TEXT" | "TINYTEXT" | "MEDIUMTEXT" | "LONGTEXT" | "ENUM" | "SET" => {
            Ok(canonical_text(row.try_get::<String, _>(index)?))
        }
        "BINARY" | "VARBINARY" | "TINYBLOB" | "BLOB" | "MEDIUMBLOB" | "LONGBLOB" => {
            Ok(canonical_blob(row.try_get::<Vec<u8>, _>(index)?, options))
        }
        "DATE" => Ok(canonical_date(row.try_get::<NaiveDate, _>(index)?)),
        "TIME" => decode_mysql_time(row, index),
        "DATETIME" | "TIMESTAMP" => Ok(CanonicalValue::TimestampMicros(
            row.try_get::<DateTime<Utc>, _>(index)?.timestamp_micros(),
        )),
        "JSON" => Ok(canonical_json(row.try_get::<serde_json::Value, _>(index)?)),
        "BIT" => {
            if matches!(hint, CanonicalType::Boolean) {
                Ok(CanonicalValue::Bool(row.try_get::<bool, _>(index)?))
            } else {
                decode_mysql_fallback(row, index, hint, options)
            }
        }
        _ => decode_mysql_fallback(row, index, hint, options),
    }
}

/// Decodifica `TIME` de MySQL con el rango completo (`-838:59:59` a
/// `838:59:59`), que `chrono::NaiveTime` no puede representar.
fn decode_mysql_time(row: &MySqlRow, index: usize) -> Result<CanonicalValue, DbError> {
    let time = row.try_get::<sqlx::mysql::types::MySqlTime, _>(index)?;
    let micros = (i64::from(time.hours()) * 3_600
        + i64::from(time.minutes()) * 60
        + i64::from(time.seconds()))
        * 1_000_000
        + i64::from(time.microseconds());
    let micros = if time.is_negative() { -micros } else { micros };
    Ok(CanonicalValue::TimestampMicros(micros))
}

fn decode_mysql_fallback(
    row: &MySqlRow,
    index: usize,
    hint: &CanonicalType,
    options: &DataDiffOptions,
) -> Result<CanonicalValue, DbError> {
    if let Ok(Some(value)) = row.try_get::<Option<String>, _>(index) {
        return Ok(canonical_text(value));
    }
    if let Ok(Some(value)) = row.try_get::<Option<Vec<u8>>, _>(index) {
        return Ok(canonical_blob(value, options));
    }
    if let Ok(Some(value)) = row.try_get::<Option<i64>, _>(index) {
        return Ok(CanonicalValue::Int(i128::from(value)));
    }
    if let Ok(Some(value)) = row.try_get::<Option<u64>, _>(index) {
        return Ok(CanonicalValue::Int(i128::from(value)));
    }
    if let Ok(Some(value)) = row.try_get::<Option<f64>, _>(index) {
        return Ok(canonical_float(value));
    }
    if let Ok(Some(value)) = row.try_get::<Option<bool>, _>(index) {
        return Ok(CanonicalValue::Bool(value));
    }
    match hint {
        CanonicalType::Json => {
            if let Ok(Some(value)) = row.try_get::<Option<serde_json::Value>, _>(index) {
                return Ok(canonical_json(value));
            }
        }
        CanonicalType::Uuid => {
            if let Ok(Some(value)) = row.try_get::<Option<sqlx::types::Uuid>, _>(index) {
                return Ok(CanonicalValue::Text(value.to_string().into_boxed_str()));
            }
        }
        CanonicalType::Decimal { .. } => {
            if let Ok(Some(value)) = row.try_get::<Option<BigDecimal>, _>(index) {
                return Ok(canonical_decimal(value));
            }
        }
        CanonicalType::Date => {
            if let Ok(Some(value)) = row.try_get::<Option<NaiveDate>, _>(index) {
                return Ok(canonical_date(value));
            }
        }
        CanonicalType::Time => {
            if let Ok(Some(value)) = row.try_get::<Option<NaiveTime>, _>(index) {
                return Ok(canonical_time(value));
            }
        }
        CanonicalType::Timestamp | CanonicalType::TimestampUtc => {
            if let Ok(Some(value)) = row.try_get::<Option<DateTime<Utc>>, _>(index) {
                return Ok(CanonicalValue::TimestampMicros(value.timestamp_micros()));
            }
        }
        _ => {}
    }
    Err(DbError::DataDiff(crate::trf!("no se pudo decodificar el valor de la columna índice {index} (tipo MySQL no soportado)", index = index)))
}

pub(super) fn decode_sqlite_row(
    row: &SqliteRow,
    types: &[CanonicalType],
    options: &DataDiffOptions,
) -> Result<Vec<CanonicalValue>, DbError> {
    let mut values = Vec::with_capacity(types.len());
    for (index, hint) in types.iter().enumerate() {
        values.push(decode_sqlite_value(row, index, hint, options)?);
    }
    Ok(values)
}

fn decode_sqlite_value(
    row: &SqliteRow,
    index: usize,
    hint: &CanonicalType,
    options: &DataDiffOptions,
) -> Result<CanonicalValue, DbError> {
    let (is_null, name) = {
        let raw = row.try_get_raw(index)?;
        (raw.is_null(), raw.type_info().name().to_ascii_uppercase())
    };
    if is_null {
        return Ok(CanonicalValue::Null);
    }

    match name.as_str() {
        "NULL" => Ok(CanonicalValue::Null),
        "INTEGER" => decode_sqlite_integer(row, index, hint),
        "REAL" => decode_sqlite_float(row, index, hint),
        "TEXT" => decode_sqlite_text(row, index, hint),
        "BLOB" => Ok(canonical_blob(row.try_get::<Vec<u8>, _>(index)?, options)),
        _ => decode_sqlite_fallback(row, index, hint, options),
    }
}

fn decode_sqlite_integer(
    row: &SqliteRow,
    index: usize,
    hint: &CanonicalType,
) -> Result<CanonicalValue, DbError> {
    let value: i64 = row.try_get(index)?;
    match hint {
        CanonicalType::Boolean => Ok(CanonicalValue::Bool(value != 0)),
        CanonicalType::Decimal { .. } => Ok(canonical_decimal(BigDecimal::from(value))),
        _ => Ok(CanonicalValue::Int(i128::from(value))),
    }
}

fn decode_sqlite_float(
    row: &SqliteRow,
    index: usize,
    hint: &CanonicalType,
) -> Result<CanonicalValue, DbError> {
    let value: f64 = row.try_get(index)?;
    match hint {
        CanonicalType::Boolean => Ok(CanonicalValue::Bool(value != 0.0)),
        CanonicalType::Decimal { .. } => Ok(canonical_decimal(decimal_from_f64(value)?)),
        CanonicalType::Float32 => Ok(canonical_float(f64::from(value as f32))),
        _ => Ok(canonical_float(value)),
    }
}

fn decode_sqlite_text(
    row: &SqliteRow,
    index: usize,
    hint: &CanonicalType,
) -> Result<CanonicalValue, DbError> {
    let text: String = row.try_get(index)?;
    match hint {
        CanonicalType::Json => {
            let value = serde_json::from_str(&text).map_err(|error| {
                DbError::DataDiff(crate::trf!("JSON inválido en la columna índice {index}: {error}", index = index, error = error))
            })?;
            Ok(canonical_json(value))
        }
        CanonicalType::Uuid => {
            let value = sqlx::types::Uuid::parse_str(&text).map_err(|error| {
                DbError::DataDiff(crate::trf!("UUID inválido en la columna índice {index}: {error}", index = index, error = error))
            })?;
            Ok(CanonicalValue::Text(value.to_string().into_boxed_str()))
        }
        CanonicalType::Date => {
            if let Ok(value) = NaiveDate::parse_from_str(&text, "%Y-%m-%d") {
                return Ok(canonical_date(value));
            }
            match parse_sqlite_datetime(&text) {
                Some(value) => Ok(canonical_date(value.date())),
                None => Err(DbError::DataDiff(crate::trf!("fecha inválida en la columna índice {index}: {text}", index = index, text = text))),
            }
        }
        CanonicalType::Time => {
            if let Ok(value) = NaiveTime::parse_from_str(&text, "%H:%M:%S%.f") {
                return Ok(canonical_time(value));
            }
            match parse_sqlite_datetime(&text) {
                Some(value) => Ok(canonical_time(value.time())),
                None => Err(DbError::DataDiff(crate::trf!("hora inválida en la columna índice {index}: {text}", index = index, text = text))),
            }
        }
        CanonicalType::Timestamp | CanonicalType::TimestampUtc => {
            match parse_sqlite_datetime(&text) {
                Some(value) => Ok(canonical_datetime(value)),
                None => Err(DbError::DataDiff(crate::trf!("fecha/hora inválida en la columna índice {index}: {text}", index = index, text = text))),
            }
        }
        CanonicalType::Decimal { .. } => {
            let value = text.parse::<BigDecimal>().map_err(|error| {
                DbError::DataDiff(crate::trf!("decimal inválido en la columna índice {index}: {error}", index = index, error = error))
            })?;
            Ok(canonical_decimal(value))
        }
        _ => Ok(canonical_text(text)),
    }
}

fn parse_sqlite_datetime(value: &str) -> Option<NaiveDateTime> {
    if let Ok(parsed) = DateTime::parse_from_rfc3339(value) {
        return Some(parsed.naive_utc());
    }
    const FORMATS: [&str; 4] = [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
    ];
    for format in FORMATS {
        if let Ok(parsed) = NaiveDateTime::parse_from_str(value, format) {
            return Some(parsed);
        }
    }
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .ok()
        .map(|date| date.and_time(NaiveTime::MIN))
}

fn decode_sqlite_fallback(
    row: &SqliteRow,
    index: usize,
    hint: &CanonicalType,
    options: &DataDiffOptions,
) -> Result<CanonicalValue, DbError> {
    if let Ok(Some(value)) = row.try_get::<Option<i64>, _>(index) {
        return Ok(CanonicalValue::Int(i128::from(value)));
    }
    if let Ok(Some(value)) = row.try_get::<Option<f64>, _>(index) {
        return Ok(canonical_float(value));
    }
    if let Ok(Some(value)) = row.try_get::<Option<String>, _>(index) {
        return Ok(canonical_text(value));
    }
    if let Ok(Some(value)) = row.try_get::<Option<Vec<u8>>, _>(index) {
        return Ok(canonical_blob(value, options));
    }
    if let Ok(Some(value)) = row.try_get::<Option<bool>, _>(index) {
        return Ok(CanonicalValue::Bool(value));
    }
    match hint {
        CanonicalType::Json => {
            if let Ok(Some(value)) = row.try_get::<Option<serde_json::Value>, _>(index) {
                return Ok(canonical_json(value));
            }
        }
        CanonicalType::Uuid => {
            if let Ok(Some(value)) = row.try_get::<Option<sqlx::types::Uuid>, _>(index) {
                return Ok(CanonicalValue::Text(value.to_string().into_boxed_str()));
            }
        }
        CanonicalType::Date => {
            if let Ok(Some(value)) = row.try_get::<Option<NaiveDate>, _>(index) {
                return Ok(canonical_date(value));
            }
        }
        CanonicalType::Time => {
            if let Ok(Some(value)) = row.try_get::<Option<NaiveTime>, _>(index) {
                return Ok(canonical_time(value));
            }
        }
        CanonicalType::Timestamp | CanonicalType::TimestampUtc => {
            if let Ok(Some(value)) = row.try_get::<Option<NaiveDateTime>, _>(index) {
                return Ok(canonical_datetime(value));
            }
        }
        _ => {}
    }
    Err(DbError::DataDiff(crate::trf!("no se pudo decodificar el valor de la columna índice {index} (tipo SQLite no soportado)", index = index)))
}
