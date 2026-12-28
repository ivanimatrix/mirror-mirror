//! Comparación estructural real de JSON, YAML, TOML y XML.
//!
//! Los documentos se convierten en un árbol de nodos y se comparan nodo a nodo
//! (objetos por clave, arrays con alineamiento LCS). Cada diferencia identifica
//! su ubicación con una ruta estructural (`$.usuario.nombre`,
//! `$.productos[2].precio`). La comparación textual canónica sigue disponible
//! en el modo semántico normal.

use crate::structured_diff::{detect_kind, StructuredKind};
use serde_json::Value;

/// Nodo del árbol estructural. Los objetos conservan el orden de sus claves.
#[derive(Clone, Debug)]
pub enum StructNode {
    Object(Vec<(String, StructNode)>),
    Array(Vec<StructNode>),
    /// Valor escalar en su representación canónica.
    Leaf(String),
}

impl StructNode {
    pub fn from_json(v: &Value) -> Self {
        match v {
            Value::Object(map) => Self::Object(
                map.iter()
                    .map(|(k, c)| (k.clone(), Self::from_json(c)))
                    .collect(),
            ),
            Value::Array(items) => Self::Array(items.iter().map(Self::from_json).collect()),
            other => Self::Leaf(other.to_string()),
        }
    }

    /// Resumen corto para mostrar en el árbol de diferencias.
    fn summary(&self) -> String {
        match self {
            Self::Object(entries) => crate::trf!("{{{} campos}}", _0 = entries.len()),
            Self::Array(items) => crate::trf!("[{} elementos]", _0 = items.len()),
            Self::Leaf(v) => v.clone(),
        }
    }
}

/// Parsea un documento estructurado a su árbol de nodos.
pub fn parse_node(text: &str, kind: StructuredKind) -> Result<StructNode, String> {
    match kind {
        StructuredKind::Json => {
            let v: Value = serde_json::from_str(text).map_err(|e| crate::trf!("JSON inválido: {e}", e = e))?;
            Ok(StructNode::from_json(&v))
        }
        StructuredKind::Yaml => {
            let v: serde_yaml::Value =
                serde_yaml::from_str(text).map_err(|e| crate::trf!("YAML inválido: {e}", e = e))?;
            let j = crate::structured_diff::yaml_to_json(v)?;
            Ok(StructNode::from_json(&j))
        }
        StructuredKind::Toml => {
            let v: toml::Value = toml::from_str(text).map_err(|e| crate::trf!("TOML inválido: {e}", e = e))?;
            let j = crate::structured_diff::toml_to_json(v);
            Ok(StructNode::from_json(&j))
        }
        StructuredKind::Xml => xml_node(text),
        _ => Err(crate::i18n::tr("formato sin árbol estructural").into()),
    }
}

/// Árbol XML a partir del tokenizador existente: atributos como `@attr` y
/// texto como `#text`; las etiquetas repetidas conservan su orden.
fn xml_node(text: &str) -> Result<StructNode, String> {
    use crate::structured_extra::{markup_tokens, MarkupToken};
    let mut stack: Vec<(String, Vec<(String, StructNode)>)> = Vec::new();
    let mut root: Option<StructNode> = None;
    for token in markup_tokens(text, false)? {
        match token {
            MarkupToken::Start {
                name,
                attributes,
                self_closing,
            } => {
                let mut entries: Vec<(String, StructNode)> = attributes
                    .into_iter()
                    .map(|(k, v)| {
                        (
                            format!("@{k}"),
                            StructNode::Leaf(v.trim_matches('"').to_string()),
                        )
                    })
                    .collect();
                if self_closing {
                    let node = StructNode::Object(entries);
                    if let Some(parent) = stack.last_mut() {
                        parent.1.push((name.clone(), node));
                    } else {
                        root = Some(StructNode::Object(vec![(name, node)]));
                    }
                } else {
                    entries.shrink_to_fit();
                    stack.push((name, entries));
                }
            }
            MarkupToken::End { name } => {
                let Some((open, entries)) = stack.pop() else {
                    return Err(crate::trf!("XML inválido: cierre </{name}> sin apertura", name = name));
                };
                if open != name {
                    return Err(crate::trf!(
                        "XML inválido: se cierra </{name}> pero está abierto <{open}>",
                        name = name,
                        open = open
                    ));
                }
                let node = StructNode::Object(entries);
                if let Some(parent) = stack.last_mut() {
                    parent.1.push((open, node));
                } else {
                    root = Some(StructNode::Object(vec![(open, node)]));
                }
            }
            MarkupToken::Text(value) => {
                let value = value.trim();
                if !value.is_empty() {
                    if let Some(parent) = stack.last_mut() {
                        parent
                            .1
                            .push(("#text".into(), StructNode::Leaf(value.to_string())));
                    }
                }
            }
        }
    }
    if let Some((open, _)) = stack.pop() {
        return Err(crate::trf!("XML inválido: falta cerrar <{open}>", open = open));
    }
    root.ok_or_else(|| crate::i18n::tr("XML sin elemento raíz").into())
}

