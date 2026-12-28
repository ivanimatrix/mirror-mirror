//! Codificación binaria compacta de valores canónicos.
//!
//! La usan el almacén de diferencias y el ordenamiento externo del modo
//! exacto. No contiene lógica de SQLite.

use bigdecimal::BigDecimal;

use crate::db::model::CanonicalValue;
use crate::db::DbError;

// ───────────────────────────── Codificación ─────────────────────────────

const TAG_NULL: u8 = 0;
const TAG_BOOL: u8 = 1;
const TAG_INT: u8 = 2;
const TAG_DECIMAL: u8 = 3;
const TAG_FLOAT: u8 = 4;
const TAG_TEXT: u8 = 5;
const TAG_BYTES: u8 = 6;
const TAG_LARGE_BLOB: u8 = 7;
const TAG_TIMESTAMP: u8 = 8;
const TAG_BLOB_SIZE: u8 = 9;

pub(super) fn encode_values(values: &[CanonicalValue]) -> Result<Vec<u8>, DbError> {
    let mut out = Vec::with_capacity(values.len() * 9 + 4);
    let count = u32::try_from(values.len())
        .map_err(|_| DbError::DataDiff(crate::i18n::tr("demasiados valores por fila").into()))?;
    out.extend_from_slice(&count.to_le_bytes());
    for value in values {
        encode_value(&mut out, value)?;
    }
    Ok(out)
}

fn encode_value(out: &mut Vec<u8>, value: &CanonicalValue) -> Result<(), DbError> {
    match value {
        CanonicalValue::Null => out.push(TAG_NULL),
        CanonicalValue::Bool(value) => {
            out.push(TAG_BOOL);
            out.push(u8::from(*value));
        }
        CanonicalValue::Int(value) => {
            out.push(TAG_INT);
            out.extend_from_slice(&value.to_le_bytes());
        }
        CanonicalValue::Decimal(value) => {
            out.push(TAG_DECIMAL);
            encode_bytes(out, value.to_string().as_bytes())?;
        }
        CanonicalValue::FloatBits(bits) => {
            out.push(TAG_FLOAT);
            out.extend_from_slice(&bits.to_le_bytes());
        }
        CanonicalValue::Text(text) => {
            out.push(TAG_TEXT);
            encode_bytes(out, text.as_bytes())?;
        }
        CanonicalValue::Bytes(bytes) => {
            out.push(TAG_BYTES);
            encode_bytes(out, bytes)?;
        }
        CanonicalValue::LargeBlob { byte_len, hash } => {
            out.push(TAG_LARGE_BLOB);
            out.extend_from_slice(&byte_len.to_le_bytes());
            out.extend_from_slice(hash);
        }
        CanonicalValue::LargeBlobSize { byte_len } => {
            out.push(TAG_BLOB_SIZE);
            out.extend_from_slice(&byte_len.to_le_bytes());
        }
        CanonicalValue::TimestampMicros(micros) => {
            out.push(TAG_TIMESTAMP);
            out.extend_from_slice(&micros.to_le_bytes());
        }
    }
    Ok(())
}

