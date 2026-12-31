#![allow(unused_imports)]
use super::super::*;
use super::common::*;
use crate::diffview::DiffView;
use crate::icons::Icon;
use crate::scan::{Entry, Meta, Relocation, RelocationKind, ScanMsg, ScanResult, Status};
use std::path::PathBuf;
use std::sync::mpsc::channel;

#[test]
fn rutas_del_explorador_remoto() {
    assert_eq!(join_remote("", "var"), "var");
    assert_eq!(join_remote("/", "var"), "/var");
    assert_eq!(join_remote("/var/", "www"), "/var/www");
    assert_eq!(join_remote("/var/www", "html"), "/var/www/html");

    assert_eq!(parent_remote(""), "");
    assert_eq!(parent_remote("/"), "/");
    assert_eq!(parent_remote("/var"), "/");
    assert_eq!(parent_remote("/var/www"), "/var");
    assert_eq!(parent_remote("/var/www/"), "/var");
    assert_eq!(parent_remote("var/www"), "var");
    assert_eq!(parent_remote("var"), "");
}

#[test]
fn intercambiar_lados_voltea_solo_izquierda_derecha() {
    assert_eq!(swapped_status(Status::LeftOnly), Status::RightOnly);
    assert_eq!(swapped_status(Status::RightOnly), Status::LeftOnly);
    // El resto de estados no depende del lado.
    for s in [
        Status::Same,
        Status::Different,
        Status::MetaOnly,
        Status::EolOnly,
    ] {
        assert_eq!(swapped_status(s), s);
    }
}

#[test]
fn carpeta_con_diferencias_muestra_no_igual() {
    // Carpeta misma en ambos lados pero con diferencias dentro -> «≠».
    assert_eq!(status_glyph(Status::Same, true), Icon::Neq);
    // Carpeta realmente igual -> «=».
    assert_eq!(status_glyph(Status::Same, false), Icon::Eq);
    // Un estado distinto conserva su símbolo aunque no sea carpeta con diff.
    assert_eq!(status_glyph(Status::Different, false), Icon::Neq);
    assert_eq!(status_glyph(Status::LeftOnly, true), Icon::TriL);
    assert_eq!(status_glyph(Status::RightOnly, false), Icon::TriR);
}

#[test]
fn insignia_distingue_diferencia_de_texto() {
    // M! solo para diferencias de texto verificadas.
    assert_eq!(
        status_badge_text(Status::Different, true, false, false, false),
        Some("M!")
    );
    // Binario o remoto sin verificar: M, nunca M!.
    assert_eq!(
        status_badge_text(Status::Different, false, false, false, false),
        Some("M")
    );
    // Metadatos y saltos de línea son diferencias distintas.
    assert_eq!(
        status_badge_text(Status::MetaOnly, false, false, false, false),
        Some("M")
    );
    assert_eq!(
        status_badge_text(Status::EolOnly, false, false, false, false),
        Some("M")
    );
    assert_eq!(
        status_badge_text(Status::RightOnly, false, false, false, false),
        Some("+")
    );
    assert_eq!(
        status_badge_text(Status::LeftOnly, false, false, false, false),
        Some("-")
    );
    assert_eq!(
        status_badge_text(Status::Same, false, true, false, false),
        Some("≠")
    );
    assert_eq!(
        status_badge_text(Status::Same, false, false, true, false),
        Some("=")
    );
    assert_eq!(
        status_badge_text(Status::Same, false, false, false, false),
        None
    );
}

#[test]
fn valida_nombres_de_archivos_y_carpetas() {
    assert!(validate_name("notas.txt").is_ok());
    assert!(validate_name("  carpeta  ").is_ok());
    assert!(validate_name("").is_err());
    assert!(validate_name("   ").is_err());
    assert!(validate_name(".").is_err());
    assert!(validate_name("..").is_err());
    assert!(validate_name("a/b").is_err());
    assert!(validate_name("a\\b").is_err());
    assert!(validate_name("a\0b").is_err());
}

#[test]
fn crea_sin_igualar_carpetas_del_otro_lado() {
    let meta = Meta::default();
    let folder_both = Entry {
        rel: PathBuf::from("a"),
        is_dir: true,
        depth: 0,
        left: Some(meta.clone()),
        right: Some(meta.clone()),
        status: Status::Same,
        text_diff: false,
        has_diff: false,
        relocation: None,
        pending: false,
        excluded: false,
    };
    let folder_right = Entry {
        rel: PathBuf::from("docs"),
        is_dir: true,
        depth: 0,
        left: None,
        right: Some(meta.clone()),
        status: Status::RightOnly,
        text_diff: false,
        has_diff: true,
        relocation: None,
        pending: false,
        excluded: false,
    };
    let nested_right = Entry {
        rel: PathBuf::from("docs/sub"),
        is_dir: true,
        depth: 1,
        left: None,
        right: Some(meta.clone()),
        status: Status::RightOnly,
        text_diff: false,
        has_diff: true,
        relocation: None,
        pending: false,
        excluded: false,
    };
    let file_in_right = Entry {
        rel: PathBuf::from("docs/nota.txt"),
        is_dir: false,
        depth: 1,
        left: None,
        right: Some(meta.clone()),
        status: Status::RightOnly,
        text_diff: false,
        has_diff: true,
        relocation: None,
        pending: false,
        excluded: false,
    };
    let file_in_a = Entry {
        rel: PathBuf::from("a/nota2.txt"),
        is_dir: false,
        depth: 1,
        left: Some(meta.clone()),
        right: None,
        status: Status::LeftOnly,
        text_diff: false,
        has_diff: true,
        relocation: None,
        pending: false,
        excluded: false,
    };
    let file_both = Entry {
        rel: PathBuf::from("a/comun.txt"),
        is_dir: false,
        depth: 1,
        left: Some(meta.clone()),
        right: Some(meta.clone()),
        status: Status::Same,
        text_diff: false,
        has_diff: false,
        relocation: None,
        pending: false,
        excluded: false,
    };
    let entries = vec![
        folder_both,
        folder_right.clone(),
        nested_right.clone(),
        file_in_right.clone(),
        file_in_a.clone(),
        file_both.clone(),
    ];

    // Carpeta "docs" solo en la derecha: en la izquierda se crea en la raíz;
    // en la derecha se crea dentro de la carpeta.
    assert_eq!(manage_parent(&entries, &folder_right, true), PathBuf::new());
    assert_eq!(
        manage_parent(&entries, &folder_right, false),
        PathBuf::from("docs")
    );

    // Carpeta anidada "docs/sub" solo en la derecha: en la izquierda NO se
    // crea "docs", se usa la raíz (ancestro existente más cercano).
    assert_eq!(manage_parent(&entries, &nested_right, true), PathBuf::new());

    // Archivo "docs/nota.txt" solo en la derecha: en la izquierda NO se crea
    // la carpeta "docs"; se crea en la raíz.
    assert_eq!(
        manage_parent(&entries, &file_in_right, true),
        PathBuf::new()
    );

    // Archivo "a/nota2.txt" solo en la derecha, pero "a" existe en ambos lados:
    // en la izquierda se crea dentro de "a".
    assert_eq!(
        manage_parent(&entries, &file_in_a, true),
        PathBuf::from("a")
    );

    // Archivo presente en ambos lados: se crea junto a él en ambos.
    assert_eq!(
        manage_parent(&entries, &file_both, true),
        PathBuf::from("a")
    );
    assert_eq!(
        manage_parent(&entries, &file_both, false),
        PathBuf::from("a")
    );
}

