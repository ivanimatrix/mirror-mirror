//! Diff semántico para archivos estructurados.
//!
//! Antes de pasar el contenido al comparador de texto se aplica una forma
//! canónica: en JSON, YAML y TOML se ordenan las claves de todos los objetos y
//! se re-serializa con una indentación estable; en CSV/TSV se detecta el
//! delimitador y se alinean las columnas según el encabezado del lado izquierdo.
//! Así, dos archivos que solo difieren en el orden de claves o columnas se
//! consideran idénticos.

use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::Path;

/// Formato estructurado detectado a partir de la extensión del archivo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StructuredKind {
    Json,
    Yaml,
    Toml,
    Csv { delimiter: u8 },
    Xml,
    Html,
    Ini,
    Properties,
    Markdown,
    Sql,
}

/// Detecta el formato por la extensión de la ruta o del nombre del archivo.
pub fn detect_kind(path: &str) -> Option<StructuredKind> {
    let ext = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "json" => Some(StructuredKind::Json),
        "yaml" | "yml" => Some(StructuredKind::Yaml),
        "toml" => Some(StructuredKind::Toml),
        "csv" => Some(StructuredKind::Csv { delimiter: b',' }),
        "tsv" | "tab" => Some(StructuredKind::Csv { delimiter: b'\t' }),
        "xml" | "xsd" | "svg" => Some(StructuredKind::Xml),
        "html" | "htm" | "xhtml" => Some(StructuredKind::Html),
        "ini" | "cfg" | "conf" => Some(StructuredKind::Ini),
        "properties" | "props" => Some(StructuredKind::Properties),
        "md" | "markdown" | "mdown" => Some(StructuredKind::Markdown),
        "sql" => Some(StructuredKind::Sql),
        _ => None,
    }
}

/// Normaliza los dos lados de una comparación. Devuelve `Err` si alguno de los
/// archivos no es de un tipo estructurado soportado o no se puede parsear.
pub fn normalize_pair(
    left: &str,
    right: &str,
    left_name: &str,
    right_name: &str,
) -> Result<(String, String), String> {
    let lk = detect_kind(left_name)
        .ok_or_else(|| crate::trf!("Tipo no soportado para el diff semántico: {left_name}", left_name = left_name))?;
    let rk = detect_kind(right_name)
        .ok_or_else(|| crate::trf!("Tipo no soportado para el diff semántico: {right_name}", right_name = right_name))?;
    match (lk, rk) {
        (StructuredKind::Json, StructuredKind::Json) => {
            Ok((normalize_json(left)?, normalize_json(right)?))
        }
        (StructuredKind::Yaml, StructuredKind::Yaml) => {
            Ok((normalize_yaml(left)?, normalize_yaml(right)?))
        }
        (StructuredKind::Toml, StructuredKind::Toml) => {
            Ok((normalize_toml(left)?, normalize_toml(right)?))
        }
        (StructuredKind::Csv { delimiter: dl }, StructuredKind::Csv { delimiter: dr }) => {
            let dl = detect_delimiter(left, dl);
            let dr = detect_delimiter(right, dr);
            normalize_csv_pair(left, right, dl, dr)
        }
        (StructuredKind::Xml, StructuredKind::Xml) => Ok((
            crate::structured_extra::normalize_xml(left)?,
            crate::structured_extra::normalize_xml(right)?,
        )),
        (StructuredKind::Html, StructuredKind::Html) => Ok((
            crate::structured_extra::normalize_html(left)?,
            crate::structured_extra::normalize_html(right)?,
        )),
        (StructuredKind::Ini, StructuredKind::Ini) => Ok((
            crate::structured_extra::normalize_ini(left)?,
            crate::structured_extra::normalize_ini(right)?,
        )),
        (StructuredKind::Properties, StructuredKind::Properties) => Ok((
            crate::structured_extra::normalize_properties(left)?,
            crate::structured_extra::normalize_properties(right)?,
        )),
        (StructuredKind::Markdown, StructuredKind::Markdown) => Ok((
            crate::structured_extra::normalize_markdown(left)?,
            crate::structured_extra::normalize_markdown(right)?,
        )),
        (StructuredKind::Sql, StructuredKind::Sql) => Ok((
            crate::structured_extra::normalize_sql_structure(left)?,
            crate::structured_extra::normalize_sql_structure(right)?,
        )),
        _ => Err(crate::i18n::tr("Los dos archivos deben tener el mismo tipo estructurado").into()),
    }
}

