//! Modelo canónico y normalización de esquemas y valores.
//!
//! El objetivo es que dos motores (o versiones) distintas produzcan el mismo
//! texto para un esquema equivalente: `INT(11)` y `INT` deben coincidir, y
//! `10.50` y `10.5` también. Todo el orden de tablas, columnas e índices es
//! determinista (`BTreeMap` / orden explícito) para que los diffs sean estables.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Motor de base de datos soportado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum DbEngine {
    Postgres,
    MySql,
    Sqlite,
}

impl DbEngine {
    /// Nombre legible del motor.
    pub fn name(self) -> &'static str {
        match self {
            DbEngine::Postgres => "PostgreSQL",
            DbEngine::MySql => "MySQL",
            DbEngine::Sqlite => "SQLite",
        }
    }
}

/// Tipo de dato normalizado entre motores.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CanonicalType {
    Int8,
    Int16,
    Int32,
    Int64,
    /// Enteros sin signo de MySQL/MariaDB. Se mantienen separados de los
    /// signed para no comparar capacidades distintas como iguales.
    UnsignedInt8,
    UnsignedInt16,
    UnsignedInt32,
    UnsignedInt64,
    Decimal {
        precision: Option<u32>,
        scale: Option<u32>,
    },
    Float32,
    Float64,
    Boolean,
    Varchar(Option<u32>),
    Text,
    Blob,
    Date,
    Time,
    /// `TIMESTAMP`/`DATETIME` sin zona horaria: se compara el valor de reloj.
    Timestamp,
    /// `TIMESTAMPTZ`/`TIMESTAMP`: instante normalizado a UTC.
    TimestampUtc,
    Json,
    Uuid,
    Unknown(String),
}

impl CanonicalType {
    /// Representación textual canónica usada en el DDL normalizado.
    pub fn canonical_name(&self) -> String {
        match self {
            CanonicalType::Int8 => "INT8".to_string(),
            CanonicalType::Int16 => "INT16".to_string(),
            CanonicalType::Int32 => "INT32".to_string(),
            CanonicalType::Int64 => "INT64".to_string(),
            CanonicalType::UnsignedInt8 => "UINT8".to_string(),
            CanonicalType::UnsignedInt16 => "UINT16".to_string(),
            CanonicalType::UnsignedInt32 => "UINT32".to_string(),
            CanonicalType::UnsignedInt64 => "UINT64".to_string(),
            CanonicalType::Decimal {
                precision: Some(p),
                scale: Some(s),
            } => format!("DECIMAL({p},{s})"),
            CanonicalType::Decimal {
                precision: Some(p),
                scale: None,
            } => format!("DECIMAL({p})"),
            CanonicalType::Decimal { .. } => "DECIMAL".to_string(),
            CanonicalType::Float32 => "FLOAT32".to_string(),
            CanonicalType::Float64 => "FLOAT64".to_string(),
            CanonicalType::Boolean => "BOOLEAN".to_string(),
            CanonicalType::Varchar(Some(n)) => format!("VARCHAR({n})"),
            CanonicalType::Varchar(None) => "VARCHAR".to_string(),
            CanonicalType::Text => "TEXT".to_string(),
            CanonicalType::Blob => "BLOB".to_string(),
            CanonicalType::Date => "DATE".to_string(),
            CanonicalType::Time => "TIME".to_string(),
            CanonicalType::Timestamp => "TIMESTAMP".to_string(),
            CanonicalType::TimestampUtc => "TIMESTAMPTZ".to_string(),
            CanonicalType::Json => "JSON".to_string(),
            CanonicalType::Uuid => "UUID".to_string(),
            CanonicalType::Unknown(raw) => format!("UNKNOWN({raw})"),
        }
    }
}

