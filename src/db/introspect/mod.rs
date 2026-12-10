//! Introspección de esquemas por motor de base de datos.
//!
//! Incluye SQLite (`sqlite_master` + `PRAGMA`), PostgreSQL
//! (`information_schema` + `pg_catalog`) y MySQL 5.6+/8/MariaDB
//! (`information_schema`). Los pools se abren siempre en solo lectura.

pub mod mysql;
pub mod postgres;
pub mod sqlite;

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::db::connection::{DbPool, DbPoolInner, SshTunnelGuard};
use crate::db::profile::DbProfile;
use crate::db::{DbError, SchemaMeta};

/// Fuente de metadatos de esquema para un motor concreto.
///
/// Las implementaciones deben ser seguras para usarse desde varias tareas
/// (`Send + Sync`) y respetar la cancelación cooperativa en cada operación de
/// I/O.
#[async_trait]
pub trait SchemaIntrospector: Send + Sync {
    /// Esquemas disponibles en la base de datos (en SQLite, habitualmente
    /// solo `main`).
    async fn list_schemas(&self) -> Result<Vec<String>, DbError>;

    /// Metadatos completos del esquema indicado.
    async fn introspect_schema(
        &self,
        schema: &str,
        cancel: &CancellationToken,
    ) -> Result<SchemaMeta, DbError>;
}

/// Introspector ya conectado, listo para usarse con cualquier motor.
///
/// Mantiene vivo el [`SshTunnelGuard`] mientras dure la conexión.
pub struct DbIntrospector {
    inner: IntrospectorKind,
    _tunnel: Option<SshTunnelGuard>,
}

enum IntrospectorKind {
    Postgres(postgres::PostgresIntrospector),
    MySql(mysql::MySqlIntrospector),
    Sqlite(sqlite::SqliteIntrospector),
}

impl DbIntrospector {
    /// Versión del servidor tal como la reporta el motor, con su nombre
    /// (por ejemplo `PostgreSQL 16.3`, `MariaDB 10.11.6` o `SQLite 3.45.1`).
    pub async fn server_version(&self) -> Result<String, DbError> {
        match &self.inner {
            IntrospectorKind::Postgres(introspector) => {
                let version: String = sqlx::query_scalar("SHOW server_version")
                    .fetch_one(introspector.pool())
                    .await?;
                Ok(format!("PostgreSQL {version}"))
            }
            IntrospectorKind::MySql(introspector) => {
                let version: String = sqlx::query_scalar("SELECT VERSION()")
                    .fetch_one(introspector.pool())
                    .await?;
                let lower = version.to_ascii_lowercase();
                let engine = if lower.contains("mariadb") {
                    "MariaDB"
                } else {
                    "MySQL"
                };
                // «8.0.36-log» o «10.11.6-MariaDB…»: solo el número.
                let number = version.split('-').next().unwrap_or(&version);
                Ok(format!("{engine} {number}"))
            }
            IntrospectorKind::Sqlite(introspector) => {
                let version: String = sqlx::query_scalar("SELECT sqlite_version()")
                    .fetch_one(introspector.pool())
                    .await?;
                Ok(format!("SQLite {version}"))
            }
        }
    }

    /// Fuente de datos para el motor de data diff, reutilizando este pool.
    pub fn data_side(&self) -> Result<crate::db::diff::DataSide, DbError> {
        match &self.inner {
            IntrospectorKind::Postgres(introspector) => Ok(crate::db::diff::DataSide::Postgres(
                introspector.pool().clone(),
            )),
            IntrospectorKind::MySql(introspector) => Ok(crate::db::diff::DataSide::MySql(
                introspector.pool().clone(),
            )),
            IntrospectorKind::Sqlite(introspector) => Ok(crate::db::diff::DataSide::Sqlite(
                introspector.pool().clone(),
            )),
        }
    }

    /// Abre el pool del perfil (con túnel SSH si procede) y devuelve un
    /// introspector listo para consultar.
    pub async fn connect(profile: &DbProfile, cancel: &CancellationToken) -> Result<Self, DbError> {
        let pool = DbPool::connect(profile, cancel).await?;
        let (inner, tunnel) = pool.into_parts();
        let inner = match inner {
            DbPoolInner::Postgres(pool) => {
                IntrospectorKind::Postgres(postgres::PostgresIntrospector::new(pool))
            }
            DbPoolInner::MySql(pool) => {
                IntrospectorKind::MySql(mysql::MySqlIntrospector::new(pool))
            }
            DbPoolInner::Sqlite(pool) => {
                IntrospectorKind::Sqlite(sqlite::SqliteIntrospector::from_pool(pool))
            }
        };
        Ok(Self {
            inner,
            _tunnel: tunnel,
        })
    }
}

#[async_trait]
impl SchemaIntrospector for DbIntrospector {
    async fn list_schemas(&self) -> Result<Vec<String>, DbError> {
        match &self.inner {
            IntrospectorKind::Postgres(introspector) => introspector.list_schemas().await,
            IntrospectorKind::MySql(introspector) => introspector.list_schemas().await,
            IntrospectorKind::Sqlite(introspector) => introspector.list_schemas().await,
        }
    }

    async fn introspect_schema(
        &self,
        schema: &str,
        cancel: &CancellationToken,
    ) -> Result<SchemaMeta, DbError> {
        match &self.inner {
            IntrospectorKind::Postgres(introspector) => {
                introspector.introspect_schema(schema, cancel).await
            }
            IntrospectorKind::MySql(introspector) => {
                introspector.introspect_schema(schema, cancel).await
            }
            IntrospectorKind::Sqlite(introspector) => {
                introspector.introspect_schema(schema, cancel).await
            }
        }
    }
}