// ───────────────────────────── JSON / YAML / TOML ─────────────────────────────

/// JSON con claves ordenadas recursivamente e indentación canónica de 2 espacios.
pub fn normalize_json(text: &str) -> Result<String, String> {
    let mut value: Value = serde_json::from_str(text).map_err(|e| crate::trf!("JSON inválido: {e}", e = e))?;
    sort_json(&mut value);
    let mut out = serde_json::to_string_pretty(&value)
        .map_err(|e| crate::trf!("No se pudo serializar el JSON: {e}", e = e))?;
    out.push('\n');
    Ok(out)
}

/// YAML con mapas ordenados y re-serializado de forma estable.
pub fn normalize_yaml(text: &str) -> Result<String, String> {
    let value: serde_yaml::Value =
        serde_yaml::from_str(text).map_err(|e| crate::trf!("YAML inválido: {e}", e = e))?;
    let mut value = yaml_to_json(value)?;
    sort_json(&mut value);
    let mut out =
        serde_yaml::to_string(&value).map_err(|e| crate::trf!("No se pudo serializar el YAML: {e}", e = e))?;
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

/// TOML con tablas ordenadas y re-serializado de forma estable.
pub fn normalize_toml(text: &str) -> Result<String, String> {
    let value: toml::Value = toml::from_str(text).map_err(|e| crate::trf!("TOML inválido: {e}", e = e))?;
    let mut value = toml_to_json(value);
    sort_json(&mut value);
    let table = json_to_toml(&value)?;
    let mut out = toml::to_string_pretty(&table)
        .map_err(|e| crate::trf!("No se pudo serializar el TOML: {e}", e = e))?;
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

/// Ordena recursivamente las claves de todos los objetos de un valor JSON.
fn sort_json(value: &mut Value) {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = std::mem::take(map).into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            for (_, child) in entries.iter_mut() {
                sort_json(child);
            }
            *map = entries.into_iter().collect();
        }
        Value::Array(items) => {
            for child in items {
                sort_json(child);
            }
        }
        _ => {}
    }
}

/// Convierte un valor YAML en el árbol JSON común para ordenarlo y serializarlo.
/// Las claves que no son cadenas se convierten a su representación textual.
pub(crate) fn yaml_to_json(value: serde_yaml::Value) -> Result<Value, String> {
    Ok(match value {
        serde_yaml::Value::Null => Value::Null,
        serde_yaml::Value::Bool(b) => Value::Bool(b),
        serde_yaml::Value::Number(n) => yaml_number_to_json(n),
        serde_yaml::Value::String(s) => Value::String(s),
        serde_yaml::Value::Sequence(items) => Value::Array(
            items
                .into_iter()
                .map(yaml_to_json)
                .collect::<Result<_, _>>()?,
        ),
        serde_yaml::Value::Mapping(map) => {
            let mut out = Map::new();
            for (key, child) in map {
                out.insert(yaml_key_to_string(key), yaml_to_json(child)?);
            }
            Value::Object(out)
        }
        serde_yaml::Value::Tagged(tagged) => yaml_to_json(tagged.value)?,
    })
}

fn yaml_number_to_json(n: serde_yaml::Number) -> Value {
    if let Some(i) = n.as_i64() {
        Value::Number(i.into())
    } else if let Some(u) = n.as_u64() {
        Value::Number(u.into())
    } else if let Some(f) = n.as_f64() {
        serde_json::Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    }
}

fn yaml_key_to_string(key: serde_yaml::Value) -> String {
    match key {
        serde_yaml::Value::String(s) => s,
        other => serde_yaml::to_string(&other)
            .map(|s| s.trim().to_string())
            .unwrap_or_default(),
    }
}

