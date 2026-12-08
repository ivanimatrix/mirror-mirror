#![allow(unused_imports)]
use crate::*;
use eframe::egui;
/// Calcula el plan de sincronización (dry-run).
pub(crate) fn compute_sync_plan(
    entries: Vec<Entry>,
    options: &SyncOptions,
    spec_l: &Spec,
    spec_r: &Spec,
    cancel: &AtomicBool,
) -> Result<SyncPlan, String> {
    let mut items = Vec::new();
    let mut stats = SyncStats::default();

    for e in entries {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }

        // Saltar exclusiones.
        if match_exclusions(&e.rel, &options.exclusions) {
            continue;
        }

        let in_l = e.left.is_some();
        let in_r = e.right.is_some();

        // Decide la acción y de qué lado a cuál se mueve.
        // `from_left` = copiar de izquierda a derecha / borrar de izquierda.
        let (action, from_left): (SyncAction, bool) = match options.mode {
            SyncMode::LeftToRight => {
                if in_l && !in_r {
                    if options.copy_new {
                        (SyncAction::CopyNew, true)
                    } else {
                        (SyncAction::Skip, true)
                    }
                } else if in_l && in_r {
                    if !e.is_dir && e.status != Status::Same && options.update_modified {
                        (SyncAction::Update, true)
                    } else {
                        (SyncAction::Skip, true)
                    }
                } else {
                    // solo a la derecha: huérfano en el destino
                    if options.delete_orphans {
                        (SyncAction::Delete, false) // borrar del lado derecho
                    } else {
                        (SyncAction::Skip, false)
                    }
                }
            }
            SyncMode::RightToLeft => {
                if in_r && !in_l {
                    if options.copy_new {
                        (SyncAction::CopyNew, false)
                    } else {
                        (SyncAction::Skip, false)
                    }
                } else if in_l && in_r {
                    if !e.is_dir && e.status != Status::Same && options.update_modified {
                        (SyncAction::Update, false)
                    } else {
                        (SyncAction::Skip, false)
                    }
                } else {
                    // solo a la izquierda: huérfano en el destino
                    if options.delete_orphans {
                        (SyncAction::Delete, true) // borrar del lado izquierdo
                    } else {
                        (SyncAction::Skip, true)
                    }
                }
            }
            SyncMode::Bidirectional => {
                if in_l && !in_r {
                    if options.copy_new {
                        (SyncAction::CopyNew, true)
                    } else {
                        (SyncAction::Skip, true)
                    }
                } else if in_r && !in_l {
                    if options.copy_new {
                        (SyncAction::CopyNew, false)
                    } else {
                        (SyncAction::Skip, false)
                    }
                } else {
                    // existe en ambos lados
                    if !e.is_dir && e.status != Status::Same {
                        // Sin un ancestro común, un cambio en ambos lados es un
                        // conflicto que se deja para decisión manual.
                        if options.update_modified {
                            (SyncAction::Conflict, true)
                        } else {
                            (SyncAction::Skip, true)
                        }
                    } else {
                        (SyncAction::Skip, true)
                    }
                }
            }
        };

        if action == SyncAction::Skip {
            stats.skip += 1;
            continue;
        }

        // Tamaño: el del archivo origen (copiar) o el del destino (borrar).
        let size = if from_left {
            e.left.as_ref().map_or(0, |m| m.size)
        } else {
            e.right.as_ref().map_or(0, |m| m.size)
        };

        match action {
            SyncAction::CopyNew => stats.copy_new += 1,
            SyncAction::Update => stats.update += 1,
            SyncAction::Delete => stats.delete += 1,
            SyncAction::Conflict => stats.conflict += 1,
            SyncAction::Skip => {}
        }
        stats.bytes += size;

        items.push(SyncItem {
            rel: e.rel.clone(),
            is_dir: e.is_dir,
            action,
            left_meta: e.left.clone(),
            right_meta: e.right.clone(),
            from_left,
            size,
        });
    }

    Ok(SyncPlan {
        items,
        stats,
        src_desc: match options.mode {
            SyncMode::LeftToRight => spec_l.describe(),
            SyncMode::RightToLeft => spec_r.describe(),
            SyncMode::Bidirectional => format!("{} <-> {}", spec_l.describe(), spec_r.describe()),
        },
        dst_desc: match options.mode {
            SyncMode::LeftToRight => spec_r.describe(),
            SyncMode::RightToLeft => spec_l.describe(),
            SyncMode::Bidirectional => format!("{} <-> {}", spec_l.describe(), spec_r.describe()),
        },
        remote: spec_l.is_remote() || spec_r.is_remote(),
    })
}

/// Ejecuta el plan de sincronización real.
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
    };

    // Copias/actualizaciones primero (padres antes que hijos), borrados después
    // (hijos antes que padres) para que las carpetas puedan vaciarse.
    let mut copies: Vec<&SyncItem> = Vec::new();
    let mut deletes: Vec<&SyncItem> = Vec::new();
    for item in &plan.items {
        match item.action {
            SyncAction::CopyNew | SyncAction::Update => copies.push(item),
            SyncAction::Delete => deletes.push(item),
            SyncAction::Conflict | SyncAction::Skip => {}
        }
    }
    deletes.sort_by(|a, b| b.rel.components().count().cmp(&a.rel.components().count()));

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

    Ok(OpOutcome::Copy(report))
}