/// Valor normalizado de una celda, apto para comparación y hashing.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CanonicalValue {
    Null,
    Bool(bool),
    Int(i128),
    /// Normalizado con `.normalized()` para que `10.50 == 10.5`.
    Decimal(bigdecimal::BigDecimal),
    /// Bits canónicos IEEE-754: `-0.0` normalizado a `+0.0` (0u64); `NaN`
    /// normalizado a un único patrón de bits.
    FloatBits(u64),
    Text(Box<str>),
    Bytes(Box<[u8]>),
    /// Para BLOBs > 64 KB: evita saturar RAM almacenando solo tamaño y hash.
    LargeBlob {
        byte_len: u64,
        hash: [u8; 32],
    },
    /// BLOB grande en modo «solo tamaño»: el contenido no se comparó.
    LargeBlobSize {
        byte_len: u64,
    },
    /// Microsegundos desde UNIX_EPOCH en UTC.
    TimestampMicros(i64),
}

/// Normaliza un `f64` a bits canónicos: `-0.0 == +0.0` y un único `NaN`.
pub fn normalize_f64(v: f64) -> u64 {
    if v.is_nan() {
        0x7ff8_0000_0000_0000
    } else if v == 0.0 {
        0
    } else {
        v.to_bits()
    }
}

/// Cita un identificador SQL con comillas dobles, duplicando las internas.
///
/// Es válido para PostgreSQL, SQLite y, en general, para cualquier motor que
/// acepte identificadores entrecomillados.
pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Colapsa los espacios en blanco de una expresión SQL para compararla de
/// forma estable (mismo texto, distinto formato).
pub fn normalize_sql(sql: &str) -> String {
    sql.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Tipo de objeto de esquema.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TableKind {
    Table,
    View,
}

/// Generación de identidad de una columna (PostgreSQL).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Identity {
    /// `GENERATED ALWAYS AS IDENTITY`.
    Always,
    /// `GENERATED BY DEFAULT AS IDENTITY`.
    ByDefault,
}

/// Columna generada a partir de una expresión.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedColumn {
    pub expression: String,
    /// `true` para `STORED`, `false` para `VIRTUAL`.
    pub stored: bool,
}

/// Metadatos avanzados de una columna que no forman parte de su tipo.
///
/// Se guardan aparte para que el modelo de datos de comparación siga siendo
/// pequeño y para que añadir un motor no obligue a tocar cada columna.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ColumnMeta {
    pub auto_increment: bool,
    pub identity: Option<Identity>,
    pub generated: Option<GeneratedColumn>,
    pub collation: Option<String>,
    /// MySQL: `ON UPDATE CURRENT_TIMESTAMP`.
    pub on_update: Option<String>,
}

impl ColumnMeta {
    /// `true` si no aporta información (para omitir líneas en el DDL).
    pub fn is_empty(&self) -> bool {
        !self.auto_increment
            && self.identity.is_none()
            && self.generated.is_none()
            && self.collation.is_none()
            && self.on_update.is_none()
    }
}

/// Restricción `CHECK`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckConstraint {
    pub name: String,
    pub expression: String,
    /// PostgreSQL 18 permite `NOT ENFORCED`; el resto siempre cumple.
    pub enforced: bool,
}

/// Metadatos de tabla que no encajan en columnas, índices o claves foráneas.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableExtras {
    pub column_meta: BTreeMap<String, ColumnMeta>,
    pub checks: BTreeMap<String, CheckConstraint>,
    /// Nombre de la restricción PRIMARY KEY, si el motor lo expone.
    pub primary_key_name: Option<String>,
    /// Características que el introspector no pudo leer con fiabilidad.
    ///
    /// Se emiten en el DDL canónico para que dos esquemas no se consideren
    /// iguales cuando falta información en ambos lados.
    pub unverified: std::collections::BTreeSet<String>,
    /// Huella del DDL original cuando hay información no verificable. Evita
    /// que dos definiciones distintas con la misma carencia se vean iguales.
    pub raw_fingerprint: Option<String>,
}

