//! Comparación estructural de esquemas y generación de DDL canónico.
//!
//! Cada tabla se convierte en un `CREATE TABLE` normalizado (columnas por
//! posición, claves primarias por orden, índices y restricciones por nombre).
//! Dos esquemas equivalentes producen exactamente el mismo texto, de modo que
//! el resultado se puede mostrar con el motor de diff de texto de la
//! aplicación (`similar`).

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use similar::TextDiff;
use tokio_util::sync::CancellationToken;

use crate::db::{DbError, SchemaIntrospector, SchemaMeta};

/// Diferencia detectada en una tabla concreta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableChange {
    /// La tabla existe solo en el esquema izquierdo.
    OnlyLeft { table: String, ddl: String },
    /// La tabla existe solo en el esquema derecho.
    OnlyRight { table: String, ddl: String },
    /// La tabla existe en ambos lados pero su DDL canónico difiere.
    Modified {
        table: String,
        left_ddl: String,
        right_ddl: String,
    },
}

impl TableChange {
    /// Nombre de la tabla afectada.
    pub fn table(&self) -> &str {
        match self {
            TableChange::OnlyLeft { table, .. }
            | TableChange::OnlyRight { table, .. }
            | TableChange::Modified { table, .. } => table,
        }
    }
}

/// Resultado completo del diff de dos esquemas.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SchemaDiffResult {
    /// DDL canónico completo del lado izquierdo.
    pub left_ddl: String,
    /// DDL canónico completo del lado derecho.
    pub right_ddl: String,
    /// Cambios ordenados por nombre de tabla.
    pub changes: Vec<TableChange>,
}

impl SchemaDiffResult {
    /// `true` si ambos esquemas son estructuralmente idénticos.
    pub fn is_equal(&self) -> bool {
        self.changes.is_empty()
    }

