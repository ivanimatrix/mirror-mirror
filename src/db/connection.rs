//! Conexiones seguras y túnel SSH para las bases de datos.
//!
//! Los pools de lectura se abren en modo de solo lectura y con un máximo de
//! cuatro conexiones. [`DbPool::connect_write`] abre una conexión de escritura
//! únicamente para aplicar cambios confirmados explícitamente por el usuario.
//! Cuando el perfil activa un túnel SSH, se abre un `SshTunnelGuard` que
//! reenvía un puerto local efímero hacia la base de datos a través del
//! servidor SSH.

use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use sqlx::mysql::{MySqlConnectOptions, MySqlPool, MySqlPoolOptions, MySqlSslMode};
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions, PgSslMode};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use ssh2::{Channel, CheckResult, KnownHostFileKind, Session};
use tokio_util::sync::CancellationToken;

use crate::db::profile::{self, DbProfile, SecretKind, SshAuth, SshTunnelProfile};
use crate::db::{DbEngine, DbError};

/// Conexiones máximas por lado: una para introspección y hasta tres para los
/// streams paralelos de la Fase 3.
const MAX_CONNECTIONS: u32 = 4;
/// Tiempo máximo para establecer el túnel SSH antes de rendirse.
const SSH_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Tiempo máximo para abrir un canal dentro del túnel.
const SSH_CHANNEL_TIMEOUT: Duration = Duration::from_secs(10);
/// `LIBSSH2_ERROR_EAGAIN`: la operación no bloqueante aún no puede completarse.
const LIBSSH2_ERROR_EAGAIN: i32 = -37;

/// Pool de base de datos junto con el túnel SSH que lo mantiene vivo.
pub struct DbPool {
    engine: DbEngine,
    inner: DbPoolInner,
    tunnel: Option<SshTunnelGuard>,
}

/// Pool concreto según el motor.
pub enum DbPoolInner {
    Postgres(PgPool),
    MySql(MySqlPool),
    Sqlite(SqlitePool),
}

impl DbPool {
    /// Abre el pool del perfil, aplicando el túnel SSH y el modo solo lectura.
    pub async fn connect(profile: &DbProfile, cancel: &CancellationToken) -> Result<Self, DbError> {
        Self::connect_mode(profile, cancel, true).await
    }

    /// Abre un pool de escritura para aplicar cambios explícitamente.
    ///
    /// Solo se usa desde la acción de sincronización confirmada por el usuario;
    /// el resto de la aplicación sigue abriendo conexiones de solo lectura.
    pub async fn connect_write(
        profile: &DbProfile,
        cancel: &CancellationToken,
    ) -> Result<Self, DbError> {
        Self::connect_mode(profile, cancel, false).await
    }

    async fn connect_mode(
        profile: &DbProfile,
        cancel: &CancellationToken,
        read_only: bool,
    ) -> Result<Self, DbError> {
        check_cancel(cancel)?;

        match profile.engine {
            DbEngine::Sqlite => {
                let pool = sqlite_pool(profile, read_only).await?;
                Ok(Self {
                    engine: DbEngine::Sqlite,
                    inner: DbPoolInner::Sqlite(pool),
                    tunnel: None,
                })
            }
            DbEngine::Postgres => {
                let (host, port, tunnel) = endpoint(profile, cancel).await?;
                let pool = postgres_pool(profile, &host, port, read_only).await?;
                Ok(Self {
                    engine: DbEngine::Postgres,
                    inner: DbPoolInner::Postgres(pool),
                    tunnel,
                })
            }
            DbEngine::MySql => {
                let (host, port, tunnel) = endpoint(profile, cancel).await?;
                let pool = mysql_pool(profile, &host, port, read_only).await?;
                Ok(Self {
                    engine: DbEngine::MySql,
                    inner: DbPoolInner::MySql(pool),
                    tunnel,
                })
            }
        }
    }

