//! Medidas manuales y reproducibles del comparador de archivos.
//!
//! Se ejecutan solo bajo demanda:
//! ```bash
//! MIRROR_FILE_BENCH_FILES=100000 MIRROR_FILE_BENCH_MB=64 \
//! cargo test --release --locked -- --ignored --nocapture file_perf
//! ```

use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

fn rss_peak_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status.lines().find_map(|line| {
                line.strip_prefix("VmHWM:")
                    .map(str::trim)
                    .and_then(|value| value.trim_end_matches(" kB").parse().ok())
            })
        })
        .unwrap_or(0)
}

#[test]
#[ignore = "medición manual de rendimiento de árboles"]
fn file_perf_arbol() {
    let count: usize = std::env::var("MIRROR_FILE_BENCH_FILES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(10_000);
    let left = tempfile::tempdir().expect("izquierda");
    let right = tempfile::tempdir().expect("derecha");
    let started = Instant::now();
    for index in 0..count {
        let dir = format!("d{:03}", index / 1_000);
        let left_dir = left.path().join(&dir);
        let right_dir = right.path().join(&dir);
        std::fs::create_dir_all(&left_dir).expect("carpeta izq");
        std::fs::create_dir_all(&right_dir).expect("carpeta der");
        let name = format!("archivo-{index}.txt");
        let content = format!("contenido {index}\n");
        std::fs::write(left_dir.join(&name), &content).expect("archivo izq");
        let right_content = if index % 10 == 0 {
            format!("contenido {index} modificado\n")
        } else {
            content
        };
        std::fs::write(right_dir.join(&name), right_content).expect("archivo der");
    }
    let prepare = started.elapsed();

    let mut l = mirror_mirror::remote::connect(&mirror_mirror::remote::Spec::Local(
        left.path().to_path_buf(),
    ))
    .expect("fs izq");
    let mut r = mirror_mirror::remote::connect(&mirror_mirror::remote::Spec::Local(
        right.path().to_path_buf(),
    ))
    .expect("fs der");
    let started = Instant::now();
    let entries = mirror_mirror::scan::compare(
        &mut *l,
        &mut *r,
        true,
        true,
        &std::collections::HashSet::new(),
        &std::collections::HashSet::new(),
        &[],
        &[],
        &AtomicBool::new(false),
    )
    .expect("comparar árboles");
    let compare = started.elapsed();
    let differences = entries
        .iter()
        .filter(|entry| entry.status != mirror_mirror::scan::Status::Same)
        .count();
    println!(
        "file_perf arbol archivos={count} diferencias={differences} preparacion={prepare:?} comparacion={compare:?} rss_pico_kb={}",
        rss_peak_kb()
    );
}

#[test]
#[ignore = "medición manual de archivos grandes"]
fn file_perf_archivo_grande() {
    let megabytes: usize = std::env::var("MIRROR_FILE_BENCH_MB")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(64);
    let left = tempfile::tempdir().expect("izquierda");
    let right = tempfile::tempdir().expect("derecha");
    let path_l = left.path().join("grande.bin");
    let path_r = right.path().join("grande.bin");
    write_large(&path_l, megabytes, false);
    write_large(&path_r, megabytes, true);

    let mut l = mirror_mirror::remote::connect(&mirror_mirror::remote::Spec::Local(
        left.path().to_path_buf(),
    ))
    .expect("fs izq");
    let mut r = mirror_mirror::remote::connect(&mirror_mirror::remote::Spec::Local(
        right.path().to_path_buf(),
    ))
    .expect("fs der");
    let started = Instant::now();
    let entries = mirror_mirror::scan::compare(
        &mut *l,
        &mut *r,
        true,
        true,
        &std::collections::HashSet::new(),
        &std::collections::HashSet::new(),
        &[],
        &[],
        &AtomicBool::new(false),
    )
    .expect("comparar archivo grande");
    let elapsed = started.elapsed();
    let status = entries
        .first()
        .map(|entry| format!("{:?}", entry.status))
        .unwrap_or_default();
    println!(
        "file_perf archivo_grande mb={megabytes} estado={status} tiempo={elapsed:?} rss_pico_kb={}",
        rss_peak_kb()
    );
}

fn write_large(path: &Path, megabytes: usize, modify_last: bool) {
    let mut file = std::fs::File::create(path).expect("crear archivo grande");
    let chunk = vec![0x5a; 1024 * 1024];
    for _ in 0..megabytes {
        file.write_all(&chunk).expect("escribir bloque");
    }
    if modify_last {
        let marker = b"diferencia";
        file.seek(SeekFrom::Start(
            (megabytes as u64) * 1024 * 1024 - marker.len() as u64,
        ))
        .expect("posicionar");
        file.write_all(marker).expect("marcar");
    }
    file.flush().expect("vaciar");
}
