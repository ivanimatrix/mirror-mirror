use super::super::*;
use super::{egui, App};
use crate::scan::{Entry, Meta, Status};
use std::path::PathBuf;

pub(super) fn entry(
    rel: &str,
    is_dir: bool,
    left: Option<Meta>,
    right: Option<Meta>,
    status: Status,
) -> Entry {
    Entry {
        rel: PathBuf::from(rel),
        is_dir,
        depth: rel.matches('/').count(),
        left,
        right,
        status,
        text_diff: !is_dir && status == Status::Different,
        has_diff: status != Status::Same,
        relocation: None,
        pending: false,
        excluded: false,
    }
}

pub(super) fn meta(size: u64) -> Meta {
    Meta {
        size,
        ..Default::default()
    }
}

pub(super) fn plan_for(entries: Vec<Entry>, options: SyncOptions) -> SyncPlan {
    use crate::remote::Spec;
    use std::sync::atomic::AtomicBool;
    let cancel = AtomicBool::new(false);
    compute_sync_plan(
        entries,
        &options,
        &Spec::Local(PathBuf::from("/l")),
        &Spec::Local(PathBuf::from("/r")),
        &cancel,
    )
    .expect("plan")
}

pub(super) fn ui_render(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
    mods: egui::Modifiers,
    dialog: bool,
) {
    install_fonts(ctx);
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1200.0, 900.0),
        )),
        events,
        modifiers: mods,
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| {
        if dialog {
            app.delete_window(ctx);
        } else {
            egui::CentralPanel::default().show(ctx, |ui| app.folders_view(ui));
        }
    });
}

pub(super) fn ui_click(
    app: &mut App,
    ctx: &egui::Context,
    pos: egui::Pos2,
    ctrl: bool,
    shift: bool,
    dialog: bool,
) {
    let mods = egui::Modifiers {
        ctrl,
        command: ctrl,
        shift,
        ..Default::default()
    };
    ui_render(app, ctx, vec![egui::Event::PointerMoved(pos)], mods, dialog);
    ui_render(
        app,
        ctx,
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: mods,
        }],
        mods,
        dialog,
    );
    ui_render(
        app,
        ctx,
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: mods,
        }],
        mods,
        dialog,
    );
}

pub(super) fn ui_vault(app: &mut App, ctx: &egui::Context) {
    install_fonts(ctx);
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1200.0, 900.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| app.vault_window(ctx));
}