/// Tipo de cambio de un nodo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Added,
    Removed,
    Changed,
    Unchanged,
}

/// Diferencia de un nodo, con su ruta estructural y sus hijos.
#[derive(Clone, Debug)]
pub struct NodeDiff {
    pub path: String,
    pub kind: NodeKind,
    /// Valor (o resumen) del lado izquierdo, si existe.
    pub left: Option<String>,
    /// Valor (o resumen) del lado derecho, si existe.
    pub right: Option<String>,
    pub children: Vec<NodeDiff>,
    /// Hay cambios en el subárbol (para expandirlo por defecto).
    pub has_changes: bool,
}

impl NodeDiff {
    /// Último segmento de la ruta (etiqueta visible en el árbol).
    pub fn label(&self) -> &str {
        let p = self.path.as_str();
        if let Some(rest) = p.rsplit_once('.') {
            if !rest.1.is_empty() {
                return rest.1;
            }
        }
        if let Some(rest) = p.rsplit_once('[') {
            return &p[rest.0.len()..];
        }
        p
    }

    /// Cuenta de cambios primarios: (agregados, eliminados, modificados).
    /// Un subárbol agregado/eliminado cuenta como un único cambio.
    pub fn counts(&self) -> (usize, usize, usize) {
        let (mut a, mut r, mut c) = (0, 0, 0);
        self.count_into(&mut a, &mut r, &mut c);
        (a, r, c)
    }

    /// Total de nodos del árbol (para acotar el dibujo de estructuras enormes).
    pub fn total_nodes(&self) -> usize {
        1 + self.children.iter().map(Self::total_nodes).sum::<usize>()
    }

    fn count_into(&self, a: &mut usize, r: &mut usize, c: &mut usize) {
        match self.kind {
            NodeKind::Added => *a += 1,
            NodeKind::Removed => *r += 1,
            NodeKind::Changed if self.children.is_empty() => *c += 1,
            _ => {
                for ch in &self.children {
                    ch.count_into(a, r, c);
                }
            }
        }
    }
}

/// Compara dos documentos estructurados por extensión. `Err` si el formato no
/// está soportado o alguno no se puede parsear.
pub fn diff_texts(
    left: &str,
    right: &str,
    left_name: &str,
    right_name: &str,
) -> Result<NodeDiff, String> {
    let lk = detect_kind(left_name).ok_or(crate::i18n::tr("tipo no soportado"))?;
    let rk = detect_kind(right_name).ok_or(crate::i18n::tr("tipo no soportado"))?;
    if lk != rk {
        return Err(crate::i18n::tr("los dos archivos deben tener el mismo tipo").into());
    }
    let l = parse_node(left, lk)?;
    let r = parse_node(right, rk)?;
    Ok(diff_at("$", &l, &r))
}

/// Ruta de una clave de objeto: `$.clave` o `$["clave compleja"]`.
fn key_path(parent: &str, key: &str) -> String {
    let simple = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '@' || c == '#');
    if simple {
        format!("{parent}.{key}")
    } else {
        format!("{parent}[\"{}\"]", key.replace('"', "\\\""))
    }
}

