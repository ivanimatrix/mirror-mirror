use super::*;
// ───────────────────────────── FTP / FTPS ─────────────────────────────

/// Cliente FTP que puede hablar en claro o con TLS explícito (FTPS).
///
/// FTPS usa TLS explícito: se conecta al puerto habitual, se negocia `AUTH
/// TLS` y solo después se envía el usuario y la contraseña. La verificación
/// del certificado la hace `native-tls` con los certificados del sistema.
enum FtpClient {
    Plain(FtpStream),
    Secure(suppaftp::NativeTlsFtpStream),
}

impl FtpClient {
    fn list(&mut self, path: Option<&str>) -> suppaftp::FtpResult<Vec<String>> {
        match self {
            FtpClient::Plain(ftp) => ftp.list(path),
            FtpClient::Secure(ftp) => ftp.list(path),
        }
    }

    fn pwd(&mut self) -> suppaftp::FtpResult<String> {
        match self {
            FtpClient::Plain(ftp) => ftp.pwd(),
            FtpClient::Secure(ftp) => ftp.pwd(),
        }
    }

    fn mkdir(&mut self, path: &str) -> suppaftp::FtpResult<()> {
        match self {
            FtpClient::Plain(ftp) => ftp.mkdir(path),
            FtpClient::Secure(ftp) => ftp.mkdir(path),
        }
    }

    fn rename(&mut self, from: &str, to: &str) -> suppaftp::FtpResult<()> {
        match self {
            FtpClient::Plain(ftp) => ftp.rename(from, to),
            FtpClient::Secure(ftp) => ftp.rename(from, to),
        }
    }

    fn rm(&mut self, path: &str) -> suppaftp::FtpResult<()> {
        match self {
            FtpClient::Plain(ftp) => ftp.rm(path),
            FtpClient::Secure(ftp) => ftp.rm(path),
        }
    }

    fn rmdir(&mut self, path: &str) -> suppaftp::FtpResult<()> {
        match self {
            FtpClient::Plain(ftp) => ftp.rmdir(path),
            FtpClient::Secure(ftp) => ftp.rmdir(path),
        }
    }

    fn retr_as_buffer(&mut self, path: &str) -> suppaftp::FtpResult<std::io::Cursor<Vec<u8>>> {
        match self {
            FtpClient::Plain(ftp) => ftp.retr_as_buffer(path),
            FtpClient::Secure(ftp) => ftp.retr_as_buffer(path),
        }
    }

    fn put_file(
        &mut self,
        path: &str,
        reader: &mut std::io::Cursor<&[u8]>,
    ) -> suppaftp::FtpResult<u64> {
        match self {
            FtpClient::Plain(ftp) => ftp.put_file(path, reader),
            FtpClient::Secure(ftp) => ftp.put_file(path, reader),
        }
    }
}

pub(crate) struct FtpFs {
    ftp: FtpClient,
    root: String,
}

pub(crate) fn connect_ftp(c: &ConnInfo) -> Result<FtpFs, String> {
    let addr = resolve(&c.host, c.port)?;
    let mut ftp = if c.secure {
        // FTPS con certificado verificado: `TlsConnector::new` usa las raíces
        // del sistema y rechaza certificados inválidos o suplantados.
        let plain = suppaftp::NativeTlsFtpStream::connect_timeout(addr, Duration::from_secs(15))
            .map_err(|e| crate::trf!("No se pudo conectar a {}:{}: {e}", _0 = c.host, _1 = c.port, e = e))?;
        let connector = suppaftp::native_tls::TlsConnector::new()
            .map_err(|e| crate::trf!("No se pudo preparar TLS para FTPS: {e}", e = e))?;
        let secure = plain
            .into_secure(suppaftp::NativeTlsConnector::from(connector), &c.host)
            .map_err(|e| crate::trf!("No se pudo negociar FTPS con {}: {e}", _0 = c.host, e = e))?;
        FtpClient::Secure(secure)
    } else {
        let plain = FtpStream::connect_timeout(addr, Duration::from_secs(15))
            .map_err(|e| crate::trf!("No se pudo conectar a {}:{}: {e}", _0 = c.host, _1 = c.port, e = e))?;
        FtpClient::Plain(plain)
    };
    let (user, pass) = if c.user.is_empty() {
        ("anonymous", "anonymous@")
    } else {
        (c.user.as_str(), c.password.as_str())
    };
    // En FTPS la autenticación viaja ya cifrada.
    match &mut ftp {
        FtpClient::Plain(ftp) => ftp
            .login(user, pass)
            .map_err(|e| crate::trf!("Autenticación FTP fallida: {e}", e = e))?,
        FtpClient::Secure(ftp) => ftp
            .login(user, pass)
            .map_err(|e| crate::trf!("Autenticación FTPS fallida: {e}", e = e))?,
    }
    match &mut ftp {
        FtpClient::Plain(ftp) => ftp
            .transfer_type(FileType::Binary)
            .map_err(|e| crate::trf!("FTP (modo binario): {e}", e = e))?,
        FtpClient::Secure(ftp) => ftp
            .transfer_type(FileType::Binary)
            .map_err(|e| crate::trf!("FTPS (modo binario): {e}", e = e))?,
    }
    Ok(FtpFs {
        ftp,
        root: c.remote_path.trim().to_string(),
    })
}