    /// Ejecuta el script en una transacción y la revierte al terminar.
    ///
    /// PostgreSQL y SQLite permiten revertir DDL transaccional. MySQL no puede
    /// hacerlo porque el DDL provoca commits implícitos.
    pub async fn execute_dry_run(&self, script: &str) -> Result<(), DbError> {
        match &self.inner {
            DbPoolInner::Postgres(pool) => {
                let dry = sqlx::AssertSqlSafe(rollback_script(script));
                sqlx::raw_sql(dry).execute(pool).await?;
            }
            DbPoolInner::Sqlite(pool) => {
                let dry = sqlx::AssertSqlSafe(rollback_script(script));
                sqlx::raw_sql(dry).execute(pool).await?;
            }
            DbPoolInner::MySql(_) => {
                return Err(DbError::Connection(
                    "Dry run no disponible para MySQL: el DDL provoca commits implícitos."
                        .to_string(),
                ));
            }
        }
        Ok(())
    }

    /// Ejecuta un script SQL completo en el pool.
    ///
    /// No se usa en el flujo de lectura: el llamador debe haber abierto el
    /// pool con [`DbPool::connect_write`] y haber confirmado la acción.
    pub async fn execute_raw(&self, script: &str) -> Result<(), DbError> {
        let script = sqlx::AssertSqlSafe(script.to_string());
        match &self.inner {
            DbPoolInner::Postgres(pool) => {
                sqlx::raw_sql(script).execute(pool).await?;
            }
            DbPoolInner::MySql(pool) => {
                sqlx::raw_sql(script).execute(pool).await?;
            }
            DbPoolInner::Sqlite(pool) => {
                sqlx::raw_sql(script).execute(pool).await?;
            }
        }
        Ok(())
    }

    /// Motor del pool.
    pub fn engine(&self) -> DbEngine {
        self.engine
    }

    pub fn postgres(&self) -> Option<&PgPool> {
        match &self.inner {
            DbPoolInner::Postgres(pool) => Some(pool),
            _ => None,
        }
    }

    pub fn mysql(&self) -> Option<&MySqlPool> {
        match &self.inner {
            DbPoolInner::MySql(pool) => Some(pool),
            _ => None,
        }
    }

    pub fn sqlite(&self) -> Option<&SqlitePool> {
        match &self.inner {
            DbPoolInner::Sqlite(pool) => Some(pool),
            _ => None,
        }
    }

    /// Separa el pool del túnel para que un introspector pueda quedarse con
    /// ambos y mantener el reenvío SSH vivo mientras dure la conexión.
    pub(crate) fn into_parts(self) -> (DbPoolInner, Option<SshTunnelGuard>) {
        (self.inner, self.tunnel)
    }
}

async fn endpoint(
    profile: &DbProfile,
    cancel: &CancellationToken,
) -> Result<(String, u16, Option<SshTunnelGuard>), DbError> {
    if let Some(ssh) = profile.ssh_tunnel.as_ref() {
        // La apertura del túnel es bloqueante (handshake SSH y espera del
        // puerto local); se ejecuta fuera del hilo del reactor.
        let profile = profile.clone();
        let cancel = cancel.clone();
        let host = ssh.host.clone();
        let port = ssh.port;
        let guard = tokio::task::spawn_blocking(move || SshTunnelGuard::open(&profile, &cancel))
            .await
            .map_err(|error| DbError::SshTunnel {
                host,
                port,
                reason: format!("el túnel SSH no pudo completarse: {error}"),
            })??;
        let local_port = guard.local_port();
        Ok(("127.0.0.1".to_string(), local_port, Some(guard)))
    } else {
        if profile.host.trim().is_empty() {
            return Err(DbError::Connection(format!(
                "El perfil '{}' no tiene host",
                profile.name
            )));
        }
        if profile.port == 0 {
            return Err(DbError::Connection(format!(
                "El perfil '{}' no tiene puerto",
                profile.name
            )));
        }
        Ok((profile.host.clone(), profile.port, None))
    }
}

async fn postgres_pool(
    profile: &DbProfile,
    host: &str,
    port: u16,
    read_only: bool,
) -> Result<PgPool, DbError> {
    let password = database_password(profile).await?;
    let mut options = PgConnectOptions::new()
        .host(host)
        .port(port)
        .username(&profile.user)
        .database(&profile.database);
    if let Some(password) = password.as_deref() {
        options = options.password(password);
    }
    if let Some(mode) = profile.ssl_mode.as_deref() {
        options = options.ssl_mode(parse_pg_ssl_mode(mode)?);
    }

    let pool = PgPoolOptions::new()
        .max_connections(MAX_CONNECTIONS)
        .acquire_timeout(profile.timeout())
        .after_connect(move |conn, _meta| {
            Box::pin(async move {
                if read_only {
                    sqlx::query("SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY")
                        .execute(&mut *conn)
                        .await?;
                }
                sqlx::query("SET TIME ZONE 'UTC'")
                    .execute(&mut *conn)
                    .await?;
                Ok(())
            })
        })
        .connect_with(options)
        .await?;
    Ok(pool)
}

