//! Comparación hexadecimal/ASCII por bloques.
//!
//! No es un editor hexadecimal: mantiene abiertos los dos archivos, lee solo
//! las filas visibles y busca diferencias en bloques de 4 KiB.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const ROW: usize = 16;
const SCAN_BLOCK: usize = 4096;

pub struct HexSource {
    pub path: PathBuf,
    pub size: u64,
    file: File,
}

impl HexSource {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        let file = File::open(path)
            .map_err(|error| crate::trf!("No se pudo abrir {}: {error}", _0 = path.display(), error = error))?;
        let size = file
            .metadata()
            .map_err(|error| crate::trf!("No se pudo medir {}: {error}", _0 = path.display(), error = error))?
            .len();
        Ok(Self {
            path: path.to_path_buf(),
            size,
            file,
        })
    }

    fn read_range(&mut self, offset: u64, length: usize) -> Result<Vec<u8>, String> {
        if offset >= self.size || length == 0 {
            return Ok(Vec::new());
        }
        let available = (self.size - offset).min(length as u64) as usize;
        let mut buffer = vec![0u8; available];
        self.file
            .seek(SeekFrom::Start(offset))
            .map_err(|error| crate::trf!("No se pudo posicionar {}: {error}", _0 = self.path.display(), error = error))?;
        self.file
            .read_exact(&mut buffer)
            .map_err(|error| crate::trf!("No se pudo leer {}: {error}", _0 = self.path.display(), error = error))?;
        Ok(buffer)
    }
}

pub struct HexDiff {
    pub left: HexSource,
    pub right: HexSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HexRow {
    pub offset: u64,
    pub left_hex: String,
    pub left_ascii: String,
    pub right_hex: String,
    pub right_ascii: String,
    pub same: bool,
    /// Bytes (0..16) que difieren entre los dos lados, para resaltarlos.
    pub diff_bytes: Vec<bool>,
}

impl HexDiff {
    pub fn open(left: impl AsRef<Path>, right: impl AsRef<Path>) -> Result<Self, String> {
        Ok(Self {
            left: HexSource::open(left)?,
            right: HexSource::open(right)?,
        })
    }

    pub fn max_size(&self) -> u64 {
        self.left.size.max(self.right.size)
    }

    pub fn row_count(&self) -> usize {
        let size = self.max_size();
        if size == 0 {
            0
        } else {
            usize::try_from(size.div_ceil(ROW as u64)).unwrap_or(usize::MAX)
        }
    }

    /// Fila visible en la posición `index`.
    pub fn row(&mut self, index: usize) -> Result<HexRow, String> {
        let offset = (index as u64) * ROW as u64;
        let left = self.left.read_range(offset, ROW)?;
        let right = self.right.read_range(offset, ROW)?;
        Ok(HexRow {
            offset,
            left_hex: hex_text(&left),
            left_ascii: ascii_text(&left),
            right_hex: hex_text(&right),
            right_ascii: ascii_text(&right),
            same: left == right,
            diff_bytes: (0..ROW).map(|i| left.get(i) != right.get(i)).collect(),
        })
    }

    /// Busca la siguiente fila diferente a partir de `from`.
    pub fn next_diff(&mut self, from: usize) -> Result<Option<usize>, String> {
        if from >= self.row_count() {
            return Ok(None);
        }
        let mut row = from;
        let total = self.row_count();
        while row < total {
            let offset = (row as u64) * ROW as u64;
            let length = SCAN_BLOCK.min((self.max_size() - offset) as usize);
            let left = self.left.read_range(offset, length)?;
            let right = self.right.read_range(offset, length)?;
            if left != right {
                let rows_in_block = length.div_ceil(ROW).max(1);
                for candidate in row..(row + rows_in_block).min(total) {
                    if !self.row(candidate)?.same {
                        return Ok(Some(candidate));
                    }
                }
            }
            row += length.div_ceil(ROW).max(1);
        }
        Ok(None)
    }

    /// Busca la fila diferente anterior a `from` (exclusiva).
    pub fn previous_diff(&mut self, from: usize) -> Result<Option<usize>, String> {
        if self.row_count() == 0 {
            return Ok(None);
        }
        let mut row = from.min(self.row_count());
        while row > 0 {
            row -= 1;
            if !self.row(row)?.same {
                return Ok(Some(row));
            }
        }
        Ok(None)
    }

    /// Número de filas diferentes (recorre el archivo por bloques).
    pub fn diff_rows(&mut self) -> Result<usize, String> {
        let mut count = 0usize;
        let mut from = 0usize;
        while let Some(row) = self.next_diff(from)? {
            count += 1;
            from = row + 1;
        }
        Ok(count)
    }
}

fn hex_text(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(ROW * 3);
    for index in 0..ROW {
        match bytes.get(index) {
            Some(byte) => out.push_str(&format!("{byte:02x} ")),
            None => out.push_str("   "),
        }
    }
    out.trim_end().to_string()
}

fn ascii_text(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| {
            if byte.is_ascii_graphic() || *byte == b' ' {
                *byte as char
            } else {
                '.'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp(name: &str, bytes: &[u8]) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("mirror-mirror-hex-{}-{name}", std::process::id()));
        let mut file = File::create(&path).expect("crear archivo");
        file.write_all(bytes).expect("escribir");
        path
    }

    #[test]
    fn filas_hex_y_ascii() {
        let a = temp("a.bin", b"Hello\0world");
        let b = temp("b.bin", b"Hello\0worLd");
        let mut diff = HexDiff::open(&a, &b).expect("abrir");
        assert_eq!(diff.row_count(), 1);
        let row = diff.row(0).expect("fila");
        assert!(!row.same);
        assert_eq!(row.left_ascii, "Hello.world");
        assert!(row.left_hex.starts_with("48 65 6c 6c 6f 00"));
        assert_eq!(diff.next_diff(0).expect("buscar"), Some(0));
        assert_eq!(diff.previous_diff(1).expect("atrás"), Some(0));
        assert_eq!(diff.diff_rows().expect("contar"), 1);
        let _ = std::fs::remove_file(a);
        let _ = std::fs::remove_file(b);
    }

    #[test]
    fn tamanos_distintos_se_marcan_como_diferencia() {
        let a = temp("c.bin", &[1u8; 40]);
        let b = temp("d.bin", &[1u8; 33]);
        let mut diff = HexDiff::open(&a, &b).expect("abrir");
        assert_eq!(diff.row_count(), 3);
        assert!(!diff.row(2).expect("fila").same);
        assert_eq!(diff.next_diff(0).expect("buscar"), Some(2));
        let _ = std::fs::remove_file(a);
        let _ = std::fs::remove_file(b);
    }

    #[test]
    fn archivos_iguales_no_tienen_diferencias() {
        let a = temp("e.bin", &[7u8; 8192]);
        let b = temp("f.bin", &[7u8; 8192]);
        let mut diff = HexDiff::open(&a, &b).expect("abrir");
        assert_eq!(diff.next_diff(0).expect("buscar"), None);
        assert_eq!(diff.diff_rows().expect("contar"), 0);
        let _ = std::fs::remove_file(a);
        let _ = std::fs::remove_file(b);
    }
}