    /// Tablas presentes solo a la izquierda, en orden alfabético.
    pub fn only_left_tables(&self) -> Vec<&str> {
        self.changes
            .iter()
            .filter_map(|change| match change {
                TableChange::OnlyLeft { table, .. } => Some(table.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Tablas presentes solo a la derecha, en orden alfabético.
    pub fn only_right_tables(&self) -> Vec<&str> {
        self.changes
            .iter()
            .filter_map(|change| match change {
                TableChange::OnlyRight { table, .. } => Some(table.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Tablas presentes en ambos lados con diferencias, en orden alfabético.
    pub fn modified_tables(&self) -> Vec<&str> {
        self.changes
            .iter()
            .filter_map(|change| match change {
                TableChange::Modified { table, .. } => Some(table.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Diff unificado de los DDL canónicos, listo para mostrarse con el mismo
    /// visor que usa la comparación de archivos.
    pub fn unified_diff(&self) -> String {
        // Deadline para que un esquema enorme no congele la interfaz.
        TextDiff::configure()
            .deadline(Instant::now() + Duration::from_millis(300))
            .diff_lines(&self.left_ddl, &self.right_ddl)
            .unified_diff()
            .context_radius(3)
            .header("izquierda", "derecha")
            .to_string()
    }
}

/// Compara dos esquemas ya introspeccionados.
pub fn diff_schemas(left: &SchemaMeta, right: &SchemaMeta) -> SchemaDiffResult {
    let names: BTreeSet<&str> = left
        .tables
        .keys()
        .chain(right.tables.keys())
        .map(String::as_str)
        .collect();

    let mut changes = Vec::new();
    for name in names {
        match (left.tables.get(name), right.tables.get(name)) {
            (Some(left_table), Some(right_table)) => {
                let left_ddl = left_table.canonical_ddl();
                let right_ddl = right_table.canonical_ddl();
                if left_ddl != right_ddl {
                    changes.push(TableChange::Modified {
                        table: name.to_string(),
                        left_ddl,
                        right_ddl,
                    });
                }
            }
            (Some(left_table), None) => changes.push(TableChange::OnlyLeft {
                table: name.to_string(),
                ddl: left_table.canonical_ddl(),
            }),
            (None, Some(right_table)) => changes.push(TableChange::OnlyRight {
                table: name.to_string(),
                ddl: right_table.canonical_ddl(),
            }),
            (None, None) => {}
        }
    }

    SchemaDiffResult {
        left_ddl: left.canonical_ddl(),
        right_ddl: right.canonical_ddl(),
        changes,
    }
}

/// Introspecciona ambos lados en paralelo y devuelve su diff de esquema.
pub async fn diff_introspectors(
    left: &dyn SchemaIntrospector,
    right: &dyn SchemaIntrospector,
    schema: &str,
    cancel: &CancellationToken,
) -> Result<SchemaDiffResult, DbError> {
    let (left_meta, right_meta) = tokio::try_join!(
        left.introspect_schema(schema, cancel),
        right.introspect_schema(schema, cancel),
    )?;
    Ok(diff_schemas(&left_meta, &right_meta))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::introspect::sqlite::SqliteIntrospector;
    use crate::db::TableKind;
    use sqlx::sqlite::SqlitePoolOptions;

    /// Crea una base SQLite en memoria con el DDL indicado y devuelve su
    /// introspector. Se usa una sola conexión para que todas las sentencias
    /// compartan la misma base en memoria.
    pub(super) async fn memory_db(ddl: &str) -> SqliteIntrospector {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("conectar SQLite en memoria");
        for statement in ddl.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            sqlx::query(sqlx::AssertSqlSafe(statement))
                .execute(&pool)
                .await
                .expect("ejecutar DDL de prueba");
        }
        SqliteIntrospector::from_pool(pool)
    }

    pub(super) async fn introspect(introspector: &SqliteIntrospector) -> SchemaMeta {
        introspector
            .introspect_schema("main", &CancellationToken::new())
            .await
            .expect("introspección de prueba")
    }

    #[tokio::test]
    async fn esquemas_iguales_no_producen_cambios() {
        let ddl = "CREATE TABLE usuarios (\
                       id INTEGER PRIMARY KEY,\
                       email TEXT NOT NULL,\
                       activo INTEGER NOT NULL DEFAULT 1\
                   );\
                   CREATE UNIQUE INDEX idx_usuarios_email ON usuarios (email);";

        let left = memory_db(ddl).await;
        let right = memory_db(ddl).await;
        let result = diff_schemas(&introspect(&left).await, &introspect(&right).await);

        assert!(
            result.is_equal(),
            "cambios inesperados: {:?}",
            result.changes
        );
        assert_eq!(result.left_ddl, result.right_ddl);
        assert!(result.left_ddl.contains("CREATE TABLE \"usuarios\""));
        assert!(result.left_ddl.contains("PRIMARY KEY (\"id\")"));
        assert!(result
            .left_ddl
            .contains("UNIQUE INDEX \"idx_usuarios_email\""));
    }

    #[tokio::test]
    async fn tabla_faltante_se_reporta_en_el_lado_correcto() {
        let left = memory_db("CREATE TABLE usuarios (id INTEGER PRIMARY KEY);").await;
        let right = memory_db(
            "CREATE TABLE usuarios (id INTEGER PRIMARY KEY);\
             CREATE TABLE pedidos (id INTEGER PRIMARY KEY);",
        )
        .await;
        let result = diff_schemas(&introspect(&left).await, &introspect(&right).await);

        assert_eq!(result.only_right_tables(), vec!["pedidos"]);
        assert!(result.only_left_tables().is_empty());
        assert!(result.modified_tables().is_empty());
        assert_eq!(result.changes.len(), 1);
        assert!(matches!(
            &result.changes[0],
            TableChange::OnlyRight { table, .. } if table == "pedidos"
        ));

        // El mismo par invertido debe reportar la tabla como solo izquierda.
        let reverse = diff_schemas(&introspect(&right).await, &introspect(&left).await);
        assert_eq!(reverse.only_left_tables(), vec!["pedidos"]);
    }

    #[tokio::test]
    async fn columna_alterada_marca_la_tabla_como_modificada() {
        let left = memory_db("CREATE TABLE usuarios (id INTEGER PRIMARY KEY, email TEXT);").await;
        let right =
            memory_db("CREATE TABLE usuarios (id INTEGER PRIMARY KEY, email VARCHAR(255));").await;
        let result = diff_schemas(&introspect(&left).await, &introspect(&right).await);

        assert_eq!(result.modified_tables(), vec!["usuarios"]);
        assert_eq!(result.changes.len(), 1);
        match &result.changes[0] {
            TableChange::Modified {
                table,
                left_ddl,
                right_ddl,
            } => {
                assert_eq!(table, "usuarios");
                assert!(left_ddl.contains("\"email\" TEXT"));
                assert!(right_ddl.contains("\"email\" VARCHAR(255)"));
                assert_ne!(left_ddl, right_ddl);
            }
            other => panic!("se esperaba una tabla modificada, se obtuvo {other:?}"),
        }
        assert!(result.unified_diff().contains("VARCHAR(255)"));
    }

    #[tokio::test]
    async fn indice_distinto_marca_la_tabla_como_modificada() {
        let base = "CREATE TABLE usuarios (id INTEGER PRIMARY KEY, email TEXT NOT NULL);";
        let left = memory_db(&format!(
            "{base} CREATE UNIQUE INDEX idx_email ON usuarios (email);"
        ))
        .await;
        let right = memory_db(&format!(
            "{base} CREATE INDEX idx_email ON usuarios (email);"
        ))
        .await;
        let result = diff_schemas(&introspect(&left).await, &introspect(&right).await);

        assert_eq!(result.modified_tables(), vec!["usuarios"]);
        assert!(result.left_ddl.contains("UNIQUE INDEX \"idx_email\""));
        assert!(!result.right_ddl.contains("UNIQUE INDEX \"idx_email\""));
        assert!(result.right_ddl.contains("INDEX \"idx_email\""));
    }

    #[tokio::test]
    async fn indice_unico_automatico_usa_nombre_canonico() {
        let left =
            memory_db("CREATE TABLE usuarios (id INTEGER PRIMARY KEY, email TEXT UNIQUE);").await;
        let right =
            memory_db("CREATE TABLE usuarios (id INTEGER PRIMARY KEY, email TEXT UNIQUE);").await;
        let result = diff_schemas(&introspect(&left).await, &introspect(&right).await);

        assert!(
            result.is_equal(),
            "cambios inesperados: {:?}",
            result.changes
        );
        assert!(!result.left_ddl.contains("sqlite_autoindex_"));
        assert!(result.left_ddl.contains("UNIQUE INDEX \"uq_email\""));
    }

    #[tokio::test]
    async fn introspecciona_vistas_y_claves_foraneas() {
        let db = memory_db(
            "CREATE TABLE usuarios (id INTEGER PRIMARY KEY);\
             CREATE TABLE pedidos (\
                 id INTEGER PRIMARY KEY,\
                 usuario_id INTEGER NOT NULL REFERENCES usuarios(id) ON DELETE CASCADE\
             );\
             CREATE VIEW v_pedidos AS SELECT id FROM pedidos;",
        )
        .await;
        let meta = introspect(&db).await;

        let view = meta
            .tables
            .get("v_pedidos")
            .expect("vista introspeccionada");
        assert_eq!(view.kind, TableKind::View);
        assert!(view.definition.is_some());

        let pedidos = meta.tables.get("pedidos").expect("tabla introspeccionada");
        assert_eq!(pedidos.constraints.len(), 1);
        let constraint = pedidos
            .constraints
            .values()
            .next()
            .expect("restricción foránea");
        assert_eq!(constraint.columns, vec!["usuario_id"]);
        assert_eq!(constraint.referenced_table, "usuarios");
        assert_eq!(constraint.referenced_columns, vec!["id"]);
        assert_eq!(constraint.on_delete.as_deref(), Some("CASCADE"));
    }

    #[tokio::test]
    async fn lista_esquemas_incluye_main() {
        let db = memory_db("CREATE TABLE t (id INTEGER PRIMARY KEY);").await;
        let schemas = db.list_schemas().await.expect("listar esquemas");
        assert!(schemas.iter().any(|schema| schema == "main"));
    }
}

#[cfg(test)]
mod advanced_tests {
    use super::tests_support::*;
    use super::*;
    use crate::db::model::CanonicalType;

    #[tokio::test]
    async fn sqlite_no_pierde_collation_generadas_ni_checks() {
        let ddl = "CREATE TABLE t (\
                       id INTEGER PRIMARY KEY AUTOINCREMENT,\
                       name TEXT COLLATE NOCASE,\
                       doble INTEGER GENERATED ALWAYS AS (id * 2) STORED,\
                       CONSTRAINT ck_positivo CHECK (id > 0)\
                   );";
        let db = memory_db(ddl).await;
        let meta = introspect(&db).await;
        let table = meta.tables.get("t").expect("tabla t");
        let ddl = table.canonical_ddl();

        assert!(ddl.contains("AUTO_INCREMENT"));
        assert!(ddl.contains("COLLATE NOCASE"));
        assert!(ddl.contains("GENERATED ALWAYS AS (id * 2) STORED"));
        assert!(ddl.contains("CONSTRAINT \"ck_positivo\" CHECK (id > 0)"));
        assert!(table.extras.checks.contains_key("ck_positivo"));
        assert!(table.extras.primary_key_name.is_none());
    }

    #[tokio::test]
    async fn sqlite_detecta_indices_por_expresion_y_parciales() {
        let ddl = "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT, active INTEGER);\
                   CREATE INDEX ix_lower ON t (lower(name) DESC) WHERE active = 1;";
        let left = memory_db(ddl).await;
        let right = memory_db(ddl).await;
        let left_meta = introspect(&left).await;
        let right_meta = introspect(&right).await;
        assert!(diff_schemas(&left_meta, &right_meta).is_equal());

        let table = left_meta.tables.get("t").expect("tabla t");
        let index = table.indexes.get("ix_lower").expect("índice");
        assert_eq!(index.predicate.as_deref(), Some("active = 1"));
        assert!(index.columns[0].descending);
        assert!(index.columns[0].expression.as_deref().is_some());
        let canonical = table.canonical_ddl();
        assert!(canonical.contains("WHERE active = 1"));
        assert!(canonical.contains("DESC"));
    }

    #[tokio::test]
    async fn sqlite_una_collation_distinta_marca_diferencia() {
        let left = memory_db("CREATE TABLE t (name TEXT COLLATE NOCASE);").await;
        let right = memory_db("CREATE TABLE t (name TEXT COLLATE BINARY);").await;
        let result = diff_schemas(&introspect(&left).await, &introspect(&right).await);
        assert_eq!(result.modified_tables(), vec!["t"]);
        assert!(result.left_ddl.contains("COLLATE NOCASE"));
        assert!(result.right_ddl.contains("COLLATE BINARY"));
    }

    #[tokio::test]
    async fn un_check_distinto_no_se_considera_igual() {
        let left = memory_db("CREATE TABLE t (id INTEGER CHECK (id > 0));").await;
        let right = memory_db("CREATE TABLE t (id INTEGER CHECK (id >= 0));").await;
        let result = diff_schemas(&introspect(&left).await, &introspect(&right).await);
        assert_eq!(result.modified_tables(), vec!["t"]);
    }

    #[tokio::test]
    async fn tipos_desconocidos_conservan_su_texto() {
        let left = memory_db("CREATE TABLE t (g GEOMETRY, u UINT64);").await;
        let right = memory_db("CREATE TABLE t (g GEOMETRY, u UINT64);").await;
        let result = diff_schemas(&introspect(&left).await, &introspect(&right).await);
        assert!(result.is_equal());
        let table = introspect(&left)
            .await
            .tables
            .get("t")
            .cloned()
            .expect("tabla");
        assert!(table.columns.iter().any(
            |column| matches!(&column.data_type, CanonicalType::Unknown(raw) if raw == "GEOMETRY")
        ));
    }
}

#[cfg(test)]
mod tests_support {
    pub(super) use super::tests::{introspect, memory_db};
}