/// Columna de una tabla o vista.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    /// Posición original (`PRAGMA table_info.cid` / `ordinal_position`).
    pub ordinal: u32,
    pub data_type: CanonicalType,
    pub nullable: bool,
    /// Expresión de `DEFAULT`, ya normalizada, si existe.
    pub default: Option<String>,
    /// Posición 1-based dentro de la PRIMARY KEY; 0 si no forma parte de ella.
    pub primary_key_position: u32,
}

impl Column {
    /// `true` si la columna pertenece a la clave primaria.
    pub fn is_primary_key(&self) -> bool {
        self.primary_key_position > 0
    }

    /// Línea canónica de la columna dentro de un `CREATE TABLE`.
    pub fn canonical_line(&self) -> String {
        self.canonical_line_with(None)
    }

    /// Línea canónica incluyendo metadatos avanzados de la columna.
    pub fn canonical_line_with(&self, meta: Option<&ColumnMeta>) -> String {
        let mut line = format!(
            "{} {}",
            quote_ident(&self.name),
            self.data_type.canonical_name()
        );
        if !self.nullable {
            line.push_str(" NOT NULL");
        }
        if let Some(default) = &self.default {
            line.push_str(" DEFAULT ");
            line.push_str(&normalize_sql(default));
        }
        if let Some(meta) = meta {
            if let Some(collation) = &meta.collation {
                line.push_str(" COLLATE ");
                line.push_str(&normalize_sql(collation));
            }
            if let Some(generated) = &meta.generated {
                line.push_str(" GENERATED ALWAYS AS (");
                line.push_str(&normalize_sql(&generated.expression));
                line.push(')');
                line.push_str(if generated.stored {
                    " STORED"
                } else {
                    " VIRTUAL"
                });
            }
            if meta.auto_increment {
                line.push_str(" AUTO_INCREMENT");
            }
            if let Some(identity) = meta.identity {
                line.push_str(match identity {
                    Identity::Always => " GENERATED ALWAYS AS IDENTITY",
                    Identity::ByDefault => " GENERATED BY DEFAULT AS IDENTITY",
                });
            }
            if let Some(on_update) = &meta.on_update {
                line.push_str(" ON UPDATE ");
                line.push_str(&normalize_sql(on_update));
            }
        }
        line
    }
}

/// Origen de un índice: declarado como índice o generado por `UNIQUE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IndexOrigin {
    #[default]
    Index,
    UniqueConstraint,
}

/// Elemento de un índice: columna o expresión, con orden.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexColumn {
    pub name: Option<String>,
    pub expression: Option<String>,
    pub descending: bool,
    pub nulls_first: Option<bool>,
    /// Longitud de prefijo (`col(10)` en MySQL).
    pub prefix_length: Option<u32>,
}

impl IndexColumn {
    pub fn column(name: impl Into<String>) -> Self {
        Self {
            name: Some(name.into()),
            expression: None,
            descending: false,
            nulls_first: None,
            prefix_length: None,
        }
    }

    pub fn expression(expression: impl Into<String>) -> Self {
        Self {
            name: None,
            expression: Some(expression.into()),
            descending: false,
            nulls_first: None,
            prefix_length: None,
        }
    }

    /// Nombre de columna, si el elemento no es una expresión.
    pub fn column_name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Texto canónico del elemento.
    pub fn canonical(&self) -> String {
        let mut text = match (&self.name, &self.expression) {
            (Some(name), _) => quote_ident(name),
            (None, Some(expression)) => format!("({})", normalize_sql(expression)),
            (None, None) => "<desconocido>".to_string(),
        };
        if let Some(length) = self.prefix_length {
            text.push_str(&format!("({length})"));
        }
        if self.descending {
            text.push_str(" DESC");
        }
        if let Some(nulls_first) = self.nulls_first {
            // El orden de NULL por defecto depende de ASC/DESC; solo se
            // explicita cuando cambia el comportamiento nativo.
            let is_default = nulls_first == self.descending;
            if !is_default {
                text.push_str(if nulls_first {
                    " NULLS FIRST"
                } else {
                    " NULLS LAST"
                });
            }
        }
        text
    }

