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
    let mut consumed: BTreeSet<PathBuf> = BTreeSet::new();

    for e in entries {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }

        // Saltar exclusiones.
        if match_exclusions(&e.rel, &options.exclusions) {
            continue;
        }
        if consumed.remove(&e.rel) {
            continue;
        }

        // Renombrado/movimiento exacto: el contenido ya existe en el destino.
        if options.rename_moves {
            if let Some(relocation) = &e.relocation {
                let applies = match options.mode {
                    SyncMode::LeftToRight => {
                        e.status == Status::LeftOnly
                            && relocation.kind != crate::scan::RelocationKind::MovedModified
                    }
                    SyncMode::RightToLeft => {
                        e.status == Status::RightOnly
                            && relocation.kind != crate::scan::RelocationKind::MovedModified
                    }
                    SyncMode::Bidirectional => false,
                };
                if applies {
                    let source_size = if e.status == Status::LeftOnly {
                        e.left.as_ref().map_or(0, |meta| meta.size)
                    } else {
                        e.right.as_ref().map_or(0, |meta| meta.size)
                    };
                    stats.rename += 1;
                    // Un renombrado no ocupa espacio adicional en el destino.
                    consumed.insert(relocation.counterpart.clone());
                    items.push(SyncItem {
                        rel: e.rel.clone(),
                        is_dir: false,
                        action: SyncAction::Rename,
                        left_meta: e.left.clone(),
                        right_meta: e.right.clone(),
                        from_left: e.status == Status::LeftOnly,
                        rename_from: Some(relocation.counterpart.clone()),
                        rename_in_left: options.mode == SyncMode::RightToLeft,
                        size: source_size,
                    });
                    continue;
                }
            }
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
            SyncAction::Rename => stats.rename += 1,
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
            rename_from: None,
            rename_in_left: false,
            size,
        });
    }

    let selected = (0..items.len()).collect();
    let (src_desc, dst_desc) = match options.mode {
        SyncMode::LeftToRight => (spec_l.describe(), spec_r.describe()),
        SyncMode::RightToLeft => (spec_r.describe(), spec_l.describe()),
        SyncMode::Bidirectional => (
            format!("{} <-> {}", spec_l.describe(), spec_r.describe()),
            format!("{} <-> {}", spec_l.describe(), spec_r.describe()),
        ),
    };
    let branches: Vec<String> = match options.mode {
        SyncMode::LeftToRight => vec![spec_r],
        SyncMode::RightToLeft => vec![spec_l],
        SyncMode::Bidirectional => vec![spec_l, spec_r],
    }
    .into_iter()
    .filter_map(|s| match s {
        Spec::Git { branch, .. } => Some(branch.clone()),
        _ => None,
    })
    .collect();
    let commit_message = if branches.is_empty() {
        String::new()
    } else {
        format!(
            "Sincronizar cambios desde {src_desc} en {}",
            branches
                .iter()
                .map(|b| format!("«{b}»"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    Ok(SyncPlan {
        items,
        stats,
        selected,
        src_desc,
        dst_desc,
        remote: spec_l.is_remote() || spec_r.is_remote(),
        mode: options.mode,
        commit_message,
    })
}