#[test]
fn patrones_glob_de_exclusion() {
    assert!(glob_match("a.tmp", "*.tmp"));
    assert!(!glob_match("dir/a.tmp", "*.tmp")); // `*` no cruza `/`
    assert!(!glob_match("a.txt", "*.tmp"));
    assert!(glob_match("node_modules/x/y.js", "node_modules/**"));
    assert!(glob_match("a/b/c.log", "**/*.log"));
    assert!(glob_match("x.log", "*.log"));
    assert!(glob_match("file1.txt", "file?.txt"));
    assert!(!glob_match("file10.txt", "file?.txt"));

    let excl = "*.tmp\n# comentario\nnode_modules/**\n";
    assert!(match_exclusions(PathBuf::from("x.tmp").as_path(), excl));
    assert!(match_exclusions(
        PathBuf::from("dir/sub/x.tmp").as_path(),
        excl
    ));
    assert!(match_exclusions(
        PathBuf::from("node_modules/pkg/index.js").as_path(),
        excl
    ));
    assert!(!match_exclusions(
        PathBuf::from("src/main.rs").as_path(),
        excl
    ));
}

#[test]
fn la_comparacion_abre_con_las_carpetas_plegadas() {
    use super::egui;
    use std::sync::mpsc::channel;
    let m = || Some(Meta::default());
    let entries = vec![
        entry("a", true, m(), m(), Status::Same),
        entry("a/x.txt", false, m(), m(), Status::Same),
        entry("b", true, m(), m(), Status::Same),
    ];
    let mut app = super::App::new();
    app.collapse_next = true;
    let (tx, rx) = channel();
    app.rx = Some(rx);
    app.scanning = true;
    tx.send(ScanMsg::Done(super::ScanResult {
        entries,
        git_l: None,
        git_r: None,
    }))
    .unwrap();
    let ctx = egui::Context::default();
    app.poll(&ctx);
    // Las carpetas de la tabla quedan plegadas; los archivos no se pliegan.
    assert!(app.collapsed.contains(&PathBuf::from("a")));
    assert!(app.collapsed.contains(&PathBuf::from("b")));
    assert!(!app.collapsed.contains(&PathBuf::from("a/x.txt")));
}

#[test]
fn abre_un_archivo_mientras_la_comparacion_sigue_en_curso() {
    use super::egui;
    use crate::remote::Spec;
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().expect("carpeta temporal");
    let (l, r) = (dir.path().join("l"), dir.path().join("r"));
    std::fs::create_dir_all(&l).unwrap();
    std::fs::create_dir_all(&r).unwrap();
    std::fs::write(l.join("a.txt"), b"uno\n").unwrap();
    std::fs::write(r.join("a.txt"), b"dos\n").unwrap();

    let sl = Spec::Local(l);
    let sr = Spec::Local(r);
    let mut app = super::App::new();
    // Simula la comparación en curso: ya llegó el listado (pendiente de verificar),
    // pero el escaneo general todavía no envía Done.
    let (tx, rx) = channel();
    app.rx = Some(rx);
    app.scanning = true;
    app.pending = Some((sl.clone(), sr.clone()));
    let m = || Some(Meta::default());
    let mut listed = entry("a.txt", false, m(), m(), Status::Same);
    listed.pending = true;
    tx.send(ScanMsg::Listed(vec![listed])).unwrap();
    let _keep_tx_alive = tx;

    let ctx = egui::Context::default();
    app.poll(&ctx);
    assert!(app.scanning, "la verificación general aún no ha terminado");
    assert!(app.spec_l.as_ref() == Some(&sl));
    assert!(app.spec_r.as_ref() == Some(&sr));

    app.open_entry_tab(0, &ctx);
    assert_eq!(
        app.tabs.len(),
        1,
        "debe poder abrirse el archivo aunque la comparación siga en curso"
    );
    assert!(app.tabs[0].left.spec == sl);
    assert!(app.tabs[0].right.spec == sr);

    let deadline = Instant::now() + Duration::from_secs(5);
    while app.tabs[0].diff.is_none() && Instant::now() < deadline {
        app.poll_tabs(&ctx);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        app.tabs[0].diff.is_some(),
        "la pestaña debe cargar el contenido durante la comparación"
    );
}