async fn mysql_pool(
    profile: &DbProfile,
    host: &str,
    port: u16,
    read_only: bool,
) -> Result<MySqlPool, DbError> {
    let password = database_password(profile).await?;
    let mut options = MySqlConnectOptions::new()
        .host(host)
        .port(port)
        .username(&profile.user)
        .database(&profile.database);
    if let Some(password) = password.as_deref() {
        options = options.password(password);
    }
    if let Some(mode) = profile.ssl_mode.as_deref() {
        options = options.ssl_mode(parse_mysql_ssl_mode(mode)?);
    }
    if let Some(charset) = profile.params.get("charset") {
        options = options.charset(charset);
    }

    let pool = MySqlPoolOptions::new()
        .max_connections(MAX_CONNECTIONS)
        .acquire_timeout(profile.timeout())
        .after_connect(move |conn, _meta| {
            Box::pin(async move {
                if read_only {
                    sqlx::query("SET SESSION TRANSACTION READ ONLY")
                        .execute(&mut *conn)
                        .await?;
                }
                sqlx::query("SET time_zone = '+00:00'")
                    .execute(&mut *conn)
                    .await?;
                Ok(())
            })
        })
        .connect_with(options)
        .await?;
    Ok(pool)
}

async fn sqlite_pool(profile: &DbProfile, read_only: bool) -> Result<SqlitePool, DbError> {
    let path = profile
        .path
        .as_deref()
        .filter(|path| !path.trim().is_empty())
        .ok_or_else(|| {
            DbError::Connection(format!(
                "El perfil SQLite '{}' no tiene archivo",
                profile.name
            ))
        })?;

    let options = SqliteConnectOptions::new()
        .filename(path)
        .read_only(read_only)
        .create_if_missing(false);

    let pool = SqlitePoolOptions::new()
        .max_connections(MAX_CONNECTIONS)
        .acquire_timeout(profile.timeout())
        .after_connect(move |conn, _meta| {
            Box::pin(async move {
                if read_only {
                    sqlx::query("PRAGMA query_only = ON")
                        .execute(&mut *conn)
                        .await?;
                }
                Ok(())
            })
        })
        .connect_with(options)
        .await?;
    Ok(pool)
}

fn rollback_script(script: &str) -> String {
    if let Some(position) = script.rfind("COMMIT;") {
        let mut dry = String::with_capacity(script.len() + 2);
        dry.push_str(&script[..position]);
        dry.push_str("ROLLBACK;");
        dry.push_str(&script[position + "COMMIT;".len()..]);
        dry
    } else {
        format!("BEGIN;\n{script}\nROLLBACK;")
    }
}

async fn database_password(profile: &DbProfile) -> Result<Option<String>, DbError> {
    if let Some(password) = &profile.password {
        return Ok(Some(password.clone()));
    }
    // El llavero puede tardar (DBus, diálogo del sistema); no debe bloquear
    // el hilo del reactor.
    let profile_id = profile.id.clone();
    tokio::task::spawn_blocking(move || {
        profile::load_secret(&profile_id, SecretKind::DatabasePassword)
    })
    .await
    .map_err(|error| DbError::Keyring(format!("no se pudo consultar el llavero: {error}")))?
}

fn check_cancel(cancel: &CancellationToken) -> Result<(), DbError> {
    if cancel.is_cancelled() {
        Err(DbError::Cancelled)
    } else {
        Ok(())
    }
}

