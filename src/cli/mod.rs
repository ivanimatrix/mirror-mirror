//! Interfaz de línea de comandos (modo *headless*).
//!
//! El binario detecta argumentos antes de inicializar `eframe`: con
//! subcomandos (`diff` o `db-diff`) se ejecuta esta fachada y no se abre
//! ninguna ventana, por lo que funciona en servidores sin `DISPLAY`.
//!
//! Códigos de salida:
//! * `0`: no hay diferencias.
//! * `1`: se detectaron diferencias (útil en pipelines).
//! * `2`: error de ejecución, de argumentos o de conexión.

mod db_diff;
mod file_diff;

use std::ffi::OsString;

use clap::{Parser, Subcommand, ValueEnum};

/// Código de salida cuando la comparación termina sin diferencias.
pub const EXIT_CLEAN: i32 = 0;
/// Código de salida cuando la comparación detecta diferencias.
pub const EXIT_DIFFERENCES: i32 = 1;
/// Código de salida ante cualquier error de ejecución o de conexión.
pub const EXIT_ERROR: i32 = 2;

/// `true` si la invocación pide el modo CLI.
///
/// Se conserva el uso histórico `mirror-mirror <carpeta_izq> <carpeta_der>`,
/// que abre la interfaz ya comparando esas carpetas: solo se activa el modo
/// *headless* cuando el primer argumento es un subcomando o una opción global.
pub fn has_cli_args(args: &[OsString]) -> bool {
    let Some(first) = args.get(1).and_then(|arg| arg.to_str()) else {
        return false;
    };
    matches!(
        first,
        "diff" | "db-diff" | "help" | "-h" | "--help" | "-V" | "--version"
    ) || first.starts_with('-')
}

/// Punto de entrada del modo CLI.
///
/// Devuelve el código de salida que el binario debe usar con
/// `std::process::exit`.
pub fn run(args: Vec<OsString>) -> i32 {
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(error) => {
            // `--help` y `--version` no son errores: clap ya usa el código 0.
            let _ = error.print();
            return error.exit_code();
        }
    };

    let result = match cli.command {
        Command::Diff(args) => file_diff::run(args),
        Command::DbDiff(args) => db_diff::run(args),
    };

    match result {
        Ok(true) => EXIT_DIFFERENCES,
        Ok(false) => EXIT_CLEAN,
        Err(message) => {
            eprintln!("Error: {message}");
            EXIT_ERROR
        }
    }
}

#[derive(Parser)]
#[command(
    name = "mirror-mirror",
    version,
    about = "Comparador de carpetas, archivos y bases de datos",
    long_about = "Compara carpetas/archivos o esquemas y datos de bases de datos sin abrir la interfaz gráfica. \
Devuelve 0 si no hay diferencias, 1 si las hay y 2 ante un error."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Compara dos carpetas o dos archivos.
    Diff(DiffArgs),
    /// Compara dos bases de datos (perfil guardado o URI de conexión).
    DbDiff(DbDiffArgs),
}

#[derive(clap::Args)]
pub(crate) struct DiffArgs {
    /// Carpeta o archivo izquierdo.
    pub left: std::path::PathBuf,
    /// Carpeta o archivo derecho.
    pub right: std::path::PathBuf,
    /// Diff semántico para JSON, YAML, TOML, CSV y TSV.
    #[arg(long)]
    pub semantic: bool,
    /// Formato del informe.
    #[arg(long, value_enum, default_value_t = ReportFormat::Text)]
    pub format: ReportFormat,
    /// Archivo donde guardar el informe (si se omite, se escribe en la salida estándar).
    #[arg(long)]
    pub output: Option<std::path::PathBuf>,
}

#[derive(clap::Args)]
pub(crate) struct DbDiffArgs {
    /// Perfil guardado (nombre o id) o URI de conexión de la izquierda.
    #[arg(long)]
    pub left: String,
    /// Perfil guardado (nombre o id) o URI de conexión de la derecha.
    #[arg(long)]
    pub right: String,
    /// Compara solo el esquema, sin leer datos de las tablas.
    #[arg(long)]
    pub schema_only: bool,
    /// Escribe el parche SQL en este archivo.
    #[arg(long = "export-sql")]
    pub export_sql: Option<std::path::PathBuf>,
    /// Esquema a comparar en ambos lados (por defecto `public`, la base o `main`).
    #[arg(long)]
    pub schema: Option<String>,
}

/// Formatos de informe del subcomando `diff`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ReportFormat {
    Text,
    Json,
    Html,
}

#[cfg(test)]
mod tests {
    use super::{has_cli_args, EXIT_ERROR};
    use clap::Parser;
    use std::ffi::OsString;

    #[test]
    fn sin_argumentos_no_activa_el_modo_cli() {
        assert!(!has_cli_args(&[OsString::from("mirror-mirror")]));
        assert!(!has_cli_args(&[
            OsString::from("mirror-mirror"),
            OsString::from("/tmp/izquierda"),
            OsString::from("/tmp/derecha"),
        ]));
        assert!(has_cli_args(&[
            OsString::from("mirror-mirror"),
            OsString::from("diff"),
        ]));
        assert!(has_cli_args(&[
            OsString::from("mirror-mirror"),
            OsString::from("--help"),
        ]));
    }

    #[test]
    fn los_errores_de_parseo_usan_el_codigo_dos() {
        let error = match super::Cli::try_parse_from([
            OsString::from("mirror-mirror"),
            OsString::from("comando-inexistente"),
        ]) {
            Ok(_) => panic!("el subcomando no debería existir"),
            Err(error) => error,
        };
        assert_eq!(error.exit_code(), EXIT_ERROR);
    }
}
