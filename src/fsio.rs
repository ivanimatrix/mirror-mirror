//! Escritura atómica de archivos: temporal + `flush` + sincronización + renombrado.
//!
//! El destino solo se reemplaza cuando el temporal está completo y sincronizado,
//! de modo que una interrupción nunca deja un archivo a medias ni destruye el
//! anterior. Si cualquier paso falla, el temporal se elimina y el archivo
//! original queda intacto.
//!
//! El temporal se crea en el **mismo directorio** que el destino para que el
//! renombrado sea atómico (mismo sistema de archivos). En Unix los archivos
//! sensibles se crean con permisos `0o600`; en Windows los permisos se heredan
//! del directorio del usuario (no hay equivalente portable de `chmod`).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Contador para que dos temporales del mismo proceso no colisionen.
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Ruta de un temporal hermano de `path`, oculto y con nombre único.
pub fn temp_sibling(path: &Path) -> PathBuf {
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    // El reloj añade unicidad entre ejecuciones: un temporal huérfano de un
    // proceso anterior (mismo PID reciclado) no bloquea la escritura.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "archivo".to_string());
    let temp = format!(".{name}.tmp-{}-{sequence}-{nanos}", std::process::id());
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.join(temp),
        _ => PathBuf::from(temp),
    }
}

/// Escribe `data` en `path` de forma atómica, conservando el archivo anterior
/// si algo falla. Los permisos del destino son los habituales del sistema.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    write_atomic_inner(path, data, false)
}

/// Igual que [`write_atomic`], pero con permisos restringidos (`0o600` en Unix).
/// Se usa para configuraciones y archivos con información sensible.
pub fn write_atomic_private(path: &Path, data: &[u8]) -> Result<(), String> {
    write_atomic_inner(path, data, true)
}

fn write_atomic_inner(path: &Path, data: &[u8], private: bool) -> Result<(), String> {
    write_atomic_with(path, private, |file| file.write_all(data))
}

/// Escribe un archivo de forma atómica generando el contenido por streaming.
///
/// `write` recibe el archivo temporal abierto y escribe en él; el destino solo
/// se reemplaza si la escritura termina, se vacía y se sincroniza. Evita tener
/// el contenido completo en memoria.
pub fn write_atomic_with<F>(path: &Path, private: bool, write: F) -> Result<(), String>
where
    F: FnOnce(&mut std::fs::File) -> std::io::Result<()>,
{
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            fs::create_dir_all(dir)
                .map_err(|error| crate::trf!("No se pudo crear {}: {error}", _0 = dir.display(), error = error))?;
        }
    }
    let temp = temp_sibling(path);
    let result = write_stream_and_replace(&temp, path, private, write);
    if result.is_err() {
        // No se deja basura si la escritura o el renombrado fallaron.
        let _ = fs::remove_file(&temp);
    }
    result
}

fn write_stream_and_replace<F>(
    temp: &Path,
    path: &Path,
    private: bool,
    write: F,
) -> Result<(), String>
where
    F: FnOnce(&mut std::fs::File) -> std::io::Result<()>,
{
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        if private {
            // Restringe desde la creación, sin ventana con permisos amplios.
            options.mode(0o600);
        }
    }
    let mut file = options
        .open(temp)
        .map_err(|error| crate::trf!("No se pudo crear el temporal {}: {error}", _0 = temp.display(), error = error))?;
    write(&mut file).map_err(|error| crate::trf!("No se pudo escribir {}: {error}", _0 = temp.display(), error = error))?;
    file.flush()
        .map_err(|error| crate::trf!("No se pudo vaciar el búfer de {}: {error}", _0 = temp.display(), error = error))?;
    file.sync_all()
        .map_err(|error| crate::trf!("No se pudo sincronizar {}: {error}", _0 = temp.display(), error = error))?;
    if private {
        restrict_permissions(temp)?;
    }
    drop(file);
    rename_atomic(temp, path)
}

/// Reemplaza `path` con `temp` de forma atómica. Sirve cuando el temporal lo
/// escribe otro componente (por ejemplo `libssh2` con `known_hosts`).
pub fn rename_atomic(temp: &Path, path: &Path) -> Result<(), String> {
    // En Unix `rename` sustituye el destino atómicamente. En Windows Rust usa
    // `MoveFileExW` con `MOVEFILE_REPLACE_EXISTING`, que también reemplaza;
    // puede fallar si el destino está abierto por otro proceso, y en ese caso
    // se informa el error sin tocar el archivo original.
    fs::rename(temp, path).map_err(|error| {
        crate::trf!(
            "No se pudo reemplazar {} con {}: {error}",
            _0 = path.display(),
            _1 = temp.display(),
            error = error
        )
    })
}

/// Elimina un temporal que ya no se necesita (mejor esfuerzo).
pub fn discard_temp(temp: &Path) {
    let _ = fs::remove_file(temp);
}

#[cfg(unix)]
fn restrict_permissions(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|error| {
        crate::trf!(
            "No se pudo restringir los permisos de {}: {error}",
            _0 = path.display(),
            error = error
        )
    })
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &Path) -> Result<(), String> {
    // Windows: el archivo hereda la ACL del directorio del perfil de usuario.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escribe_y_reemplaza_conservando_el_contenido() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let path = dir.path().join("config.json");
        write_atomic(&path, b"uno").expect("primera escritura");
        assert_eq!(fs::read(&path).expect("leer"), b"uno");
        write_atomic(&path, b"dos").expect("segunda escritura");
        assert_eq!(fs::read(&path).expect("leer"), b"dos");
        // No quedan temporales en el directorio.
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .expect("listar")
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "quedaron temporales: {leftovers:?}");
    }

    #[test]
    fn crea_los_directorios_que_falten() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let path = dir.path().join("a").join("b").join("config.json");
        write_atomic_private(&path, b"datos").expect("escritura");
        assert_eq!(fs::read(&path).expect("leer"), b"datos");
    }

    #[cfg(unix)]
    #[test]
    fn los_archivos_privados_quedan_con_permisos_restrictivos() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let path = dir.path().join("secretos.json");
        write_atomic_private(&path, b"datos").expect("escritura");
        let mode = fs::metadata(&path).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn un_destino_imposible_conserva_el_archivo_anterior() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let path = dir.path().join("config.json");
        write_atomic(&path, b"original").expect("escritura inicial");
        // El destino es un directorio: el renombrado debe fallar.
        let blocker = dir.path().join("config.json");
        fs::remove_file(&blocker).expect("quitar archivo");
        fs::create_dir(&blocker).expect("crear directorio");
        let error = write_atomic(&blocker, b"nuevo").expect_err("debe fallar");
        assert!(error.contains("No se pudo"), "error inesperado: {error}");
        assert!(blocker.is_dir(), "el directorio no debe haberse destruido");
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .expect("listar")
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "quedaron temporales: {leftovers:?}");
    }

    #[test]
    fn el_temporal_es_hermano_del_destino() {
        let dir = tempfile::tempdir().expect("carpeta temporal");
        let path = dir.path().join("datos.json");
        let temp = temp_sibling(&path);
        assert_eq!(temp.parent(), path.parent());
        assert_ne!(temp, path);
        assert!(temp
            .file_name()
            .expect("nombre")
            .to_string_lossy()
            .starts_with(".datos.json.tmp-"));
    }
}
