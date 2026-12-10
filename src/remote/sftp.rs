use super::*;
// ───────────────────────────── SFTP ─────────────────────────────

pub(crate) struct SftpFs {
    _sess: Session,
    sftp: Sftp,
    root: String,
}

// La política de claves de host (huella, aprobación, known_hosts) es común con
// el túnel SSH de Database Compare: vive en `crate::ssh`.
pub use crate::ssh::{forget_host_key, parse_host_key_mismatch};

pub(crate) fn connect_sftp(c: &ConnInfo) -> Result<SftpFs, String> {
    let addr = resolve(&c.host, c.port)?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(15))
        .map_err(|e| format!("No se pudo conectar a {}:{}: {e}", c.host, c.port))?;
    let mut sess = Session::new().map_err(|e| format!("SSH: {e}"))?;
    sess.set_tcp_stream(tcp);
    sess.set_timeout(60_000);
    sess.handshake()
        .map_err(|e| format!("Handshake SSH: {e}"))?;
    crate::ssh::verify(&sess, &c.host, c.port).map_err(|failure| failure.message())?;

    match c.auth {
        Auth::Password => sess.userauth_password(&c.user, &c.password),
        Auth::Key => {
            let pass = if c.passphrase.is_empty() {
                None
            } else {
                Some(c.passphrase.as_str())
            };
            sess.userauth_pubkey_file(&c.user, None, &crate::ssh::expand_tilde(&c.key_path), pass)
        }
        Auth::Agent => sess.userauth_agent(&c.user),
    }
    .map_err(|e| format!("Autenticación fallida: {e}"))?;
    if !sess.authenticated() {
        return Err("Autenticación fallida".into());
    }
    // Después del handshake y la autenticación: configurarlo antes corrompe el
    // intercambio de claves de libssh2.
    sess.set_keepalive(true, 30);
    let sftp = sess.sftp().map_err(|e| format!("SFTP: {e}"))?;
    Ok(SftpFs {
        _sess: sess,
        sftp,
        root: c.remote_path.trim().to_string(),
    })
}

fn list_sftp(
    sftp: &Sftp,
    root: &str,
    dir: &Path,
    out: &mut Listing,
    top: bool,
    cancel: &AtomicBool,
) -> Result<(), String> {
    if cancelled(cancel) {
        return Err(CANCELLED.into());
    }
    let abs = rjoin(root, dir);
    let items = match sftp.readdir(Path::new(&abs)) {
        Ok(i) => i,
        Err(e) if top => return Err(format!("{abs}: {e}")),
        Err(_) => return Ok(()), // subcarpeta sin permisos: se omite
    };
    for (p, st) in items {
        let Some(name) = p.file_name().map(|n| n.to_string_lossy().to_string()) else {
            continue;
        };
        if name == "." || name == ".." || name == ".git" {
            continue;
        }
        let rel = dir.join(&name);
        let is_dir = st.is_dir();
        out.insert(
            rel.clone(),
            (
                is_dir,
                Meta {
                    size: st.size.unwrap_or(0),
                    modified: st.mtime.map(|t| UNIX_EPOCH + Duration::from_secs(t)),
                    mode: st.perm.map(|m| m & 0o7777),
                },
            ),
        );
        if is_dir {
            list_sftp(sftp, root, &rel, out, false, cancel)?;
        }
    }
    Ok(())
}

/// Borra recursivamente una carpeta remota SFTP.
fn remove_dir_sftp(sftp: &Sftp, abs: &str) -> Result<(), String> {
    let items = sftp
        .readdir(Path::new(abs))
        .map_err(|e| format!("{abs}: {e}"))?;
    for (p, st) in items {
        if st.is_dir() {
            remove_dir_sftp(sftp, &p.to_string_lossy())?;
        } else {
            sftp.unlink(&p)
                .map_err(|e| format!("{}: {e}", p.display()))?;
        }
    }
    sftp.rmdir(Path::new(abs))
        .map_err(|e| format!("{abs}: {e}"))
}

impl Fs for SftpFs {
    fn list(&mut self, cancel: &AtomicBool) -> Result<Listing, String> {
        let mut out = Listing::new();
        list_sftp(
            &self.sftp,
            &self.root,
            Path::new(""),
            &mut out,
            true,
            cancel,
        )?;
        Ok(out)
    }