fn diff_at(path: &str, l: &StructNode, r: &StructNode) -> NodeDiff {
    match (l, r) {
        (StructNode::Object(a), StructNode::Object(b)) => {
            let children = diff_object(path, a, b);
            let has_changes = children.iter().any(|c| c.kind != NodeKind::Unchanged);
            NodeDiff {
                path: path.to_string(),
                kind: if has_changes {
                    NodeKind::Changed
                } else {
                    NodeKind::Unchanged
                },
                left: Some(l.summary()),
                right: Some(r.summary()),
                children,
                has_changes,
            }
        }
        (StructNode::Array(a), StructNode::Array(b)) => {
            let children = diff_array(path, a, b);
            let has_changes = children.iter().any(|c| c.kind != NodeKind::Unchanged);
            NodeDiff {
                path: path.to_string(),
                kind: if has_changes {
                    NodeKind::Changed
                } else {
                    NodeKind::Unchanged
                },
                left: Some(l.summary()),
                right: Some(r.summary()),
                children,
                has_changes,
            }
        }
        (StructNode::Leaf(x), StructNode::Leaf(y)) => NodeDiff {
            path: path.to_string(),
            kind: if x == y {
                NodeKind::Unchanged
            } else {
                NodeKind::Changed
            },
            left: Some(x.clone()),
            right: Some(y.clone()),
            children: vec![],
            has_changes: x != y,
        },
        _ => NodeDiff {
            path: path.to_string(),
            kind: NodeKind::Changed,
            left: Some(l.summary()),
            right: Some(r.summary()),
            children: vec![],
            has_changes: true,
        },
    }
}

/// Objetos: unión de claves en orden estable; las claves repetidas se emparejan
/// por ocurrencia y las sobrantes quedan como agregadas/eliminadas.
fn diff_object(
    path: &str,
    a: &[(String, StructNode)],
    b: &[(String, StructNode)],
) -> Vec<NodeDiff> {
    use std::collections::HashMap;
    let mut index_a: HashMap<&str, Vec<&StructNode>> = HashMap::new();
    for (k, v) in a {
        index_a.entry(k.as_str()).or_default().push(v);
    }
    let mut index_b: HashMap<&str, Vec<&StructNode>> = HashMap::new();
    for (k, v) in b {
        index_b.entry(k.as_str()).or_default().push(v);
    }
    let mut keys: Vec<&str> = Vec::new();
    for (k, _) in a {
        if !keys.contains(&k.as_str()) {
            keys.push(k.as_str());
        }
    }
    for (k, _) in b {
        if !keys.contains(&k.as_str()) {
            keys.push(k.as_str());
        }
    }
    let mut out = Vec::new();
    for key in keys {
        let la = index_a.get(key).map(Vec::as_slice).unwrap_or(&[]);
        let lb = index_b.get(key).map(Vec::as_slice).unwrap_or(&[]);
        let common = la.len().min(lb.len());
        for i in 0..common {
            let p = if i == 0 && la.len() == 1 && lb.len() == 1 {
                key_path(path, key)
            } else {
                format!("{}[{i}]", key_path(path, key))
            };
            out.push(diff_at(&p, la[i], lb[i]));
        }
        for (i, node) in la.iter().enumerate().skip(common) {
            let p = if la.len() == 1 {
                key_path(path, key)
            } else {
                format!("{}[{i}]", key_path(path, key))
            };
            out.push(subtree(&p, node, NodeKind::Removed));
        }
        for (i, node) in lb.iter().enumerate().skip(common) {
            let p = if lb.len() == 1 {
                key_path(path, key)
            } else {
                format!("{}[{i}]", key_path(path, key))
            };
            out.push(subtree(&p, node, NodeKind::Added));
        }
    }
    out
}

/// Máximo de elementos para alinear arrays con LCS (si no, por posición).
const MAX_LCS_ITEMS: usize = 2000;

