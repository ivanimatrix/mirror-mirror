//! Renderizado de literales e identificadores según el dialecto de destino.

use chrono::{DateTime, Utc};

use crate::db::model::{quote_ident, CanonicalType, CanonicalValue, DbEngine};
use crate::db::DbError;

pub(crate) fn quote(engine: DbEngine, name: &str) -> String {
    match engine {
        DbEngine::MySql => format!("`{}`", name.replace('`', "``")),
        DbEngine::Postgres | DbEngine::Sqlite => quote_ident(name),
    }
}

pub(crate) fn qualified(engine: DbEngine, schema: &str, table: &str) -> String {
    if schema.trim().is_empty() {
        quote(engine, table)
    } else {
        format!("{}.{}", quote(engine, schema), quote(engine, table))
    }
}

pub(crate) fn render_literal(
    engine: DbEngine,
    data_type: &CanonicalType,
    value: &CanonicalValue,
    warnings: &mut Vec<String>,
) -> Result<String, DbError> {
    Ok(match value {
        CanonicalValue::Null => "NULL".to_string(),
        CanonicalValue::Bool(value) => match engine {
            DbEngine::Postgres => {
                if *value {
                    "TRUE".to_string()
                } else {
                    "FALSE".to_string()
                }
            }
            DbEngine::MySql | DbEngine::Sqlite => {
                if *value {
                    "1".to_string()
                } else {
                    "0".to_string()
                }
            }
        },
        CanonicalValue::Int(value) => value.to_string(),
        CanonicalValue::Decimal(value) => value.to_string(),
        CanonicalValue::FloatBits(bits) => render_float(engine, f64::from_bits(*bits), warnings),
        CanonicalValue::Text(text) => render_text(engine, data_type, text, warnings),
        CanonicalValue::Bytes(bytes) => render_bytes(engine, bytes),
        CanonicalValue::LargeBlob { byte_len, .. } => {
            return Err(DbError::SyncGen(format!(
                "no se puede generar un literal para un BLOB de {byte_len} bytes; omítelo antes"
            )))
        }
        CanonicalValue::TimestampMicros(micros) => {
            render_temporal(engine, data_type, *micros, warnings)
        }
    })
}

pub(crate) fn render_float(engine: DbEngine, value: f64, warnings: &mut Vec<String>) -> String {
    if value.is_nan() {
        return match engine {
            DbEngine::Postgres => "'NaN'::double precision".to_string(),
            DbEngine::MySql | DbEngine::Sqlite => {
                warnings.push(
                    "Un valor NaN no se puede representar en este motor; se usará NULL."
                        .to_string(),
                );
                "NULL".to_string()
            }
        };
    }
    if value.is_infinite() {
        return match engine {
            DbEngine::Postgres => {
                if value.is_sign_negative() {
                    "'-Infinity'::double precision".to_string()
                } else {
                    "'Infinity'::double precision".to_string()
                }
            }
            DbEngine::MySql | DbEngine::Sqlite => {
                warnings.push(
                    "Un valor infinito no se puede representar en este motor; se usará NULL."
                        .to_string(),
                );
                "NULL".to_string()
            }
        };
    }
    format!("{value:?}")
}

pub(crate) fn render_text(
    engine: DbEngine,
    data_type: &CanonicalType,
    text: &str,
    warnings: &mut Vec<String>,
) -> String {
    let escaped = escape_text(engine, text, warnings);
    match (engine, data_type) {
        (DbEngine::Postgres, CanonicalType::Json) => format!("'{escaped}'::jsonb"),
        (DbEngine::Postgres, CanonicalType::Uuid) => format!("'{escaped}'::uuid"),
        _ => format!("'{escaped}'"),
    }
}

pub(crate) fn escape_text(engine: DbEngine, text: &str, warnings: &mut Vec<String>) -> String {
    let text = if text.contains('\0') {
        warnings.push(
            "Se eliminó un byte NUL de un valor de texto: no se puede representar en SQL."
                .to_string(),
        );
        text.replace('\0', "")
    } else {
        text.to_string()
    };

    match engine {
        DbEngine::MySql => {
            let mut escaped = String::with_capacity(text.len());
            for character in text.chars() {
                match character {
                    '\'' => escaped.push_str("''"),
                    '\\' => escaped.push_str("\\\\"),
                    '\n' => escaped.push_str("\\n"),
                    '\r' => escaped.push_str("\\r"),
                    '\u{1a}' => escaped.push_str("\\Z"),
                    _ => escaped.push(character),
                }
            }
            escaped
        }
        DbEngine::Postgres | DbEngine::Sqlite => text.replace('\'', "''"),
    }
}

pub(crate) fn render_bytes(engine: DbEngine, bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        hex.push_str(&format!("{byte:02x}"));
    }
    match engine {
        DbEngine::Postgres => format!("'\\x{hex}'::bytea"),
        DbEngine::MySql | DbEngine::Sqlite => format!("X'{hex}'"),
    }
}

pub(crate) fn render_temporal(
    engine: DbEngine,
    data_type: &CanonicalType,
    micros: i64,
    warnings: &mut Vec<String>,
) -> String {
    if matches!(data_type, CanonicalType::Time) {
        // MySQL admite TIME negativo y de hasta 838 horas; no se puede pasar
        // por `DateTime` sin perder el signo o la magnitud.
        return format!("'{}'", format_time_micros(micros));
    }

    let Some(instant) = DateTime::<Utc>::from_timestamp_micros(micros) else {
        warnings.push(format!(
            "El instante {micros} µs está fuera de rango; se usará NULL."
        ));
        return "NULL".to_string();
    };

    match data_type {
        CanonicalType::Date => format!("'{}'", instant.format("%Y-%m-%d")),
        _ => {
            let text = instant.format("%Y-%m-%d %H:%M:%S%.6f").to_string();
            match engine {
                DbEngine::Postgres => format!("'{text}+00:00'"),
                DbEngine::MySql | DbEngine::Sqlite => format!("'{text}'"),
            }
        }
    }
}

pub(crate) fn format_time_micros(micros: i64) -> String {
    let sign = if micros < 0 { "-" } else { "" };
    let absolute = micros.unsigned_abs();
    let hours = absolute / 3_600_000_000;
    let minutes = (absolute / 60_000_000) % 60;
    let seconds = (absolute / 1_000_000) % 60;
    let fraction = absolute % 1_000_000;
    format!("{sign}{hours:02}:{minutes:02}:{seconds:02}.{fraction:06}")
}

pub(crate) fn format_key(pk: &[CanonicalValue]) -> String {
    pk.iter().map(display_value).collect::<Vec<_>>().join(", ")
}

pub(crate) fn display_value(value: &CanonicalValue) -> String {
    match value {
        CanonicalValue::Null => "NULL".to_string(),
        CanonicalValue::Bool(value) => value.to_string(),
        CanonicalValue::Int(value) => value.to_string(),
        CanonicalValue::Decimal(value) => value.to_string(),
        CanonicalValue::FloatBits(bits) => format!("{:?}", f64::from_bits(*bits)),
        CanonicalValue::Text(text) => {
            format!("\"{}\"", text.replace('\n', "\\n").replace('\r', "\\r"))
        }
        CanonicalValue::Bytes(bytes) => format!("<{} bytes>", bytes.len()),
        CanonicalValue::LargeBlob { byte_len, .. } => format!("<blob {byte_len} bytes>"),
        CanonicalValue::TimestampMicros(value) => value.to_string(),
    }
}
