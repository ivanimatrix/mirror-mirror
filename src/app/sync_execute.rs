#![allow(unused_imports)]
use crate::*;
use eframe::egui;
use std::collections::HashSet;
use std::sync::atomic::Ordering;

/// Ejecuta el plan de sincronización real.
pub(crate) fn execute_sync_plan(
    plan: SyncPlan,
    spec_l: &Spec,
    spec_r: &Spec,
    cancel: &AtomicBool,
    progress: &AtomicUsize,
    ctx: &egui::Context,
) -> Result<OpOutcome, String> {
    let mut left_fs = remote::connect(spec_l)?;
    let mut right_fs = remote::connect(spec_r)?;
    let mut ensured = HashSet::new();
    let mut report = CopyReport {
        files: 0,
        dirs: 0,
        errors: Vec::new(),
        commits: Vec::new(),
    };

    // Copias/actualizaciones primero (padres antes que hijos), borrados después
    // (hijos antes que padres) para que las carpetas puedan vaciarse.
    let mut renames: Vec<&SyncItem> = Vec::new();
    let mut copies: Vec<&SyncItem> = Vec::new();
    let mut deletes: Vec<&SyncItem> = Vec::new();
    for item in &plan.items {
        match item.action {
            SyncAction::Rename => renames.push(item),
            SyncAction::CopyNew | SyncAction::Update => copies.push(item),
            SyncAction::Delete => deletes.push(item),
            SyncAction::Conflict | SyncAction::Skip => {}
        }
    }
    for item in renames {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        let Some(from) = &item.rename_from else {
            report.errors.push(format!(
                "{}: renombrado sin ruta de origen",
                item.rel.display()
            ));
            continue;
        };
        let dst_fs: &mut dyn Fs = if item.rename_in_left {
            &mut *left_fs
        } else {
            &mut *right_fs
        };
        if let Err(err) = dst_fs.rename(from, &item.rel) {
            report
                .errors
                .push(format!("{}: {}", item.rel.display(), err));
        } else {
            report.files += 1;
        }
        progress.fetch_add(1, Ordering::Relaxed);
        ctx.request_repaint();
    }
    deletes.sort_by_key(|item| std::cmp::Reverse(item.rel.components().count()));

    for item in copies {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        let (src_fs, dst_fs): (&mut dyn Fs, &mut dyn Fs) = if item.from_left {
            (&mut *left_fs, &mut *right_fs)
        } else {
            (&mut *right_fs, &mut *left_fs)
        };
        let src_mtime = if item.from_left {
            item.left_meta.as_ref().and_then(|m| m.modified)
        } else {
            item.right_meta.as_ref().and_then(|m| m.modified)
        };
        let copy_item = CopyItem {
            rel: item.rel.clone(),
            is_dir: item.is_dir,
            mtime: src_mtime,
        };
        if let Err(err) = copy_one(src_fs, dst_fs, &copy_item, &mut ensured) {
            report
                .errors
                .push(format!("{}: {}", item.rel.display(), err));
        } else if item.is_dir {
            report.dirs += 1;
        } else {
            report.files += 1;
        }
        progress.fetch_add(1, Ordering::Relaxed);
        ctx.request_repaint();
    }

    for item in deletes {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        let dst_fs: &mut dyn Fs = if item.from_left {
            &mut *left_fs
        } else {
            &mut *right_fs
        };
        if item.is_dir {
            if let Err(err) = dst_fs.remove_dir(&item.rel) {
                report
                    .errors
                    .push(format!("{} (carpeta): {}", item.rel.display(), err));
            } else {
                report.dirs += 1;
            }
        } else if let Err(err) = dst_fs.remove_file(&item.rel) {
            report
                .errors
                .push(format!("{}: {}", item.rel.display(), err));
        } else {
            report.files += 1;
        }
        progress.fetch_add(1, Ordering::Relaxed);
        ctx.request_repaint();
    }

    let mut finish = |fs: &mut dyn Fs| match fs.finish(&plan.commit_message) {
        Ok(Some(commit)) => report.commits.push(commit),
        Ok(None) => {}
        Err(e) => report.errors.push(e),
    };
    if matches!(plan.mode, SyncMode::RightToLeft | SyncMode::Bidirectional) {
        finish(&mut *left_fs);
    }
    if matches!(plan.mode, SyncMode::LeftToRight | SyncMode::Bidirectional) {
        finish(&mut *right_fs);
    }

    Ok(OpOutcome::Copy(report))
}
