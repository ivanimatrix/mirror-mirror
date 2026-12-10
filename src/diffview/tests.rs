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