#[test]
fn guarda_un_archivo_mientras_la_comparacion_de_carpetas_sigue_en_curso() {
    use crate::remote::Spec;
    use crate::tabs::FileRef;
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().expect("carpeta temporal");
    let (l, r) = (dir.path().join("l"), dir.path().join("r"));
    std::fs::create_dir_all(&l).unwrap();
    std::fs::create_dir_all(&r).unwrap();
    std::fs::write(l.join("a.txt"), b"uno\n").unwrap();
    std::fs::write(r.join("a.txt"), b"dos\n").unwrap();

    let mut app = super::App::new();
    app.spec_l = Some(Spec::Local(l.clone()));
    app.spec_r = Some(Spec::Local(r.clone()));
    let m = || Some(Meta::default());
    app.entries = vec![entry("a.txt", false, m(), m(), Status::Different)];
    let ctx = egui::Context::default();
    let left = FileRef {
        spec: Spec::Local(l.clone()),
        rel: PathBuf::from("a.txt"),
        exists: true,
    };
    let right = FileRef {
        spec: Spec::Local(r.clone()),
        rel: PathBuf::from("a.txt"),
        exists: true,
    };
    app.open_tab(left, right, &ctx);
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.tabs[0].diff.is_none() && Instant::now() < deadline {
        app.poll_tabs(&ctx);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(app.tabs[0].diff.is_some());

    // La comparación de carpetas sigue activa (el canal no ha enviado Done).
    app.scanning = true;
    let (tx, rx) = channel();
    app.rx = Some(rx);

    // Se edita el lado derecho y se guarda mientras el escaneo continúa.
    app.tabs[0].diff.as_mut().unwrap().buf_r = "uno\n".into();
    let tab_id = app.tabs[0].id;
    app.start_save(tab_id, false, &ctx);
    assert!(app.copying, "el guardado debe iniciarse durante el escaneo");

    let deadline = Instant::now() + Duration::from_secs(5);
    while app.copying && Instant::now() < deadline {
        app.poll(&ctx);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!app.copying, "el guardado debe terminar sin esperar al escaneo");
    assert!(app.scanning, "la comparación de carpetas debe seguir en curso");
    assert_eq!(std::fs::read_to_string(r.join("a.txt")).unwrap(), "uno\n");
    assert_eq!(app.journal.len(), 1, "el guardado queda en el historial");
    assert_eq!(
        app.pending_entry_refreshes.len(),
        1,
        "la fila se refresca cuando termine la comparación"
    );

    // Al terminar el escaneo se aplica el refresco pendiente de la fila.
    tx.send(ScanMsg::Done(super::ScanResult {
        entries: vec![entry("a.txt", false, m(), m(), Status::Different)],
        git_l: None,
        git_r: None,
    }))
    .unwrap();
    app.poll(&ctx);
    assert!(!app.scanning);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && app.entries[0].status != Status::Same {
        app.poll_entry_updates();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        app.entries[0].status,
        Status::Same,
        "la fila guardada debe quedar actualizada tras el escaneo"
    );
}

#[test]
fn actualizar_una_entrada_recalcula_solo_su_fila_y_sus_padres() {
    let m = || Some(Meta::default());
    let mut app = super::App::new();
    app.entries = vec![
        entry("src", true, m(), m(), Status::Same),
        entry("src/a.txt", false, m(), m(), Status::Different),
        entry("src/b.txt", false, m(), m(), Status::Same),
    ];
    app.entries[0].has_diff = true;

    // El archivo guardado pasa a ser igual: la carpeta deja de tener diferencias.
    app.apply_entry_update(true, entry("src/a.txt", false, m(), m(), Status::Same));
    assert_eq!(app.entries.len(), 3, "no se añaden ni se quitan filas");
    assert_eq!(app.entries[1].status, Status::Same);
    assert!(!app.entries[0].has_diff);

    // Si otro hermano sigue difiriendo, la carpeta debe seguir marcada.
    app.entries[2].status = Status::Different;
    app.apply_entry_update(true, entry("src/a.txt", false, m(), m(), Status::Same));
    assert!(app.entries[0].has_diff);

    // Y al resolver el último hermano, el padre vuelve a quedar limpio.
    app.apply_entry_update(true, entry("src/b.txt", false, m(), m(), Status::Same));
    assert!(!app.entries[0].has_diff);
}

#[test]
fn guardar_refresca_solo_la_fila_afectada_en_segundo_plano() {
    use crate::remote::Spec;
    use crate::tabs::FileRef;
    use std::time::{Duration, Instant};

    let base = std::env::temp_dir().join(format!(
        "mirror_mirror_row_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let (l, r) = (base.join("l"), base.join("r"));
    std::fs::create_dir_all(&l).unwrap();
    std::fs::create_dir_all(&r).unwrap();
    std::fs::write(l.join("a.txt"), b"uno\n").unwrap();
    std::fs::write(r.join("a.txt"), b"uno\n").unwrap();

    let mut app = super::App::new();
    app.spec_l = Some(Spec::Local(l.clone()));
    app.spec_r = Some(Spec::Local(r.clone()));
    let m = || Some(Meta::default());
    app.entries = vec![entry("a.txt", false, m(), m(), Status::Different)];

    // Se guarda el contenido del lado izquierdo: ahora coincide con el derecho.
    std::fs::write(l.join("a.txt"), b"uno\n").unwrap();
    let file = FileRef {
        spec: Spec::Local(l.clone()),
        rel: PathBuf::from("a.txt"),
        exists: true,
    };
    let ctx = egui::Context::default();
    app.spawn_entry_refresh_for(&file, &ctx);

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        app.poll_entry_updates();
        if app.entries[0].status == Status::Same {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(app.entries[0].status, Status::Same);
    assert_eq!(
        app.entries.len(),
        1,
        "no se recalcula la comparación entera"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn boton_buscar_abre_el_modal() {
    use super::egui;
    use egui::Modifiers;
    let m = || Some(Meta::default());
    let mut app = super::App::new();
    app.entries = vec![entry("a.txt", false, m(), m(), Status::Same)];
    let ctx = egui::Context::default();
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    let rect = app.dbg.search_button.expect("no se dibujó el botón Buscar");
    ui_click(&mut app, &ctx, rect.center(), false, false, false);
    assert!(
        app.search_prompt.is_some(),
        "el botón Buscar no abrió el modal"
    );
}

#[test]
fn buscador_de_carpetas_y_archivos() {
    use crate::treeview::TreeRow;
    let m = || Some(Meta::default());
    let entries = vec![
        entry("src/main.rs", false, m(), m(), Status::Same),
        entry("src/lib.rs", false, m(), None, Status::LeftOnly),
        entry("docs/readme.md", false, None, m(), Status::RightOnly),
    ];
    let mut app = super::App::new();
    app.entries = entries;

    let (hits, _) = app.search_matches("main", false, false);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].rel, PathBuf::from("src/main.rs"));
    assert!(hits[0].left && hits[0].right);

    // La búsqueda no distingue mayúsculas y marca el lado de cada fila.
    let (hits, _) = app.search_matches("LIB", false, false);
    assert_eq!(hits[0].rel, PathBuf::from("src/lib.rs"));
    assert!(hits[0].left && !hits[0].right);

    app.focus_on_match(&hits[0]);
    assert_eq!(app.scroll_to_entry, Some(1));
    assert!(app.selected.contains(&1));

    // Sin tabla de comparación se busca en las filas del árbol.
    app.entries.clear();
    app.tree_l.rows.push(TreeRow {
        rel: PathBuf::from("docs/readme.md"),
        is_dir: false,
        size: 1,
        modified: None,
        depth: 1,
    });
    let (hits, _) = app.search_matches("readme", false, false);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].entry.is_none());
    app.focus_on_match(&hits[0]);
    assert!(app.tree_l.scroll_to.is_some());
    assert!(app.tree_l.expanded.contains(&PathBuf::from("docs")));
}

#[test]
fn atajos_de_seleccion_de_diferencias() {
    use super::egui;
    use egui::{Event, Key, Modifiers};
    let m = || Some(Meta::default());
    let entries = vec![
        entry("a.txt", false, m(), None, Status::LeftOnly),
        entry("b.txt", false, None, m(), Status::RightOnly),
        entry("c.txt", false, m(), m(), Status::Same),
    ];
    let mut app = super::App::new();
    app.entries = entries;
    app.diff_side = super::DiffSide::Right;
    let ctx = egui::Context::default();

    // Ctrl+D: comportamiento normal, ambas diferencias.
    let mods = Modifiers {
        command: true,
        ctrl: true,
        ..Default::default()
    };
    ui_render(
        &mut app,
        &ctx,
        vec![Event::Key {
            key: Key::D,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: mods,
        }],
        mods,
        false,
    );
    assert_eq!(app.diff_side, super::DiffSide::Both);
    assert_eq!(app.selected.len(), 2);

    // Ctrl+Mayús+D: solo se selecciona lo que existe en la izquierda.
    let mods = Modifiers {
        command: true,
        ctrl: true,
        shift: true,
        ..Default::default()
    };
    ui_render(
        &mut app,
        &ctx,
        vec![Event::Key {
            key: Key::D,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: mods,
        }],
        mods,
        false,
    );
    assert_eq!(app.diff_side, super::DiffSide::Left);
    assert_eq!(app.selected.len(), 1);
}

#[test]
fn oculta_entradas_del_panel_opuesto() {
    use super::{side_matches, DiffSide};
    let m = || Some(Meta::default());
    let izq = entry("a.txt", false, m(), None, Status::LeftOnly);
    let der = entry("b.txt", false, None, m(), Status::RightOnly);
    let ambos = entry("c.txt", false, m(), m(), Status::Same);

    assert!(side_matches(&izq, DiffSide::Both));
    assert!(side_matches(&der, DiffSide::Both));
    assert!(side_matches(&ambos, DiffSide::Both));

    // Con referencia izquierda, lo que solo existe a la derecha se oculta.
    assert!(side_matches(&izq, DiffSide::Left));
    assert!(!side_matches(&der, DiffSide::Left));
    assert!(side_matches(&ambos, DiffSide::Left));

    // Y al revés con referencia derecha.
    assert!(!side_matches(&izq, DiffSide::Right));
    assert!(side_matches(&der, DiffSide::Right));
    assert!(side_matches(&ambos, DiffSide::Right));
}

#[test]
fn seleccionar_diferencias_por_lado() {
    use super::{ancestors_of, diff_indices, DiffSide};
    let m = || Some(Meta::default());
    let entries = vec![
        entry("a.txt", false, m(), None, Status::LeftOnly),
        entry("b.txt", false, None, m(), Status::RightOnly),
        entry("c.txt", false, m(), m(), Status::Different),
        entry("d.txt", false, m(), m(), Status::Same),
        entry("src/e.txt", false, m(), None, Status::LeftOnly),
    ];
    let all = |_: &Entry| false;

    assert_eq!(diff_indices(&entries, DiffSide::Both, all).len(), 4);
    assert_eq!(diff_indices(&entries, DiffSide::Left, all).len(), 3);
    assert_eq!(diff_indices(&entries, DiffSide::Right, all).len(), 2);

    // Un archivo oculto por .gitignore no se selecciona en ningún modo.
    let hidden = |e: &Entry| e.rel.as_path() == std::path::Path::new("c.txt");
    assert_eq!(diff_indices(&entries, DiffSide::Both, hidden).len(), 3);

    let anc = ancestors_of(&entries, &diff_indices(&entries, DiffSide::Left, all));
    assert!(anc.contains(&PathBuf::from("src")));
    assert!(!anc.contains(&PathBuf::from("docs")));
}

#[test]
fn refrescar_arbol_tras_seleccionar_diferencias() {
    use std::collections::BTreeSet;
    let m = || Some(Meta::default());
    let entries = vec![
        entry("src", true, m(), m(), Status::Same),
        entry("src/e.txt", false, m(), None, Status::LeftOnly),
        entry("docs", true, m(), m(), Status::Same),
        entry("docs/f.txt", false, None, m(), Status::RightOnly),
    ];
    let mut app = super::App::new();
    app.entries = entries;
    app.selected = BTreeSet::from([1]); // solo src/e.txt
    app.refresh_tree_for_selection();

    assert!(app.collapsed.contains(&PathBuf::from("docs")));
    assert!(!app.collapsed.contains(&PathBuf::from("src")));
    // El árbol se reconstruye solo con el primer nivel.
    assert_eq!(app.tree_l.rows.len(), 2);
    assert_eq!(app.tree_r.rows.len(), 2);
}

#[test]
fn abrir_workspace_restaura_pestanas_y_opciones() {
    use crate::vault::{ConnectionProfile, ProfileMeta};
    use crate::workspace::{FileWorkspace, ViewOptions, WorkspaceEndpoint, WorkspaceFile};

    let dir = tempfile::tempdir().expect("carpeta temporal");
    std::fs::write(dir.path().join("a.txt"), "uno\n").expect("izquierda");
    std::fs::write(dir.path().join("b.txt"), "dos\n").expect("derecha");
    let endpoint = |name: &str, file: &str| {
        WorkspaceEndpoint::file(
            ConnectionProfile::LocalPath {
                meta: ProfileMeta::named(name),
                path: dir.path().display().to_string(),
            },
            file,
            true,
        )
    };
    let workspace = WorkspaceFile {
        name: "Prueba".into(),
        files: vec![FileWorkspace {
            left: endpoint("izq", "a.txt"),
            right: endpoint("der", "b.txt"),
        }],
        active_tab: 1,
        view: ViewOptions {
            only_diff: true,
            tree_filter: "txt".into(),
            diff_show_all: false,
            diff_context: 5,
            ..ViewOptions::default()
        },
        ..WorkspaceFile::default()
    };

    let ctx = egui::Context::default();
    let mut app = super::App::new();
    let warnings = app.restore_workspace(&workspace, &ctx);

    assert!(warnings.is_empty(), "avisos: {warnings:?}");
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.active, 1);
    assert_eq!(app.tabs[0].left.rel, PathBuf::from("a.txt"));
    assert_eq!(app.tabs[0].right.rel, PathBuf::from("b.txt"));
    assert!(app.only_diff);
    assert_eq!(app.tree_filter, "txt");
    assert!(!app.diff_show_all);
    assert_eq!(app.diff_context, 5);
}

#[test]
fn load_session_restaura_exclusiones_y_diferencias() {
    use crate::workspace::{DiffExclusion, ExclusionKind};

    let left = tempfile::tempdir().expect("izquierda");
    let right = tempfile::tempdir().expect("derecha");
    std::fs::write(left.path().join("a.txt"), "uno\n").expect("archivo izq");
    std::fs::write(right.path().join("a.txt"), "uno\n").expect("archivo der");
    std::fs::write(left.path().join("oculto.txt"), "secreto\n").expect("oculto izq");
    std::fs::write(right.path().join("oculto.txt"), "secreto\n").expect("oculto der");

    let mut app = super::App::new();
    app.sessions.insert(0, crate::profiles::Session {
        name: "guardada".into(),
        left: crate::profiles::Profile {
            name: "izq".into(),
            kind: "local".into(),
            path: left.path().display().to_string(),
            ..Default::default()
        },
        right: crate::profiles::Profile {
            name: "der".into(),
            kind: "local".into(),
            path: right.path().display().to_string(),
            ..Default::default()
        },
        deep: true,
        meta_check: false,
        diff_exclusions_l: vec![DiffExclusion {
            pattern: "version".into(),
            kind: ExclusionKind::Literal,
        }],
        diff_exclusions_r: vec![DiffExclusion {
            pattern: "^fecha".into(),
            kind: ExclusionKind::Regex,
        }],
        excluded_paths: vec![PathBuf::from("oculto.txt")],
        ..Default::default()
    });

    let ctx = egui::Context::default();
    app.load_session(0, &ctx);

    assert_eq!(app.diff_exclusions_l.len(), 1);
    assert_eq!(app.diff_exclusions_l[0].pattern, "version");
    assert!(matches!(app.diff_exclusions_l[0].kind, ExclusionKind::Literal));
    assert_eq!(app.diff_exclusions_r.len(), 1);
    assert_eq!(app.diff_exclusions_r[0].pattern, "^fecha");
    assert!(matches!(app.diff_exclusions_r[0].kind, ExclusionKind::Regex));
    assert!(app.path_is_excluded(PathBuf::from("oculto.txt").as_path()));

    // Al guardar de nuevo la sesión, las exclusiones manuales se conservan.
    let saved = app.build_current_session("guardada".into(), None, &mut Vec::new());
    assert_eq!(saved.excluded_paths, vec![PathBuf::from("oculto.txt")]);
    assert_eq!(saved.diff_exclusions_l, app.diff_exclusions_l);
    assert_eq!(saved.diff_exclusions_r, app.diff_exclusions_r);
    app.cancel_all();
}

#[test]
fn abrir_workspace_restaura_rutas_excluidas() {
    use crate::workspace::{ViewOptions, WorkspaceFile};
    let mut workspace = WorkspaceFile::default();
    workspace.view = ViewOptions {
        excluded_paths: vec![PathBuf::from("docs"), PathBuf::from("build/out.log")],
        ..ViewOptions::default()
    };
    let ctx = egui::Context::default();
    let mut app = super::App::new();
    app.exclude_paths([PathBuf::from("viejo")]);
    let warnings = app.restore_workspace(&workspace, &ctx);
    assert!(warnings.is_empty());
    assert!(app.path_is_excluded(PathBuf::from("docs").as_path()));
    assert!(app.path_is_excluded(PathBuf::from("docs/sub/a.txt").as_path()));
    assert!(app.path_is_excluded(PathBuf::from("build/out.log/extra").as_path()));
    assert!(app.path_is_excluded(PathBuf::from("build/out.log").as_path()));
    assert!(!app.path_is_excluded(PathBuf::from("viejo").as_path()));

    let captured = app.capture_workspace("prueba".into());
    assert_eq!(
        captured.view.excluded_paths,
        vec![PathBuf::from("build/out.log"), PathBuf::from("docs")]
    );
}

#[test]
fn oculta_gitignore_por_lado() {
    let mut b = ignore::gitignore::GitignoreBuilder::new("/repo");
    b.add_line(None, "*.log").unwrap();
    b.add_line(None, "target/").unwrap();
    let gi = b.build().unwrap();
    let meta = || Some(Meta::default());

    let solo_izq_log = entry("a.log", false, meta(), None, Status::LeftOnly);
    let ambos_log = entry("b.log", false, meta(), meta(), Status::Same);
    let normal = entry("c.txt", false, meta(), None, Status::LeftOnly);

    // Sin activar el filtro no se oculta nada.
    assert!(!crate::treeview::hidden_by_gitignore(
        &solo_izq_log,
        Some(&gi),
        false,
        None,
        false
    ));
    // Existe solo en el lado que lo ignora: se oculta.
    assert!(crate::treeview::hidden_by_gitignore(
        &solo_izq_log,
        Some(&gi),
        true,
        None,
        false
    ));
    // Existe en ambos lados: si solo lo ignora uno, sigue visible.
    assert!(!crate::treeview::hidden_by_gitignore(
        &ambos_log,
        Some(&gi),
        true,
        None,
        true
    ));
    // Un archivo no ignorado permanece visible.
    assert!(!crate::treeview::hidden_by_gitignore(
        &normal,
        Some(&gi),
        true,
        None,
        false
    ));
    // El contenido de una carpeta ignorada también se oculta.
    let dentro_de_target = entry("target/debug/x.bin", false, meta(), None, Status::LeftOnly);
    assert!(crate::treeview::hidden_by_gitignore(
        &dentro_de_target,
        Some(&gi),
        true,
        None,
        false
    ));
}
#[test]
fn plan_izquierda_a_derecha() {
    use super::{SyncAction, SyncMode, SyncOptions};
    let entries = vec![
        entry("nuevo.txt", false, Some(meta(10)), None, Status::LeftOnly),
        entry(
            "cambia.txt",
            false,
            Some(meta(20)),
            Some(meta(5)),
            Status::Different,
        ),
        entry(
            "igual.txt",
            false,
            Some(meta(7)),
            Some(meta(7)),
            Status::Same,
        ),
        entry(
            "huerfano.txt",
            false,
            None,
            Some(meta(9)),
            Status::RightOnly,
        ),
    ];
    let options = SyncOptions {
        mode: SyncMode::LeftToRight,
        copy_new: true,
        update_modified: true,
        delete_orphans: true,
        rename_moves: true,
        exclusions: String::new(),
    };
    let plan = plan_for(entries, options);
    assert_eq!(plan.stats.copy_new, 1);
    assert_eq!(plan.stats.update, 1);
    assert_eq!(plan.stats.delete, 1);
    assert_eq!(plan.stats.skip, 1);
    // El total de bytes suma copias y borrados.
    assert_eq!(plan.stats.bytes, 10 + 20 + 9);

    let nuevo = plan
        .items
        .iter()
        .find(|i| i.rel.as_path() == std::path::Path::new("nuevo.txt"))
        .unwrap();
    assert_eq!(nuevo.action, SyncAction::CopyNew);
    assert!(nuevo.from_left);

    let huerfano = plan
        .items
        .iter()
        .find(|i| i.rel.as_path() == std::path::Path::new("huerfano.txt"))
        .unwrap();
    assert_eq!(huerfano.action, SyncAction::Delete);
    // Borrar del lado derecho.
    assert!(!huerfano.from_left);
}

#[test]
fn plan_respeta_exclusiones() {
    use super::{SyncMode, SyncOptions};
    let entries = vec![
        entry("mantener.txt", false, Some(meta(1)), None, Status::LeftOnly),
        entry("basura.tmp", false, Some(meta(2)), None, Status::LeftOnly),
    ];
    let options = SyncOptions {
        mode: SyncMode::LeftToRight,
        copy_new: true,
        update_modified: true,
        delete_orphans: false,
        rename_moves: true,
        exclusions: "*.tmp".into(),
    };
    let plan = plan_for(entries, options);
    assert_eq!(plan.items.len(), 1);
    assert_eq!(plan.items[0].rel, PathBuf::from("mantener.txt"));
}

#[test]
fn plan_bidireccional_marca_conflictos() {
    use super::{SyncAction, SyncMode, SyncOptions};
    let entries = vec![
        entry("solo_izq.txt", false, Some(meta(1)), None, Status::LeftOnly),
        entry(
            "solo_der.txt",
            false,
            None,
            Some(meta(2)),
            Status::RightOnly,
        ),
        entry(
            "conflicto.txt",
            false,
            Some(meta(3)),
            Some(meta(4)),
            Status::Different,
        ),
        entry(
            "igual.txt",
            false,
            Some(meta(5)),
            Some(meta(5)),
            Status::Same,
        ),
    ];
    let options = SyncOptions {
        mode: SyncMode::Bidirectional,
        copy_new: true,
        update_modified: true,
        delete_orphans: false,
        rename_moves: true,
        exclusions: String::new(),
    };
    let plan = plan_for(entries, options);
    assert_eq!(plan.stats.copy_new, 2);
    assert_eq!(plan.stats.conflict, 1);
    assert_eq!(plan.stats.skip, 1);

    let izq = plan
        .items
        .iter()
        .find(|i| i.rel.as_path() == std::path::Path::new("solo_izq.txt"))
        .unwrap();
    assert!(izq.from_left);
    let der = plan
        .items
        .iter()
        .find(|i| i.rel.as_path() == std::path::Path::new("solo_der.txt"))
        .unwrap();
    assert!(!der.from_left);
    let conflicto = plan
        .items
        .iter()
        .find(|i| i.rel.as_path() == std::path::Path::new("conflicto.txt"))
        .unwrap();
    assert_eq!(conflicto.action, SyncAction::Conflict);
}

#[test]
fn tamano_recursivo_de_carpeta() {
    let entries = vec![
        entry("docs", true, Some(meta(0)), Some(meta(0)), Status::Same),
        entry(
            "docs/a.txt",
            false,
            Some(meta(10)),
            Some(meta(10)),
            Status::Same,
        ),
        entry("docs/sub", true, Some(meta(0)), Some(meta(0)), Status::Same),
        entry(
            "docs/sub/b.txt",
            false,
            Some(meta(25)),
            Some(meta(30)),
            Status::Different,
        ),
        entry(
            "otro.txt",
            false,
            Some(meta(99)),
            Some(meta(99)),
            Status::Same,
        ),
    ];
    // Solo cuenta los archivos bajo "docs", por el lado pedido.
    assert_eq!(
        folder_size(&entries, PathBuf::from("docs").as_path(), true),
        (35, 2)
    );
    assert_eq!(
        folder_size(&entries, PathBuf::from("docs").as_path(), false),
        (40, 2)
    );
    // Una carpeta sin archivos da cero.
    assert_eq!(
        folder_size(&entries, PathBuf::from("docs/vacia").as_path(), true),
        (0, 0)
    );
}

#[test]
fn filtro_solo_contenido_omite_metadatos_y_saltos() {
    let entries = vec![
        entry("docs", true, Some(meta(0)), Some(meta(0)), Status::Same),
        entry(
            "docs/eol.txt",
            false,
            Some(meta(1)),
            Some(meta(1)),
            Status::EolOnly,
        ),
        entry(
            "docs/meta.txt",
            false,
            Some(meta(1)),
            Some(meta(1)),
            Status::MetaOnly,
        ),
        entry(
            "docs/real.txt",
            false,
            Some(meta(2)),
            Some(meta(3)),
            Status::Different,
        ),
        entry(
            "docs/nested",
            true,
            Some(meta(0)),
            Some(meta(0)),
            Status::Same,
        ),
        entry(
            "docs/nested/nuevo.txt",
            false,
            Some(meta(4)),
            None,
            Status::LeftOnly,
        ),
        entry(
            "otro.txt",
            false,
            Some(meta(5)),
            Some(meta(5)),
            Status::Same,
        ),
        {
            let mut e = entry(
                "docs/excluido.txt",
                false,
                Some(meta(6)),
                Some(meta(7)),
                Status::Different,
            );
            e.excluded = true;
            e
        },
    ];
    let vis = content_diff_paths(&entries);
    // Diferencias reales y sus carpetas contenedoras: visibles.
    assert!(vis.contains(&PathBuf::from("docs/real.txt")));
    assert!(vis.contains(&PathBuf::from("docs/nested/nuevo.txt")));
    assert!(vis.contains(&PathBuf::from("docs")));
    assert!(vis.contains(&PathBuf::from("docs/nested")));
    // Solo metadatos o solo saltos de línea: omitidos.
    assert!(!vis.contains(&PathBuf::from("docs/eol.txt")));
    assert!(!vis.contains(&PathBuf::from("docs/meta.txt")));
    assert!(!vis.contains(&PathBuf::from("otro.txt")));
    // Excluido por exclusiones por diferencias: omitido.
    assert!(!vis.contains(&PathBuf::from("docs/excluido.txt")));
}

#[test]
fn plan_usa_rename_para_contenido_identico_ya_presente() {
    let mut left = entry("nuevo.txt", false, Some(meta(10)), None, Status::LeftOnly);
    left.relocation = Some(Relocation {
        counterpart: PathBuf::from("viejo.txt"),
        kind: RelocationKind::Renamed,
    });
    let mut right = entry("viejo.txt", false, None, Some(meta(10)), Status::RightOnly);
    right.relocation = Some(Relocation {
        counterpart: PathBuf::from("nuevo.txt"),
        kind: RelocationKind::Renamed,
    });
    let options = SyncOptions {
        mode: SyncMode::LeftToRight,
        copy_new: true,
        update_modified: true,
        delete_orphans: false,
        rename_moves: true,
        exclusions: String::new(),
    };
    let plan = plan_for(vec![left, right], options);
    assert_eq!(plan.stats.rename, 1);
    assert_eq!(plan.stats.copy_new, 0);
    assert_eq!(plan.stats.delete, 0);
    assert_eq!(plan.items.len(), 1);
    let item = &plan.items[0];
    assert_eq!(item.action, SyncAction::Rename);
    assert_eq!(item.rel, PathBuf::from("nuevo.txt"));
    assert_eq!(
        item.rename_from.as_deref(),
        Some(std::path::Path::new("viejo.txt"))
    );
    assert!(!item.rename_in_left);
    assert_eq!(plan.selected.len(), 1);
}

#[test]
fn comparar_ramas_exige_un_repositorio_git_y_dos_ramas_distintas() {
    use crate::app::branches::branch_compare_specs;
    use crate::remote::Spec;
    let dir = std::env::temp_dir().join(format!(
        "mirror-mirror-branch-compare-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let err = branch_compare_specs(&dir.display().to_string(), "main", "feature")
        .err()
        .unwrap();
    assert!(err.contains("repositorio git"), "{err}");

    let repo = git2::Repository::init(&dir).unwrap();
    if let Ok(mut cfg) = repo.config() {
        // En Windows `core.autocrlf` suele estar activo; aquí no se toca la
        // carpeta de trabajo, pero así la prueba no depende del sistema.
        let _ = cfg.set_bool("core.autocrlf", false);
    }
    let blob = repo.blob(b"hola").unwrap();
    let mut tb = repo.treebuilder(None).unwrap();
    tb.insert("a.txt", blob, 0o100644).unwrap();
    let tree_id = tb.write().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let sig = git2::Signature::now("Prueba", "prueba@example.com").unwrap();
    let oid = repo
        .commit(Some("refs/heads/main"), &sig, &sig, "inicio", &tree, &[])
        .unwrap();
    let commit = repo.find_commit(oid).unwrap();
    repo.branch("feature", &commit, false).unwrap();

    let err = branch_compare_specs(&dir.display().to_string(), "main", "main")
        .err()
        .unwrap();
    assert!(err.contains("dos ramas distintas"), "{err}");
    let err = branch_compare_specs(&dir.display().to_string(), "main", "nope")
        .err()
        .unwrap();
    assert!(err.contains("no existe"), "{err}");
    let (l, r) = branch_compare_specs(&dir.display().to_string(), "main", "feature").unwrap();
    assert!(matches!(l, Spec::Git { ref branch, .. } if branch == "main"));
    assert!(matches!(r, Spec::Git { ref branch, .. } if branch == "feature"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn desde_la_comparacion_de_ramas_se_cambia_la_rama_de_la_carpeta_de_trabajo() {
    use crate::remote::Spec;
    use git2::Repository;

    fn git_commit(
        repo: &Repository,
        refname: &str,
        parent: Option<git2::Oid>,
        files: &[(&str, &[u8])],
    ) -> git2::Oid {
        use git2::{IndexEntry, IndexTime, Signature};
        let mut index = repo.index().unwrap();
        index.clear().unwrap();
        if let Some(p) = parent {
            let tree = repo.find_commit(p).unwrap().tree().unwrap();
            index.read_tree(&tree).unwrap();
        }
        for (path, data) in files {
            let e = IndexEntry {
                ctime: IndexTime::new(0, 0),
                mtime: IndexTime::new(0, 0),
                dev: 0,
                ino: 0,
                mode: 0o100644,
                uid: 0,
                gid: 0,
                file_size: data.len() as u32,
                id: git2::Oid::zero(),
                flags: 0,
                flags_extended: 0,
                path: path.as_bytes().to_vec(),
            };
            index.add_frombuffer(&e, data).unwrap();
        }
        let tree = repo.find_tree(index.write_tree_to(repo).unwrap()).unwrap();
        let sig = Signature::now("Prueba", "prueba@example.com").unwrap();
        let parent = parent.map(|p| repo.find_commit(p).unwrap());
        let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
        repo.commit(Some(refname), &sig, &sig, "commit", &tree, &parents)
            .unwrap()
    }

    let dir = std::env::temp_dir().join(format!(
        "mirror-mirror-checkout-rama-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let repo = Repository::init(&dir).unwrap();
    if let Ok(mut cfg) = repo.config() {
        let _ = cfg.set_bool("core.autocrlf", false);
    }
    let main = git_commit(&repo, "refs/heads/main", None, &[("a.txt", b"uno\n")]);
    git_commit(
        &repo,
        "refs/heads/feature",
        Some(main),
        &[("a.txt", b"dos\n")],
    );
    repo.set_head("refs/heads/main").unwrap();
    let mut cb = git2::build::CheckoutBuilder::new();
    cb.force();
    repo.checkout_head(Some(&mut cb)).unwrap();

    let mut app = App::new();
    app.spec_l = Some(Spec::Git {
        dir: dir.clone(),
        branch: "feature".into(),
    });
    app.spec_r = Some(Spec::Git {
        dir: dir.clone(),
        branch: "main".into(),
    });
    app.git_l = app.spec_l.as_ref().and_then(git_for);
    app.git_r = app.spec_r.as_ref().and_then(git_for);

    let ctx = eframe::egui::Context::default();
    app.checkout_branch_from_compare(true, &ctx);

    // La carpeta de trabajo pasa a feature y la comparación no se relanza.
    assert_eq!(repo.head().unwrap().shorthand(), Some("feature"));
    assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"dos\n");
    assert!(app.msg.contains("feature"), "{}", app.msg);
    assert_eq!(app.git_l.as_ref().unwrap().head, "feature");
    assert!(app.rx.is_none());
    assert!(!app.scanning);

    // Con cambios que se sobrescribirían, el checkout seguro no toca nada.
    crate::gitinfo::checkout(&dir, "main").unwrap();
    std::fs::write(dir.join("a.txt"), b"local\n").unwrap();
    app.msg.clear();
    app.checkout_branch_from_compare(true, &ctx);
    assert_eq!(repo.head().unwrap().shorthand(), Some("main"));
    assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"local\n");
    assert!(
        app.msg.contains("No se pudo cambiar la carpeta de trabajo"),
        "{}",
        app.msg
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn abrir_un_diff_verificado_actualiza_la_insignia_de_la_fila() {
    use super::egui;
    use crate::remote::Spec;
    use crate::tabs::{FileRef, FileTab};
    use std::sync::mpsc::channel;

    let spec_l = Spec::Local(PathBuf::from("/izq"));
    let spec_r = Spec::Local(PathBuf::from("/der"));
    let mut app = super::App::new();
    app.spec_l = Some(spec_l.clone());
    app.spec_r = Some(spec_r.clone());
    // Como en la comparación rápida remota: distinto tamaño, sin verificar texto.
    let mut fila = entry(
        "zz_correos_competencias.php",
        false,
        Some(meta(9265)),
        Some(meta(9279)),
        Status::Different,
    );
    fila.text_diff = false;
    app.entries = vec![
        entry("html", true, Some(meta(0)), Some(meta(0)), Status::Same),
        fila,
    ];
    app.entries[0].has_diff = true;
    app.entries[1].rel = PathBuf::from("html/zz_correos_competencias.php");
    app.entries[1].depth = 1;

    let (tx, rx) = channel();
    let f = |spec: &Spec| FileRef {
        spec: spec.clone(),
        rel: PathBuf::from("html/zz_correos_competencias.php"),
        exists: true,
    };
    app.tabs.push(FileTab {
        id: 1,
        left: f(&spec_l),
        right: f(&spec_r),
        diff: None,
        rx: Some(rx),
        hl_rx: None,
        hl_done: false,
        hl_version: 0,
        stamp_l: None,
        stamp_r: None,
        ext_l: false,
        ext_r: false,
    });
    let dv = DiffView::from_texts(
        "if ($x) { die(\"Correos ya enviados\"); }\n",
        "if ($x) { die(\"Correos enviados\"); }\n",
        true,
        true,
        true,
    );
    tx.send(dv).unwrap();
    app.poll_tabs(&egui::Context::default());

    assert_eq!(app.entries[1].status, Status::Different);
    assert!(
        app.entries[1].text_diff,
        "el diff cargado verifica la diferencia de texto y debe mostrar M!"
    );
    assert_eq!(
        status_badge_text(
            app.entries[1].status,
            app.entries[1].text_diff,
            app.entries[1].has_diff,
            false,
            false
        ),
        Some("M!")
    );
    assert!(app.entries[0].has_diff);
}

#[test]
fn abrir_un_diff_con_solo_cambios_de_eol_no_marca_texto() {
    use super::egui;
    use crate::remote::Spec;
    use crate::tabs::{FileRef, FileTab};
    use std::sync::mpsc::channel;

    let spec_l = Spec::Local(PathBuf::from("/izq"));
    let spec_r = Spec::Local(PathBuf::from("/der"));
    let mut app = super::App::new();
    app.spec_l = Some(spec_l.clone());
    app.spec_r = Some(spec_r.clone());
    let mut fila = entry(
        "eol.txt",
        false,
        Some(meta(10)),
        Some(meta(12)),
        Status::Different,
    );
    fila.text_diff = false;
    app.entries = vec![fila];

    let (tx, rx) = channel();
    let f = |spec: &Spec| FileRef {
        spec: spec.clone(),
        rel: PathBuf::from("eol.txt"),
        exists: true,
    };
    app.tabs.push(FileTab {
        id: 1,
        left: f(&spec_l),
        right: f(&spec_r),
        diff: None,
        rx: Some(rx),
        hl_rx: None,
        hl_done: false,
        hl_version: 0,
        stamp_l: None,
        stamp_r: None,
        ext_l: false,
        ext_r: false,
    });
    // El visor normaliza a LF en los buffers, pero la info conserva el EOL.
    let mut dv = DiffView::from_texts("uno\r\ndos\r\n", "uno\ndos\n", true, true, true);
    let info = |text: &str| {
        crate::analysis::FileInfo::analyze(
            text.as_bytes(),
            crate::analysis::FileStat {
                size: text.len() as u64,
                ..Default::default()
            },
        )
    };
    dv.info_l = Some(info("uno\r\ndos\r\n"));
    dv.info_r = Some(info("uno\ndos\n"));
    tx.send(dv).unwrap();
    app.poll_tabs(&egui::Context::default());

    assert_eq!(app.entries[0].status, Status::EolOnly);
    assert!(!app.entries[0].text_diff, "solo EOL no debe mostrar M!");
    assert_eq!(
        status_badge_text(
            app.entries[0].status,
            app.entries[0].text_diff,
            app.entries[0].has_diff,
            false,
            false
        ),
        Some("M")
    );
}
