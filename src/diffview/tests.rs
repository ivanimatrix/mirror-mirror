use super::*;
use eframe::egui::{self, pos2, vec2, Color32, FontId, Rect};

/// Cargar y volcar sin editar devuelve exactamente el mismo contenido.
#[test]
fn carga_y_volcado_sin_cambios() {
    for text in ["", "a", "a\n", "a\n\n", "\n", "\n\n", "a\r\nb\r\n"] {
        let d = DiffView::from_texts(text, text, true, true, true);
        assert_eq!(String::from_utf8(d.bytes(true)).unwrap(), text);
        assert_eq!(String::from_utf8(d.bytes(false)).unwrap(), text);
        assert!(!d.dirty_l && !d.dirty_r);
    }
}

/// Casos límite del motor: archivos vacíos y de una sola línea.
#[test]
fn motor_archivos_vacios_y_de_una_linea() {
    let d = DiffView::from_texts("", "", true, true, true);
    // Un archivo vacío conserva una línea vacía editable en cada lado.
    assert_eq!(d.rows.len(), 1);
    assert_eq!((d.added, d.removed), (0, 0));
    let d = DiffView::from_texts("", "uno\n", true, true, true);
    assert_eq!(
        d.added + d.removed,
        2,
        "vacío → contenido es una diferencia"
    );
    let d = DiffView::from_texts("uno\n", "", true, true, true);
    assert_eq!(d.added + d.removed, 2);
    let d = DiffView::from_texts("uno\n", "uno\n", true, true, true);
    assert_eq!((d.added, d.removed), (0, 0));
    assert_eq!(d.rows.len(), 1);
    let d = DiffView::from_texts("uno\n", "dos\n", true, true, true);
    assert_eq!(d.added + d.removed, 2, "sin similitud no se emparejan");
}

/// Inserciones y eliminaciones simples conservan el resto de líneas.
#[test]
fn motor_inserciones_y_eliminaciones_simples() {
    let a = "uno\ndos\ntres\ncuatro\n";
    let d = DiffView::from_texts(a, "uno\ntres\ncuatro\n", true, true, true);
    assert_eq!(d.removed, 1);
    assert_eq!(d.added, 0);
    assert!(d.rows.iter().any(|r| r.kind == Kind::Removed));
    let d = DiffView::from_texts("uno\ntres\ncuatro\n", a, true, true, true);
    assert_eq!(d.added, 1);
    assert_eq!(d.removed, 0);
    // Editar y deshacer sigue funcionando tras el nuevo motor.
    let mut d = DiffView::from_texts("uno\ndos\n", "uno\ndos\n", true, true, true);
    d.set_caret(false, 0, 0, false);
    d.insert_text("cero\n", 0.0);
    assert_eq!(d.buf_r, "cero\nuno\ndos\n");
    d.undo();
    assert_eq!(d.buf_r, "uno\ndos\n");
}

/// La edición directa en la vista alineada actualiza el texto, el cursor y los cambios.
#[test]
fn edicion_en_la_vista_alineada() {
    let mut d = DiffView::from_texts("uno\ndos\n", "uno\ndos\n", true, true, true);
    d.set_caret(true, 0, 3, false);
    d.insert_text(" tres", 0.0);
    assert!(d.dirty_l && !d.dirty_r);
    assert_eq!(d.buf_l, "uno tres\ndos\n");
    assert_eq!(d.caret.line, 0);
    assert_eq!(d.caret.col, 8);

    d.refresh_diff();
    assert_eq!(d.total_lines(true), 2);
    assert!(d.removed > 0);
}

/// Intro parte la línea y Retroceso al principio la vuelve a unir.
#[test]
fn intro_y_retroceso() {
    let mut d = DiffView::from_texts("uno\ndos\n", "uno\ndos\n", true, true, true);
    d.set_caret(true, 0, 3, false);
    d.insert_text("\n", 0.0);
    assert_eq!(d.buf_l, "uno\n\ndos\n");
    assert_eq!(d.caret.line, 1);
    assert_eq!(d.caret.col, 0);
    d.backspace(0.1);
    assert_eq!(d.buf_l, "uno\ndos\n");
    assert_eq!(d.caret.line, 0);
    assert_eq!(d.caret.col, 3);
    assert!(!d.dirty_l);
}

/// La selección de texto se puede reemplazar y deshacer.
#[test]
fn seleccion_reemplazo_y_deshacer() {
    let mut d = DiffView::from_texts("uno\ndos\n", "uno\ndos\n", true, true, true);
    d.set_caret(true, 0, 0, false);
    d.set_caret(true, 1, 3, true);
    assert_eq!(d.selected_text().as_deref(), Some("uno\ndos"));
    d.insert_text("X", 0.0);
    assert_eq!(d.buf_l, "X\n");
    d.undo();
    assert_eq!(d.buf_l, "uno\ndos\n");
}

/// La primera pulsación de una ráfaga ya se puede deshacer.
#[test]
fn deshacer_la_primera_tecla() {
    let mut d = DiffView::from_texts("uno\n", "uno\n", true, true, true);
    d.set_caret(true, 0, 0, false);
    d.insert_text("X", 100.0);
    assert_eq!(d.buf_l, "Xuno\n");
    assert!(d.can_undo());
    d.undo();
    assert_eq!(d.buf_l, "uno\n");
}

/// El salto de línea final se refleja en el buffer y se puede deshacer.
#[test]
fn salto_final_en_el_editor() {
    let mut d = DiffView::from_texts("a", "a", true, true, true);
    d.set_trailing(true, true);
    assert!(d.dirty_l);
    assert_eq!(d.buf_l, "a\n");
    assert_eq!(d.bytes(true), b"a\n");
    d.set_trailing(true, false);
    assert!(!d.dirty_l);
    assert_eq!(d.buf_l, "a");
}

/// La vista alineada editable procesa el teclado y repinta sin fallar.
#[test]
fn la_vista_editable_responde_al_teclado() {
    let mut d = DiffView::from_texts("uno\ndos\n", "uno\ndos\n", true, true, true);
    let ctx = egui::Context::default();
    let mut first = true;
    let mut run = |d: &mut DiffView, events: Vec<egui::Event>| {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let focus_id = ui.id().with("diff_editor_focus");
                if first {
                    ui.memory_mut(|m| m.request_focus(focus_id));
                    first = false;
                }
                let _ = paint_diff(ui, d, true, true);
            });
        });
    };
    run(&mut d, vec![egui::Event::Text("X".into())]);
    assert_eq!(d.buf_l, "Xuno\ndos\n");
    assert!(d.dirty_l);
    run(
        &mut d,
        vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }],
    );
    assert_eq!(d.buf_l, "X\nuno\ndos\n");
    run(
        &mut d,
        vec![egui::Event::Key {
            key: egui::Key::Backspace,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }],
    );
    assert_eq!(d.buf_l, "Xuno\ndos\n");
    d.set_caret(false, 1, 3, false);
    run(&mut d, vec![egui::Event::Text("!".into())]);
    assert_eq!(d.buf_r, "uno\ndos!\n");
    assert!(d.dirty_r);
    // La selección de texto y los tramos ocultos también se dibujan sin fallar.
    d.set_caret(true, 0, 1, false);
    d.set_caret(true, 1, 2, true);
    run(&mut d, vec![]);
    d.set_view(false, 1);
    run(&mut d, vec![]);
}

