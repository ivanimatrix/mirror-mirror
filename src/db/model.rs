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
            CanonicalType::TimestampUtc => "TIMESTAMP".to_string(),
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
        line
    }
}

/// Índice (único o no) de una tabla.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    /// Nombre canónico. Para índices automáticos de `UNIQUE` se usa
    /// `UNIQUE(<columnas>)` para no depender de nombres generados por el motor.
    pub name: String,
    pub unique: bool,
    pub columns: Vec<String>,
    /// Índice parcial (`WHERE ...`). La expresión exacta se añade en una fase
    /// posterior; aquí solo se marca para no ocultar la diferencia.
    pub partial: bool,
}

impl Index {
    /// Línea canónica del índice dentro de un `CREATE TABLE`.
    pub fn canonical_line(&self) -> String {
        let kind = if self.unique { "UNIQUE INDEX" } else { "INDEX" };
        let columns = self
            .columns
            .iter()
            .map(|c| quote_ident(c))
            .collect::<Vec<_>>()
            .join(", ");
        let mut line = format!("{kind} {} ({columns})", quote_ident(&self.name));
        if self.partial {
            line.push_str(" /* partial */");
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
            .map(|column| format!("    {}", column.canonical_line()))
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

        for index in self.indexes.values() {
            lines.push(format!("    {}", index.canonical_line()));
        }
        for constraint in self.constraints.values() {
            lines.push(format!("    {}", constraint.canonical_line()));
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
