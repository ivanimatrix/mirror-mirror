//! División de scripts SQL en sentencias individuales.
//!
//! Se usa tanto para ejecutar y cancelar un script sentencia a sentencia como
//! para contar las sentencias de un informe. El divisor respeta:
//!
//! - cadenas entre comillas simples, dobles y acentos graves, con `''`,
//!   `""` y ` `` ` duplicados como escape;
//! - barras invertidas de escape dentro de cadenas (MySQL);
//! - comentarios de línea `--` y `#`, y comentarios de bloque `/* … */`;
//! - cadenas con etiqueta de PostgreSQL (`$$…$$`, `$tag$…$tag$`).
//!
//! No interpreta el contenido: solo localiza los `;` que separan sentencias.

/// Divide `script` en sentencias, descartando las vacías y los `;` finales.
///
/// Cada sentencia conserva su texto exacto (sin el `;` separador), recortado
/// por ambos extremos.
pub fn split_statements(script: &str) -> Vec<&str> {
    let bytes = script.as_bytes();
    let mut statements = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;

    while index < bytes.len() {
        match bytes[index] {
            quote @ (b'\'' | b'"' | b'`') => {
                index += 1;
                while index < bytes.len() {
                    match bytes[index] {
                        b'\\' if quote != b'`' => index += 2,
                        current if current == quote => {
                            // Comilla duplicada: sigue dentro de la cadena.
                            if index + 1 < bytes.len() && bytes[index + 1] == quote {
                                index += 2;
                            } else {
                                index += 1;
                                break;
                            }
                        }
                        _ => index += 1,
                    }
                }
            }
            b'-' if bytes.get(index + 1) == Some(&b'-') => {
                index += 2;
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'#' if !matches!(bytes.get(index + 1), Some(b'>' | b'-')) => {
                index += 1;
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index += 2;
                while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/')
                {
                    index += 1;
                }
                index = (index + 2).min(bytes.len());
            }
            b'$' => match dollar_tag(&bytes[index..]) {
                Some(tag) => {
                    let mut cursor = index + tag.len();
                    let mut end = None;
                    while cursor + tag.len() <= bytes.len() {
                        if &bytes[cursor..cursor + tag.len()] == tag {
                            end = Some(cursor + tag.len());
                            break;
                        }
                        cursor += 1;
                    }
                    index = end.unwrap_or(bytes.len());
                }
                None => index += 1,
            },
            b';' => {
                push_statement(&mut statements, script, start, index);
                index += 1;
                start = index;
            }
            _ => index += 1,
        }
    }
    push_statement(&mut statements, script, start, bytes.len());
    statements
}

fn push_statement<'a>(out: &mut Vec<&'a str>, script: &'a str, start: usize, end: usize) {
    let statement = script[start..end].trim();
    if !statement.is_empty() && has_code(statement) {
        out.push(statement);
    }
}

/// Indica si `statement` contiene algo más que espacios y comentarios.
///
/// Así un script formado solo por comentarios no se considera una sentencia
/// (ni se envía al servidor, ni infla el contador del informe).
fn has_code(statement: &str) -> bool {
    let bytes = statement.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            byte if byte.is_ascii_whitespace() => index += 1,
            b'-' if bytes.get(index + 1) == Some(&b'-') => {
                index += 2;
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'#' if !matches!(bytes.get(index + 1), Some(b'>' | b'-')) => {
                index += 1;
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index += 2;
                while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/')
                {
                    index += 1;
                }
                index = (index + 2).min(bytes.len());
            }
            _ => return true,
        }
    }
    false
}

/// Si `bytes` empieza por una etiqueta de dólar válida (`$`, `$tag$`), devuelve
/// la etiqueta completa. `$1` (parámetro posicional) no es una etiqueta.
fn dollar_tag(bytes: &[u8]) -> Option<&[u8]> {
    if bytes.first() != Some(&b'$') {
        return None;
    }
    let mut cursor = 1;
    while cursor < bytes.len() && (bytes[cursor].is_ascii_alphanumeric() || bytes[cursor] == b'_') {
        cursor += 1;
    }
    if bytes.get(cursor) == Some(&b'$') {
        Some(&bytes[..=cursor])
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::split_statements;

    #[test]
    fn separa_sentencias_simples() {
        let sql = "BEGIN;\nCREATE TABLE a (id INT);\nINSERT INTO a VALUES (1);\nCOMMIT;";
        let statements = split_statements(sql);
        assert_eq!(
            statements,
            vec![
                "BEGIN",
                "CREATE TABLE a (id INT)",
                "INSERT INTO a VALUES (1)",
                "COMMIT"
            ]
        );
    }

    #[test]
    fn respeta_puntos_y_comas_dentro_de_cadenas() {
        let sql = "INSERT INTO t VALUES ('a;b', \"c;d\", `e;f`);";
        let statements = split_statements(sql);
        assert_eq!(statements.len(), 1);
        assert!(statements[0].contains("'a;b'"));
    }

    #[test]
    fn respeta_comillas_escapadas_y_barras_invertidas() {
        let sql = "INSERT INTO t VALUES ('it''s; ok'); INSERT INTO t VALUES ('a\\';b');";
        let statements = split_statements(sql);
        assert_eq!(statements.len(), 2);
        assert!(statements[0].contains("it''s; ok"));
        assert!(statements[1].contains("a\\';b"));
    }

    #[test]
    fn ignora_puntos_y_comas_en_comentarios() {
        let sql = "-- comentario; con punto y coma\nSELECT 1; /* otro; */ SELECT 2;";
        let statements = split_statements(sql);
        assert_eq!(statements.len(), 2);
        assert!(statements[0].contains("SELECT 1"));
        assert!(statements[1].contains("SELECT 2"));
    }

    #[test]
    fn respeta_cadenas_con_etiqueta_de_postgres() {
        let sql =
            "CREATE FUNCTION f() RETURNS void AS $$ BEGIN; END; $$ LANGUAGE plpgsql; SELECT 1;";
        let statements = split_statements(sql);
        assert_eq!(statements.len(), 2);
        assert!(statements[0].contains("BEGIN; END;"));
    }

    #[test]
    fn no_confunde_los_operadores_json_de_postgres_con_comentarios() {
        let sql = "SELECT data #> '{a}', data #>> '{b}' FROM t; SELECT 2;";
        let statements = split_statements(sql);
        assert_eq!(statements.len(), 2);
        assert!(statements[0].contains("#>"));
        assert!(statements[0].contains("#>>"));
    }

    #[test]
    fn un_script_vacio_no_produce_sentencias() {
        assert!(split_statements("  ;\n; -- nada\n/* solo comentario; */").is_empty());
    }
}
