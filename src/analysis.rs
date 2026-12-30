//! Análisis de un archivo: saltos de línea, codificación y metadatos.

use std::time::SystemTime;

/// Codificación detectada o elegida para un archivo de texto.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    /// ISO-8859-1: cada byte es un carácter Unicode del mismo valor.
    Latin1,
    Windows1252,
    Utf16Le,
    Utf16Be,
}

impl Encoding {
    pub const ALL: [Encoding; 6] = [
        Encoding::Utf8,
        Encoding::Utf8Bom,
        Encoding::Latin1,
        Encoding::Windows1252,
        Encoding::Utf16Le,
        Encoding::Utf16Be,
    ];

    /// Detecta la codificación a partir de los bytes del archivo.
    ///
    /// Si un archivo no se puede decodificar sin pérdida en una codificación,
    /// se elige Latin-1 o Windows-1252, que representan todos los bytes y
    /// permiten volver a escribir exactamente los mismos bytes.
    pub fn detect(bytes: &[u8]) -> Encoding {
        if bytes.starts_with(&[0xFF, 0xFE]) {
            Encoding::Utf16Le
        } else if bytes.starts_with(&[0xFE, 0xFF]) {
            Encoding::Utf16Be
        } else if let Some(body) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
            if std::str::from_utf8(body).is_ok() {
                Encoding::Utf8Bom
            } else if bytes.iter().any(|&b| (0x80..=0x9F).contains(&b)) {
                Encoding::Windows1252
            } else {
                Encoding::Latin1
            }
        } else if std::str::from_utf8(bytes).is_ok() {
            Encoding::Utf8
        } else if bytes.iter().any(|&b| (0x80..=0x9F).contains(&b)) {
            Encoding::Windows1252
        } else {
            Encoding::Latin1
        }
    }

    pub fn is_utf8(self) -> bool {
        matches!(self, Encoding::Utf8 | Encoding::Utf8Bom)
    }

    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 BOM",
            Encoding::Latin1 => "ISO-8859-1 (Latin-1)",
            Encoding::Windows1252 => "Windows-1252",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
        }
    }

    /// Decodifica bytes según esta codificación.
    pub fn decode(self, bytes: &[u8]) -> String {
        match self {
            Encoding::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
            Encoding::Utf8Bom => {
                let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
                String::from_utf8_lossy(body).into_owned()
            }
            Encoding::Latin1 => bytes.iter().map(|&b| char::from(b)).collect(),
            Encoding::Windows1252 => bytes.iter().map(|&b| cp1252_char(b)).collect(),
            Encoding::Utf16Le => decode_utf16(bytes.strip_prefix(&[0xFF, 0xFE]).unwrap_or(bytes), true),
            Encoding::Utf16Be => decode_utf16(bytes.strip_prefix(&[0xFE, 0xFF]).unwrap_or(bytes), false),
        }
    }

    /// Codifica el texto en esta codificación. Devuelve un error si algún
    /// carácter no se puede representar (para no corromper el archivo).
    pub fn encode(self, text: &str) -> Result<Vec<u8>, String> {
        match self {
            Encoding::Utf8 => Ok(text.as_bytes().to_vec()),
            Encoding::Utf8Bom => {
                let mut out = Vec::with_capacity(text.len() + 3);
                out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
                out.extend_from_slice(text.as_bytes());
                Ok(out)
            }
            Encoding::Latin1 => {
                let mut out = Vec::with_capacity(text.len());
                for ch in text.chars() {
                    let code = ch as u32;
                    if code <= 0xFF {
                        out.push(code as u8);
                    } else {
                        return Err(crate::trf!(
                            "El carácter «{ch}» no se puede representar en {enc}",
                            ch = ch,
                            enc = self.label()
                        ));
                    }
                }
                Ok(out)
            }
            Encoding::Windows1252 => {
                let mut out = Vec::with_capacity(text.len());
                for ch in text.chars() {
                    let code = ch as u32;
                    if code <= 0x7F || (0xA0..=0xFF).contains(&code) {
                        out.push(code as u8);
                    } else if let Some(i) = CP1252.iter().position(|&c| c == ch) {
                        out.push(0x80 + i as u8);
                    } else {
                        return Err(crate::trf!(
                            "El carácter «{ch}» no se puede representar en {enc}",
                            ch = ch,
                            enc = self.label()
                        ));
                    }
                }
                Ok(out)
            }
            Encoding::Utf16Le => Ok(encode_utf16(text, true)),
            Encoding::Utf16Be => Ok(encode_utf16(text, false)),
        }
    }
}

/// Caracteres de Windows-1252 para los bytes 0x80..=0x9F. Los huecos sin
/// asignar se conservan como controles C1 para que la conversión sea reversible.
const CP1252: [char; 32] = [
    '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}', '\u{017D}', '\u{008F}',
    '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
];