/// Convierte un valor TOML en el árbol JSON común.
pub(crate) fn toml_to_json(value: toml::Value) -> Value {
    match value {
        toml::Value::String(s) => Value::String(s),
        toml::Value::Integer(i) => Value::Number(i.into()),
        toml::Value::Float(f) => serde_json::Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        toml::Value::Boolean(b) => Value::Bool(b),
        toml::Value::Datetime(dt) => Value::String(dt.to_string()),
        toml::Value::Array(items) => Value::Array(items.into_iter().map(toml_to_json).collect()),
        toml::Value::Table(map) => {
            let mut out = Map::new();
            for (key, child) in map {
                out.insert(key, toml_to_json(child));
            }
            Value::Object(out)
        }
    }
}

/// Vuelve a convertir el árbol JSON ordenado en un valor TOML serializable.
fn json_to_toml(value: &Value) -> Result<toml::Value, String> {
    Ok(match value {
        Value::Null => return Err(crate::i18n::tr("TOML no admite valores nulos").into()),
        Value::Bool(b) => toml::Value::Boolean(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                toml::Value::Integer(i)
            } else if let Some(f) = n.as_f64() {
                toml::Value::Float(f)
            } else {
                return Err(crate::trf!("Número no representable en TOML: {n}", n = n));
            }
        }
        Value::String(s) => toml::Value::String(s.clone()),
        Value::Array(items) => toml::Value::Array(
            items
                .iter()
                .map(json_to_toml)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        Value::Object(map) => {
            let mut table = toml::Table::new();
            for (key, child) in map {
                table.insert(key.clone(), json_to_toml(child)?);
            }
            toml::Value::Table(table)
        }
    })
}

// ───────────────────────────────── CSV / TSV ─────────────────────────────────

/// Normaliza un par de CSV/TSV: detecta el delimitador, reordena las columnas
/// del lado derecho según el encabezado izquierdo y presenta ambas tablas en
/// columnas alineadas.
pub fn normalize_csv_pair(
    left: &str,
    right: &str,
    left_delimiter: u8,
    right_delimiter: u8,
) -> Result<(String, String), String> {
    let left_rows = parse_delimited(left, left_delimiter as char);
    let mut right_rows = parse_delimited(right, right_delimiter as char);

    // El esquema de referencia es el encabezado izquierdo.
    let schema = left_rows.first().cloned().unwrap_or_default();
    if !schema.is_empty() {
        right_rows = align_to_schema(&right_rows, &schema);
    }

    let columns = left_rows
        .iter()
        .chain(right_rows.iter())
        .map(Vec::len)
        .max()
        .unwrap_or(0);
    let widths = column_widths(&left_rows, &right_rows, columns);
    Ok((
        render_table(&left_rows, &widths),
        render_table(&right_rows, &widths),
    ))
}

/// Detecta el delimitador más probable en la primera línea con contenido.
pub(crate) fn detect_delimiter(text: &str, fallback: u8) -> u8 {
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let mut best = (fallback, 0usize);
    for candidate in *b",;\t|" {
        let count = count_unquoted(first, candidate as char);
        if count > best.1 {
            best = (candidate, count);
        }
    }
    best.0
}

fn count_unquoted(line: &str, delimiter: char) -> usize {
    let mut count = 0usize;
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            if in_quotes && chars.peek() == Some(&'"') {
                chars.next();
            } else {
                in_quotes = !in_quotes;
            }
        } else if !in_quotes && c == delimiter {
            count += 1;
        }
    }
    count
}

