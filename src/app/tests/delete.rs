#![allow(unused_imports)]
use super::super::*;
use super::common::*;
use crate::scan::{Entry, Meta, Status};
use std::path::PathBuf;

#[test]
fn borrado_por_lotes_ordena_y_detecta_lados() {
    use std::collections::BTreeSet;
    let entries = vec![
        entry("docs", true, Some(meta(0)), Some(meta(0)), Status::Same),
        entry(
            "docs/a.txt",
            false,
            Some(meta(1)),
            Some(meta(1)),
            Status::Same,
        ),
        entry("docs/b.txt", false, Some(meta(2)), None, Status::LeftOnly),
        entry(
            "suelto.txt",
            false,
            Some(meta(3)),
            Some(meta(3)),
            Status::Same,
        ),
    ];
    // Elegir la carpeta junto con sus hijos deja solo la carpeta: borrarla
    // ya elimina todo su contenido. Los hermanos sí se conservan.
    let selected: BTreeSet<usize> = [0, 1, 2, 3].into_iter().collect();
    let p = super::DeletePrompt::from_selection(&entries, &selected, true, true, None).unwrap();
    assert_eq!(p.items.len(), 2);
    assert!(p
        .items
        .iter()
        .any(|i| i.rel.as_path() == std::path::Path::new("docs")));
    assert!(p
        .items
        .iter()
        .any(|i| i.rel.as_path() == std::path::Path::new("suelto.txt")));
    assert!(p.left && p.right);
    // b.txt solo está a la izquierda; con la derecha en solo lectura queda desmarcada.
    let p2 = super::DeletePrompt::from_selection(&entries, &selected, true, false, None).unwrap();
    assert!(p2.left);
    assert!(!p2.right);
    // Restringido a un panel, solo se borra en ese lado.
    let pl =
        super::DeletePrompt::from_selection(&entries, &selected, true, true, Some(true)).unwrap();
    assert!(pl.left && !pl.right && pl.items.iter().all(|i| i.in_left));
    let pr =
        super::DeletePrompt::from_selection(&entries, &selected, true, true, Some(false)).unwrap();
    assert!(!pr.left && pr.right && pr.items.iter().all(|i| i.in_right));
    // Si nada de lo seleccionado existe en ese panel, no hay borrado.
    let solo_izq: BTreeSet<usize> = [2].into_iter().collect();
    assert!(
        super::DeletePrompt::from_selection(&entries, &solo_izq, true, true, Some(false)).is_none()
    );
}