fn encode_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), DbError> {
    let len = u32::try_from(bytes.len())
        .map_err(|_| DbError::DataDiff(crate::i18n::tr("valor demasiado grande para el almacén temporal").into()))?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

pub(super) fn decode_values(bytes: &[u8]) -> Result<Box<[CanonicalValue]>, DbError> {
    let mut reader = Reader::new(bytes);
    let count = reader.u32()? as usize;
    let mut values = Vec::with_capacity(count);
    for _ in 0..count {
        values.push(decode_value(&mut reader)?);
    }
    if !reader.is_empty() {
        return Err(corrupt(crate::i18n::tr("sobran bytes al final de los valores")));
    }
    Ok(values.into_boxed_slice())
}

fn decode_value(reader: &mut Reader<'_>) -> Result<CanonicalValue, DbError> {
    match reader.u8()? {
        TAG_NULL => Ok(CanonicalValue::Null),
        TAG_BOOL => Ok(CanonicalValue::Bool(reader.u8()? != 0)),
        TAG_INT => Ok(CanonicalValue::Int(i128::from_le_bytes(reader.array()?))),
        TAG_DECIMAL => {
            let text = reader.utf8()?;
            let value = text.parse::<BigDecimal>().map_err(|error| {
                corrupt(&crate::trf!("decimal inválido en el almacén temporal: {error}", error = error))
            })?;
            Ok(CanonicalValue::Decimal(value.normalized()))
        }
        TAG_FLOAT => Ok(CanonicalValue::FloatBits(u64::from_le_bytes(
            reader.array()?,
        ))),
        TAG_TEXT => Ok(CanonicalValue::Text(
            reader.utf8()?.to_string().into_boxed_str(),
        )),
        TAG_BYTES => Ok(CanonicalValue::Bytes(
            reader.bytes()?.to_vec().into_boxed_slice(),
        )),
        TAG_LARGE_BLOB => Ok(CanonicalValue::LargeBlob {
            byte_len: u64::from_le_bytes(reader.array()?),
            hash: reader.array()?,
        }),
        TAG_BLOB_SIZE => Ok(CanonicalValue::LargeBlobSize {
            byte_len: u64::from_le_bytes(reader.array()?),
        }),
        TAG_TIMESTAMP => Ok(CanonicalValue::TimestampMicros(i64::from_le_bytes(
            reader.array()?,
        ))),
        other => Err(corrupt(&crate::trf!("etiqueta de valor desconocida en el almacén temporal: {other}", other = other))),
    }
}

pub(super) fn encode_u16s(values: &[u16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len() * 2 + 4);
    out.extend_from_slice(&(values.len() as u32).to_le_bytes());
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

pub(super) fn decode_u16s(bytes: &[u8]) -> Result<Vec<u16>, DbError> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let mut reader = Reader::new(bytes);
    let count = reader.u32()? as usize;
    let mut values = Vec::with_capacity(count);
    for _ in 0..count {
        values.push(u16::from_le_bytes(
            reader
                .bytes_exact(2)?
                .try_into()
                .map_err(|_| corrupt("u16"))?,
        ));
    }
    Ok(values)
}

fn corrupt(message: &str) -> DbError {
    DbError::DataDiff(crate::trf!("almacén temporal corrupto: {message}", message = message))
}

struct Reader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    fn is_empty(&self) -> bool {
        self.position >= self.bytes.len()
    }

    fn bytes_exact(&mut self, len: usize) -> Result<&'a [u8], DbError> {
        let end = self
            .position
            .checked_add(len)
            .ok_or_else(|| corrupt("desbordamiento de longitud"))?;
        let slice = self
            .bytes
            .get(self.position..end)
            .ok_or_else(|| corrupt("datos truncados"))?;
        self.position = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, DbError> {
        Ok(self.bytes_exact(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, DbError> {
        Ok(u32::from_le_bytes(
            self.bytes_exact(4)?
                .try_into()
                .map_err(|_| corrupt("u32"))?,
        ))
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], DbError> {
        self.bytes_exact(N)?
            .try_into()
            .map_err(|_| corrupt("array"))
    }

    fn bytes(&mut self) -> Result<&'a [u8], DbError> {
        let len = self.u32()? as usize;
        self.bytes_exact(len)
    }

    fn utf8(&mut self) -> Result<&'a str, DbError> {
        std::str::from_utf8(self.bytes()?)
            .map_err(|error| corrupt(&crate::trf!("texto inválido: {error}", error = error)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_codificacion_es_reversible() {
        let values = vec![
            CanonicalValue::Null,
            CanonicalValue::Bool(true),
            CanonicalValue::Int(-123),
            CanonicalValue::Decimal("10.50".parse().expect("decimal")),
            CanonicalValue::FloatBits(42),
            CanonicalValue::Text("hola".into()),
            CanonicalValue::Bytes(vec![1, 2, 3].into_boxed_slice()),
            CanonicalValue::LargeBlob {
                byte_len: 99,
                hash: [5; 32],
            },
            CanonicalValue::LargeBlobSize { byte_len: 123 },
            CanonicalValue::TimestampMicros(-9),
        ];
        let encoded = encode_values(&values).expect("codificar");
        let decoded = decode_values(&encoded).expect("decodificar");
        assert_eq!(decoded.as_ref(), values.as_slice());
    }
}