/// Parser CSV mínimo con soporte de campos entrecomillados y comillas escapadas.
pub(crate) fn parse_delimited(text: &str, delimiter: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => in_quotes = true,
            c if c == delimiter => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            other => field.push(other),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// Reordena las columnas de `table` para que coincidan con el encabezado de
/// referencia. Las columnas extra del lado derecho se conservan al final.
fn align_to_schema(table: &[Vec<String>], schema: &[String]) -> Vec<Vec<String>> {
    let Some(header) = table.first() else {
        return Vec::new();
    };
    let mut index: HashMap<&str, usize> = HashMap::new();
    for (i, name) in header.iter().enumerate() {
        index.entry(name.as_str()).or_insert(i);
    }
    let extra: Vec<usize> = header
        .iter()
        .enumerate()
        .filter(|(_, name)| !schema.iter().any(|s| s == *name))
        .map(|(i, _)| i)
        .collect();

    let mut out = Vec::with_capacity(table.len());
    for (r, source) in table.iter().enumerate() {
        let mut row = Vec::with_capacity(schema.len() + extra.len());
        for name in schema {
            if r == 0 {
                row.push(name.clone());
            } else {
                row.push(
                    index
                        .get(name.as_str())
                        .and_then(|&i| source.get(i))
                        .cloned()
                        .unwrap_or_default(),
                );
            }
        }
        for &i in &extra {
            row.push(source.get(i).cloned().unwrap_or_default());
        }
        out.push(row);
    }
    out
}

fn column_widths(left: &[Vec<String>], right: &[Vec<String>], columns: usize) -> Vec<usize> {
    let mut widths = vec![0usize; columns];
    for row in left.iter().chain(right.iter()) {
        for (i, cell) in row.iter().enumerate() {
            if i < widths.len() {
                widths[i] = widths[i].max(cell.chars().count());
            }
        }
    }
    widths
}

fn render_table(table: &[Vec<String>], widths: &[usize]) -> String {
    let mut out = String::new();
    for row in table {
        let mut line = String::new();
        for (i, width) in widths.iter().enumerate() {
            let cell = row.get(i).map(String::as_str).unwrap_or("");
            if i > 0 {
                line.push_str(" | ");
            }
            line.push_str(cell);
            for _ in cell.chars().count()..*width {
                line.push(' ');
            }
        }
        while line.ends_with(' ') {
            line.pop();
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structured_extra::{
        normalize_html, normalize_ini, normalize_markdown, normalize_sql_structure, normalize_xml,
    };

    #[test]
    fn json_ignora_el_orden_de_claves() {
        let a = r#"{"z": 1, "a": {"y": true, "x": [3, 2, 1]}}"#;
        let b = r#"{
            "a": {"x": [3, 2, 1], "y": true},
            "z": 1
        }"#;
        let (na, nb) = normalize_pair(a, b, "a.json", "b.json").unwrap();
        assert_eq!(na, nb);
    }

    #[test]
    fn json_detecta_cambios_de_valor() {
        let a = r#"{"a": 1, "b": 2}"#;
        let b = r#"{"a": 1, "b": 3}"#;
        let (na, nb) = normalize_pair(a, b, "a.json", "b.json").unwrap();
        assert_ne!(na, nb);
    }

    #[test]
    fn yaml_ignora_el_orden_de_claves() {
        let a = "z: 1\na:\n  y: true\n  x: hola\n";
        let b = "a:\n  x: hola\n  y: true\nz: 1\n";
        let (na, nb) = normalize_pair(a, b, "a.yaml", "b.yml").unwrap();
        assert_eq!(na, nb);
    }

    #[test]
    fn toml_ignora_el_orden_de_claves() {
        let a = "z = 1\nw = 2\n[a]\ny = true\nx = 2\n";
        let b = "w = 2\nz = 1\n[a]\nx = 2\ny = true\n";
        let (na, nb) = normalize_pair(a, b, "a.toml", "b.toml").unwrap();
        assert_eq!(na, nb);
    }

    #[test]
    fn csv_alinea_columnas_por_encabezado() {
        let a = "id,nombre\n1,Ana\n2,Luis\n";
        let b = "nombre,id\nAna,1\nLuis,2\n";
        let (na, nb) = normalize_csv_pair(a, b, b',', b',').unwrap();
        assert_eq!(na, nb);
        assert!(na.contains("id"));
        assert!(na.contains("nombre"));
    }

    #[test]
    fn csv_detecta_punto_y_coma() {
        assert_eq!(detect_delimiter("id;nombre;edad\n1;Ana;30\n", b','), b';');
    }

    #[test]
    fn tsv_se_detecta_por_extension() {
        assert_eq!(
            detect_kind("datos.tsv"),
            Some(StructuredKind::Csv { delimiter: b'\t' })
        );
        assert_eq!(detect_kind("datos.txt"), None);
    }

    #[test]
    fn extension_no_soportada_es_error() {
        assert!(normalize_pair("a", "b", "a.txt", "b.txt").is_err());
    }

    #[test]
    fn xml_normaliza_atributos_y_espacios_sin_perder_orden() {
        let a = r#"<?xml version="1.0"?><raiz b="2" a="1"><hijo> texto </hijo></raiz>"#;
        let b = "<raiz a='1' b='2'>\n  <hijo>texto</hijo>\n</raiz>";
        let (na, nb) = normalize_pair(a, b, "a.xml", "b.xml").unwrap();
        assert_eq!(na, nb);
        assert!(na.contains("<raiz a=\"1\" b=\"2\">"));
        assert!(na.contains("#text: texto"));
        assert!(normalize_xml("<a><b></a>").is_err());
        assert!(normalize_xml("<a>").is_err());
    }

    #[test]
    fn html_ignora_mayusculas_y_ordena_atributos() {
        let a = r#"<!doctype html><HTML><BODY Class="x" id="y"><P>Hola</P></BODY></HTML>"#;
        let b = r#"<html><body id="y" class="x"><p>Hola</p></body></html>"#;
        let (na, nb) = normalize_pair(a, b, "a.html", "b.html").unwrap();
        assert_eq!(na, nb);
        assert!(na.contains("<html>"));
        assert!(normalize_html("sin etiquetas").is_err());
    }

    #[test]
    fn ini_ordena_secciones_y_claves_pero_conserva_duplicados() {
        let a = "[db]\nhost=a\nport=1\n[app]\nname=x\n";
        let b = "[app]\nname=x\n[db]\nport=1\nhost=a\n";
        let (na, nb) = normalize_pair(a, b, "a.ini", "b.ini").unwrap();
        assert_eq!(na, nb);
        let duplicated = normalize_ini("[s]\na=1\na=2\n").unwrap();
        assert!(duplicated.contains("a=1") && duplicated.contains("a=2"));
        assert!(normalize_ini("[s]\nsin_separador\n").is_err());
    }

    #[test]
    fn properties_resuelve_continuaciones() {
        let a = "a=1\nb=linea \\\n  continuada\n";
        let b = "b=linea continuada\na=1\n";
        let (na, nb) = normalize_pair(a, b, "a.properties", "b.properties").unwrap();
        assert_eq!(na, nb);
        assert!(na.contains("b=linea continuada"));
    }

    #[test]
    fn markdown_compara_bloques_y_conserva_codigo() {
        let a = "# Título\n\n- uno\n- dos\n\n```rust\nfn main() {}\n```\n";
        let b = "# Título\n- uno\n- dos\n```rust\nfn main() {}\n```\n";
        let left = normalize_markdown(a).unwrap();
        let right = normalize_markdown(b).unwrap();
        assert_eq!(left, right);
        assert!(left.contains("H1: Título"));
        assert!(left.contains("CODE[rust]:"));
        assert!(normalize_markdown("```\nsin cerrar").is_err());
    }

    #[test]
    fn sql_normaliza_palabras_clave_y_comentarios() {
        let a = "select id, 'Texto' from usuarios -- comentario\nwhere id != 1;";
        let b = "SELECT id, 'Texto' FROM usuarios WHERE id <> 1;";
        let (na, nb) = normalize_pair(a, b, "a.sql", "b.sql").unwrap();
        assert_eq!(na, nb);
        assert!(na.contains("'Texto'"));
        assert!(normalize_sql_structure("-- solo comentario").is_err());
    }

    #[test]
    fn detecta_los_nuevos_formatos() {
        assert_eq!(detect_kind("a.xml"), Some(StructuredKind::Xml));
        assert_eq!(detect_kind("a.html"), Some(StructuredKind::Html));
        assert_eq!(detect_kind("a.ini"), Some(StructuredKind::Ini));
        assert_eq!(
            detect_kind("a.properties"),
            Some(StructuredKind::Properties)
        );
        assert_eq!(detect_kind("a.md"), Some(StructuredKind::Markdown));
        assert_eq!(detect_kind("a.sql"), Some(StructuredKind::Sql));
    }
}
