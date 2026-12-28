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
        .map_err(|e| crate::trf!("No se pudo conectar a {}:{}: {e}", _0 = c.host, _1 = c.port, e = e))?;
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
    .map_err(|e| crate::trf!("Autenticación fallida: {e}", e = e))?;
    if !sess.authenticated() {
        return Err(crate::i18n::tr("Autenticación fallida").into());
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

/// Cita un argumento para el shell remoto entre comillas simples.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn parse_find_time(s: &str) -> Option<SystemTime> {
    let (secs, frac) = s.split_once('.').unwrap_or((s, ""));
    let secs: i64 = secs.parse().ok()?;
    let mut frac9: String = frac.chars().take(9).collect();
    while frac9.len() < 9 {
        frac9.push('0');
    }
    let nanos: u32 = if frac.is_empty() {
        0
    } else {
        frac9.parse().ok()?
    };
    if secs >= 0 {
        UNIX_EPOCH.checked_add(Duration::new(secs as u64, nanos))
    } else {
        let total = secs.unsigned_abs().checked_mul(1_000_000_000)?;
        let total = total.checked_sub(nanos as u64)?;
        UNIX_EPOCH.checked_sub(Duration::from_nanos(total))
    }
}

/// Interpreta la salida NUL de `find -printf '%y\0%s\0%T@\0%m\0%P\0'`.
pub(super) fn parse_find_listing(raw: &[u8]) -> Option<Listing> {
    if raw.is_empty() {
        return Some(Listing::new());
    }
    if raw.last() != Some(&0) {
        return None;
    }
    let mut fields = raw[..raw.len() - 1].split(|&b| b == 0);
    let mut out = Listing::new();
    while let Some(kind) = fields.next() {
        let size = fields.next()?;
        let mtime = fields.next()?;
        let mode = fields.next()?;
        let path = fields.next()?;
        if kind.len() != 1 {
            return None;
        }
        let rel = PathBuf::from(String::from_utf8_lossy(path).into_owned());
        if rel.as_os_str().is_empty()
            || rel
                .components()
                .any(|c| c.as_os_str() == std::ffi::OsStr::new(".git"))
        {
            continue;
        }
        let size: u64 = std::str::from_utf8(size).ok()?.parse().ok()?;
        let modified = parse_find_time(std::str::from_utf8(mtime).ok()?);
        let mode = u32::from_str_radix(std::str::from_utf8(mode).ok()?, 8)
            .ok()
            .map(|m| m & 0o7777);
        out.insert(
            rel,
            (
                kind == b"d",
                Meta {
                    size,
                    modified,
                    mode,
                },
            ),
        );
    }
    Some(out)
}

/// Listado recursivo en un solo comando remoto cuando el servidor tiene GNU
/// `find`: evita un `readdir` SFTP por cada carpeta (uno o varios RTT de red).
/// Devuelve `Ok(None)` si el servidor no permite `exec` o `find` no sirve,
/// para caer al recorrido SFTP normal.
fn list_sftp_fast(
    sess: &Session,
    root: &str,
    cancel: &AtomicBool,
) -> Result<Option<Listing>, String> {
    let root = root.trim();
    let start = if root.is_empty() {
        "."
    } else if root == "/" {
        "/"
    } else {
        root.trim_end_matches('/')
    };
    let cmd = format!(
        "LC_ALL=C find {} -mindepth 1 -name .git -prune -o -printf '%y\\0%s\\0%T@\\0%m\\0%P\\0' 2>/dev/null",
        shell_quote(start)
    );
    let Ok(mut ch) = sess.channel_session() else {
        return Ok(None);
    };
    if ch.exec(&cmd).is_err() {
        let _ = ch.close();
        return Ok(None);
    }
    let mut raw = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        if cancelled(cancel) {
            let _ = ch.close();
            return Err(CANCELLED.into());
        }
        match ch.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&buf[..n]),
            Err(_) => {
                let _ = ch.close();
                return Ok(None);
            }
        }
    }
    let _ = ch.close();
    if ch.wait_close().is_err() {
        return Ok(None);
    }
    let status = ch.exit_status().unwrap_or(-1);
    if status != 0 && (status != 1 || raw.is_empty()) {
        return Ok(None);
    }
    Ok(parse_find_listing(&raw))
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
        if let Some(out) = list_sftp_fast(&self._sess, &self.root, cancel)? {
            return Ok(out);
        }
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
                .map_err(|e| crate::trf!("No se pudo crear {abs}: {e}", abs = abs, e = e))?;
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