fn cp1252_char(b: u8) -> char {
    if (0x80..=0x9F).contains(&b) {
        CP1252[(b - 0x80) as usize]
    } else {
        char::from(b)
    }
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> String {
    let mut out = String::with_capacity(bytes.len() / 2);
    let (chunks, remainder) = bytes.as_chunks::<2>();
    let units = chunks.iter().map(|c| {
        if little_endian {
            u16::from_le_bytes(*c)
        } else {
            u16::from_be_bytes(*c)
        }
    });
    for r in char::decode_utf16(units) {
        out.push(r.unwrap_or(char::REPLACEMENT_CHARACTER));
    }
    if !remainder.is_empty() {
        out.push(char::REPLACEMENT_CHARACTER);
    }
    out
}

fn encode_utf16(text: &str, little_endian: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + text.len() * 2);
    if little_endian {
        out.extend_from_slice(&[0xFF, 0xFE]);
    } else {
        out.extend_from_slice(&[0xFE, 0xFF]);
    }
    for unit in text.encode_utf16() {
        let bytes = if little_endian {
            unit.to_le_bytes()
        } else {
            unit.to_be_bytes()
        };
        out.extend_from_slice(&bytes);
    }
    out
}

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
    pub encoding: Encoding,
    pub lines: usize,
}

impl FileInfo {
    pub fn analyze(bytes: &[u8], mut stat: FileStat) -> FileInfo {
        let encoding = Encoding::detect(bytes);
        // En UTF-16 los saltos de línea ocupan dos bytes; se analizan sobre el
        // texto ya decodificado para no confundir CR/LF con bytes nulos.
        let decoded;
        let scan: &[u8] = if matches!(encoding, Encoding::Utf16Le | Encoding::Utf16Be) {
            decoded = encoding.decode(bytes).into_bytes();
            &decoded
        } else {
            bytes
        };
        let (mut lf, mut crlf, mut cr) = (0usize, 0usize, 0usize);
        let mut i = 0;
        while i < scan.len() {
            match scan[i] {
                b'\r' => {
                    if scan.get(i + 1) == Some(&b'\n') {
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
        let final_newline = matches!(scan.last(), Some(b'\n') | Some(b'\r'));
        let breaks = lf + crlf + cr;
        let lines = breaks
            + if scan.is_empty() || final_newline {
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
            utf8: encoding.is_utf8(),
            encoding,
            lines,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codificaciones_conservan_los_bytes_al_decodificar_y_codificar() {
        for bytes in [
            b"hola\r\n".as_slice(),
            b"caf\xe9\r\n",
            b"caf\xe8 \xff",
            b"\x80\x81\x8d\x90\x9d\xff",
        ] {
            let enc = Encoding::detect(bytes);
            let text = enc.decode(bytes);
            assert_eq!(enc.encode(&text).unwrap(), bytes, "ida y vuelta con {enc:?}");
        }

        for enc in Encoding::ALL {
            let original = if enc == Encoding::Windows1252 {
                "precio: 10 €\n"
            } else {
                "hola\nmundo café\n"
            };
            let bytes = enc.encode(original).unwrap();
            let detected = Encoding::detect(&bytes);
            assert_eq!(detected, enc, "detección con {enc:?}");
            let text = detected.decode(&bytes);
            assert_eq!(text, original, "decodificación con {enc:?}");
            assert_eq!(detected.encode(&text).unwrap(), bytes, "recodificación con {enc:?}");
        }

        let win = Encoding::Windows1252.encode("precio: 10 €").unwrap();
        assert_eq!(Encoding::detect(&win), Encoding::Windows1252);
        assert_eq!(Encoding::Windows1252.decode(&win), "precio: 10 €");
        assert!(Encoding::Latin1.encode("€").is_err());
        assert_eq!(Encoding::Windows1252.encode("€").unwrap(), vec![0x80]);
    }

    #[test]
    fn utf16_con_bom_se_detecta_y_analiza_saltos_de_linea() {
        let bytes = Encoding::Utf16Le
            .encode("uno\r\ndos\r\n")
            .unwrap();
        assert_eq!(Encoding::detect(&bytes), Encoding::Utf16Le);
        let info = FileInfo::analyze(
            &bytes,
            FileStat {
                size: 0,
                modified: None,
                mode: None,
            },
        );
        assert_eq!(info.encoding, Encoding::Utf16Le);
        assert_eq!(info.eol, Eol::Crlf);
        assert!(info.final_newline);
        assert_eq!(info.lines, 2);
        assert_eq!(info.stat.size, bytes.len() as u64);
    }
}