/// Arrays: alineamiento LCS de elementos idénticos para no marcar como
/// modificados los elementos que solo se desplazaron al insertar/borrar.
fn diff_array(path: &str, a: &[StructNode], b: &[StructNode]) -> Vec<NodeDiff> {
    let mut out = Vec::new();
    if a.len() <= MAX_LCS_ITEMS && b.len() <= MAX_LCS_ITEMS {
        let sa: Vec<String> = a.iter().map(canonical).collect();
        let sb: Vec<String> = b.iter().map(canonical).collect();
        for op in similar::capture_diff_slices(similar::Algorithm::Myers, &sa, &sb) {
            match op {
                similar::DiffOp::Equal {
                    old_index,
                    new_index,
                    len,
                } => {
                    for k in 0..len {
                        out.push(diff_at(
                            &format!("{path}[{}]", old_index + k),
                            &a[old_index + k],
                            &b[new_index + k],
                        ));
                    }
                }
                similar::DiffOp::Delete {
                    old_index, old_len, ..
                } => {
                    for k in 0..old_len {
                        out.push(subtree(
                            &format!("{path}[{}]", old_index + k),
                            &a[old_index + k],
                            NodeKind::Removed,
                        ));
                    }
                }
                similar::DiffOp::Insert {
                    new_index, new_len, ..
                } => {
                    for k in 0..new_len {
                        out.push(subtree(
                            &format!("{path}[{}]", new_index + k),
                            &b[new_index + k],
                            NodeKind::Added,
                        ));
                    }
                }
                similar::DiffOp::Replace {
                    old_index,
                    old_len,
                    new_index,
                    new_len,
                } => {
                    let common = old_len.min(new_len);
                    for k in 0..common {
                        out.push(diff_at(
                            &format!("{path}[{}]", old_index + k),
                            &a[old_index + k],
                            &b[new_index + k],
                        ));
                    }
                    for k in common..old_len {
                        out.push(subtree(
                            &format!("{path}[{}]", old_index + k),
                            &a[old_index + k],
                            NodeKind::Removed,
                        ));
                    }
                    for k in common..new_len {
                        out.push(subtree(
                            &format!("{path}[{}]", new_index + k),
                            &b[new_index + k],
                            NodeKind::Added,
                        ));
                    }
                }
            }
        }
    } else {
        let common = a.len().min(b.len());
        for i in 0..common {
            out.push(diff_at(&format!("{path}[{i}]"), &a[i], &b[i]));
        }
        for (i, node) in a.iter().enumerate().skip(common) {
            out.push(subtree(&format!("{path}[{i}]"), node, NodeKind::Removed));
        }
        for (i, node) in b.iter().enumerate().skip(common) {
            out.push(subtree(&format!("{path}[{i}]"), node, NodeKind::Added));
        }
    }
    out
}

/// Serialización canónica de un nodo para comparar elementos de arrays.
fn canonical(node: &StructNode) -> String {
    match node {
        StructNode::Leaf(v) => format!("L{v}"),
        StructNode::Object(entries) => {
            let mut parts: Vec<String> = entries
                .iter()
                .map(|(k, v)| format!("{k}={}", canonical(v)))
                .collect();
            parts.sort();
            format!("O{{{}}}", parts.join(","))
        }
        StructNode::Array(items) => {
            format!(
                "A[{}]",
                items.iter().map(canonical).collect::<Vec<_>>().join(",")
            )
        }
    }
}