fn parse_pg_ssl_mode(value: &str) -> Result<PgSslMode, DbError> {
    match value.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "disable" | "disabled" => Ok(PgSslMode::Disable),
        "allow" => Ok(PgSslMode::Allow),
        "prefer" | "preferred" => Ok(PgSslMode::Prefer),
        "require" | "required" => Ok(PgSslMode::Require),
        "verify_ca" => Ok(PgSslMode::VerifyCa),
        "verify_full" => Ok(PgSslMode::VerifyFull),
        other => Err(DbError::Connection(format!(
            "ssl_mode de PostgreSQL no válido: {other}"
        ))),
    }
}

fn parse_mysql_ssl_mode(value: &str) -> Result<MySqlSslMode, DbError> {
    match value.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "disable" | "disabled" => Ok(MySqlSslMode::Disabled),
        "prefer" | "preferred" => Ok(MySqlSslMode::Preferred),
        "require" | "required" => Ok(MySqlSslMode::Required),
        "verify_ca" => Ok(MySqlSslMode::VerifyCa),
        "verify_identity" | "verify_full" => Ok(MySqlSslMode::VerifyIdentity),
        other => Err(DbError::Connection(format!(
            "ssl_mode de MySQL no válido: {other}"
        ))),
    }
}

// ───────────────────────────── Túnel SSH ─────────────────────────────

/// Túnel SSH de puerto local hacia la base de datos.
///
/// El hilo del túnel es el único propietario de la `Session`; cada conexión
/// local aceptada abre un canal `direct-tcpip` y se reenvía en dos hilos con
/// modo no bloqueante (necesario porque todos los canales comparten el mutex
/// interno de la sesión SSH).
pub struct SshTunnelGuard {
    local_addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl SshTunnelGuard {
    /// Abre el túnel descrito por el perfil, leyendo los secretos del llavero
    /// cuando no estén ya en memoria.
    ///
    /// Es una operación bloqueante (handshake SSH y espera del puerto local):
    /// debe invocarse desde un hilo de fondo o con `spawn_blocking`.
    pub fn open(profile: &DbProfile, cancel: &CancellationToken) -> Result<Self, DbError> {
        let mut ssh = profile
            .ssh_tunnel
            .clone()
            .ok_or_else(|| DbError::SshTunnel {
                host: profile.host.clone(),
                port: profile.port,
                reason: "el perfil no tiene túnel SSH".into(),
            })?;
        if ssh.db_host.trim().is_empty() {
            ssh.db_host = profile.host.clone();
        }
        if ssh.db_port == 0 {
            ssh.db_port = profile.port;
        }
        if ssh.db_host.trim().is_empty() {
            return Err(tunnel_error(
                &ssh,
                "falta el host de la base de datos para el túnel SSH",
            ));
        }
        if ssh.db_port == 0 {
            return Err(tunnel_error(
                &ssh,
                "falta el puerto de la base de datos para el túnel SSH",
            ));
        }

        let ssh_password = match ssh.auth {
            SshAuth::Password => match &profile.ssh_password {
                Some(password) => Some(password.clone()),
                None => profile::load_secret(&profile.id, SecretKind::SshPassword)?,
            },
            _ => None,
        };
        let ssh_passphrase = match ssh.auth {
            SshAuth::Key => match &profile.ssh_passphrase {
                Some(passphrase) => Some(passphrase.clone()),
                None => profile::load_secret(&profile.id, SecretKind::SshPassphrase)?,
            },
            _ => None,
        };

        Self::open_with(
            &ssh,
            ssh_password.as_deref(),
            ssh_passphrase.as_deref(),
            profile.timeout(),
            cancel,
        )
    }

    /// Variante que recibe los secretos ya resueltos (útil para pruebas y para
    /// la interfaz, que puede mantenerlos en memoria).
    ///
    /// Al igual que [`SshTunnelGuard::open`], es bloqueante.
    pub fn open_with(
        ssh: &SshTunnelProfile,
        ssh_password: Option<&str>,
        passphrase: Option<&str>,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<Self, DbError> {
        check_cancel(cancel)?;

        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread_ssh = ssh.clone();
        let password = ssh_password.map(str::to_string);
        let passphrase = passphrase.map(str::to_string);

        let handle = thread::Builder::new()
            .name("db-ssh-tunnel".into())
            .spawn(move || {
                tunnel_thread(thread_ssh, password, passphrase, thread_stop, ready_tx);
            })
            .map_err(|e| tunnel_error(ssh, format!("no se pudo crear el hilo del túnel: {e}")))?;

        let deadline = Instant::now() + timeout;
        loop {
            if cancel.is_cancelled() {
                stop.store(true, Ordering::SeqCst);
                return Err(DbError::Cancelled);
            }
            match ready_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Ok(port)) => {
                    return Ok(Self {
                        local_addr: SocketAddr::from(([127, 0, 0, 1], port)),
                        stop,
                        thread: Some(handle),
                    });
                }
                Ok(Err(error)) => {
                    let _ = handle.join();
                    return Err(error);
                }
                Err(RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
                Err(RecvTimeoutError::Timeout) => {
                    stop.store(true, Ordering::SeqCst);
                    return Err(tunnel_error(
                        ssh,
                        "tiempo de espera agotado al establecer el túnel SSH",
                    ));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(tunnel_error(
                        ssh,
                        "el hilo del túnel terminó antes de estar listo",
                    ));
                }
            }
        }
    }

    /// Puerto local efímero al que debe conectarse `sqlx`.
    pub fn local_port(&self) -> u16 {
        self.local_addr.port()
    }

    /// Dirección local completa del túnel.
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }
}

