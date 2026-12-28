use super::*;

/// Hilo de un lado que mantiene una conexión abierta y lista carpetas bajo
/// demanda. Reutiliza el mismo `Fs` (y por tanto la sesión SSH/SFTP) para todas
/// las expansiones, en vez de reconectar por cada carpeta.
fn tree_loader_loop(
    left: bool,
    spec: remote::Spec,
    rx: std::sync::mpsc::Receiver<TreeReq>,
    tx: std::sync::mpsc::Sender<TreeMsg>,
    ctx: egui::Context,
) {
    let mut fs: Option<Box<dyn remote::Fs>> = None;
    while let Ok(req) = rx.recv() {
        if fs.is_none() {
            match remote::connect(&spec) {
                Ok(f) => fs = Some(f),
                Err(e) => {
                    let _ = tx.send(TreeMsg {
                        left,
                        gen: req.gen,
                        dir: req.dir,
                        res: Err(e),
                    });
                    ctx.request_repaint();
                    continue;
                }
            }
        }
        let cancel = AtomicBool::new(false);
        let res = (|| -> Result<(Vec<TreeRow>, Option<Gitignore>), String> {
            let fs = fs.as_mut().expect(crate::i18n::tr("conexión abierta"));
            let children = fs.list_children(&req.dir, &cancel)?;
            let gitignore = if req.dir.as_os_str().is_empty() {
                fs.local_path(Path::new(""))
                    .and_then(|p| load_gitignore(&p))
            } else {
                None
            };
            let rows = children
                .into_iter()
                .map(|(rel, is_dir, meta)| TreeRow {
                    depth: rel.components().count().saturating_sub(1),
                    rel,
                    is_dir,
                    size: meta.size,
                    modified: meta.modified,
                })
                .collect();
            Ok((rows, gitignore))
        })();
        // Ante un error se descarta la conexión para que la próxima petición
        // pueda reconectar si el servidor la cerró.
        if res.is_err() {
            fs = None;
        }
        let _ = tx.send(TreeMsg {
            left,
            gen: req.gen,
            dir: req.dir,
            res,
        });
        ctx.request_repaint();
    }
}

