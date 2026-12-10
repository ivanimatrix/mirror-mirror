//! Hashes BLAKE3, reducción checksum y normalización de valores.
//!
//! Este modo no ordena ni almacena filas: cada fila se resume y se acumula en
//! un estado de tamaño constante (recuento, XOR y suma de los hashes).

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::db::model::{CanonicalType, CanonicalValue};
use crate::db::DbError;

use super::{
    check_cancel, DataDiffEvent, DataDiffOptions, DataDiffPlan, DataSide, DiffMode, DiffSide,
    DiffStats,
};

/// Resumen del modo checksum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChecksumStats {
    pub left_count: u64,
    pub right_count: u64,
    pub equal: bool,
}

pub(super) async fn run_checksum(
    left: &DataSide,
    right: &DataSide,
    plan: &DataDiffPlan,
    options: &DataDiffOptions,
    cancel: &CancellationToken,
    tx: mpsc::Sender<DataDiffEvent>,
) -> Result<DiffStats, DbError> {
    let left_sql = plan.select_sql(DiffSide::Left, left.engine());
    let right_sql = plan.select_sql(DiffSide::Right, right.engine());
    let left_types = plan.types(DiffSide::Left);
    let right_types = plan.types(DiffSide::Right);

    let left_checksum = checksum_side(
        left,
        &left_sql,
        &left_types,
        options,
        &plan.filter_values(DiffSide::Left),
        cancel,
        &tx,
    )
    .await?;
    let right_checksum = checksum_side(
        right,
        &right_sql,
        &right_types,
        options,
        &plan.filter_values(DiffSide::Right),
        cancel,
        &tx,
    )
    .await?;
    let equal = left_checksum.matches(&right_checksum);
    let left_count = left_checksum.count;
    let right_count = right_checksum.count;

    let stats = DiffStats {
        mode: DiffMode::Checksum,
        identical_rows: if equal { left_count } else { 0 },
        total_left: left_count,
        total_right: right_count,
        ..DiffStats::default()
    };

    let _ = tx
        .send(DataDiffEvent::Checksum(ChecksumStats {
            left_count,
            right_count,
            equal,
        }))
        .await;
    let _ = tx.send(DataDiffEvent::Finished(stats)).await;
    Ok(stats)
}

#[allow(clippy::too_many_arguments)]
async fn checksum_side(
    side: &DataSide,
    sql: &str,
    types: &[CanonicalType],
    options: &DataDiffOptions,
    values: &[&super::FilterValue],
    cancel: &CancellationToken,
    tx: &mpsc::Sender<DataDiffEvent>,
) -> Result<ChecksumAccumulator, DbError> {
    let mut stream = side.stream(sql, values)?;
    let mut accumulator = ChecksumAccumulator::default();

    // Auditoría 2.4: memoria constante. Solo vive `values` (la fila actual) y
    // el acumulador de tamaño fijo; nunca se guarda un Vec con todas las filas.
    while let Some(values) = stream.next(types, options, cancel).await? {
        check_cancel(cancel)?;
        if tx.is_closed() {
            return Err(DbError::Cancelled);
        }
        let values = normalize_values(values, options);
        accumulator.add(&hash_values(&values));
    }
    Ok(accumulator)
}

/// Reducción conmutativa de los hashes de fila para el modo checksum.
///
/// El XOR por sí solo no distingue multiconjuntos con filas duplicadas (dos
/// copias idénticas se cancelan), por eso se acompaña de una suma con
/// desbordamiento y del recuento de filas.
#[derive(Debug, Default)]
struct ChecksumAccumulator {
    count: u64,
    xor: [u8; 32],
    sum: [u64; 4],
}

impl ChecksumAccumulator {
    fn add(&mut self, hash: &[u8; 32]) {
        self.count += 1;
        for (slot, byte) in self.xor.iter_mut().zip(hash.iter()) {
            *slot ^= *byte;
        }
        for (slot, chunk) in self.sum.iter_mut().zip(hash.as_chunks::<8>().0) {
            *slot = slot.wrapping_add(u64::from_le_bytes(*chunk));
        }
    }

    fn matches(&self, other: &Self) -> bool {
        self.count == other.count && self.xor == other.xor && self.sum == other.sum
    }
}

pub(super) fn normalize_values(
    values: Vec<CanonicalValue>,
    options: &DataDiffOptions,
) -> Vec<CanonicalValue> {
    if options.trim_trailing_spaces {
        values.into_iter().map(trim_trailing).collect()
    } else {
        values
    }
}

fn trim_trailing(value: CanonicalValue) -> CanonicalValue {
    match value {
        CanonicalValue::Text(text) => CanonicalValue::Text(text.trim_end_matches(' ').into()),
        other => other,
    }
}

/// Hash BLAKE3 determinista de una fila canónica.
pub fn hash_values(values: &[CanonicalValue]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    for value in values {
        hash_value(&mut hasher, value);
    }
    *hasher.finalize().as_bytes()
}

fn hash_value(hasher: &mut blake3::Hasher, value: &CanonicalValue) {
    match value {
        CanonicalValue::Null => {
            hasher.update(&[0]);
        }
        CanonicalValue::Bool(value) => {
            hasher.update(&[1, u8::from(*value)]);
        }
        CanonicalValue::Int(value) => {
            hasher.update(&[2]);
            hasher.update(&value.to_le_bytes());
        }
        CanonicalValue::Decimal(value) => {
            let text = value.to_string();
            hasher.update(&[3]);
            hasher.update(&(text.len() as u64).to_le_bytes());
            hasher.update(text.as_bytes());
        }
        CanonicalValue::FloatBits(value) => {
            hasher.update(&[4]);
            hasher.update(&value.to_le_bytes());
        }
        CanonicalValue::Text(value) => {
            hasher.update(&[5]);
            hasher.update(&(value.len() as u64).to_le_bytes());
            hasher.update(value.as_bytes());
        }
        CanonicalValue::Bytes(value) => {
            hasher.update(&[6]);
            hasher.update(&(value.len() as u64).to_le_bytes());
            hasher.update(value);
        }
        CanonicalValue::LargeBlob { byte_len, hash } => {
            hasher.update(&[7]);
            hasher.update(&byte_len.to_le_bytes());
            hasher.update(hash);
        }
        CanonicalValue::LargeBlobSize { byte_len } => {
            // Etiqueta distinta: el tamaño no se presenta como contenido igual.
            hasher.update(&[9]);
            hasher.update(&byte_len.to_le_bytes());
        }
        CanonicalValue::TimestampMicros(value) => {
            hasher.update(&[8]);
            hasher.update(&value.to_le_bytes());
        }
    }
}