impl Drop for SshTunnelGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn tunnel_thread(
    ssh: SshTunnelProfile,
    password: Option<String>,
    passphrase: Option<String>,
    stop: Arc<AtomicBool>,
    ready: mpsc::SyncSender<Result<u16, DbError>>,
) {
    let session = match establish(&ssh, password.as_deref(), passphrase.as_deref()) {
        Ok(session) => session,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };

    let listener = match TcpListener::bind(("127.0.0.1", 0)) {
        Ok(listener) => listener,
        Err(e) => {
            let _ = ready.send(Err(tunnel_error(
                &ssh,
                format!("no se pudo abrir el puerto local: {e}"),
            )));
            return;
        }
    };
    let port = match listener.local_addr() {
        Ok(addr) => addr.port(),
        Err(e) => {
            let _ = ready.send(Err(tunnel_error(
                &ssh,
                format!("no se pudo consultar el puerto local: {e}"),
            )));
            return;
        }
    };
    if ready.send(Ok(port)).is_err() {
        return;
    }

    let _ = listener.set_nonblocking(true);
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                match open_channel(&session, &ssh.db_host, ssh.db_port, &stop) {
                    Ok(channel) => spawn_relay(stream, channel, Arc::clone(&stop)),
                    Err(_) => {
                        let _ = stream.shutdown(Shutdown::Both);
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => break,
        }
    }
}

fn establish(
    ssh: &SshTunnelProfile,
    password: Option<&str>,
    passphrase: Option<&str>,
) -> Result<Session, DbError> {
    let addr = resolve(ssh)?;
    let tcp = TcpStream::connect_timeout(&addr, SSH_CONNECT_TIMEOUT).map_err(|e| {
        tunnel_error(
            ssh,
            format!("no se pudo conectar a {}:{}: {e}", ssh.host, ssh.port),
        )
    })?;
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(30)));

    let mut session = Session::new().map_err(|e| tunnel_error(ssh, format!("SSH: {e}")))?;
    session.set_tcp_stream(tcp);
    session.set_timeout(30_000);
    session
        .handshake()
        .map_err(|e| tunnel_error(ssh, format!("handshake SSH: {e}")))?;

    verify_host(&session, ssh)?;

    match ssh.auth {
        SshAuth::Password => {
            let password =
                password.ok_or_else(|| tunnel_error(ssh, "falta la contraseña del túnel SSH"))?;
            session.userauth_password(&ssh.user, password)
        }
        SshAuth::Key => {
            let key_path = ssh
                .key_path
                .as_deref()
                .ok_or_else(|| tunnel_error(ssh, "falta la ruta de la clave SSH"))?;
            session.userauth_pubkey_file(&ssh.user, None, &expand_tilde(key_path), passphrase)
        }
        SshAuth::Agent => session.userauth_agent(&ssh.user),
    }
    .map_err(|e| tunnel_error(ssh, format!("autenticación SSH fallida: {e}")))?;

    if !session.authenticated() {
        return Err(tunnel_error(ssh, "autenticación SSH fallida"));
    }

    // Debe configurarse después del handshake: hacerlo antes corrompe el estado
    // interno de libssh2 y el intercambio de claves falla con
    // «Unable to exchange encryption keys».
    session.set_keepalive(true, 30);

    // Necesario para que la lectura de un canal no bloquee las escrituras del
    // otro hilo: ambos comparten el mutex interno de la sesión.
    session.set_blocking(false);
    Ok(session)
}