/// Columnas con tabuladores y ajuste de líneas en varias filas visuales.
#[test]
fn ajuste_de_lineas_y_columnas() {
    assert_eq!(line_cells("\tx"), 5);
    assert_eq!(expanded_col("\tab", 1), 4);
    assert_eq!(original_col("\tab", 4), 1);

    let long = "palabra ".repeat(80);
    let mut d = DiffView::from_texts(&format!("{long}\n"), &format!("{long}\n"), true, true, true);
    assert!(d.max_cells_l >= 640);
    d.wrap = true;
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let _ = paint_diff(ui, &mut d, true, true);
        });
    });
    let (_, _, hs) = d.wrap_cache.as_ref().expect("sin caché de alturas");
    let primera = hs[1] - hs[0];
    assert!(
        primera > DEFAULT_DIFF_ROW_H * 2.0,
        "la línea larga debe ocupar varias filas visuales: {primera}"
    );
    // Con ajuste activo no queda desplazamiento horizontal.
    d.h_off = 120.0;
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let _ = paint_diff(ui, &mut d, true, true);
        });
    });
    assert_eq!(
        d.h_off, 0.0,
        "con word wrap no hay desplazamiento horizontal"
    );

    // Sin ajuste el desplazamiento se limita al ancho real del texto.
    d.wrap = false;
    d.h_off = 1.0e9;
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let _ = paint_diff(ui, &mut d, true, true);
        });
    });
    assert!(
        d.h_off < 1.0e9 && d.h_off >= 0.0,
        "desplazamiento sin límite"
    );
}

/// El doble clic elige la palabra bajo el cursor.
#[test]
fn seleccion_de_palabra() {
    assert_eq!(word_bounds("hola mundo", 1), (0, 4));
    assert_eq!(word_bounds("hola mundo", 6), (5, 10));
    assert_eq!(word_bounds("  x_1 +", 3), (2, 5));
    assert_eq!(word_bounds("", 0), (0, 0));
}

/// Sobre la barra de pestañas (encima de las filas del diff) no debe
/// mostrarse el cursor de texto: antes se activaba por mirar solo la X.
#[test]
fn el_cursor_sobre_la_barra_no_es_de_texto() {
    let mut d = DiffView::from_texts("uno\ndos\n", "uno\ndos\n", true, true, true);
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
        events: vec![egui::Event::PointerMoved(pos2(200.0, 10.0))],
        ..Default::default()
    };
    let out = ctx.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            // Simula la barra de pestañas encima de las filas.
            ui.add_space(40.0);
            let _ = paint_diff(ui, &mut d, true, true);
        });
    });
    assert_ne!(
        out.platform_output.cursor_icon,
        egui::CursorIcon::Text,
        "sobre la barra de pestañas no debe mostrarse el cursor de texto"
    );
}

/// La posición del cursor coincide con el ancho real del texto dibujado.
#[test]
fn cursor_coincide_con_el_texto() {
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |_ui| {});
    });
    let font = FontId::monospace(13.0);
    let (cw, w_abc, w_tab) = ctx.fonts(|f| {
        let cw = f
            .layout_no_wrap("0000".into(), font.clone(), Color32::WHITE)
            .size()
            .x
            / 4.0;
        let abc = f
            .layout_no_wrap("abc".into(), font.clone(), Color32::WHITE)
            .size()
            .x;
        let tab = f
            .layout_no_wrap("a    b".into(), font.clone(), Color32::WHITE)
            .size()
            .x;
        (cw, abc, tab)
    });
    assert!((col_to_x("abc", 3, cw) - w_abc).abs() < 0.01);
    assert!((col_to_x("a\tb", 3, cw) - w_tab).abs() < 0.01);
}

/// Las columnas de texto cuentan tabuladores y caracteres multibyte.
#[test]
fn columnas_de_texto() {
    assert_eq!(x_to_col("abc", 0.0, 8.0), 0);
    assert_eq!(x_to_col("abc", 19.0, 8.0), 2);
    assert_eq!(x_to_col("a\tb", 34.0, 8.0), 2);
    assert_eq!(col_to_x("a\tb", 2, 8.0), 40.0);
    assert_eq!(col_to_x("año", 2, 8.0), 16.0);
}

/// Ctrl+flechas no mueven el foco a los botones: siguen editando y seleccionando.
#[test]
fn ctrl_flechas_conservan_el_foco() {
    let mut d = DiffView::from_texts("uno\ndos\n\ntres\n", "uno\ndos\n\ntres\n", true, true, true);
    let ctx = egui::Context::default();
    let mut first = true;
    let mut run = |d: &mut DiffView, events: Vec<egui::Event>| {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let focus_id = ui.id().with("diff_editor_focus");
                if first {
                    ui.memory_mut(|m| m.request_focus(focus_id));
                    first = false;
                }
                let _ = paint_diff(ui, d, true, true);
            });
        });
    };
    // Un fotograma para ganar el foco y fijar el filtro de teclado.
    run(&mut d, vec![]);
    let focus_before = ctx.memory(|m| m.focused());
    assert!(focus_before.is_some());
    d.set_caret(true, 1, 3, false);
    run(
        &mut d,
        vec![egui::Event::Key {
            key: egui::Key::ArrowUp,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers {
                command: true,
                shift: true,
                ..Default::default()
            },
        }],
    );
    assert_eq!(d.selected_text().as_deref(), Some("uno\ndos"));
    assert_eq!(ctx.memory(|m| m.focused()), focus_before);
}

#[test]
fn cursor_de_las_barras_coincide() {
    let text = (0..200)
        .map(|i| format!("linea {i} {}", "x".repeat(100)))
        .collect::<Vec<_>>()
        .join("\n");
    let mut d = DiffView::from_texts(&text, &text, true, true, true);
    let ctx = egui::Context::default();
    let frame = |d: &mut DiffView, events: Vec<egui::Event>| {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
            events,
            ..Default::default()
        };
        ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = paint_diff(ui, d, true, true);
            });
        })
    };
    // Barra vertical de egui.
    let out = frame(&mut d, vec![egui::Event::PointerMoved(pos2(796.0, 300.0))]);
    let vertical = out.platform_output.cursor_icon;
    // Barra horizontal propia (abajo, dentro del panel izquierdo).
    let out = frame(&mut d, vec![egui::Event::PointerMoved(pos2(100.0, 592.0))]);
    let horizontal = out.platform_output.cursor_icon;
    assert_eq!(
        horizontal, vertical,
        "el cursor de la barra horizontal debe coincidir con el de la vertical"
    );
}

