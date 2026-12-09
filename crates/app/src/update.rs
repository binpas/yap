// SPDX-License-Identifier: GPL-3.0-only

use std::{
    collections::BTreeMap,
    env,
    sync::{Arc, atomic::AtomicU64},
    time::Duration,
};

use semver::Version;
use serde::Deserialize;
#[cfg(any(target_os = "windows", target_os = "linux"))]
use std::path::Path;
#[cfg(any(target_os = "windows", target_os = "linux"))]
use std::{fs, io, path::PathBuf};
use url::{Host, Url};

#[cfg(any(target_os = "windows", target_os = "linux"))]
use {
    sha2::{Digest, Sha256},
    std::sync::atomic::Ordering,
    tempfile::TempDir,
    tokio::io::AsyncWriteExt,
};

const LATEST: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/latest/download");
const PUBLIC_KEY: &str = include_str!("../../../packaging/update.pub");
const MANIFEST_LIMIT: usize = 64 * 1024;
const SIGNATURE_LIMIT: usize = 4 * 1024;
const ASSET_LIMIT: u64 = 1024 * 1024 * 1024;
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(any(target_os = "windows", target_os = "linux"))]
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: String,
    notes: String,
    files: BTreeMap<String, ManifestAsset>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestAsset {
    url: String,
    size: u64,
    sha256: String,
}

#[derive(Clone, Debug)]
pub(crate) struct Asset {
    pub size: u64,
    url: Url,
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    sha256: [u8; 32],
}

impl Asset {
    pub(crate) fn url(&self) -> &Url {
        &self.url
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Release {
    pub version: String,
    pub notes: Url,
    pub asset: Option<Asset>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Installer {
    #[cfg(target_os = "windows")]
    Windows,
    #[cfg(target_os = "linux")]
    AppImage(PathBuf),
    Manual(&'static str),
}

fn platform() -> Option<&'static str> {
    if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("windows-x64")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("linux-x86_64")
    } else if cfg!(target_os = "macos") {
        Some("macos-universal")
    } else {
        None
    }
}

fn loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    }
}

fn allowed_url(url: &Url, local_http: bool) -> bool {
    url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && (url.scheme() == "https" || (local_http && url.scheme() == "http" && loopback(url)))
}

fn parse_url(text: &str, local_http: bool) -> Result<Url, String> {
    Url::parse(text)
        .ok()
        .filter(|url| allowed_url(url, local_http))
        .ok_or_else(|| "Update URLs must use HTTPS (HTTP is allowed only on loopback)".into())
}

fn source() -> Result<Url, String> {
    let value = match env::var("YAP_UPDATE_URL") {
        Ok(value) if !value.is_empty() => value,
        Ok(_) | Err(env::VarError::NotPresent) => LATEST.to_owned(),
        Err(err) => return Err(format!("Invalid YAP_UPDATE_URL: {err}")),
    };
    let mut url = parse_url(&value, true)?;
    if url.query().is_some() || url.fragment().is_some() {
        return Err("The update feed must be a directory URL".into());
    }
    url.path_segments_mut()
        .map_err(|_| "The update feed must be a directory URL")?
        .pop_if_empty()
        .push("");
    Ok(url)
}

fn client(local_http: bool) -> Result<reqwest::Client, String> {
    use rustls_platform_verifier::BuilderVerifierExt as _;

    let mut tls = rustls::ClientConfig::builder()
        .with_platform_verifier()
        .map_err(|err| err.to_string())?
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    let mut builder = reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(20))
        .no_gzip()
        .user_agent(concat!("yap/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            let allow_http = local_http
                && attempt
                    .previous()
                    .last()
                    .is_some_and(|url| url.scheme() == "http");
            if attempt.previous().len() > 5 || !allowed_url(attempt.url(), allow_http) {
                return attempt.error("Unsafe update redirect or too many redirects");
            }
            attempt.follow()
        }));
    if local_http {
        builder = builder.no_proxy();
    }
    builder.build().map_err(|err| err.to_string())
}