impl App {
    fn spawn_tree_loader(
        tx: std::sync::mpsc::Sender<TreeMsg>,
        left: bool,
        spec: remote::Spec,
        ctx: &egui::Context,
    ) -> TreeLoader {
        let (req_tx, req_rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let worker_spec = spec.clone();
        std::thread::spawn(move || tree_loader_loop(left, worker_spec, req_rx, tx, ctx));
        TreeLoader { spec, tx: req_tx }
    }
    /// Datos de cabecera de un panel: protocolo, ruta, rama y cambios sin confirmar.
    pub(crate) fn tree_pane_info(&self, left: bool) -> TreePaneInfo {
        let (spec, cfg, tree, git) = if left {
            (&self.spec_l, &self.cfg_l, &self.tree_l, &self.git_l)
        } else {
            (&self.spec_r, &self.cfg_r, &self.tree_r, &self.git_r)
        };
        // En modo árbol el panel refleja la carpeta del formulario (recién
        // listada), no los orígenes de la comparación anterior, que aún se
        // puede consultar con «Ver la comparación anterior».
        let listed = if self.tree_mode {
            cfg.to_spec().ok()
        } else {
            None
        };
        let spec = listed.as_ref().or(spec.as_ref());
        let (protocol, mut path, mut branch) = match spec {
            Some(remote::Spec::Local(p)) => ("LOCAL", p.display().to_string(), None),
            Some(remote::Spec::Git { dir, branch }) => {
                ("GIT", dir.display().to_string(), Some(branch.clone()))
            }
            Some(remote::Spec::Sftp(c)) => (
                "SFTP",
                format!("{}@{}:{}  ·  {}", c.user, c.host, c.port, c.remote_path),
                None,
            ),
            Some(remote::Spec::Ftp(c)) => (
                "FTP",
                format!("{}@{}:{}  ·  {}", c.user, c.host, c.port, c.remote_path),
                None,
            ),
            None => match cfg.kind {
                crate::SrcKind::Local => ("LOCAL", cfg.path.clone(), None),
                crate::SrcKind::Sftp => (
                    "SFTP",
                    format!("{}@{}:{}", cfg.user, cfg.host, cfg.port),
                    None,
                ),
                crate::SrcKind::Ftp => (
                    "FTP",
                    format!("{}@{}:{}", cfg.user, cfg.host, cfg.port),
                    None,
                ),
            },
        };
        if path.trim().is_empty() {
            path = tree.label.clone();
        }
        if branch.is_none() {
            if let Some(g) = git.as_ref() {
                branch = Some(g.snapshot.clone().unwrap_or_else(|| g.head.clone()));
            }
        }
        let dirty = git.as_ref().map(|g| g.dirty.len()).unwrap_or(0);
        TreePaneInfo {
            protocol,
            path,
            branch,
            dirty,
        }
    }

    /// Lista (en segundo plano) la carpeta que hay en el formulario de un lado.
    pub fn list_side(&mut self, left: bool, ctx: &egui::Context) {
        let cfg = if left { &self.cfg_l } else { &self.cfg_r };
        let spec = match cfg.to_spec() {
            Ok(s) => s,
            Err(e) => {
                self.msg = format!("{}: {e}", if left { crate::i18n::tr("Izquierda") } else { crate::i18n::tr("Derecha") }, e = e);
                return;
            }
        };
        let gen = if left {
            self.tree_gen_l += 1;
            self.tree_gen_l
        } else {
            self.tree_gen_r += 1;
            self.tree_gen_r
        };
        let tree_tx = self.tree_tx.clone();
        let tree = if left {
            &mut self.tree_l
        } else {
            &mut self.tree_r
        };
        tree.loading = true;
        tree.error = None;
        tree.label = spec.describe();
        tree.rows.clear();
        tree.expanded.clear();
        tree.loaded.clear();
        tree.loading_dirs.clear();
        tree.expand_all = false;
        tree.gitignore = None;
        // El cargador anterior (si lo había) se descarta al soltar su canal.
        tree.loader = None;
        self.tree_mode = true;
        self.tree_from_listing = true;
        self.tree_filter.clear();
        self.tree_selected.clear();
        self.tree_anchor = None;
        self.msg = crate::i18n::tr("Listando carpeta…").into();

        let loader = Self::spawn_tree_loader(tree_tx, left, spec, ctx);
        // Solo el primer nivel: el resto se carga al desplegar cada carpeta.
        let _ = loader.tx.send(TreeReq {
            gen,
            dir: PathBuf::new(),
        });
        tree.loader = Some(loader);
    }

    /// Recibe los listados que terminaron (raíz o una carpeta desplegada).
    pub fn poll_trees(&mut self) {
        while let Ok(msg) = self.tree_rx.try_recv() {
            let current = if msg.left {
                self.tree_gen_l
            } else {
                self.tree_gen_r
            };
            if msg.gen != current {
                continue;
            }
            let tree = if msg.left {
                &mut self.tree_l
            } else {
                &mut self.tree_r
            };
            tree.loading_dirs.remove(&msg.dir);
            let is_root = msg.dir.as_os_str().is_empty();
            if is_root {
                tree.loading = false;
            }
            match msg.res {
                Ok((rows, gitignore)) => {
                    if is_root {
                        self.msg = crate::trf!("{} elementos en la raíz", _0 = rows.len());
                        tree.rows = rows;
                        tree.expanded.clear();
                        tree.loaded.clear();
                        tree.loaded.insert(PathBuf::new());
                        tree.loading_dirs.clear();
                        tree.expand_all = false;
                        tree.gitignore = gitignore;
                        tree.error = None;
                    } else {
                        insert_children(tree, &msg.dir, rows);
                    }
                }
                Err(e) => {
                    if is_root {
                        tree.rows.clear();
                        tree.expanded.clear();
                        tree.loaded.clear();
                        tree.loading_dirs.clear();
                        tree.gitignore = None;
                        tree.error = Some(e);
                    } else {
                        // Evita reintentar en bucle una carpeta que no se pudo listar.
                        tree.loaded.insert(msg.dir.clone());
                        self.msg = e;
                    }
                }
            }
            self.tree_mode = true;
        }
    }

    /// Tras una comparación, el primer nivel de cada lado se deduce de sus
    /// resultados. Los niveles siguientes se cargan al desplegar (árbol diferido).
    pub fn fill_trees_from_entries(&mut self) {
        self.tree_from_listing = false;
        for left in [true, false] {
            let rows: Vec<TreeRow> = self
                .entries
                .iter()
                .filter(|e| e.depth == 0)
                .filter_map(|e| {
                    let m = if left { &e.left } else { &e.right };
                    m.as_ref().map(|m| TreeRow {
                        rel: e.rel.clone(),
                        is_dir: e.is_dir,
                        size: m.size,
                        modified: m.modified,
                        depth: e.depth,
                    })
                })
                .collect();
            let label = if left { &self.spec_l } else { &self.spec_r }
                .as_ref()
                .map(|s| s.describe())
                .unwrap_or_default();
            let gitignore = gitignore_for(if left {
                self.spec_l.as_ref()
            } else {
                self.spec_r.as_ref()
            });
            let tree = if left {
                &mut self.tree_l
            } else {
                &mut self.tree_r
            };
            tree.rows = rows;
            tree.label = label;
            tree.gitignore = gitignore;
            tree.loading = false;
            tree.error = None;
            tree.expanded.clear();
            tree.loaded.clear();
            tree.loaded.insert(PathBuf::new());
            tree.loading_dirs.clear();
            tree.expand_all = false;
        }
    }

    /// Pide en segundo plano el contenido de las carpetas desplegadas que aún
    /// no se han cargado. Así el árbol crece solo cuando el usuario lo pide.
    pub(super) fn ensure_tree_loaded(&mut self, left: bool, ctx: &egui::Context) {
        // En modo árbol manda la carpeta del formulario (aún sin comparación);
        // tras comparar, el origen guardado de la última comparación.
        let spec = if self.tree_mode {
            (if left {
                self.cfg_l.to_spec()
            } else {
                self.cfg_r.to_spec()
            })
            .ok()
        } else if left {
            self.spec_l.clone()
        } else {
            self.spec_r.clone()
        };
        let Some(spec) = spec else {
            return;
        };
        let gen = if left {
            self.tree_gen_l
        } else {
            self.tree_gen_r
        };
        if self
            .tree_side_mut(left)
            .loader
            .as_ref()
            .is_none_or(|l| l.spec != spec)
        {
            let loader = Self::spawn_tree_loader(self.tree_tx.clone(), left, spec, ctx);
            self.tree_side_mut(left).loader = Some(loader);
        }
        let tree = self.tree_side_mut(left);
        if tree.loading {
            return;
        }
        let mut want: Vec<PathBuf> = if tree.expand_all {
            tree.rows
                .iter()
                .filter(|r| r.is_dir)
                .map(|r| r.rel.clone())
                .collect()
        } else {
            tree.expanded.iter().cloned().collect()
        };
        want.retain(|d| !tree.loaded.contains(d) && !tree.loading_dirs.contains(d));
        // No abrir demasiadas peticiones a la vez (sobre todo en servidores remotos).
        let libres = 4usize.saturating_sub(tree.loading_dirs.len());
        want.truncate(libres);
        if want.is_empty() {
            return;
        }
        for dir in want {
            let sent = tree.loader.as_ref().is_some_and(|l| {
                l.tx.send(TreeReq {
                    gen,
                    dir: dir.clone(),
                })
                .is_ok()
            });
            if !sent {
                // El hilo del cargador ya no está: se reintentará al recrearlo.
                tree.loader = None;
                tree.loading_dirs.remove(&dir);
                continue;
            }
            tree.loading_dirs.insert(dir);
        }
    }

    fn tree_side_mut(&mut self, left: bool) -> &mut SideTree {
        if left {
            &mut self.tree_l
        } else {
            &mut self.tree_r
        }
    }
}