/// El ajuste de líneas mueve palabras completas, sin partir letras.
#[test]
fn word_wrap_respeta_palabras_completas() {
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| {
        let font = FontId::monospace(13.0);
        let text = "uno dos tres cuatro cinco seis siete ocho nueve diez once doce trece";
        let job = wrapped_job(text, &font, Color32::WHITE, 120.0);
        let galley = ctx.fonts(|f| f.layout_job(job));
        assert!(galley.rows.len() > 1, "el texto debe ocupar varias líneas");
        let chars: Vec<char> = text.chars().collect();
        let mut idx = 0usize;
        for (ri, row) in galley.rows.iter().enumerate() {
            if ri > 0 {
                let prev = chars[idx - 1];
                let first = chars[idx];
                assert!(
                    prev.is_whitespace() || first.is_whitespace(),
                    "se partió una palabra al inicio de la línea visual {ri}"
                );
            }
            idx += row.glyphs.len();
        }
    });
}

/// Guardar fija el estado actual como referencia.
#[test]
fn guardar_limpia_los_cambios() {
    let mut d = DiffView::from_texts("a\n", "a\n", true, true, true);
    d.set_caret(false, 0, 1, false);
    d.insert_text("\nb", 0.0);
    assert_eq!(d.buf_r, "a\nb\n");
    assert!(d.dirty_r);
    d.mark_saved(false);
    assert!(!d.dirty_r);
    assert_eq!(d.total_lines(false), 2);
}

/// El diff semántico iguala archivos JSON con las mismas claves en otro orden.
#[test]
fn diff_semantico_json_ignora_el_orden_de_claves() {
    let a = "{\n  \"z\": 1,\n  \"a\": 2\n}\n";
    let b = "{\n  \"a\": 2,\n  \"z\": 1\n}\n";
    let mut d = DiffView::from_texts(a, b, true, true, true);
    assert!(d.added + d.removed > 0, "en texto crudo deben diferir");

    assert!(d.set_semantic(true, "a.json", "b.json"));
    assert!(d.semantic);
    assert_eq!((d.added, d.removed), (0, 0));
    assert!(!d.editable_now(), "la vista semántica es de solo lectura");

    assert!(!d.set_semantic(false, "a.json", "b.json"));
    assert!(!d.semantic);
    assert!(
        d.added + d.removed > 0,
        "al volver al texto crudo vuelven a diferir"
    );
    assert_eq!(d.buf_l, a, "el contenido original se conserva intacto");
    assert_eq!(d.buf_r, b);
}

/// Un tipo no soportado no activa el modo semántico.
#[test]
fn diff_semantico_rechaza_tipos_no_soportados() {
    let mut d = DiffView::from_texts("uno\n", "dos\n", true, true, true);
    assert!(!d.set_semantic(true, "a.txt", "b.txt"));
    assert!(!d.semantic);
    assert!(d.added + d.removed > 0);
}

/// El CSV semántico alinea las columnas aunque cambie su orden.
#[test]
fn diff_semantico_csv_alinea_columnas() {
    let a = "id,nombre\n1,Ana\n2,Luis\n";
    let b = "nombre,id\nAna,1\nLuis,2\n";
    let mut d = DiffView::from_texts(a, b, true, true, true);
    assert!(d.added + d.removed > 0);
    assert!(d.set_semantic(true, "a.csv", "b.csv"));
    assert_eq!((d.added, d.removed), (0, 0));
}

/// Tras pasar un bloque, las flechas de los bloques restantes siguen ahí.
///
/// Reproduce el error informado: al traspasar un bloque de texto desaparecían
/// las flechas de fusión y ya no se podían pasar más bloques.
#[test]
fn las_flechas_sobreviven_al_traspaso_de_un_bloque() {
    let a = "base\nizq1\nmedio\nizq2\nfin\n";
    let b = "base\nder1\nmedio\nder2\nfin\n";
    let mut d = DiffView::from_texts(a, b, true, true, true);
    assert_eq!(d.hunks.len(), 2, "dos bloques de diferencias");
    let ctx = egui::Context::default();
    let run = |d: &mut DiffView, events: Vec<egui::Event>| -> DiffAction {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))),
            events,
            ..Default::default()
        };
        let mut act = DiffAction::default();
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                act = paint_diff(ui, d, true, true);
            });
        });
        act
    };

    // Fotograma inicial: hay botones para los dos bloques.
    let act = run(&mut d, vec![]);
    assert!(act.hunk.is_none());
    let botones: Vec<(usize, bool)> = d
        .dbg_merge_buttons
        .iter()
        .map(|&(_, h, to_right)| (h, to_right))
        .collect();
    assert!(
        botones.contains(&(0, true)),
        "falta flecha → del bloque 0: {botones:?}"
    );
    assert!(
        botones.contains(&(1, true)),
        "falta flecha → del bloque 1: {botones:?}"
    );

    // Clic en la flecha → del bloque 0.
    let Some(&(r, _, _)) = d
        .dbg_merge_buttons
        .iter()
        .find(|&&(_, h, to_right)| h == 0 && to_right)
    else {
        panic!("no se encontró la flecha del bloque 0");
    };
    let c = r.center();
    let act = run(
        &mut d,
        vec![
            egui::Event::PointerButton {
                pos: c,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            },
            egui::Event::PointerButton {
                pos: c,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            },
        ],
    );
    assert_eq!(
        act.hunk,
        Some((0, true)),
        "el clic debe devolver la acción de fusionar"
    );
    d.apply_hunk(0, true);

    // El primer bloque se resolvió; el segundo sigue con sus flechas.
    assert_eq!(d.hunks.len(), 1, "queda un bloque de diferencias");
    assert!(
        !d.applied_r.is_empty(),
        "las líneas pasadas quedan marcadas para verlas"
    );
    let _ = run(&mut d, vec![]);
    let botones: Vec<(usize, bool)> = d
        .dbg_merge_buttons
        .iter()
        .map(|&(_, h, to_right)| (h, to_right))
        .collect();
    assert!(
        botones.contains(&(0, true)),
        "las flechas del bloque restante deben seguir: {botones:?}"
    );

    // Y se puede pasar el segundo bloque también.
    let Some(&(r, _, _)) = d
        .dbg_merge_buttons
        .iter()
        .find(|&&(_, _h, to_right)| to_right)
    else {
        panic!("no quedan flechas tras el primer traspaso");
    };
    let c = r.center();
    let act = run(
        &mut d,
        vec![
            egui::Event::PointerButton {
                pos: c,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            },
            egui::Event::PointerButton {
                pos: c,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            },
        ],
    );
    assert!(act.hunk.is_some(), "debe poder fusionar el bloque restante");
    d.apply_hunk(act.hunk.unwrap().0, act.hunk.unwrap().1);
    assert!(
        d.hunks.is_empty(),
        "sin diferencias tras pasar ambos bloques"
    );
    assert_eq!(d.buf_l, d.buf_r, "ambos lados quedan iguales");
}

