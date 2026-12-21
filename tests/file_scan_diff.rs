//! Pruebas de integración del comparador de carpetas y archivos.
//!
//! Cubren el recorrido de directorios temporales reales, la clasificación de
//! contenido binario y de texto, los saltos de línea (`CRLF` frente a `LF`),
//! los permisos y los enlaces simbólicos.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use mirror_mirror::remote::{connect, Spec};
use mirror_mirror::scan::{compare, Entry, Status};

/// Compara dos carpetas locales usando la misma ruta de código que la interfaz.
fn compare_dirs(left: &Path, right: &Path, deep: bool, meta_check: bool) -> Vec<Entry> {
    let mut left_fs = connect(&Spec::Local(left.to_path_buf())).expect("abrir carpeta izquierda");
    let mut right_fs = connect(&Spec::Local(right.to_path_buf())).expect("abrir carpeta derecha");
    compare(
        left_fs.as_mut(),
        right_fs.as_mut(),
        deep,
        meta_check,
        &std::collections::HashSet::new(),
        &std::collections::HashSet::new(),
        &[],
        &[],
        &AtomicBool::new(false),
    )
    .expect("comparar carpetas")
}

fn status_of(entries: &[Entry], rel: &str) -> Status {
    entries
        .iter()
        .find(|entry| entry.rel == Path::new(rel))
        .unwrap_or_else(|| panic!("no se encontró la entrada {rel}"))
        .status
}

fn has_diff(entries: &[Entry], rel: &str) -> bool {
    entries
        .iter()
        .find(|entry| entry.rel == Path::new(rel))
        .unwrap_or_else(|| panic!("no se encontró la entrada {rel}"))
        .has_diff
}

fn write(base: &Path, rel: &str, bytes: &[u8]) {
    let path = base.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("crear carpeta de prueba");
    }
    std::fs::write(path, bytes).expect("escribir archivo de prueba");
}

#[test]
fn detecta_altas_bajas_y_contenido_distinto_en_carpetas_anidadas() {
    let left = tempfile::tempdir().expect("temporal izquierdo");
    let right = tempfile::tempdir().expect("temporal derecho");

    write(left.path(), "comun/igual.txt", b"mismo contenido\n");
    write(right.path(), "comun/igual.txt", b"mismo contenido\n");

    write(left.path(), "comun/distinto.txt", b"izquierda\n");
    write(right.path(), "comun/distinto.txt", b"derecha\n");

    write(left.path(), "solo_izquierda.txt", b"solo aqui\n");
    write(right.path(), "solo_derecha.txt", b"solo alli\n");

    write(left.path(), "anidada/profunda/archivo.txt", b"a\n");
    write(right.path(), "anidada/profunda/archivo.txt", b"b\n");

    let entries = compare_dirs(left.path(), right.path(), false, false);

    assert_eq!(status_of(&entries, "comun/igual.txt"), Status::Same);
    assert_eq!(status_of(&entries, "comun/distinto.txt"), Status::Different);
    assert_eq!(status_of(&entries, "solo_izquierda.txt"), Status::LeftOnly);
    assert_eq!(status_of(&entries, "solo_derecha.txt"), Status::RightOnly);
    assert_eq!(
        status_of(&entries, "anidada/profunda/archivo.txt"),
        Status::Different
    );

    // Las carpetas que contienen algo distinto se marcan para el árbol.
    assert!(!has_diff(&entries, "comun/igual.txt"));
    assert!(has_diff(&entries, "comun/distinto.txt"));
    assert!(has_diff(&entries, "comun"));
    assert!(has_diff(&entries, "anidada"));
    assert!(has_diff(&entries, "anidada/profunda"));
}

#[test]
fn distingue_cambios_binarios_de_cambios_de_texto() {
    let left = tempfile::tempdir().expect("temporal izquierdo");
    let right = tempfile::tempdir().expect("temporal derecho");

    // Mismo binario: no hay diferencias.
    write(left.path(), "igual.bin", &[0, 1, 2, 3, 0, 255]);
    write(right.path(), "igual.bin", &[0, 1, 2, 3, 0, 255]);

    // Binarios distintos: un byte cambiado debe ser Different, nunca EolOnly.
    write(left.path(), "cambia.bin", &[0, 1, 2, 3, 0, 255]);
    write(right.path(), "cambia.bin", &[0, 1, 2, 3, 1, 255]);

    // Texto idéntico y texto realmente distinto.
    write(left.path(), "texto.txt", b"linea uno\nlinea dos\n");
    write(right.path(), "texto.txt", b"linea uno\nlinea dos\n");
    write(left.path(), "texto_cambia.txt", b"hola mundo\n");
    write(right.path(), "texto_cambia.txt", b"hola rust\n");

    let entries = compare_dirs(left.path(), right.path(), false, false);

    assert_eq!(status_of(&entries, "igual.bin"), Status::Same);
    assert_eq!(status_of(&entries, "cambia.bin"), Status::Different);
    assert_eq!(status_of(&entries, "texto.txt"), Status::Same);
    assert_eq!(status_of(&entries, "texto_cambia.txt"), Status::Different);
}