    /// `true` si corresponde a una columna concreta.
    pub fn is_column(&self, column: &str) -> bool {
        self.name.as_deref() == Some(column)
    }
}

/// Índice (único o no) de una tabla.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    /// Nombre canónico. Para índices automáticos de `UNIQUE` se usa
    /// `uq_<columnas>` para no depender de nombres generados por el motor.
    pub name: String,
    pub unique: bool,
    pub columns: Vec<IndexColumn>,
    /// Expresión `WHERE` de un índice parcial.
    pub predicate: Option<String>,
    /// Método de acceso (`btree`, `hash`, `gin`, `BTREE`, ...).
    pub method: Option<String>,
    /// Columnas `INCLUDE` (covering index de PostgreSQL).
    pub include: Vec<String>,
    pub origin: IndexOrigin,
}

impl Index {
    /// `true` si el índice tiene una cláusula `WHERE`.
    pub fn is_partial(&self) -> bool {
        self.predicate.is_some()
    }

    /// Nombres de columnas simples (las expresiones se omiten).
    pub fn column_names(&self) -> Vec<&str> {
        self.columns
            .iter()
            .filter_map(|column| column.column_name())
            .collect()
    }

    /// Línea canónica del índice dentro de un `CREATE TABLE`.
    pub fn canonical_line(&self) -> String {
        let kind = if self.unique { "UNIQUE INDEX" } else { "INDEX" };
        let columns = self
            .columns
            .iter()
            .map(IndexColumn::canonical)
            .collect::<Vec<_>>()
            .join(", ");
        let mut line = format!("{kind} {}", quote_ident(&self.name));
        if let Some(method) = &self.method {
            // B-tree es el método por defecto en los tres motores.
            if !method.eq_ignore_ascii_case("btree") {
                line.push_str(" USING ");
                line.push_str(&normalize_sql(method));
            }
        }
        line.push_str(&format!(" ({columns})"));
        if !self.include.is_empty() {
            let include = self
                .include
                .iter()
                .map(|column| quote_ident(column))
                .collect::<Vec<_>>()
                .join(", ");
            line.push_str(&format!(" INCLUDE ({include})"));
        }
        if let Some(predicate) = &self.predicate {
            line.push_str(" WHERE ");
            line.push_str(&normalize_sql(predicate));
        }
        line
    }
}

/// Restricción de clave foránea.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Constraint {
    pub name: String,
    pub columns: Vec<String>,
    pub referenced_table: String,
    pub referenced_columns: Vec<String>,
    pub on_delete: Option<String>,
    pub on_update: Option<String>,
    /// `MATCH FULL` / `MATCH PARTIAL` / `MATCH SIMPLE`.
    pub match_type: Option<String>,
    pub deferrable: bool,
    pub initially_deferred: bool,
}

impl Constraint {
    /// Línea canónica de la restricción dentro de un `CREATE TABLE`.
    pub fn canonical_line(&self) -> String {
        let columns = self
            .columns
            .iter()
            .map(|c| quote_ident(c))
            .collect::<Vec<_>>()
            .join(", ");
        let mut line = format!(
            "FOREIGN KEY ({columns}) REFERENCES {}",
            quote_ident(&self.referenced_table)
        );
        if !self.referenced_columns.is_empty() {
            let referenced = self
                .referenced_columns
                .iter()
                .map(|c| quote_ident(c))
                .collect::<Vec<_>>()
                .join(", ");
            line.push_str(&format!(" ({referenced})"));
        }
        if let Some(action) = &self.on_delete {
            if !action.eq_ignore_ascii_case("NO ACTION") {
                line.push_str(" ON DELETE ");
                line.push_str(&normalize_sql(action));
            }
        }
        if let Some(action) = &self.on_update {
            if !action.eq_ignore_ascii_case("NO ACTION") {
                line.push_str(" ON UPDATE ");
                line.push_str(&normalize_sql(action));
            }
        }
        if let Some(match_type) = &self.match_type {
            if !match_type.eq_ignore_ascii_case("SIMPLE") {
                line.push_str(" MATCH ");
                line.push_str(&normalize_sql(match_type));
            }
        }
        if self.deferrable {
            line.push_str(" DEFERRABLE");
            if self.initially_deferred {
                line.push_str(" INITIALLY DEFERRED");
            }
        }
        line
    }
}