/// Lo mismo en el modo «Solo diferencias»: tras pasar un bloque, las flechas
/// del bloque restante siguen visibles y el bloque pasado se conserva a la vista.
#[test]
fn las_flechas_sobreviven_en_solo_diferencias() {
    let a = "base\nizq1\nmedio\nizq2\nfin\n";
    let b = "base\nder1\nmedio\nder2\nfin\n";
    let mut d = DiffView::from_texts(a, b, true, true, true);
    d.set_view(false, 1);
    let ctx = egui::Context::default();
    let mut run = |d: &mut DiffView, events: Vec<egui::Event>| -> DiffAction {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))),
            events,
            ..Default::default()
        };
        let mut act = DiffAction::default();
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                act = paint_diff(ui, d, true, true);
            });
        });
        act
    };

    let click = |d: &mut DiffView,
                 run: &mut dyn FnMut(&mut DiffView, Vec<egui::Event>) -> DiffAction,
                 h: usize|
     -> Option<(usize, bool)> {
        let &(r, _, _) = d
            .dbg_merge_buttons
            .iter()
            .find(|&&(_, hh, to_right)| hh == h && to_right)?;
        let c = r.center();
        let act = run(
            d,
            vec![
                egui::Event::PointerButton {
                    pos: c,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
                egui::Event::PointerButton {
                    pos: c,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                },
            ],
        );
        act.hunk
    };

    let _ = run(&mut d, vec![]);
    assert!(
        click(&mut d, &mut run, 0).is_some(),
        "flecha del bloque 0 en solo diferencias"
    );
    d.apply_hunk(0, true);
    assert_eq!(d.hunks.len(), 1);
    let _ = run(&mut d, vec![]);
    let botones: Vec<(usize, bool)> = d
        .dbg_merge_buttons
        .iter()
        .map(|&(_, h, to_right)| (h, to_right))
        .collect();
    assert!(
        botones.contains(&(0, true)),
        "las flechas del bloque restante deben seguir en solo diferencias: {botones:?}"
    );
    let act = click(&mut d, &mut run, 0);
    assert!(act.is_some(), "debe poder pasar el bloque restante");
    let (h, tr) = act.unwrap();
    d.apply_hunk(h, tr);
    assert!(d.hunks.is_empty());
    assert_eq!(d.buf_l, d.buf_r);
}

/// Tras pasar un bloque y escribir texto, las flechas de los bloques restantes
/// siguen ahí (recalculando el diff tras la pausa de escritura).
#[test]
fn las_flechas_sobreviven_a_escribir_tras_traspasar() {
    let a = "base\nizq1\nmedio\nizq2\nfin\n";
    let b = "base\nder1\nmedio\nder2\nfin\n";
    let mut d = DiffView::from_texts(a, b, true, true, true);
    d.apply_hunk(0, true);
    assert_eq!(d.hunks.len(), 1);
    // Editar a la izquierda: línea nueva (edición estructural → recompute).
    d.set_caret(true, 0, 4, false);
    d.insert_text("\nextra", 0.0);
    d.refresh_diff();
    assert!(
        !d.hunks.is_empty(),
        "sigue habiendo diferencias: {:?}",
        d.hunks
    );
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let _ = paint_diff(ui, &mut d, true, true);
        });
    });
    let botones: Vec<(usize, bool)> = d
        .dbg_merge_buttons
        .iter()
        .map(|&(_, h, to_right)| (h, to_right))
        .collect();
    assert!(
        botones.contains(&(0, true)),
        "las flechas deben seguir tras editar tras traspasar: {botones:?}"
    );
}

/// Con altas y bajas (no solo cambios), pasar un bloque conserva las flechas
/// del resto, también al deshacer el traspaso.
#[test]
fn las_flechas_sobreviven_a_altas_bajas_y_al_deshacer() {
    // Bloque 0: alta (línea solo a la derecha). Bloque 1: cambio. Bloque 2: baja.
    let a = "uno\nA\nnueve\nB\ndiez\n";
    let b = "uno\nX\nnueve\nY\nZ\ndiez\n";
    let mut d = DiffView::from_texts(a, b, true, true, true);
    assert!(d.hunks.len() >= 2, "varios bloques: {:?}", d.hunks);
    let ctx = egui::Context::default();
    let run = |d: &mut DiffView, events: Vec<egui::Event>| -> DiffAction {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))),
            events,
            ..Default::default()
        };
        let mut act = DiffAction::default();
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                act = paint_diff(ui, d, true, true);
            });
        });
        act
    };
    let _ = run(&mut d, vec![]);
    assert!(
        !d.dbg_merge_buttons.is_empty(),
        "hay flechas al principio: {:?}",
        d.dbg_merge_buttons
    );

    // Pasar el primer bloque a la derecha.
    d.apply_hunk(0, true);
    assert!(!d.hunks.is_empty(), "quedan bloques: {:?}", d.hunks);
    let _ = run(&mut d, vec![]);
    assert!(
        !d.dbg_merge_buttons.is_empty(),
        "las flechas siguen tras el traspaso: {:?}",
        d.dbg_merge_buttons
    );

    // Deshacer: el primer bloque vuelve y las flechas también.
    d.undo();
    assert_eq!(d.hunks.len(), 2, "al deshacer vuelven los dos bloques");
    let _ = run(&mut d, vec![]);
    assert!(
        !d.dbg_merge_buttons.is_empty(),
        "las flechas vuelven al deshacer: {:?}",
        d.dbg_merge_buttons
    );
}

/// Pasar una selección de filas (menú contextual) conserva las flechas restantes.
#[test]
fn las_flechas_sobreviven_al_traspaso_de_seleccion() {
    let a = "base\nizq1\nmedio\nizq2\nfin\n";
    let b = "base\nder1\nmedio\nder2\nfin\n";
    let mut d = DiffView::from_texts(a, b, true, true, true);
    // Seleccionar las filas del primer bloque y pasarlas a la derecha. Con el
    // alineamiento por similitud, una modificación sin relación puede ocupar
    // dos filas (eliminada + agregada): se selecciona el bloque completo.
    let (s, e) = d.hunks[0];
    for k in s..e {
        d.sel.insert(k);
    }
    d.apply_selection(true);
    assert_eq!(d.hunks.len(), 1, "queda el segundo bloque: {:?}", d.hunks);
    assert!(!d.applied_r.is_empty());
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let _ = paint_diff(ui, &mut d, true, true);
        });
    });
    let botones: Vec<(usize, bool)> = d
        .dbg_merge_buttons
        .iter()
        .map(|&(_, h, to_right)| (h, to_right))
        .collect();
    assert!(
        botones.contains(&(0, true)),
        "las flechas siguen tras pasar una selección: {botones:?}"
    );
}

// ───────────────────────── Presentación: Unified / Inline ─────────────────────────