    fn list_dir(&mut self, rel: &Path, cancel: &AtomicBool) -> Result<Vec<(String, bool)>, String> {
        if cancelled(cancel) {
            return Err(CANCELLED.into());
        }
        let abs = rjoin(&self.root, rel);
        let items = self
            .sftp
            .readdir(Path::new(&abs))
            .map_err(|e| format!("{abs}: {e}"))?;
        let mut out = Vec::new();
        for (p, st) in items {
            let Some(name) = p.file_name().map(|n| n.to_string_lossy().to_string()) else {
                continue;
            };
            if name == "." || name == ".." || name == ".git" {
                continue;
            }
            out.push((name, st.is_dir()));
        }
        sort_rows(&mut out);
        Ok(out)
    }

    fn list_children(
        &mut self,
        rel: &Path,
        cancel: &AtomicBool,
    ) -> Result<Vec<(PathBuf, bool, Meta)>, String> {
        if cancelled(cancel) {
            return Err(CANCELLED.into());
        }
        let abs = rjoin(&self.root, rel);
        let items = self
            .sftp
            .readdir(Path::new(&abs))
            .map_err(|e| format!("{abs}: {e}"))?;
        let mut out = Vec::new();
        for (p, st) in items {
            if cancelled(cancel) {
                return Err(CANCELLED.into());
            }
            let Some(name) = p.file_name().map(|n| n.to_string_lossy().to_string()) else {
                continue;
            };
            if name == "." || name == ".." || name == ".git" {
                continue;
            }
            out.push((
                rel.join(&name),
                st.is_dir(),
                Meta {
                    size: st.size.unwrap_or(0),
                    modified: st.mtime.map(|t| UNIX_EPOCH + Duration::from_secs(t)),
                    mode: st.perm.map(|m| m & 0o7777),
                },
            ));
        }
        sort_children(&mut out);
        Ok(out)
    }

    fn real_dir(&mut self, rel: &Path) -> Result<String, String> {
        let abs = rjoin(&self.root, rel);
        let p = self
            .sftp
            .realpath(Path::new(&abs))
            .map_err(|e| format!("{abs}: {e}"))?;
        Ok(normalize_remote(&p.to_string_lossy()))
    }

    fn read(&mut self, rel: &Path, max: u64) -> Result<Vec<u8>, String> {
        let abs = rjoin(&self.root, rel);
        let mut f = self
            .sftp
            .open(Path::new(&abs))
            .map_err(|e| format!("{abs}: {e}"))?;
        let mut buf = Vec::new();
        Read::take(&mut f, max + 1)
            .read_to_end(&mut buf)
            .map_err(|e| e.to_string())?;
        if buf.len() as u64 > max {
            return Err(too_big(max));
        }
        Ok(buf)
    }

    fn mkdir_all(&mut self, rel: &Path) -> Result<(), String> {
        let mut cur = PathBuf::new();
        for c in rel.components() {
            cur.push(c);
            let abs = rjoin(&self.root, &cur);
            if self.sftp.stat(Path::new(&abs)).is_ok() {
                continue;
            }
            self.sftp
                .mkdir(Path::new(&abs), 0o755)
                .map_err(|e| format!("No se pudo crear {abs}: {e}"))?;
        }
        Ok(())
    }

    fn write(&mut self, rel: &Path, data: &[u8], _mtime: Option<SystemTime>) -> Result<(), String> {
        let abs = rjoin(&self.root, rel);
        let mut f = self
            .sftp
            .create(Path::new(&abs))
            .map_err(|e| format!("{abs}: {e}"))?;
        f.write_all(data).map_err(|e| format!("{abs}: {e}"))
    }

    fn remove_file(&mut self, rel: &Path) -> Result<(), String> {
        let abs = rjoin(&self.root, rel);
        self.sftp
            .unlink(Path::new(&abs))
            .map_err(|e| format!("{abs}: {e}"))
    }

    fn remove_dir(&mut self, rel: &Path) -> Result<(), String> {
        let abs = rjoin(&self.root, rel);
        remove_dir_sftp(&self.sftp, &abs)
    }

    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String> {
        let a = rjoin(&self.root, from);
        let b = rjoin(&self.root, to);
        self.sftp
            .rename(Path::new(&a), Path::new(&b), None)
            .map_err(|e| format!("{a} → {b}: {e}"))
    }

    fn stat(&mut self, rel: &Path) -> FileStat {
        let abs = rjoin(&self.root, rel);
        match self.sftp.stat(Path::new(&abs)) {
            Ok(st) => FileStat {
                size: st.size.unwrap_or(0),
                modified: st.mtime.map(|t| UNIX_EPOCH + Duration::from_secs(t)),
                mode: st.perm.map(|m| m & 0o7777),
            },
            Err(_) => FileStat::default(),
        }
    }
}