#[test]
fn borrado_por_lotes_elimina_en_disco() {
    use std::sync::mpsc::TryRecvError;
    let base = std::env::temp_dir().join(format!("mm_batch_del_{}", std::process::id()));
    let l = base.join("l");
    let r = base.join("r");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(l.join("sub")).unwrap();
    std::fs::create_dir_all(&r).unwrap();
    std::fs::write(l.join("a.txt"), b"x").unwrap();
    std::fs::write(l.join("sub/b.txt"), b"y").unwrap();
    std::fs::write(r.join("a.txt"), b"x").unwrap();
    std::fs::write(r.join("c.txt"), b"z").unwrap();

    let mut app = super::App::new();
    app.spec_l = Some(crate::remote::Spec::Local(l.clone()));
    app.spec_r = Some(crate::remote::Spec::Local(r.clone()));
    app.entries = vec![
        entry("a.txt", false, Some(meta(1)), Some(meta(1)), Status::Same),
        entry("sub", true, Some(meta(0)), None, Status::LeftOnly),
        entry("sub/b.txt", false, Some(meta(1)), None, Status::LeftOnly),
        entry("c.txt", false, None, Some(meta(1)), Status::RightOnly),
    ];
    app.selected = (0..app.entries.len()).collect();
    let p =
        super::DeletePrompt::from_selection(&app.entries, &app.selected, true, true, None).unwrap();
    let ctx = super::egui::Context::default();
    app.start_batch_delete(p, &ctx);
    assert!(app.op_rx.is_some(), "no arrancó el borrado: {:#?}", app.msg);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match app.op_rx.as_ref().unwrap().try_recv() {
            Ok(res) => {
                res.expect("el borrado devolvió error");
                break;
            }
            Err(TryRecvError::Empty) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(e) => panic!("el borrado no terminó: {e:?}"),
        }
    }
    assert!(!l.join("a.txt").exists());
    assert!(!l.join("sub").exists());
    assert!(!r.join("a.txt").exists());
    assert!(!r.join("c.txt").exists());
    let _ = std::fs::remove_dir_all(&base);
}
#[test]
fn ui_flujo_borrado_multiple() {
    use super::egui;
    use egui::Modifiers;
    use std::sync::mpsc::TryRecvError;

    let base = std::env::temp_dir().join(format!("mm_ui_del_{}", std::process::id()));
    let l = base.join("l");
    let r = base.join("r");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&l).unwrap();
    std::fs::create_dir_all(&r).unwrap();
    for n in ["a", "b"] {
        std::fs::write(l.join(format!("{n}.txt")), b"x").unwrap();
        std::fs::write(r.join(format!("{n}.txt")), b"x").unwrap();
    }

    let mut app = super::App::new();
    app.spec_l = Some(crate::remote::Spec::Local(l.clone()));
    app.spec_r = Some(crate::remote::Spec::Local(r.clone()));
    app.entries = vec![
        entry("a.txt", false, Some(meta(1)), Some(meta(1)), Status::Same),
        entry("b.txt", false, Some(meta(1)), Some(meta(1)), Status::Same),
    ];

    let ctx = egui::Context::default();
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    let rows = app.dbg.rows.clone();
    assert_eq!(rows.len(), 2, "no se dibujaron las filas");
    // La fila tiene dos mitades (izquierda/derecha) y un hueco central:
    // se pulsa dentro de la mitad izquierda.
    let spots: Vec<egui::Pos2> = rows
        .iter()
        .map(|r| egui::pos2(r.left() + 100.0, r.center().y))
        .collect();

    // Ctrl+clic en las dos filas: selección múltiple.
    ui_click(&mut app, &ctx, spots[0], true, false, false);
    ui_click(&mut app, &ctx, spots[1], true, false, false);
    assert_eq!(app.selected.len(), 2, "Ctrl+clic no selecciona varios");

    // Clic normal + Mayús+clic: rango.
    ui_click(&mut app, &ctx, spots[0], false, false, false);
    assert_eq!(app.selected.len(), 1);
    ui_click(&mut app, &ctx, spots[1], false, true, false);
    assert_eq!(app.selected.len(), 2, "Mayús+clic no selecciona el rango");

    // Pulsar «Borrar selección…».
    let tb = app.dbg.toolbar_delete.expect("no hay botón de borrar");
    ui_click(&mut app, &ctx, tb.center(), false, false, false);
    let prompt = app.delete_prompt.as_ref().expect("no se abrió el diálogo");
    assert_eq!(prompt.items.len(), 2);

    // Pulsar «Borrar» en el diálogo (dos frames para que se asiente).
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), true);
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), true);
    let db = app
        .dbg
        .dialog_delete
        .expect("no hay botón Borrar en el diálogo");
    ui_click(&mut app, &ctx, db.center(), false, false, true);
    assert!(
        app.op_rx.is_some(),
        "el diálogo no inició el borrado: {}",
        app.msg
    );

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match app.op_rx.as_ref().unwrap().try_recv() {
            Ok(res) => {
                res.expect("el borrado devolvió error");
                break;
            }
            Err(TryRecvError::Empty) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(e) => panic!("el borrado no terminó: {e:?}"),
        }
    }
    assert!(!l.join("a.txt").exists());
    assert!(!l.join("b.txt").exists());
    assert!(!r.join("a.txt").exists());
    assert!(!r.join("b.txt").exists());
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn ui_borrado_contextual_por_panel() {
    use super::egui;
    use egui::{Event, Modifiers, PointerButton};
    use std::sync::mpsc::TryRecvError;

    let base = std::env::temp_dir().join(format!("mm_ui_ctx_{}", std::process::id()));
    let l = base.join("l");
    let r = base.join("r");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&l).unwrap();
    std::fs::create_dir_all(&r).unwrap();
    for n in ["a", "b"] {
        std::fs::write(l.join(format!("{n}.txt")), b"x").unwrap();
        std::fs::write(r.join(format!("{n}.txt")), b"x").unwrap();
    }

    let mut app = super::App::new();
    app.spec_l = Some(crate::remote::Spec::Local(l.clone()));
    app.spec_r = Some(crate::remote::Spec::Local(r.clone()));
    app.entries = vec![
        entry("a.txt", false, Some(meta(1)), Some(meta(1)), Status::Same),
        entry("b.txt", false, Some(meta(1)), Some(meta(1)), Status::Same),
    ];

    let ctx = egui::Context::default();
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    let rows = app.dbg.rows.clone();
    assert_eq!(rows.len(), 2);
    let p0 = egui::pos2(rows[0].left() + 100.0, rows[0].center().y);
    let p1 = egui::pos2(rows[1].left() + 100.0, rows[1].center().y);
    ui_click(&mut app, &ctx, p0, true, false, false);
    ui_click(&mut app, &ctx, p1, true, false, false);
    assert_eq!(app.selected.len(), 2);

    // Clic derecho en la mitad izquierda: menú de ese panel.
    let mods = Modifiers::default();
    for ev in [
        Event::PointerMoved(p0),
        Event::PointerButton {
            pos: p0,
            button: PointerButton::Secondary,
            pressed: true,
            modifiers: mods,
        },
        Event::PointerButton {
            pos: p0,
            button: PointerButton::Secondary,
            pressed: false,
            modifiers: mods,
        },
    ] {
        ui_render(&mut app, &ctx, vec![ev], mods, false);
    }
    ui_render(&mut app, &ctx, vec![], mods, false);
    ui_render(&mut app, &ctx, vec![], mods, false);
    let item = app
        .dbg
        .context_delete
        .expect("no se dibujó «Borrar selección…» en el menú");
    ui_click(&mut app, &ctx, item.center(), false, false, false);

    let prompt = app
        .delete_prompt
        .as_ref()
        .expect("el menú contextual no abrió el diálogo");
    assert!(
        prompt.left && !prompt.right,
        "debe borrar solo el panel izquierdo"
    );
    assert_eq!(prompt.items.len(), 2);

    // Confirmar: solo desaparecen los archivos de la izquierda.
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), true);
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), true);
    let db = app.dbg.dialog_delete.expect("sin botón Borrar");
    ui_click(&mut app, &ctx, db.center(), false, false, true);
    assert!(app.op_rx.is_some(), "no inició el borrado: {}", app.msg);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match app.op_rx.as_ref().unwrap().try_recv() {
            Ok(res) => {
                res.expect("el borrado devolvió error");
                break;
            }
            Err(TryRecvError::Empty) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(e) => panic!("el borrado no terminó: {e:?}"),
        }
    }
    assert!(!l.join("a.txt").exists());
    assert!(!l.join("b.txt").exists());
    assert!(r.join("a.txt").exists(), "no debe borrar a la derecha");
    assert!(r.join("b.txt").exists(), "no debe borrar a la derecha");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn ui_flujo_borrado_multiple_en_arbol() {
    use super::egui;
    use crate::treeview::{SideTree, TreeRow};
    use egui::Modifiers;
    use std::sync::mpsc::TryRecvError;

    let base = std::env::temp_dir().join(format!("mm_ui_tree_{}", std::process::id()));
    let l = base.join("l");
    let r = base.join("r");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(l.join("sub")).unwrap();
    std::fs::create_dir_all(r.join("sub")).unwrap();
    for d in [&l, &r] {
        std::fs::write(d.join("a.txt"), b"x").unwrap();
        std::fs::write(d.join("sub/b.txt"), b"y").unwrap();
    }

    let rows = vec![
        TreeRow {
            rel: PathBuf::from("a.txt"),
            is_dir: false,
            size: 1,
            modified: None,
            depth: 0,
        },
        TreeRow {
            rel: PathBuf::from("sub"),
            is_dir: true,
            size: 0,
            modified: None,
            depth: 0,
        },
        TreeRow {
            rel: PathBuf::from("sub/b.txt"),
            is_dir: false,
            size: 1,
            modified: None,
            depth: 1,
        },
    ];

    let mut app = super::App::new();
    app.spec_l = Some(crate::remote::Spec::Local(l.clone()));
    app.spec_r = Some(crate::remote::Spec::Local(r.clone()));
    app.tree_mode = true;
    app.tree_l = SideTree {
        rows: rows.clone(),
        label: "izquierda".into(),
        ..Default::default()
    };
    app.tree_r = SideTree {
        rows,
        label: "derecha".into(),
        ..Default::default()
    };

    let ctx = egui::Context::default();
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    let rects = app.dbg.rows.clone();
    assert!(
        rects.len() >= 4,
        "no se dibujaron las filas del árbol: {}",
        rects.len()
    );

    // Ctrl+clic en «a.txt» y en la carpeta «sub» del panel izquierdo.
    ui_click(&mut app, &ctx, rects[0].center(), true, false, false);
    ui_click(&mut app, &ctx, rects[1].center(), true, false, false);
    assert_eq!(app.tree_selected.len(), 2, "Ctrl+clic en el árbol");

    let tb = app
        .dbg
        .toolbar_delete
        .expect("no hay botón de borrar en el árbol");
    ui_click(&mut app, &ctx, tb.center(), false, false, false);
    let prompt = app.delete_prompt.as_ref().expect("no se abrió el diálogo");
    assert_eq!(prompt.items.len(), 2);

    ui_render(&mut app, &ctx, vec![], Modifiers::default(), true);
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), true);
    let db = app
        .dbg
        .dialog_delete
        .expect("no hay botón Borrar en el diálogo");
    ui_click(&mut app, &ctx, db.center(), false, false, true);
    assert!(
        app.op_rx.is_some(),
        "el diálogo no inició el borrado: {}",
        app.msg
    );

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match app.op_rx.as_ref().unwrap().try_recv() {
            Ok(res) => {
                res.expect("el borrado devolvió error");
                break;
            }
            Err(TryRecvError::Empty) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(e) => panic!("el borrado no terminó: {e:?}"),
        }
    }
    assert!(!l.join("a.txt").exists());
    assert!(!l.join("sub").exists());
    assert!(!r.join("a.txt").exists());
    assert!(!r.join("sub").exists());
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn ui_excluir_archivo_y_carpeta_desde_menu_contextual() {
    use super::egui;
    use egui::{Event, Modifiers, PointerButton};

    let mut app = super::App::new();
    app.entries = vec![
        entry("docs", true, Some(meta(0)), Some(meta(0)), Status::Same),
        entry("docs/a.txt", false, Some(meta(1)), Some(meta(1)), Status::Different),
        entry("suelto.txt", false, Some(meta(1)), Some(meta(1)), Status::Same),
    ];
    app.entries[0].has_diff = true;
    app.entries[1].has_diff = true;
    app.scanning = true; // sigue comparando: excluir no debe relanzar el escaneo

    let ctx = egui::Context::default();
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    let rows = app.dbg.rows.clone();
    let p = egui::pos2(rows[0].left() + 100.0, rows[0].center().y);
    let mods = Modifiers::default();
    for ev in [
        Event::PointerMoved(p),
        Event::PointerButton {
            pos: p,
            button: PointerButton::Secondary,
            pressed: true,
            modifiers: mods,
        },
        Event::PointerButton {
            pos: p,
            button: PointerButton::Secondary,
            pressed: false,
            modifiers: mods,
        },
    ] {
        ui_render(&mut app, &ctx, vec![ev], mods, false);
    }
    ui_render(&mut app, &ctx, vec![], mods, false);
    ui_render(&mut app, &ctx, vec![], mods, false);
    let item = app.dbg.context_exclude.expect("sin «Excluir…» en el menú");
    ui_click(&mut app, &ctx, item.center(), false, false, false);

    assert!(app.scanning, "excluir no debe cancelar/reiniciar la comparación");
    assert_eq!(app.entries.len(), 1);
    assert_eq!(app.entries[0].rel, PathBuf::from("suelto.txt"));
    assert!(app.path_is_excluded(PathBuf::from("docs/a.txt").as_path()));

    // Sacar la carpeta de la exclusión la restaura (con sus hijos) sin recomparar.
    app.unexclude_paths([PathBuf::from("docs")]);
    assert!(app.scanning, "incluir de nuevo tampoco debe relanzar el escaneo");
    assert_eq!(app.entries.len(), 3);
    assert!(app.entries.iter().any(|e| e.rel == PathBuf::from("docs")));
    assert!(app.entries.iter().any(|e| e.rel == PathBuf::from("docs/a.txt")));
    assert!(!app.path_is_excluded(PathBuf::from("docs/a.txt").as_path()));
}
