//! Errores accionables del módulo de bases de datos.

use std::fmt;

/// Error producido por cualquier operación del comparador de bases de datos.
#[derive(Debug)]
pub enum DbError {
    Connection(String),
    SshTunnel {
        host: String,
        port: u16,
        reason: String,
    },
    Keyring(String),
    Profile(String),
    DataDiff(String),
    SyncGen(String),
    Sql(sqlx::Error),
    MissingPrimaryKey { table: String },
    SortOrderViolation { table: String },
    Cancelled,
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DbError::Connection(reason) => write!(
                f,
                "{}",
                crate::trf!("Error de conexión a base de datos: {}", _0 = reason)
            ),
            DbError::SshTunnel {
                host,
                port,
                reason,
            } => write!(
                f,
                "{}",
                crate::trf!(
                    "Error de túnel SSH ({host}:{port}): {reason}",
                    host = host,
                    port = port,
                    reason = reason
                )
            ),
            DbError::Keyring(reason) => write!(
                f,
                "{}",
                crate::trf!("Error de almacén de credenciales: {}", _0 = reason)
            ),
            DbError::Profile(reason) => write!(
                f,
                "{}",
                crate::trf!("Error de perfil de conexión: {}", _0 = reason)
            ),
            DbError::DataDiff(reason) => write!(
                f,
                "{}",
                crate::trf!("Error de comparación de datos: {}", _0 = reason)
            ),
            DbError::SyncGen(reason) => write!(
                f,
                "{}",
                crate::trf!("Error de generación de SQL de sincronización: {}", _0 = reason)
            ),
            DbError::Sql(error) => write!(
                f,
                "{}",
                crate::trf!("Error de consulta SQL: {}", _0 = error)
            ),
            DbError::MissingPrimaryKey { table } => write!(
                f,
                "{}",
                crate::trf!(
                    "La tabla '{table}' no posee Primary Key ni clave única seleccionada",
                    table = table
                )
            ),
            DbError::SortOrderViolation { table } => write!(
                f,
                "{}",
                crate::trf!(
                    "Ordenamiento inconsistente detectado en '{table}' (posible diferencia de collation en PK de texto)",
                    table = table
                )
            ),
            DbError::Cancelled => f.write_str(crate::i18n::tr("Operación cancelada por el usuario")),
        }
    }
}

impl std::error::Error for DbError {}

impl From<sqlx::Error> for DbError {
    fn from(error: sqlx::Error) -> Self {
        DbError::Sql(error)
    }
}
