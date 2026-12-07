# Publicar una versión (solo mantenedores)

Esta guía es para quien mantiene el repositorio y publica releases. No es necesaria para usar la aplicación.

## Compilar y publicar

El workflow de `.github/workflows/release.yml` compila para Linux, macOS (ARM e Intel) y Windows en cada subida a `main` y en cada Pull Request. Al subir una etiqueta que empiece por `v`, además publica un release con los binarios:

```bash
# Antes de etiquetar, actualiza `version` en Cargo.toml (y en
# package.metadata.bundle.version) a la misma versión del tag, sin la «v».
git tag v0.9.1
git push origin v0.9.1
```

La aplicación compara la versión compilada (`CARGO_PKG_VERSION`) con el último release de GitHub. Si el tag es más nuevo, los usuarios verán el aviso de actualización.

Notas del workflow:

- macOS se compila con `--features vendored` porque OpenSSL no viene instalado en el sistema.
- Windows se compila con `+crt-static` (`.cargo/config.toml`) para no depender del Visual C++ Redistributable.
- La firma de Windows solo se ejecuta fuera de los Pull Requests y se omite si no hay certificado configurado.

### Firma para Windows (SmartScreen)

Windows decide si muestra el aviso «Windows protegió tu PC» según la **firma Authenticode** del `.exe` y su reputación. Un `.sha256` sirve para comprobar que la descarga no se corrompió, pero **no identifica al fabricante**: para eso hay que firmar el ejecutable.

Si todavía no has configurado un certificado, los `.exe` del release se publican **sin firmar** y SmartScreen puede mostrar el aviso; es lo esperado y los usuarios pueden verificar el `.sha256`. Para firmar automáticamente, el workflow ya incluye el paso con `signtool` y **se salta sin fallar** si no hay certificado configurado. Para activarlo:

1. Consigue un certificado de **Code Signing** (no sirve uno de TLS/SSL). Los certificados nuevos suelen tener la clave privada en hardware/HSM; si tu proveedor no te da un `.pfx`, usa una de las alternativas de más abajo.
2. Convierte el `.pfx` a base64 y guárdalo como secretos del repositorio (**Settings → Secrets and variables → Actions**):
   - `WINDOWS_PFX_BASE64`: el `.pfx` en base64.
   - `WINDOWS_PFX_PASSWORD`: la contraseña del `.pfx`.

   En Linux/macOS:
   ```bash
   base64 -w0 certificado.pfx > certificado.pfx.b64
   ```
   En Windows (PowerShell):
   ```powershell
   [Convert]::ToBase64String([IO.File]::ReadAllBytes("certificado.pfx")) | Set-Clipboard
   ```
3. Vuelve a lanzar el workflow. El `.exe` se firma y se verifica antes de empaquetarlo.

Alternativas recomendadas si no tienes certificado propio:

- **SignPath Foundation** (gratis para proyectos open source): solicita el alta en <https://signpath.org/apply>. Tras la aprobación, instala su GitHub App, crea un proyecto/política de firma y añade el secreto `SIGNPATH_API_TOKEN` y la variable `SIGNPATH_ORGANIZATION_ID`. Después se sube el `.exe` sin firmar como artefacto y se firma con `signpath/github-action-submit-signing-request`; los slugs los muestra SignPath al crear el proyecto. Es la opción más sencilla para un repositorio público y evita gestionar la clave privada.

  Esquema del paso (sustituye al paso PFX):
  ```yaml
  - name: Subir el .exe sin firmar
    id: upload-unsigned
    uses: actions/upload-artifact@v4
    with:
      name: windows-unsigned
      path: target/x86_64-pc-windows-msvc/release/mirror-mirror.exe

  - name: Firmar con SignPath
    uses: signpath/github-action-submit-signing-request@v3
    with:
      api-token: ${{ secrets.SIGNPATH_API_TOKEN }}
      organization-id: ${{ vars.SIGNPATH_ORGANIZATION_ID }}
      project-slug: mirror-mirror
      signing-policy-slug: release-signing
      github-artifact-id: ${{ steps.upload-unsigned.outputs.artifact-id }}
      output-artifact-directory: signed
  ```
  Luego se empaqueta `signed/mirror-mirror.exe` en el `.zip`.
- **Azure Trusted Signing**: servicio de Microsoft con HSM gestionado, integrable con GitHub Actions mediante `azure/trusted-signing-action`. Requiere cuenta de Azure y validación de la organización.
- **Certificado EV/OV con HSM en la nube**: DigiCert KeyLocker, SSL.com eSigner, etc. Se integra en CI con sus herramientas; no necesitas exportar la clave.

Notas importantes:

- La firma evita el «editor desconocido», pero **SmartScreen puede seguir avisando al principio** hasta que el certificado gane reputación con las descargas. Ningún certificado garantiza desaparecer del aviso desde el primer día.
- Firma siempre el `.exe` **antes** de crear el `.zip` (el workflow ya lo hace así).
- El `.exe` de Windows también se compila con `+crt-static` (`.cargo/config.toml`), así que no depende de `VCRUNTIME140.dll` ni del instalador de Visual C++ Redistributable.
- Para comprobar la firma de una descarga en Windows:
  ```powershell
  Get-AuthenticodeSignature .\mirror-mirror.exe | Format-List Status, SignerCertificate
  ```