/// Tabla o vista de un esquema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub name: String,
    pub kind: TableKind,
    pub columns: Vec<Column>,
    pub indexes: BTreeMap<String, Index>,
    pub constraints: BTreeMap<String, Constraint>,
    /// Información avanzada de columnas, CHECK y limitaciones del introspector.
    pub extras: TableExtras,
    /// Definición original de una vista (`sqlite_master.sql`), si aplica.
    pub definition: Option<String>,
}

impl Table {
    /// Genera el DDL canónico normalizado de la tabla o vista.
    ///
    /// El orden es determinista: columnas por posición original, claves
    /// primarias por posición, índices y restricciones por nombre.
    pub fn canonical_ddl(&self) -> String {
        if self.kind == TableKind::View {
            let definition = self
                .definition
                .as_deref()
                .map(normalize_sql)
                .unwrap_or_default();
            return format!("-- Vista: {}\n{definition}\n", self.name);
        }

        let mut columns: Vec<&Column> = self.columns.iter().collect();
        columns.sort_by_key(|c| c.ordinal);

        let mut lines: Vec<String> = columns
            .iter()
            .map(|column| {
                let meta = self.extras.column_meta.get(&column.name);
                format!("    {}", column.canonical_line_with(meta))
            })
            .collect();

        let mut primary_key: Vec<&Column> = self
            .columns
            .iter()
            .filter(|column| column.is_primary_key())
            .collect();
        primary_key.sort_by_key(|column| column.primary_key_position);
        if !primary_key.is_empty() {
            let names = primary_key
                .iter()
                .map(|column| quote_ident(&column.name))
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!("    PRIMARY KEY ({names})"));
        }

        for check in self.extras.checks.values() {
            let mut line = format!("    CONSTRAINT {} CHECK (", quote_ident(&check.name));
            line.push_str(&normalize_sql(&check.expression));
            line.push(')');
            if !check.enforced {
                line.push_str(" NOT ENFORCED");
            }
            lines.push(line);
        }
        for index in self.indexes.values() {
            lines.push(format!("    {}", index.canonical_line()));
        }
        for constraint in self.constraints.values() {
            lines.push(format!("    {}", constraint.canonical_line()));
        }
        for feature in &self.extras.unverified {
            lines.push(format!("    -- SIN VERIFICAR: {feature}"));
        }
        if let Some(fingerprint) = &self.extras.raw_fingerprint {
            lines.push(format!("    -- Huella DDL original: {fingerprint}"));
        }

        format!(
            "CREATE TABLE {} (\n{}\n);\n",
            quote_ident(&self.name),
            lines.join(",\n")
        )
    }
}

/// Esquema con sus tablas, ordenadas por nombre.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Schema {
    pub name: String,
    pub tables: BTreeMap<String, Table>,
}

/// Catálogo completo (conjunto de esquemas).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Catalog {
    pub schemas: BTreeMap<String, Schema>,
}

/// Resultado de introspección de un esquema concreto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaMeta {
    pub engine: DbEngine,
    pub schema: String,
    pub tables: BTreeMap<String, Table>,
}

impl SchemaMeta {
    /// DDL canónico de todas las tablas, en orden alfabético.
    pub fn canonical_ddl(&self) -> String {
        let mut out = String::new();
        for table in self.tables.values() {
            out.push_str(&table.canonical_ddl());
            out.push('\n');
        }
        out
    }
}