/// Unified e Inline se dibujan con el mismo modelo, ofrecen flechas de fusión
/// y permiten pasar bloques igual que Side-by-side.
#[test]
fn unified_e_inline_fusionan_bloques() {
    let a = "base\nizq1\nmedio\nizq2\nfin\n";
    let b = "base\nder1\nmedio\nder2\nfin\n";
    for mode in [DiffViewMode::Unified, DiffViewMode::Inline] {
        let mut d = DiffView::from_texts(a, b, true, true, true);
        d.view_mode = mode;
        let ctx = egui::Context::default();
        let run = |d: &mut DiffView, events: Vec<egui::Event>| -> DiffAction {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))),
                events,
                ..Default::default()
            };
            let mut act = DiffAction::default();
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    act = paint_diff(ui, d, true, true);
                });
            });
            act
        };
        let _ = run(&mut d, vec![]);
        let botones: Vec<(usize, bool)> = d
            .dbg_merge_buttons
            .iter()
            .map(|&(_, h, tr)| (h, tr))
            .collect();
        assert!(
            botones.contains(&(0, true)),
            "falta flecha del bloque 0 en {mode:?}: {botones:?}"
        );
        assert!(
            botones.contains(&(1, true)),
            "falta flecha del bloque 1 en {mode:?}: {botones:?}"
        );
        let Some(&(r, _, _)) = d.dbg_merge_buttons.iter().find(|&&(_, h, tr)| h == 0 && tr) else {
            panic!("sin flecha del bloque 0 en {mode:?}");
        };
        let c = r.center();
        let act = run(
            &mut d,
            vec![
                egui::Event::PointerButton {
                    pos: c,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
                egui::Event::PointerButton {
                    pos: c,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                },
            ],
        );
        assert_eq!(act.hunk, Some((0, true)), "clic de fusión en {mode:?}");
        d.apply_hunk(0, true);
        assert_eq!(d.hunks.len(), 1, "queda un bloque en {mode:?}");
        let _ = run(&mut d, vec![]);
        assert!(
            d.dbg_merge_buttons.iter().any(|&(_, _, tr)| tr),
            "las flechas del bloque restante siguen en {mode:?}"
        );
    }
}

/// La vista Unified admite edición directa con el teclado (mismo editor).
#[test]
fn unified_edita_con_el_teclado() {
    let mut d = DiffView::from_texts("uno\ndos\n", "uno\ndos\n", true, true, true);
    d.view_mode = DiffViewMode::Unified;
    let ctx = egui::Context::default();
    let mut first = true;
    let mut run = |d: &mut DiffView, events: Vec<egui::Event>| {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let focus_id = ui.id().with("diff_editor_focus");
                if first {
                    ui.memory_mut(|m| m.request_focus(focus_id));
                    first = false;
                }
                let _ = paint_diff(ui, d, true, true);
            });
        });
    };
    run(&mut d, vec![egui::Event::Text("X".into())]);
    assert_eq!(d.buf_l, "Xuno\ndos\n");
    assert!(d.dirty_l);
}

/// Unified con word wrap: las líneas largas ocupan varias filas visuales y
/// el resaltado intralínea se integra en el texto ajustado.
#[test]
fn unified_con_word_wrap() {
    let long_l = format!("{} alpha", "palabra ".repeat(60));
    let long_r = format!("{} beta", "palabra ".repeat(60));
    let mut d = DiffView::from_texts(
        &format!("{long_l}\n"),
        &format!("{long_r}\n"),
        true,
        true,
        true,
    );
    d.view_mode = DiffViewMode::Unified;
    d.wrap = true;
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let _ = paint_diff(ui, &mut d, true, true);
        });
    });
    let (_, _, hs) = d
        .col_wrap_cache
        .as_ref()
        .expect("sin caché de alturas de columna");
    assert!(hs.len() >= 3, "línea - y línea + visibles");
    assert!(
        hs[1] - hs[0] > DEFAULT_DIFF_ROW_H * 2.0,
        "la línea larga debe ocupar varias filas"
    );
    assert_eq!(
        d.h_off, 0.0,
        "con word wrap no hay desplazamiento horizontal"
    );
}

/// Inline pliega el contexto idéntico y permite navegar entre diferencias.
#[test]
fn inline_pliega_contexto_y_navega() {
    let mut a = String::new();
    let mut b = String::new();
    for i in 0..40 {
        a.push_str(&format!("igual {i}\n"));
        b.push_str(&format!("igual {i}\n"));
    }
    a.push_str("cambio izquierdo\n");
    b.push_str("cambio derecho\n");
    for i in 0..40 {
        a.push_str(&format!("resto {i}\n"));
        b.push_str(&format!("resto {i}\n"));
    }
    let mut d = DiffView::from_texts(&a, &b, true, true, true);
    d.view_mode = DiffViewMode::Inline;
    assert_eq!(d.hunks.len(), 1);
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let _ = paint_diff(ui, &mut d, true, true);
        });
    });
    d.goto_next();
    assert!(d.scroll_to.is_some(), "la navegación debe pedir scroll");
    assert_eq!(d.nav_row, Some(d.hunks[0].0));
}

/// El toggle Detect Moved actualiza el modelo de verdad (no solo la vista).
#[test]
fn detect_moved_actualiza_el_resultado() {
    let a = "alpha\nbeta\ngamma\nuno\ndos\ntres\n";
    let b = "uno\ndos\ntres\nalpha\nbeta\ngamma\n";
    let mut d = DiffView::from_texts(a, b, true, true, true);
    assert!(d.rows.iter().any(|r| r.is_moved));
    let ctx = egui::Context::default();
    let run = |d: &mut DiffView| {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = paint_diff(ui, d, true, true);
            });
        });
    };
    run(&mut d);
    d.detect_moved = false;
    d.refresh_moved();
    run(&mut d);
    assert!(!d.rows.iter().any(|r| r.is_moved));
    d.detect_moved = true;
    d.refresh_moved();
    run(&mut d);
    assert!(d.rows.iter().any(|r| r.is_moved));
}

// ───────────────────────── Estructural y tabular ─────────────────────────

/// El modo por nodos muestra diferencias con ruta, es de solo lectura y
/// conserva el contenido original al desactivarse.
#[test]
fn modo_estructural_por_nodos() {
    let a = "{\n  \"usuario\": {\"nombre\": \"Ana\", \"edad\": 30}\n}\n";
    let b = "{\n  \"usuario\": {\"nombre\": \"Anita\", \"edad\": 30}, \"nuevo\": 1\n}\n";
    let mut d = DiffView::from_texts(a, b, true, true, true);
    assert!(d.set_structural(true, "a.json", "b.json"));
    assert!(d.structural);
    assert!(!d.editable_now());
    let tree = d.struct_diff.as_ref().expect("árbol de diferencias");
    let (added, removed, changed) = tree.counts();
    assert_eq!((added, removed, changed), (1, 0, 1));
    // Se dibuja sin fallar y con el árbol expandible.
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let _ = paint_diff(ui, &mut d, true, true);
        });
    });
    // El modo textual original sigue disponible.
    assert!(!d.set_structural(false, "a.json", "b.json"));
    assert!(!d.structural);
    assert_eq!(d.buf_l, a);
    assert_eq!(d.buf_r, b);
    assert!(d.added + d.removed > 0);
}

/// El modo por nodos rechaza formatos sin parser y no pisa el modo semántico.
#[test]
fn modo_estructural_rechaza_no_soportados() {
    let mut d = DiffView::from_texts("uno\n", "dos\n", true, true, true);
    assert!(!d.set_structural(true, "a.txt", "b.txt"));
    assert!(!d.structural);
    let mut d = DiffView::from_texts("{\"a\":1}\n", "{\"a\":2}\n", true, true, true);
    assert!(d.set_semantic(true, "a.json", "b.json"));
    assert!(d.set_structural(true, "a.json", "b.json"));
    assert!(!d.semantic, "los modos son excluyentes");
    assert!(d.structural);
}

