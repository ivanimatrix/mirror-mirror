//! Análisis de un archivo: saltos de línea, codificación y metadatos.

use std::time::SystemTime;

/// Estilo de saltos de línea de un archivo.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Eol {
    /// Sin saltos de línea (archivo vacío o de una sola línea sin salto final).
    Sin,
    Lf,
    Crlf,
    Cr,
    Mixto {
        lf: usize,
        crlf: usize,
        cr: usize,
    },
}

impl Eol {
    pub fn from_style(s: &str) -> Eol {
        if s == "\r\n" {
            Eol::Crlf
        } else {
            Eol::Lf
        }
    }

    pub fn label(&self) -> String {
        match self {
            Eol::Sin => crate::i18n::tr("Sin saltos de línea").into(),
            Eol::Lf => crate::i18n::tr("LF (Unix y macOS)").into(),
            Eol::Crlf => crate::i18n::tr("CRLF (Windows)").into(),
            Eol::Cr => crate::i18n::tr("CR (Mac clásico)").into(),
            Eol::Mixto { lf, crlf, cr } => {
                let mut parts = vec![];
                if *lf > 0 {
                    parts.push(format!("LF {lf}"));
                }
                if *crlf > 0 {
                    parts.push(format!("CRLF {crlf}"));
                }
                if *cr > 0 {
                    parts.push(format!("CR {cr}"));
                }
                crate::trf!("Mixto ({})", _0 = parts.join(", "))
            }
        }
    }

    /// Clase para comparar dos archivos (un archivo mixto es distinto de uno uniforme).
    pub fn class(&self) -> u8 {
        match self {
            Eol::Sin => 0,
            Eol::Lf => 1,
            Eol::Crlf => 2,
            Eol::Cr => 3,
            Eol::Mixto { .. } => 4,
        }
    }
}

/// Metadatos del archivo según el sistema donde está.
#[derive(Clone, Debug, Default)]
pub struct FileStat {
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// Permisos (solo donde existen: Unix, SFTP, git).
    pub mode: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct FileInfo {
    pub stat: FileStat,
    pub eol: Eol,
    pub final_newline: bool,
    pub bom: bool,
    pub utf8: bool,
    pub lines: usize,
}

impl FileInfo {
    pub fn analyze(bytes: &[u8], mut stat: FileStat) -> FileInfo {
        let (mut lf, mut crlf, mut cr) = (0usize, 0usize, 0usize);
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\r' => {
                    if bytes.get(i + 1) == Some(&b'\n') {
                        crlf += 1;
                        i += 1; // consume también el \n
                    } else {
                        cr += 1;
                    }
                }
                b'\n' => lf += 1,
                _ => {}
            }
            i += 1;
        }
        let kinds = [lf > 0, crlf > 0, cr > 0].iter().filter(|&&x| x).count();
        let eol = match kinds {
            0 => Eol::Sin,
            1 if lf > 0 => Eol::Lf,
            1 if crlf > 0 => Eol::Crlf,
            1 => Eol::Cr,
            _ => Eol::Mixto { lf, crlf, cr },
        };
        let final_newline = matches!(bytes.last(), Some(b'\n') | Some(b'\r'));
        let breaks = lf + crlf + cr;
        let lines = breaks
            + if bytes.is_empty() || final_newline {
                0
            } else {
                1
            };
        stat.size = bytes.len() as u64;
        FileInfo {
            stat,
            eol,
            final_newline,
            bom: bytes.starts_with(&[0xEF, 0xBB, 0xBF]),
            utf8: std::str::from_utf8(bytes).is_ok(),
            lines,
        }
    }
}