#[test]
fn detecta_diferencias_solo_de_saltos_de_linea() {
    let left = tempfile::tempdir().expect("temporal izquierdo");
    let right = tempfile::tempdir().expect("temporal derecho");

    write(left.path(), "lf.txt", b"uno\ndos\ntres\n");
    write(right.path(), "lf.txt", b"uno\r\ndos\r\ntres\r\n");

    write(left.path(), "cr.txt", b"uno\ndos\ntres\n");
    write(right.path(), "cr.txt", b"uno\rdos\rtres\r");

    write(left.path(), "final.txt", b"uno\ndos\ntres\n");
    write(right.path(), "final.txt", b"uno\ndos\ntres");

    write(left.path(), "contenido.txt", b"uno\ndos\ntres\n");
    write(right.path(), "contenido.txt", b"uno\ndos\ncuatro\n");

    let entries = compare_dirs(left.path(), right.path(), false, false);

    // `lf.txt` solo cambia LF -> CRLF; `cr.txt` solo cambia LF -> CR.
    assert_eq!(status_of(&entries, "lf.txt"), Status::EolOnly);
    assert_eq!(status_of(&entries, "cr.txt"), Status::EolOnly);
    // Solo cambia el salto de línea final.
    assert_eq!(status_of(&entries, "final.txt"), Status::EolOnly);
    assert_eq!(status_of(&entries, "contenido.txt"), Status::Different);
}

#[cfg(unix)]
#[test]
fn permisos_distintos_solo_se_reportan_con_la_comprobacion_de_metadatos() {
    use std::os::unix::fs::PermissionsExt;

    let left = tempfile::tempdir().expect("temporal izquierdo");
    let right = tempfile::tempdir().expect("temporal derecho");

    write(left.path(), "script.sh", b"#!/bin/sh\necho hola\n");
    write(right.path(), "script.sh", b"#!/bin/sh\necho hola\n");
    std::fs::set_permissions(
        left.path().join("script.sh"),
        std::fs::Permissions::from_mode(0o755),
    )
    .expect("permisos izquierda");
    std::fs::set_permissions(
        right.path().join("script.sh"),
        std::fs::Permissions::from_mode(0o644),
    )
    .expect("permisos derecha");

    let sin_metadatos = compare_dirs(left.path(), right.path(), false, false);
    assert_eq!(status_of(&sin_metadatos, "script.sh"), Status::Same);

    let con_metadatos = compare_dirs(left.path(), right.path(), false, true);
    assert_eq!(status_of(&con_metadatos, "script.sh"), Status::MetaOnly);
}

#[cfg(unix)]
#[test]
fn maneja_enlaces_simbolicos_iguales_y_presentes_en_un_solo_lado() {
    use std::os::unix::fs::symlink;

    let left = tempfile::tempdir().expect("temporal izquierdo");
    let right = tempfile::tempdir().expect("temporal derecho");

    write(left.path(), "real.txt", b"contenido\n");
    write(right.path(), "real.txt", b"contenido\n");
    symlink("real.txt", left.path().join("enlace.txt")).expect("enlace izquierdo");
    symlink("real.txt", right.path().join("enlace.txt")).expect("enlace derecho");

    // Un enlace que solo existe a la izquierda debe reportarse como tal, sin
    // seguir el destino ni confundirlo con un archivo normal.
    symlink("real.txt", left.path().join("solo_enlace.txt")).expect("enlace exclusivo");

    let entries = compare_dirs(left.path(), right.path(), false, false);

    assert_eq!(status_of(&entries, "enlace.txt"), Status::Same);
    assert_eq!(status_of(&entries, "solo_enlace.txt"), Status::LeftOnly);
}
