//! Errores accionables del módulo de bases de datos.

/// Error producido por cualquier operación del comparador de bases de datos.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("Error de conexión a base de datos: {0}")]
    Connection(String),
    #[error("Error de túnel SSH ({host}:{port}): {reason}")]
    SshTunnel {
        host: String,
        port: u16,
        reason: String,
    },
    #[error("Error de almacén de credenciales: {0}")]
    Keyring(String),
    #[error("Error de perfil de conexión: {0}")]
    Profile(String),
    #[error("Error de comparación de datos: {0}")]
    DataDiff(String),
    #[error("Error de generación de SQL de sincronización: {0}")]
    SyncGen(String),
    #[error("Error de consulta SQL: {0}")]
    Sql(#[from] sqlx::Error),
    #[error("La tabla '{table}' no posee Primary Key ni clave única seleccionada")]
    MissingPrimaryKey { table: String },
    #[error(
        "Ordenamiento inconsistente detectado en '{table}' (posible diferencia de collation en PK de texto)"
    )]
    SortOrderViolation { table: String },
    #[error("Operación cancelada por el usuario")]
    Cancelled,
}