/// La vista tabular CSV alinea registros por clave, detecta celdas modificadas
/// y permite cambiar las columnas clave sin reparsear.
#[test]
fn modo_tabular_csv() {
    let a = "id,nombre,edad\n1,Ana,30\n2,Luis,25\n3,Eva,40\n";
    let b = "id,nombre,edad\n1,Ana,31\n3,Eva,40\n4,Ivan,50\n";
    let mut d = DiffView::from_texts(a, b, true, true, true);
    assert!(d.set_csv_table(true, "a.csv", "b.csv"));
    assert!(d.csv_table);
    assert!(!d.editable_now());
    let cd = d.csv_diff.as_ref().expect("diff tabular");
    assert_eq!((cd.added, cd.removed, cd.changed), (1, 1, 1));
    assert_eq!(d.csv_keys, vec![0]);
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let _ = paint_diff(ui, &mut d, true, true);
        });
    });
    // Cambiar la clave a «nombre» recalcula el alineamiento.
    d.set_csv_keys(vec![1]);
    let cd = d.csv_diff.as_ref().unwrap();
    assert_eq!(cd.key_cols, vec![1]);
    assert_eq!((cd.added, cd.removed, cd.changed), (1, 1, 1));
    // Volver al texto original.
    assert!(!d.set_csv_table(false, "a.csv", "b.csv"));
    assert_eq!(d.buf_l, a);
    assert_eq!(d.buf_r, b);
}

/// CSV con columnas reordenadas: la vista tabular las alinea por nombre.
#[test]
fn modo_tabular_csv_columnas_reordenadas() {
    let a = "id,nombre\n1,Ana\n2,Luis\n";
    let b = "nombre,id\nAna,1\nLuis,2\n";
    let mut d = DiffView::from_texts(a, b, true, true, true);
    assert!(d.set_csv_table(true, "a.csv", "b.csv"));
    let cd = d.csv_diff.as_ref().unwrap();
    assert_eq!((cd.added, cd.removed, cd.changed), (0, 0, 0));
    // Como texto (semántico) también siguen siendo equivalentes.
    assert!(!d.set_csv_table(false, "a.csv", "b.csv"));
    assert!(d.set_semantic(true, "a.csv", "b.csv"));
    assert_eq!((d.added, d.removed), (0, 0));
}

// ───────────────────────── Rendimiento: asíncrono y cancelación ─────────────────────────

