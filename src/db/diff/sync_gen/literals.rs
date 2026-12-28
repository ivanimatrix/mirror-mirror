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
        CanonicalValue::FloatBits(bits) => {
            render_float(engine, data_type, f64::from_bits(*bits), warnings)?
        }
        CanonicalValue::Text(text) => render_text(engine, data_type, text, warnings)?,
        CanonicalValue::Bytes(bytes) => render_bytes(engine, bytes),
        CanonicalValue::LargeBlob { byte_len, .. } | CanonicalValue::LargeBlobSize { byte_len } => {
            return Err(DbError::SyncGen(crate::trf!("no se puede generar un literal para un BLOB de {byte_len} bytes; omítelo antes", byte_len = byte_len)))
        }
        CanonicalValue::TimestampMicros(micros) => {
            render_temporal(engine, data_type, *micros, warnings)?
        }
    })
}

/// Tipo SQL del literal flotante, para no convertir un `f32` a un `f64`
/// decimal largo que no representa el valor original.
fn float_cast(data_type: &CanonicalType) -> &'static str {
    match data_type {
        CanonicalType::Float32 => "real",
        _ => "double precision",
    }
}

pub(crate) fn render_float(
    engine: DbEngine,
    data_type: &CanonicalType,
    value: f64,
    _warnings: &mut Vec<String>,
) -> Result<String, DbError> {
    if value.is_nan() {
        return match engine {
            DbEngine::Postgres => Ok(format!("'NaN'::{}", float_cast(data_type))),
            DbEngine::MySql | DbEngine::Sqlite => Err(DbError::SyncGen(
                crate::i18n::tr("un valor NaN no se puede representar en este motor; no se sustituirá por NULL")
                    .to_string(),
            )),
        };
    }
    if value.is_infinite() {
        return match engine {
            DbEngine::Postgres => {
                let text = if value.is_sign_negative() {
                    "'-Infinity'"
                } else {
                    "'Infinity'"
                };
                Ok(format!("{text}::{}", float_cast(data_type)))
            }
            DbEngine::MySql | DbEngine::Sqlite => Err(DbError::SyncGen(
                crate::i18n::tr("un valor infinito no se puede representar en este motor; no se sustituirá por NULL")
                    .to_string(),
            )),
        };
    }
    Ok(match data_type {
        CanonicalType::Float32 => format!("{:?}", value as f32),
        _ => format!("{value:?}"),
    })
}

pub(crate) fn render_text(
    engine: DbEngine,
    data_type: &CanonicalType,
    text: &str,
    warnings: &mut Vec<String>,
) -> Result<String, DbError> {
    let escaped = escape_text(engine, text, warnings)?;
    Ok(match (engine, data_type) {
        (DbEngine::Postgres, CanonicalType::Json) => format!("'{escaped}'::jsonb"),
        (DbEngine::Postgres, CanonicalType::Uuid) => format!("'{escaped}'::uuid"),
        _ => format!("'{escaped}'"),
    })
}

pub(crate) fn escape_text(
    engine: DbEngine,
    text: &str,
    _warnings: &mut Vec<String>,
) -> Result<String, DbError> {
    match engine {
        DbEngine::MySql => {
            // Los literales con barra invertida o caracteres de control
            // dependen de `NO_BACKSLASH_ESCAPES`. Para que el script sea
            // correcto con cualquier `sql_mode`, se emite un literal binario
            // UTF-8 explícito.
            let needs_hex = text
                .chars()
                .any(|character| matches!(character, '\\' | '\0' | '\n' | '\r' | '\u{1a}'));
            if needs_hex {
                let mut hex = String::with_capacity(text.len() * 2);
                for byte in text.as_bytes() {
                    hex.push_str(&format!("{byte:02x}"));
                }
                Ok(format!("CONVERT(X'{hex}' USING utf8mb4)"))
            } else {
                Ok(text.replace('\'', "''"))
            }
        }
        DbEngine::Postgres | DbEngine::Sqlite => {
            if text.contains('\0') {
                return Err(DbError::SyncGen(
                    crate::i18n::tr("un valor de texto contiene NUL y no se puede representar en este motor")
                        .to_string(),
                ));
            }
            Ok(text.replace('\'', "''"))
        }
    }
}

pub(crate) fn render_bytes(engine: DbEngine, bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        hex.push_str(&format!("{byte:02x}"));
    }
    match engine {
        // `decode` no depende de `standard_conforming_strings` ni del escape
        // de barras invertidas del literal.
        DbEngine::Postgres => format!("decode('{hex}', 'hex')"),
        DbEngine::MySql | DbEngine::Sqlite => format!("X'{hex}'"),
    }
}

pub(crate) fn render_temporal(
    engine: DbEngine,
    data_type: &CanonicalType,
    micros: i64,
    warnings: &mut Vec<String>,
) -> Result<String, DbError> {
    if matches!(data_type, CanonicalType::Time) {
        // MySQL admite TIME negativo y de hasta 838 horas; no se puede pasar
        // por `DateTime` sin perder el signo o la magnitud.
        let absolute = micros.unsigned_abs();
        match engine {
            DbEngine::MySql => {
                let max = (838 * 3600 + 59 * 60 + 59) * 1_000_000 + 999_999;
                if absolute > max {
                    return Err(DbError::SyncGen(
                        crate::i18n::tr("un valor TIME supera el rango de MySQL (±838 horas)").to_string(),
                    ));
                }
                Ok(format!("'{}'", format_time_micros(micros)))
            }
            DbEngine::Postgres => {
                if micros < 0 || absolute >= 24 * 3_600_000_000 {
                    return Err(DbError::SyncGen(
                        crate::i18n::tr("PostgreSQL no admite TIME negativo ni de 24 horas o más").to_string(),
                    ));
                }
                Ok(format!("'{}'", format_time_micros(micros)))
            }
            DbEngine::Sqlite => Ok(format!("'{}'", format_time_micros(micros))),
        }
    } else {
        let Some(instant) = DateTime::<Utc>::from_timestamp_micros(micros) else {
            return Err(DbError::SyncGen(crate::trf!("el instante {micros} µs está fuera de rango para el motor destino", micros = micros)));
        };

        match data_type {
            CanonicalType::Date => Ok(format!("'{}'", instant.format("%Y-%m-%d"))),
            CanonicalType::Timestamp => {
                // Sin zona horaria: el valor canónico es el reloj tal cual.
                Ok(format!("'{}'", instant.format("%Y-%m-%d %H:%M:%S%.6f")))
            }
            _ => {
                let text = instant.format("%Y-%m-%d %H:%M:%S%.6f").to_string();
                match engine {
                    DbEngine::Postgres => Ok(format!("'{text}+00:00'")),
                    DbEngine::MySql => {
                        warnings.push(
                            crate::i18n::tr("Los TIMESTAMP con zona se escriben como UTC; asegúrate de que la sesión MySQL use una zona horaria UTC.")
                                .to_string(),
                        );
                        Ok(format!("'{text}'"))
                    }
                    DbEngine::Sqlite => Ok(format!("'{text}'")),
                }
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
        CanonicalValue::LargeBlobSize { byte_len } => {
            crate::trf!("<blob {byte_len} bytes, solo tamaño>", byte_len = byte_len)
        }
        CanonicalValue::TimestampMicros(value) => value.to_string(),
    }
}