fn list_ftp(
    ftp: &mut FtpClient,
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
    let lines = match ftp.list(Some(abs.as_str())) {
        Ok(l) => l,
        Err(e) if top => return Err(format!("{abs}: {e}")),
        Err(_) => return Ok(()),
    };
    for line in lines {
        let Ok(f) = FtpEntry::try_from(line.as_str()) else {
            continue;
        };
        let name = f.name().to_string();
        if name == "." || name == ".." || name == ".git" {
            continue;
        }
        let rel = dir.join(&name);
        let is_dir = f.is_directory();
        out.insert(
            rel.clone(),
            (
                is_dir,
                Meta {
                    size: f.size() as u64,
                    modified: Some(f.modified()),
                    mode: None,
                },
            ),
        );
        if is_dir {
            list_ftp(ftp, root, &rel, out, false, cancel)?;
        }
    }
    Ok(())
}

/// Borra recursivamente una carpeta remota FTP.
fn remove_dir_ftp(ftp: &mut FtpClient, abs: &str) -> Result<(), String> {
    let lines = ftp.list(Some(abs)).map_err(|e| format!("{abs}: {e}"))?;
    for line in lines {
        let Ok(f) = FtpEntry::try_from(line.as_str()) else {
            continue;
        };
        let name = f.name().to_string();
        if name == "." || name == ".." {
            continue;
        }
        let child = rjoin(abs, Path::new(&name));
        if f.is_directory() {
            remove_dir_ftp(ftp, &child)?;
        } else {
            ftp.rm(child.as_str())
                .map_err(|e| format!("{child}: {e}"))?;
        }
    }
    ftp.rmdir(abs).map_err(|e| format!("{abs}: {e}"))
}

impl Fs for FtpFs {
    fn mtime_tolerance(&self) -> u64 {
        120
    }

    fn list(&mut self, cancel: &AtomicBool) -> Result<Listing, String> {
        let mut out = Listing::new();
        list_ftp(
            &mut self.ftp,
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
        let lines = self
            .ftp
            .list(Some(abs.as_str()))
            .map_err(|e| format!("{abs}: {e}"))?;
        let mut out = Vec::new();
        for line in lines {
            let Ok(f) = FtpEntry::try_from(line.as_str()) else {
                continue;
            };
            let name = f.name().to_string();
            if name == "." || name == ".." || name == ".git" {
                continue;
            }
            out.push((name, f.is_directory()));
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
        let lines = self
            .ftp
            .list(Some(abs.as_str()))
            .map_err(|e| format!("{abs}: {e}"))?;
        let mut out = Vec::new();
        for line in lines {
            if cancelled(cancel) {
                return Err(CANCELLED.into());
            }
            let Ok(f) = FtpEntry::try_from(line.as_str()) else {
                continue;
            };
            let name = f.name().to_string();
            if name == "." || name == ".." || name == ".git" {
                continue;
            }
            out.push((
                rel.join(&name),
                f.is_directory(),
                Meta {
                    size: f.size() as u64,
                    modified: Some(f.modified()),
                    mode: None,
                },
            ));
        }
        sort_children(&mut out);
        Ok(out)
    }

    fn real_dir(&mut self, rel: &Path) -> Result<String, String> {
        // FTP no ofrece realpath portable: la carpeta de inicio es `PWD`; si la
        // raíz configurada es relativa, se une a esa carpeta de inicio.
        let root = self.root.trim();
        let abs = if root.is_empty() {
            self.ftp.pwd().map_err(|e| format!("PWD: {e}"))?
        } else if root.starts_with('/') {
            root.to_string()
        } else {
            let pwd = self.ftp.pwd().map_err(|e| format!("PWD: {e}"))?;
            rjoin(&pwd, Path::new(root))
        };
        let abs = if rel.as_os_str().is_empty() {
            abs
        } else {
            rjoin(&abs, rel)
        };
        Ok(normalize_remote(&abs))
    }

    fn read(&mut self, rel: &Path, max: u64) -> Result<Vec<u8>, String> {
        let abs = rjoin(&self.root, rel);
        let cur = self
            .ftp
            .retr_as_buffer(&abs)
            .map_err(|e| format!("{abs}: {e}"))?;
        let v = cur.into_inner();
        if v.len() as u64 > max {
            return Err(too_big(max));
        }
        Ok(v)
    }

    fn mkdir_all(&mut self, rel: &Path) -> Result<(), String> {
        let mut cur = PathBuf::new();
        for c in rel.components() {
            cur.push(c);
            let abs = rjoin(&self.root, &cur);
            // Si ya existe, el servidor responde con error: se ignora.
            // Un fallo real aparecerá al escribir el archivo.
            let _ = self.ftp.mkdir(abs.as_str());
        }
        Ok(())
    }

    fn write(&mut self, rel: &Path, data: &[u8], _mtime: Option<SystemTime>) -> Result<(), String> {
        let abs = rjoin(&self.root, rel);
        let mut cur = std::io::Cursor::new(data);
        self.ftp
            .put_file(abs.as_str(), &mut cur)
            .map(|_| ())
            .map_err(|e| format!("{abs}: {e}"))
    }

    fn remove_file(&mut self, rel: &Path) -> Result<(), String> {
        let abs = rjoin(&self.root, rel);
        self.ftp.rm(abs.as_str()).map_err(|e| format!("{abs}: {e}"))
    }

    fn remove_dir(&mut self, rel: &Path) -> Result<(), String> {
        let abs = rjoin(&self.root, rel);
        remove_dir_ftp(&mut self.ftp, &abs)
    }

    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String> {
        let a = rjoin(&self.root, from);
        let b = rjoin(&self.root, to);
        self.ftp
            .rename(a.as_str(), b.as_str())
            .map_err(|e| format!("{a} → {b}: {e}"))
    }
}