fn verify_host(session: &Session, ssh: &SshTunnelProfile) -> Result<(), DbError> {
    let (key, key_type) = session
        .host_key()
        .ok_or_else(|| tunnel_error(ssh, "el servidor SSH no envió su clave de host"))?;
    let mut known_hosts = session
        .known_hosts()
        .map_err(|e| tunnel_error(ssh, format!("known_hosts: {e}")))?;
    let path = home_dir().map(|home| home.join(".ssh").join("known_hosts"));
    let read_ok = match &path {
        Some(path) if path.exists() => known_hosts
            .read_file(path, KnownHostFileKind::OpenSSH)
            .is_ok(),
        Some(_) => true,
        None => false,
    };

    match known_hosts.check_port(&ssh.host, ssh.port, key) {
        CheckResult::Match => Ok(()),
        CheckResult::Mismatch => Err(tunnel_error(
            ssh,
            format!(
                "la clave del host «{}» no coincide con ~/.ssh/known_hosts",
                ssh.host
            ),
        )),
        CheckResult::NotFound => {
            let entry = if ssh.port == 22 {
                ssh.host.clone()
            } else {
                format!("[{}]:{}", ssh.host, ssh.port)
            };
            known_hosts
                .add(&entry, key, "mirror-mirror", key_type.into())
                .map_err(|e| tunnel_error(ssh, format!("known_hosts: {e}")))?;
            if let (Some(path), true) = (&path, read_ok) {
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = known_hosts.write_file(path, KnownHostFileKind::OpenSSH);
            }
            Ok(())
        }
        CheckResult::Failure => Err(tunnel_error(
            ssh,
            "no se pudo verificar la clave del servidor SSH",
        )),
    }
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let raw = std::env::var_os("USERPROFILE")
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()))
            .or_else(
                || match (std::env::var_os("HOMEDRIVE"), std::env::var_os("HOMEPATH")) {
                    (Some(drive), Some(path)) if !drive.is_empty() && !path.is_empty() => {
                        let mut full = drive;
                        full.push(path);
                        Some(full)
                    }
                    _ => None,
                },
            );
        return raw.map(|path| normalize_windows_home(PathBuf::from(path)));
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }
}

/// Convierte una ruta de Git Bash (`/c/Users/...`) en una ruta de Windows.
#[cfg(windows)]
fn normalize_windows_home(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    let bytes = text.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b'/' {
        let drive = (bytes[1] as char).to_ascii_uppercase();
        let rest = text[3..].replace('/', "\\");
        return PathBuf::from(format!("{drive}:\\{rest}"));
    }
    path
}

/// Expande `~` y `~/` al directorio personal, como hacen las herramientas SSH.
fn expand_tilde(path: &str) -> PathBuf {
    let rest = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\"));
    match rest.and_then(|rest| home_dir().map(|home| home.join(rest))) {
        Some(expanded) => expanded,
        None => PathBuf::from(path),
    }
}

fn resolve(ssh: &SshTunnelProfile) -> Result<SocketAddr, DbError> {
    (ssh.host.as_str(), ssh.port)
        .to_socket_addrs()
        .map_err(|e| tunnel_error(ssh, format!("no se pudo resolver {}: {e}", ssh.host)))?
        .next()
        .ok_or_else(|| tunnel_error(ssh, format!("{} no tiene direcciones", ssh.host)))
}

fn tunnel_error(ssh: &SshTunnelProfile, reason: impl Into<String>) -> DbError {
    DbError::SshTunnel {
        host: ssh.host.clone(),
        port: ssh.port,
        reason: reason.into(),
    }
}