async fn response(
    client: &reqwest::Client,
    url: Url,
    timeout: Duration,
) -> Result<reqwest::Response, String> {
    let response = client
        .get(url)
        .timeout(timeout)
        .send()
        .await
        .map_err(|err| err.to_string())?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(format!(
            "Update server returned HTTP {}",
            response.status().as_u16()
        ));
    }
    Ok(response)
}

async fn fetch(client: &reqwest::Client, url: Url, limit: usize) -> Result<Vec<u8>, String> {
    let mut response = response(client, url, CHECK_TIMEOUT).await?;
    if response
        .content_length()
        .is_some_and(|len| len > limit as u64)
    {
        return Err("Update metadata is too large".into());
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|err| err.to_string())? {
        if chunk.len() > limit - data.len() {
            return Err("Update metadata is too large".into());
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

pub(crate) async fn check(current: &str) -> Result<Option<Release>, String> {
    let feed = source()?;
    let local_http = feed.scheme() == "http";
    let client = client(local_http)?;
    let (manifest, signature) = tokio::try_join!(
        fetch(
            &client,
            feed.join("update.json").map_err(|err| err.to_string())?,
            MANIFEST_LIMIT
        ),
        fetch(
            &client,
            feed.join("update.json.minisig")
                .map_err(|err| err.to_string())?,
            SIGNATURE_LIMIT
        ),
    )?;
    let manifest = verify(&manifest, &signature, PUBLIC_KEY)?;
    newer(manifest, current, local_http)
}

fn verify(manifest: &[u8], signature: &[u8], key: &str) -> Result<Manifest, String> {
    use minisign_verify::{PublicKey, Signature};

    let key = PublicKey::decode(key).map_err(|err| format!("Unreadable update key: {err}"))?;
    let signature = std::str::from_utf8(signature).map_err(|_| "Unreadable update signature")?;
    let signature = Signature::decode(signature)
        .map_err(|err| format!("Unreadable update signature: {err}"))?;
    key.verify(manifest, &signature, false)
        .map_err(|_| "The update signature does not match")?;
    serde_json::from_slice(manifest).map_err(|err| format!("Invalid update manifest: {err}"))
}

fn newer(manifest: Manifest, current: &str, local_http: bool) -> Result<Option<Release>, String> {
    let current =
        Version::parse(current).map_err(|err| format!("Invalid installed version: {err}"))?;
    let version = Version::parse(&manifest.version)
        .map_err(|err| format!("Invalid release version: {err}"))?;
    let notes = parse_url(&manifest.notes, local_http)?;
    let mut asset = None;
    for (platform_id, file) in manifest.files {
        let url = parse_url(&file.url, local_http)?;
        if !(1..=ASSET_LIMIT).contains(&file.size) {
            return Err("Invalid update file size".into());
        }
        let _sha256 = parse_sha256(&file.sha256).ok_or("Invalid update SHA-256")?;
        if Some(platform_id.as_str()) == platform() {
            asset = Some(Asset {
                url,
                size: file.size,
                #[cfg(any(target_os = "windows", target_os = "linux"))]
                sha256: _sha256,
            });
        }
    }
    Ok(version.cmp_precedence(&current).is_gt().then_some(Release {
        version: manifest.version,
        notes,
        asset,
    }))
}

fn parse_sha256(text: &str) -> Option<[u8; 32]> {
    fn digit(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }
    let text: &[u8; 64] = text.as_bytes().try_into().ok()?;
    let mut hash = [0; 32];
    for (byte, pair) in hash.iter_mut().zip(text.chunks_exact(2)) {
        *byte = (digit(pair[0])? << 4) | digit(pair[1])?;
    }
    Some(hash)
}

pub(crate) fn installer() -> Installer {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    if windows_install().is_some() {
        return Installer::Windows;
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    if let Some(path) = appimage() {
        return Installer::AppImage(path);
    }
    Installer::Manual(if cfg!(target_os = "windows") {
        "Only copies installed with yap Setup can update themselves"
    } else if cfg!(target_os = "linux") {
        "Only the yap AppImage can update itself"
    } else {
        "Download and install this update manually"
    })
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn appimage() -> Option<PathBuf> {
    let appdir = fs::canonicalize(env::var_os("APPDIR")?).ok()?;
    let running = env::current_exe().ok()?.canonicalize().ok()?;
    let image = fs::canonicalize(env::var_os("APPIMAGE")?).ok()?;
    if !running.starts_with(appdir) || !image.is_file() || image == running {
        return None;
    }
    // AppImage type 2 identifies itself in the unused bytes of the ELF header.
    use std::io::Read as _;
    let mut header = [0; 11];
    fs::File::open(&image).ok()?.read_exact(&mut header).ok()?;
    (header[..4] == *b"\x7fELF" && header[8..] == *b"AI\x02").then_some(image)
}

#[cfg(target_os = "windows")]
fn windows_install() -> Option<(PathBuf, &'static str)> {
    use winreg::{RegKey, enums::*};

    const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{B6D3F1A2-5C47-4E8B-9A1D-3F2E7C9B0D45}_is1";
    let exe = env::current_exe().ok()?;
    let folder = exe.parent()?.canonicalize().ok()?;
    for (hive, scope) in [
        (HKEY_CURRENT_USER, "/CURRENTUSER"),
        (HKEY_LOCAL_MACHINE, "/ALLUSERS"),
    ] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let Ok(key) =
                RegKey::predef(hive).open_subkey_with_flags(UNINSTALL_KEY, KEY_READ | view)
            else {
                continue;
            };
            let Ok(location) = key.get_value::<String, _>("InstallLocation") else {
                continue;
            };
            let path: PathBuf = Path::new(&location).components().collect();
            if path.canonicalize().ok().as_ref() == Some(&folder) {
                return Some((path, scope));
            }
        }
    }
    None
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
struct Destination {
    folder: PathBuf,
    filename: &'static str,
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
struct Staging {
    dir: TempDir,
    path: PathBuf,
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
impl Destination {
    fn create(self) -> io::Result<(Staging, fs::File)> {
        let mut builder = tempfile::Builder::new();
        builder.prefix(".yap-update-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let dir = builder.tempdir_in(self.folder)?;
        let path = dir.path().join(self.filename);
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok((Staging { dir, path }, file))
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
async fn download(
    asset: Asset,
    destination: Destination,
    progress: &AtomicU64,
) -> Result<Staging, String> {
    progress.store(0, Ordering::Relaxed);
    if !(1..=ASSET_LIMIT).contains(&asset.size) {
        return Err("Invalid update file size".into());
    }
    let client = client(asset.url.scheme() == "http")?;
    let mut response = response(&client, asset.url, DOWNLOAD_TIMEOUT).await?;
    if response
        .content_length()
        .is_some_and(|size| size != asset.size)
    {
        return Err("The update download is the wrong size".into());
    }
    let (staging, file) = tokio::task::spawn_blocking(move || destination.create())
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| format!("Cannot stage the update: {err}"))?;
    let mut file = tokio::fs::File::from_std(file);
    let mut hash = Sha256::new();
    let mut received = 0;
    while let Some(chunk) = response.chunk().await.map_err(|err| err.to_string())? {
        received += chunk.len() as u64;
        if received > asset.size {
            return Err("The update download is the wrong size".into());
        }
        hash.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|err| err.to_string())?;
        progress.store(received, Ordering::Relaxed);
    }
    if received != asset.size {
        return Err("The update download is the wrong size".into());
    }
    if <[u8; 32]>::from(hash.finalize()) != asset.sha256 {
        return Err("The update download failed SHA-256 verification".into());
    }
    file.flush().await.map_err(|err| err.to_string())?;
    file.sync_all().await.map_err(|err| err.to_string())?;
    Ok(staging)
}

pub(crate) async fn install(
    installer: Installer,
    asset: Asset,
    progress: Arc<AtomicU64>,
) -> Result<(), String> {
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = (asset, progress);
        let Installer::Manual(reason) = installer;
        Err(reason.into())
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        if let Installer::Manual(reason) = installer {
            return Err(reason.into());
        }
        if self::installer() != installer {
            return Err("This copy of yap cannot install the update".into());
        }
        let destination = match &installer {
            #[cfg(target_os = "windows")]
            Installer::Windows => Destination {
                folder: env::temp_dir(),
                filename: "yap-setup.exe",
            },
            #[cfg(target_os = "linux")]
            Installer::AppImage(path) => Destination {
                folder: path
                    .parent()
                    .ok_or("Cannot locate the AppImage directory")?
                    .to_owned(),
                filename: "yap.AppImage",
            },
            Installer::Manual(reason) => return Err((*reason).into()),
        };
        let verified = download(asset, destination, &progress).await?;
        tokio::task::spawn_blocking(move || apply(installer, verified))
            .await
            .map_err(|err| err.to_string())?
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn apply(installer: Installer, verified: Staging) -> Result<(), String> {
    if self::installer() != installer {
        return Err("The yap installation changed during the download".into());
    }
    match installer {
        #[cfg(target_os = "windows")]
        Installer::Windows => {
            use std::{ffi::OsString, process::Command};

            let (folder, scope) = windows_install().ok_or("Cannot locate the yap installation")?;
            let mut dir = OsString::from("/DIR=");
            dir.push(folder);
            Command::new(&verified.path)
                .current_dir(verified.dir.path())
                .args([
                    "/SILENT",
                    "/SUPPRESSMSGBOXES",
                    "/NORESTART",
                    "/CLOSEAPPLICATIONS",
                    "/RELAUNCH=1",
                    scope,
                ])
                .arg(dir)
                .spawn()
                .map_err(|err| format!("Cannot start yap Setup: {err}"))?;
            // Inno's bootstrapper can reopen this file after this process exits.
            let _ = verified.dir.keep();
            Ok(())
        }
        #[cfg(target_os = "linux")]
        Installer::AppImage(target) => replace_appimage(&target, verified).map(|_| ()),
        Installer::Manual(reason) => Err(reason.into()),
    }
}

#[cfg(target_os = "linux")]
fn replace_appimage(target: &Path, verified: Staging) -> Result<std::process::Child, String> {
    use std::os::unix::fs::PermissionsExt;

    let failed = |err| format!("Cannot replace {}: {err}", target.display());
    let permissions = fs::metadata(target).map_err(failed)?.permissions();
    fs::set_permissions(
        &verified.path,
        fs::Permissions::from_mode(0o700 | (permissions.mode() & 0o055)),
    )
    .map_err(failed)?;
    let old = verified.dir.path().join("previous.AppImage");
    fs::hard_link(target, &old).map_err(failed)?;
    fs::rename(&verified.path, target).map_err(failed)?;
    match relaunch(target) {
        Ok(child) => Ok(child),
        Err(err) => {
            if let Err(rollback) = fs::rename(&old, target) {
                // Preserve the old file for manual recovery if the filesystem refused rollback.
                let _ = verified.dir.keep();
                return Err(format!(
                    "Cannot start the new yap: {err}. Cannot restore the previous AppImage: {rollback}. The previous file is at {}",
                    old.display()
                ));
            }
            Err(format!(
                "Cannot start the new yap: {err}. The previous AppImage was restored"
            ))
        }
    }
}

#[cfg(target_os = "linux")]
fn relaunch(target: &Path) -> io::Result<std::process::Child> {
    use std::{os::unix::process::CommandExt, process::Command};

    let mut command = Command::new(target);
    if let Some(appdir) = env::var_os("APPDIR")
        && env::current_dir().is_ok_and(|dir| dir.starts_with(appdir))
        && let Some(parent) = target.parent()
    {
        command.current_dir(parent);
    }
    for name in ["APPDIR", "APPIMAGE", "ARGV0", "OWD"] {
        command.env_remove(name);
    }
    // Mark descriptors rather than closing them here: Command::spawn needs its
    // error pipe to report a failed exec; inherited FUSE descriptors must not leak.
    // SAFETY: only async-signal-safe syscalls are run after fork.
    unsafe {
        command.pre_exec(|| {
            if libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) != 0
            {
                let mut limits = std::mem::zeroed();
                if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limits) != 0 {
                    return Err(io::Error::last_os_error());
                }
                for fd in 3..limits.rlim_cur.min(libc::c_int::MAX as libc::rlim_t) as libc::c_int {
                    if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) == -1 {
                        let err = io::Error::last_os_error();
                        if err.raw_os_error() != Some(libc::EBADF) {
                            return Err(err);
                        }
                    }
                }
            }
            Ok(())
        });
    }
    command.spawn()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Signed fixture from fwidi's updater tests, using its throwaway test key.
    const TEST_KEY: &str = "untrusted comment: minisign public key: FE845E7B3FA68E76\n\
        RWR2jqY/e16E/sac9UiRFanXHwcleBC0F/AQS8hoU+tcm+NaJHhhhLd7\n";
    const SIGNATURE: &[u8] = b"untrusted comment: signature from rsign secret key\n\
        RUR2jqY/e16E/h+HyJbTK6rmuED8FnTM/D7buUhA9IzbZfRs3mWA1PBA16lj8vu6/MIerQrumN0B1FsDQbrnxizIyxQdRB6KYAM=\n\
        trusted comment: vbash test manifest\n\
        7MOey7I4nTPelKf8snGynNSKm9wFcpK0tjcCL7NJc/Vo4NAC+j6FXjyQz4QE0C8vCdYumuWM2YdzBj0Sih1BAQ==\n";
    const SIGNED: &[u8] = br#"{
  "version": "9.9.9",
  "notes": "https://github.com/binpas/vbash/releases/tag/v9.9.9",
  "files": {
    "linux-x86_64": { "url": "https://github.com/binpas/vbash/releases/download/v9.9.9/vbash-9.9.9-x86_64.AppImage", "size": 3, "sha256": "f2ca1bb6c7e907d06dafe4687e579fce76b37e4e93b7605022da52e6ccc26fd2" }
  }
}
"#;

    #[test]
    fn rejects_tampering_malformed_signatures_and_wrong_keys() {
        assert_eq!(
            verify(SIGNED, SIGNATURE, TEST_KEY).unwrap().version,
            "9.9.9"
        );
        let mut changed = SIGNED.to_vec();
        let digit = changed.iter_mut().find(|byte| **byte == b'9').unwrap();
        *digit = b'8';
        assert!(verify(&changed, SIGNATURE, TEST_KEY).is_err());
        assert!(verify(SIGNED, b"bad signature", TEST_KEY).is_err());
        assert!(verify(SIGNED, SIGNATURE, PUBLIC_KEY).is_err());
    }

    #[test]
    fn offers_only_strictly_newer_semver_releases() {
        let manifest = |version: &str| {
            let mut manifest = verify(SIGNED, SIGNATURE, TEST_KEY).unwrap();
            manifest.version = version.into();
            manifest
        };
        assert!(newer(manifest("0.10.0"), "0.9.9", false).unwrap().is_some());
        assert!(
            newer(manifest("1.0.0"), "1.0.0-rc.1", false)
                .unwrap()
                .is_some()
        );
        for release in ["1.0.0-rc.1", "1.0.0", "1.0.0+other", "0.9.9"] {
            assert!(newer(manifest(release), "1.0.0", false).unwrap().is_none());
        }
        assert!(newer(manifest("1.2"), "1.0.0", false).is_err());
        assert!(newer(manifest("1.2.0"), "garbage", false).is_err());
    }

    #[test]
    fn rejects_unsafe_manifest_urls_and_invalid_asset_metadata() {
        assert!(parse_url("http://127.0.0.1:1234/feed", true).is_ok());
        assert!(parse_url("http://[::1]:1234/feed", true).is_ok());
        assert!(parse_url("http://127.0.0.1:1234/feed", false).is_err());
        assert!(parse_url("http://example.test/feed", true).is_err());
        assert!(parse_url("https://user@example.test/feed", true).is_err());
        for size in [0, ASSET_LIMIT + 1, 3] {
            let mut manifest = verify(SIGNED, SIGNATURE, TEST_KEY).unwrap();
            let asset = manifest.files.values_mut().next().unwrap();
            asset.size = size;
            if size == 3 {
                asset.sha256 = "bad".into();
            }
            assert!(newer(manifest, "1.0.0", false).is_err());
        }
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    async fn stream_asset(
        folder: &Path,
        body: &[u8],
        size: u64,
        sha256: [u8; 32],
        progress: &AtomicU64,
    ) -> Result<Staging, String> {
        use tokio::{io::AsyncReadExt as _, net::TcpListener};

        // Each test owns its listener; chunked transfer exercises streamed size checks.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/update", listener.local_addr().unwrap())).unwrap();
        let write = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
            }
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
            stream
                .write_all(format!("{:x}\r\n", body.len()).as_bytes())
                .await
                .unwrap();
            stream.write_all(body).await.unwrap();
            stream.write_all(b"\r\n0\r\n\r\n").await.unwrap();
        };
        let destination = Destination {
            folder: folder.to_owned(),
            filename: "test-update",
        };
        let asset = Asset { url, size, sha256 };
        let (result, ()) = tokio::join!(download(asset, destination, progress), write);
        result
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[test]
    fn wrong_length_or_digest_leaves_nothing_to_install() {
        crate::net::native::RUNTIME.block_on(async {
            let folder = tempfile::tempdir().unwrap();
            let progress = AtomicU64::new(0);
            let body = b"payload";
            let hash = Sha256::digest(body).into();
            for (size, hash, error) in [
                (6, hash, "wrong size"),
                (8, hash, "wrong size"),
                (7, [0; 32], "SHA-256"),
            ] {
                let result = stream_asset(folder.path(), body, size, hash, &progress).await;
                assert!(matches!(result, Err(message) if message.contains(error)));
                assert!(folder.path().read_dir().unwrap().next().is_none());
            }
        });
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn replaces_with_verified_file_and_restores_previous_file_if_exec_fails() {
        crate::net::native::RUNTIME.block_on(async {
            let folder = tempfile::tempdir().unwrap();
            let target = folder.path().join("yap.AppImage");
            let body = b"#!/bin/sh\nexit 23\n";
            let progress = AtomicU64::new(0);
            fs::write(&target, b"previous").unwrap();
            let staged = stream_asset(
                folder.path(),
                body,
                body.len() as u64,
                Sha256::digest(body).into(),
                &progress,
            )
            .await
            .unwrap();
            assert_eq!(progress.load(Ordering::Relaxed), body.len() as u64);
            let status = replace_appimage(&target, staged).unwrap().wait().unwrap();
            assert_eq!(status.code(), Some(23));
            assert_eq!(fs::read(&target).unwrap(), body);

            let broken = b"#!/nonexistent/interpreter\n";
            let staged = stream_asset(
                folder.path(),
                broken,
                broken.len() as u64,
                Sha256::digest(broken).into(),
                &progress,
            )
            .await
            .unwrap();
            assert!(
                replace_appimage(&target, staged)
                    .unwrap_err()
                    .contains("restored")
            );
            assert_eq!(fs::read(&target).unwrap(), body);
            assert_eq!(folder.path().read_dir().unwrap().count(), 1);
        });
    }
}