/// Subárbol completo marcado como agregado o eliminado.
fn subtree(path: &str, node: &StructNode, kind: NodeKind) -> NodeDiff {
    let (left, right) = match kind {
        NodeKind::Added => (None, Some(node.summary())),
        _ => (Some(node.summary()), None),
    };
    let children = match node {
        StructNode::Object(entries) => entries
            .iter()
            .enumerate()
            .map(|(i, (k, v))| {
                let p = if entries.len() == 1 {
                    key_path(path, k)
                } else {
                    format!("{}[{i}]", key_path(path, k))
                };
                subtree(&p, v, kind)
            })
            .collect(),
        StructNode::Array(items) => items
            .iter()
            .enumerate()
            .map(|(i, v)| subtree(&format!("{path}[{i}]"), v, kind))
            .collect(),
        StructNode::Leaf(_) => vec![],
    };
    NodeDiff {
        path: path.to_string(),
        kind,
        left,
        right,
        children,
        has_changes: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find<'a>(node: &'a NodeDiff, path: &str) -> Option<&'a NodeDiff> {
        if node.path == path {
            return Some(node);
        }
        node.children.iter().find_map(|c| find(c, path))
    }

    #[test]
    fn json_claves_reordenadas_sin_cambios() {
        let a = r#"{"z": 1, "a": {"y": true, "x": 2}}"#;
        let b = r#"{"a": {"x": 2, "y": true}, "z": 1}"#;
        let d = diff_texts(a, b, "a.json", "b.json").unwrap();
        assert_eq!(d.kind, NodeKind::Unchanged);
        assert_eq!(d.counts(), (0, 0, 0));
    }

    #[test]
    fn json_valor_modificado_con_ruta() {
        let a = r#"{"usuario": {"nombre": "Ana", "edad": 30}}"#;
        let b = r#"{"usuario": {"nombre": "Anita", "edad": 30}}"#;
        let d = diff_texts(a, b, "a.json", "b.json").unwrap();
        let n = find(&d, "$.usuario.nombre").expect("ruta del cambio");
        assert_eq!(n.kind, NodeKind::Changed);
        assert_eq!(n.left.as_deref(), Some("\"Ana\""));
        assert_eq!(n.right.as_deref(), Some("\"Anita\""));
        assert_eq!(d.counts(), (0, 0, 1));
    }

    #[test]
    fn json_nodos_agregados_y_eliminados() {
        let a = r#"{"viejo": 1, "comun": 2}"#;
        let b = r#"{"comun": 2, "nuevo": {"x": 3}}"#;
        let d = diff_texts(a, b, "a.json", "b.json").unwrap();
        assert_eq!(find(&d, "$.viejo").unwrap().kind, NodeKind::Removed);
        assert_eq!(find(&d, "$.nuevo").unwrap().kind, NodeKind::Added);
        assert_eq!(d.counts(), (1, 1, 0));
    }

    #[test]
    fn arrays_con_insercion_no_marca_todo_como_cambiado() {
        let a = r#"{"productos": [{"precio": 1}, {"precio": 2}]}"#;
        let b = r#"{"productos": [{"precio": 0}, {"precio": 1}, {"precio": 2}]}"#;
        let d = diff_texts(a, b, "a.json", "b.json").unwrap();
        assert_eq!(d.counts(), (1, 0, 0), "solo el elemento insertado");
        assert_eq!(find(&d, "$.productos[0]").unwrap().kind, NodeKind::Added);
    }

    #[test]
    fn array_precio_modificado_con_ruta() {
        let a = r#"{"productos": [{"precio": 1}, {"precio": 2}]}"#;
        let b = r#"{"productos": [{"precio": 1}, {"precio": 9}]}"#;
        let d = diff_texts(a, b, "a.json", "b.json").unwrap();
        let n = find(&d, "$.productos[1].precio").expect("ruta anidada");
        assert_eq!(n.kind, NodeKind::Changed);
    }

    #[test]
    fn yaml_y_toml_estructurales() {
        let d = diff_texts("a:\n  x: 1\n", "a:\n  x: 2\n", "a.yaml", "b.yml").unwrap();
        assert_eq!(find(&d, "$.a.x").unwrap().kind, NodeKind::Changed);
        let d = diff_texts("[t]\nx = 1\n", "[t]\nx = 2\n", "a.toml", "b.toml").unwrap();
        assert_eq!(find(&d, "$.t.x").unwrap().kind, NodeKind::Changed);
    }

    #[test]
    fn xml_atributos_y_texto() {
        let a = r#"<raiz a="1"><hijo>texto</hijo></raiz>"#;
        let b = r#"<raiz a="2"><hijo>texto</hijo></raiz>"#;
        let d = diff_texts(a, b, "a.xml", "b.xml").unwrap();
        assert_eq!(find(&d, "$.raiz.@a").unwrap().kind, NodeKind::Changed);
        assert_eq!(
            find(&d, "$.raiz.hijo.#text").unwrap().kind,
            NodeKind::Unchanged
        );
    }

    #[test]
    fn claves_duplicadas_se_emparejan_por_ocurrencia() {
        let a = r#"<r><i>1</i><i>2</i></r>"#;
        let b = r#"<r><i>1</i><i>3</i></r>"#;
        let d = diff_texts(a, b, "a.xml", "b.xml").unwrap();
        assert_eq!(d.counts(), (0, 0, 1));
    }

    #[test]
    fn formato_no_soportado_es_error() {
        assert!(diff_texts("a", "b", "a.txt", "b.txt").is_err());
        assert!(diff_texts("{}", "{}", "a.json", "b.yaml").is_err());
        assert!(diff_texts("{roto", "{}", "a.json", "b.json").is_err());
    }
}