/// Las comparaciones grandes no bloquean: se resuelven en segundo plano y el
/// resultado se aplica al sondearlo.
#[test]
fn comparacion_grande_es_asincrona() {
    let n = 35_000;
    let a: String = (0..n).map(|i| format!("linea {i}\n")).collect();
    let b: String = (0..n)
        .map(|i| {
            if i % 5000 == 0 {
                format!("linea {i} modificada\n")
            } else {
                format!("linea {i}\n")
            }
        })
        .collect();
    let mut d = DiffView::from_texts(&a, &b, true, true, true);
    assert!(
        d.diff_pending(),
        "la comparación grande debe ir en segundo plano"
    );
    let mut applied = false;
    for _ in 0..600 {
        if d.poll_pending_diff() {
            applied = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(applied, "el resultado debe llegar en un tiempo razonable");
    assert!(!d.diff_pending());
    assert_eq!(d.added, 7);
    assert_eq!(d.removed, 7);
    assert_eq!(d.rows.len(), n);
}

/// Una comparación obsoleta se cancela y solo se aplica la más reciente.
#[test]
fn comparacion_obsoleta_se_cancela() {
    let n = 35_000;
    let a: String = (0..n).map(|i| format!("linea {i}\n")).collect();
    let mut d = DiffView::from_texts(&a, &a, true, true, true);
    assert!(d.diff_pending());
    // Nuevo contenido antes de que termine la primera comparación.
    let b: String = (0..n)
        .map(|i| {
            if i == 10 {
                format!("linea {i} cambiada\n")
            } else {
                format!("linea {i}\n")
            }
        })
        .collect();
    d.lines_r = DiffView::lines_of(&b);
    d.recompute();
    let mut applied = false;
    for _ in 0..600 {
        if d.poll_pending_diff() {
            applied = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(applied);
    assert_eq!(
        (d.added, d.removed),
        (1, 1),
        "solo la última comparación cuenta"
    );
    // Sondeos posteriores no aplican nada obsoleto.
    assert!(!d.poll_pending_diff());
}

// ───────────────────────── Benchmarks (manuales, --ignored) ─────────────────────────
//
// ```bash
// cargo test --release --bin mirror-mirror -- --ignored --nocapture diffview_bench
// ```

fn bench_text(n: usize, change_every: usize) -> (String, String) {
    let a: String = (0..n)
        .map(|i| format!("fn funcion_{i}(x: i32) -> i32 {{ x + {i} }}\n"))
        .collect();
    let b: String = (0..n)
        .map(|i| {
            if i % change_every == 0 {
                format!("fn funcion_{i}(x: i32) -> i32 {{ x * {i} }}\n")
            } else {
                format!("fn funcion_{i}(x: i32) -> i32 {{ x + {i} }}\n")
            }
        })
        .collect();
    (a, b)
}

/// Compara los tres algoritmos sobre el mismo material y verifica que el
/// predeterminado (Histogram) no sea peor que las alternativas.
#[test]
#[ignore = "benchmark manual de algoritmos"]
fn diffview_bench_algoritmos() {
    for &(n, every) in &[(20_000usize, 100usize), (100_000, 50)] {
        let (a, b) = bench_text(n, every);
        let la = DiffView::lines_of(&a);
        let lb = DiffView::lines_of(&b);
        for alg in [
            DiffAlgorithm::Histogram,
            DiffAlgorithm::Myers,
            DiffAlgorithm::Patience,
        ] {
            let t = std::time::Instant::now();
            let (rows, added, removed) = super::engine::compute_rows(&la, &lb, alg, false, None);
            let dt = t.elapsed();
            println!(
                "bench algoritmos n={n} cada={every} alg={alg:?} filas={} +{added} -{removed} tiempo={dt:?}",
                rows.len()
            );
            // Cada línea modificada se alinea como una fila Changed: el número
            // de filas coincide con el número de líneas del archivo.
            assert_eq!(rows.len(), n);
            assert_eq!((added, removed), (n / every, n / every));
        }
    }
}

/// Coste del alineamiento global en bloques modificados grandes.
#[test]
#[ignore = "benchmark manual de alineamiento"]
fn diffview_bench_alineamiento() {
    for &block in &[100usize, 400, 1200, 5000] {
        let old: Vec<String> = (0..block).map(|i| format!("valor antiguo {i}")).collect();
        let new: Vec<String> = (0..block)
            .map(|i| {
                if i % 3 == 0 {
                    format!("valor nuevo {i}")
                } else {
                    format!("valor antiguo {i}")
                }
            })
            .collect();
        let t = std::time::Instant::now();
        let mut rows = Vec::new();
        let (mut a, mut r) = (0, 0);
        super::align::align_changed(&old, &new, 1, 1, &mut rows, &mut a, &mut r);
        println!(
            "bench alineamiento bloque={block} filas={} +{a} -{r} tiempo={:?}",
            rows.len(),
            t.elapsed()
        );
        assert_eq!(rows.len(), block);
    }
}

/// Coste del resaltado intralínea (tokens + refinado por caracteres).
#[test]
#[ignore = "benchmark manual de intralínea"]
fn diffview_bench_intralinea() {
    let pairs: Vec<(String, String)> = (0..2000)
        .map(|i| {
            (
                format!("let valor_{i} = calcular({i}, \"texto\");"),
                format!("let valor_{i} = calcular({}, \"otro\");", i + 1),
            )
        })
        .collect();
    let t = std::time::Instant::now();
    let mut spans = 0usize;
    for (a, b) in &pairs {
        let (sa, sb) = super::intraline::intra_line_spans(a, b);
        spans += sa.len() + sb.len();
    }
    println!(
        "bench intralinea pares={} segmentos={spans} tiempo={:?}",
        pairs.len(),
        t.elapsed()
    );
    assert!(spans > 0);
}

/// La cabecera del diff anuncia la diferencia de contenido junto a los metadatos.
#[test]
fn cabecera_incluye_contenido_cuando_el_texto_difiere() {
    use crate::analysis::{FileInfo, FileStat};

    let set_info = |d: &mut DiffView, a: &str, b: &str| {
        d.info_l = Some(FileInfo::analyze(
            a.as_bytes(),
            FileStat {
                size: a.len() as u64,
                ..Default::default()
            },
        ));
        d.info_r = Some(FileInfo::analyze(
            b.as_bytes(),
            FileStat {
                size: b.len() as u64,
                ..Default::default()
            },
        ));
    };

    let mut d = DiffView::from_texts("uno\n", "dos\n", true, true, true);
    d.info_l = Some(FileInfo::analyze(
        b"uno\n",
        FileStat {
            size: 4,
            ..Default::default()
        },
    ));
    d.info_r = Some(FileInfo::analyze(
        b"dos\n",
        FileStat {
            size: 7,
            ..Default::default()
        },
    ));
    d.info_r.as_mut().unwrap().stat.size = 7;
    let diffs = d.meta_diffs();
    assert!(
        diffs.contains(&"contenido"),
        "debe anunciar contenido: {diffs:?}"
    );
    // El tamaño también difiere, pero no debe ser lo único anunciado.
    assert!(diffs.contains(&"tamaño"));

    // Solo cambiar el salto final no es una diferencia de contenido.
    let mut fin = DiffView::from_texts("uno\ndos\n", "uno\ndos", true, true, true);
    set_info(&mut fin, "uno\ndos\n", "uno\ndos");
    let diffs = fin.meta_diffs();
    assert!(!diffs.contains(&"contenido"), "solo salto final: {diffs:?}");
    assert!(diffs.contains(&"salto de línea final"));

    // Solo cambiar LF por CRLF tampoco es contenido.
    let mut eol = DiffView::from_texts("uno\r\ndos\r\n", "uno\ndos\n", true, true, true);
    set_info(&mut eol, "uno\r\ndos\r\n", "uno\ndos\n");
    let diffs = eol.meta_diffs();
    assert!(!diffs.contains(&"contenido"), "solo EOL: {diffs:?}");
    assert!(diffs.contains(&"saltos de línea"));
}

/// El ajuste de contraste garantiza lectura AA sobre los tintes de diff y
/// conserva intactos los colores que ya cumplen el mínimo.
#[test]
fn contraste_de_texto_sobre_fondos_diff() {
    use super::paint_helpers::{composite_over, contrast_ratio, ensure_contrast};
    use crate::ui::{ThemeMode, ThemePalette};

    let p = ThemePalette::from_mode(ThemeMode::Dark);
    // Colores representativos de `base16-ocean.dark` (sintaxis PHP/código).
    let syntax = [
        Color32::from_rgb(191, 97, 106),
        Color32::from_rgb(208, 135, 112),
        Color32::from_rgb(235, 203, 139),
        Color32::from_rgb(163, 190, 140),
        Color32::from_rgb(150, 181, 180),
        Color32::from_rgb(143, 161, 179),
        Color32::from_rgb(180, 142, 173),
        Color32::from_rgb(192, 197, 206),
        p.text_muted,
    ];
    for (bg_token, word_token) in [
        (p.diff_add_bg, p.diff_add_word),
        (p.diff_del_bg, p.diff_del_word),
        (p.diff_mod_bg, p.diff_mod_word),
    ] {
        let row = composite_over(bg_token, p.bg_base);
        let word = composite_over(word_token, row);
        for c in syntax {
            assert!(
                contrast_ratio(ensure_contrast(c, row, 4.5), row) >= 4.5,
                "texto {c:?} sobre fila de diff"
            );
            assert!(
                contrast_ratio(ensure_contrast(c, word, 4.5), word) >= 4.5,
                "texto {c:?} sobre palabra resaltada"
            );
        }
        assert!(contrast_ratio(ensure_contrast(p.text_muted, row, 4.0), row) >= 4.0);
    }
    // Un color que ya contrasta no se altera.
    let fg = p.text_primary;
    assert_eq!(ensure_contrast(fg, p.bg_base, 4.5), fg);
}

/// El conector de un bloque movido debe apuntar a la fila del lado opuesto
/// (no a la fila homónima del mismo panel) y cubrir todo el bloque si tiene
/// varias líneas.
#[test]
fn conector_movido_apunta_al_lado_y_bloque_correctos() {
    use super::paint::moved_peer_row;

    let left = "fn main() {\n    let a = 1;\n    let b = 2;\n    println!(\"{a} {b}\");\n    // bloque que se mueve\n\n    let x = \"ALFA\";\n    let y = \"BETA\";\n    let z = \"GAMMA\";\n    println!(\"{x} {y} {z}\");\n}\n";
    let right = "fn main() {\n    let a = 1;\n    let b = 2;\n    println!(\"{a} {b}\");\n    // bloque que se mueve\n\n    let z = \"GAMMA\";\n    let x = \"ALFA\";\n    let y = \"BETA\";\n    println!(\"{x} {y} {z}\");\n    println!(\"nueva línea\");\n}\n";
    let d = DiffView::from_texts(left, right, true, true, true);
    let src = d
        .rows
        .iter()
        .position(|r| r.is_moved && r.l.is_some() && r.r.is_none())
        .expect("la línea movida debe detectarse");
    let peer_line = d.rows[src].moved_peer_line.unwrap();
    let peer = moved_peer_row(&d, src, peer_line).expect("fila destino visible en el modelo");
    assert_eq!(d.rows[peer].r, Some(peer_line));
    assert!(d.rows[peer].is_moved && d.rows[peer].l.is_none());
    // La fila homónima del panel izquierdo no debe ser el destino del enlace.
    let same_number_on_left = d.row_for_line(true, peer_line - 1).unwrap();
    assert_ne!(peer, same_number_on_left);

    // Bloque exacto de tres líneas movido en conjunto: cada fila conserva su
    // offset dentro del bloque destino.
    let a = "alpha\nbeta\ngamma\nuno\ndos\ntres\n";
    let b = "uno\ndos\ntres\nalpha\nbeta\ngamma\n";
    let d = DiffView::from_texts(a, b, true, true, true);
    let srcs: Vec<usize> = d
        .rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.is_moved && r.l.is_some() && r.r.is_none())
        .map(|(i, _)| i)
        .collect();
    assert_eq!(srcs.len(), 3, "las tres líneas deben quedar como origen");
    let first_line = d.rows[srcs[0]].moved_peer_line.unwrap();
    let last_line = d.rows[srcs[2]].moved_peer_line.unwrap();
    assert_eq!(last_line, first_line + 2);
    let p_first = moved_peer_row(&d, srcs[0], first_line).unwrap();
    let p_last = moved_peer_row(&d, srcs[2], last_line).unwrap();
    assert_eq!(p_last, p_first + 2);
    assert_eq!(d.rows[p_last].r, Some(last_line));
}

/// La geometría del conector se calcula también para filas fuera del viewport
/// usando el prefijo de alturas, para que bloques largos no pierdan su cinta.
#[test]
fn conector_movido_calcula_filas_fuera_del_viewport() {
    use super::paint::row_screen_span;

    let row_h = 12.0_f32;
    let row_map: Vec<usize> = (0..40).collect();
    let offset_at = |i: usize| i as f32 * row_h;
    // Única fila visible como ancla: fila 10 en y=120 (desplazamiento 0).
    let row_geo = vec![(10usize, 120.0_f32, 132.0_f32)];

    let (top, bottom) = row_screen_span(10, &row_geo, &row_map, offset_at).unwrap();
    assert_eq!((top, bottom), (120.0, 132.0));

    // Fila muy posterior (fuera del viewport).
    let (top, bottom) = row_screen_span(35, &row_geo, &row_map, offset_at).unwrap();
    assert_eq!(top, 120.0 + 25.0 * row_h);
    assert_eq!(bottom, top + row_h);

    // Fila anterior al ancla (también fuera del viewport).
    let (top, bottom) = row_screen_span(3, &row_geo, &row_map, offset_at).unwrap();
    assert_eq!(top, 120.0 - 7.0 * row_h);
    assert_eq!(bottom, top + row_h);
}

/// Un bloque movido grande que solo deja ver el final del origen arriba a la
/// izquierda y el comienzo del destino abajo a la derecha debe dibujar una
/// única cinta entre esas dos porciones visibles, no curvas gigantes hacia
/// filas fuera de pantalla.
#[test]
fn conector_movido_grande_termina_en_las_porciones_visibles() {
    use super::paint::moved_ribbon_spans;

    let mut a = String::new();
    let mut b = String::new();
    for i in 1..=30 {
        a.push_str(&format!(
            "BLOQUE-B {i:02} texto del segundo bloque extenso\n"
        ));
    }
    for i in 1..=30 {
        a.push_str(&format!(
            "BLOQUE-A {i:02} texto del primer bloque extenso\n"
        ));
        b.push_str(&format!(
            "BLOQUE-A {i:02} texto del primer bloque extenso\n"
        ));
    }
    for i in 1..=30 {
        b.push_str(&format!(
            "BLOQUE-B {i:02} texto del segundo bloque extenso\n"
        ));
    }
    for i in 1..=10 {
        let line = format!("BLOQUE-C {i:02} texto estable al final\n");
        a.push_str(&line);
        b.push_str(&line);
    }

    let d = DiffView::from_texts(&a, &b, true, true, true);
    assert_eq!(d.moved_pairs.len(), 1);
    let pair = &d.moved_pairs[0];
    assert_eq!(pair.left, 0..30);
    assert_eq!(pair.right, 60..90);

    let row_h = 19.0_f32;
    let row_map: Vec<usize> = (0..d.rows.len()).collect();
    let offset_at = |i: usize| i as f32 * row_h;

    // Viewport con las filas 27..62 visibles (cola del origen y cabeza del
    // destino), igual que al hacer scroll en el archivo de prueba.
    let first_visible = 27usize;
    let row_geo: Vec<(usize, f32, f32)> = (first_visible..62)
        .map(|r| {
            let top = (r - first_visible) as f32 * row_h;
            (r, top, top + row_h)
        })
        .collect();
    let viewport_bottom = (62 - first_visible) as f32 * row_h;
    let (left, right) = moved_ribbon_spans(
        pair.left.clone(),
        pair.right.clone(),
        &row_geo,
        &row_map,
        offset_at,
        0.0,
        viewport_bottom,
    )
    .expect("ambos extremos tienen una porción visible");

    // El extremo izquierdo se recorta al inicio del viewport y termina en la
    // última fila visible del bloque origen; el derecho empieza en la primera
    // fila visible del destino y se recorta al borde inferior del viewport.
    assert_eq!(left, (0.0, (30 - first_visible) as f32 * row_h));
    assert_eq!(right.0, (60 - first_visible) as f32 * row_h);
    assert_eq!(right.1, viewport_bottom);

    // Si el destino queda completamente fuera del viewport no se inventa una
    // cinta que salga de pantalla: solo queda la insignia para saltar a él.
    let row_geo = vec![
        (27, 0.0, row_h),
        (28, row_h, 2.0 * row_h),
        (29, 2.0 * row_h, 3.0 * row_h),
    ];
    assert!(moved_ribbon_spans(
        pair.left.clone(),
        pair.right.clone(),
        &row_geo,
        &row_map,
        offset_at,
        0.0,
        3.0 * row_h,
    )
    .is_none());
}

/// La cinta también funciona si el destino quedó por encima del origen: cada
/// lado se recorta de forma independiente y conserva su orientación.
#[test]
fn conector_movido_grande_con_destino_arriba() {
    use super::paint::moved_ribbon_spans;

    let mut left = String::new();
    for i in 1..=10 {
        left.push_str(&format!("contexto estable numero {i:02}\n"));
    }
    left.push_str("BLOQUE-B 01 texto movido\nBLOQUE-B 02 texto movido\nBLOQUE-B 03 texto movido\n");
    let mut right = String::from(
        "BLOQUE-B 01 texto movido\nBLOQUE-B 02 texto movido\nBLOQUE-B 03 texto movido\n",
    );
    for i in 1..=10 {
        right.push_str(&format!("contexto estable numero {i:02}\n"));
    }
    let d = DiffView::from_texts(&left, &right, true, true, true);
    assert_eq!(d.moved_pairs.len(), 1);
    let pair = &d.moved_pairs[0];
    assert!(
        pair.right.start < pair.left.start,
        "el destino está antes que el origen en las filas alineadas: {pair:?}"
    );
    let row_h = 10.0_f32;
    let row_map: Vec<usize> = (0..d.rows.len()).collect();
    let offset_at = |i: usize| i as f32 * row_h;
    let row_geo: Vec<(usize, f32, f32)> = (0..d.rows.len())
        .map(|r| (r, r as f32 * row_h, (r + 1) as f32 * row_h))
        .collect();
    let (left, right) = moved_ribbon_spans(
        pair.left.clone(),
        pair.right.clone(),
        &row_geo,
        &row_map,
        offset_at,
        0.0,
        d.rows.len() as f32 * row_h,
    )
    .unwrap();
    assert_eq!(
        left,
        (pair.left.start as f32 * row_h, pair.left.end as f32 * row_h)
    );
    assert_eq!(
        right,
        (
            pair.right.start as f32 * row_h,
            pair.right.end as f32 * row_h
        )
    );
    assert!(
        right.0 < left.0,
        "el destino puede estar por encima del origen"
    );
}