fn open_channel(
    session: &Session,
    host: &str,
    port: u16,
    stop: &AtomicBool,
) -> Result<Channel, DbError> {
    let deadline = Instant::now() + SSH_CHANNEL_TIMEOUT;
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err(DbError::Cancelled);
        }
        match session.channel_direct_tcpip(host, port, None) {
            Ok(channel) => return Ok(channel),
            Err(e) if is_would_block(&e) => {
                if Instant::now() >= deadline {
                    return Err(DbError::SshTunnel {
                        host: host.to_string(),
                        port,
                        reason: "tiempo de espera agotado al abrir el canal SSH".into(),
                    });
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                return Err(DbError::SshTunnel {
                    host: host.to_string(),
                    port,
                    reason: e.to_string(),
                });
            }
        }
    }
}

fn is_would_block(error: &ssh2::Error) -> bool {
    matches!(error.code(), ssh2::ErrorCode::Session(LIBSSH2_ERROR_EAGAIN))
}

fn spawn_relay(stream: TcpStream, channel: Channel, stop: Arc<AtomicBool>) {
    let _ = thread::Builder::new()
        .name("db-ssh-relay".into())
        .spawn(move || {
            let Ok(tcp_write) = stream.try_clone() else {
                return;
            };
            let mut channel_write = channel.clone();
            let mut channel_read = channel;
            let up_stop = Arc::clone(&stop);
            let down_stop = Arc::clone(&stop);

            let up = thread::spawn(move || {
                copy_tcp_to_channel(stream, &mut channel_write, &up_stop);
            });
            let down = thread::spawn(move || {
                copy_channel_to_tcp(&mut channel_read, tcp_write, &down_stop);
            });
            let _ = up.join();
            let _ = down.join();
        });
}

fn copy_tcp_to_channel(mut tcp: TcpStream, channel: &mut Channel, stop: &AtomicBool) {
    let _ = tcp.set_nonblocking(true);
    let mut buffer = [0u8; 16 * 1024];
    while !stop.load(Ordering::SeqCst) {
        match tcp.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                if !write_all(channel, &buffer[..read], stop) {
                    break;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(_) => break,
        }
    }
    let _ = channel.close();
}

fn copy_channel_to_tcp(channel: &mut Channel, mut tcp: TcpStream, stop: &AtomicBool) {
    let _ = tcp.set_nonblocking(true);
    let mut buffer = [0u8; 16 * 1024];
    while !stop.load(Ordering::SeqCst) {
        match channel.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                if !write_all(&mut tcp, &buffer[..read], stop) {
                    break;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(_) => break,
        }
    }
    let _ = tcp.shutdown(Shutdown::Both);
}

fn write_all(writer: &mut impl Write, mut data: &[u8], stop: &AtomicBool) -> bool {
    while !data.is_empty() {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        match writer.write(data) {
            Ok(0) => thread::sleep(Duration::from_millis(5)),
            Ok(written) => data = &data[written..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(_) => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpreta_los_modos_ssl_de_postgres() {
        assert!(matches!(
            parse_pg_ssl_mode("disable"),
            Ok(PgSslMode::Disable)
        ));
        assert!(matches!(
            parse_pg_ssl_mode("verify-ca"),
            Ok(PgSslMode::VerifyCa)
        ));
        assert!(matches!(
            parse_pg_ssl_mode("VERIFY_FULL"),
            Ok(PgSslMode::VerifyFull)
        ));
        assert!(parse_pg_ssl_mode("inventado").is_err());
    }

    #[test]
    fn interpreta_los_modos_ssl_de_mysql() {
        assert!(matches!(
            parse_mysql_ssl_mode("disabled"),
            Ok(MySqlSslMode::Disabled)
        ));
        assert!(matches!(
            parse_mysql_ssl_mode("prefer"),
            Ok(MySqlSslMode::Preferred)
        ));
        assert!(matches!(
            parse_mysql_ssl_mode("verify-identity"),
            Ok(MySqlSslMode::VerifyIdentity)
        ));
        assert!(parse_mysql_ssl_mode("inventado").is_err());
    }

    #[test]
    fn el_tiempo_de_conexion_se_limita() {
        let mut profile = DbProfile::new("p", "P", DbEngine::Postgres);
        profile.connect_timeout_secs = 0;
        assert_eq!(profile.timeout(), Duration::from_secs(1));
        profile.connect_timeout_secs = 9999;
        assert_eq!(profile.timeout(), Duration::from_secs(300));
    }
}
