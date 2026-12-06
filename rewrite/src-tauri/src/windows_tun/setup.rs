use std::{io, os::windows::io::AsRawHandle, path::Path, time::Duration};

use flclash_contracts::{
    model::{AppError, ErrorCode},
    wire::TunPackageStatus,
};
use flclash_platform_windows::{WindowsHelper, lock_verified_tun_installer};
use reqwest::{Client, StatusCode};
use semver::Version;
use serde::Deserialize;
use tokio::{io::AsyncWriteExt, sync::Mutex};
use url::Url;
use windows_sys::Win32::{
    System::{
        SystemInformation::{IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64},
        Threading::{GetCurrentProcess, INFINITE, IsWow64Process2, WaitForSingleObject},
    },
    UI::WindowsAndMessaging::SW_SHOWNORMAL,
};

use super::{ELEVATION, elevate};

const RELEASES: &str = "https://api.github.com/repos/Ive4/FlClashX/releases";
const DOWNLOADS: &str = "https://github.com/Ive4/FlClashX/releases/download/";
const MAX_INSTALLER_BYTES: u64 = 512 * 1024 * 1024;
static INSTALLER: Mutex<()> = Mutex::const_new(());

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
}

pub(crate) async fn status() -> Result<TunPackageStatus, AppError> {
    Ok(if WindowsHelper.has_installed_tun_package().await? {
        TunPackageStatus::Installed
    } else {
        TunPackageStatus::Missing
    })
}

pub(crate) async fn install(
    authorize: impl Fn() -> Result<(), AppError> + Send + 'static,
) -> Result<TunPackageStatus, AppError> {
    let installer = INSTALLER
        .try_lock()
        .map_err(|_| issue(ErrorCode::VersionConflict, "tunInstallerBusy", true))?;
    if status().await? == TunPackageStatus::Installed {
        return Ok(TunPackageStatus::Installed);
    }

    let architecture = native_architecture()?;
    let current = Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo package version");
    let client = Client::builder()
        .user_agent("FlClashX")
        .https_only(true)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(180))
        .build()
        .map_err(|_| download_error())?;
    let releases = client
        .get(RELEASES)
        .send()
        .await
        .map_err(|_| download_error())?;
    if releases.status() == StatusCode::NOT_FOUND {
        return Err(no_release());
    }
    let releases = releases.error_for_status().map_err(|_| download_error())?;
    let releases: Vec<Release> =
        serde_json::from_slice(&releases.bytes().await.map_err(|_| download_error())?)
            .map_err(|_| download_error())?;
    let (release, asset) =
        select_installer(&releases, architecture, &current).ok_or_else(no_release)?;
    let digest = asset
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .ok_or_else(|| issue(ErrorCode::SignatureInvalid, "tunInstaller", false))?
        .to_owned();

    let staging = tempfile::Builder::new()
        .prefix("flclashx-tun-setup-")
        .tempdir()
        .map_err(|_| disk_error())?;
    let path = staging.path().join(&asset.name);
    let mut url = Url::parse(DOWNLOADS).expect("fixed release download URL");
    url.path_segments_mut()
        .expect("hierarchical release download URL")
        .pop_if_empty()
        .push(&release.tag_name)
        .push(&asset.name);
    download(&client, url, asset.size, &path).await?;

    let consent = ELEVATION.lock().await;
    tokio::task::spawn_blocking(move || {
        let verified = lock_verified_tun_installer(&path, &digest)
            .map_err(|_| issue(ErrorCode::SignatureInvalid, "tunInstaller", false))?;
        authorize()?;
        let process = elevate(&path, "", SW_SHOWNORMAL).map_err(|error| {
            if error.kind() == io::ErrorKind::PermissionDenied {
                issue(ErrorCode::PermissionDenied, "tunInstaller", true)
            } else {
                issue(ErrorCode::NetworkUnavailable, "tunInstallerLaunch", true)
            }
        })?;
        drop(consent);
        drop(verified);
        std::thread::spawn(move || {
            unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) };
            drop(process);
            drop(staging);
            drop(installer);
        });
        Ok(TunPackageStatus::InstallerOpened)
    })
    .await
    .map_err(|_| issue(ErrorCode::NetworkUnavailable, "tunInstallerLaunch", true))?
}

fn select_installer<'a>(
    releases: &'a [Release],
    architecture: &str,
    current: &Version,
) -> Option<(&'a Release, &'a Asset)> {
    let suffix = format!("-windows-{architecture}-TUN-signed-setup.exe");
    releases
        .iter()
        .flat_map(|release| release.assets.iter().map(move |asset| (release, asset)))
        .filter_map(|(release, asset)| {
            let version = asset
                .name
                .strip_prefix("FlClashX-")?
                .strip_suffix(&suffix)?;
            let version = Version::parse(version).ok()?;
            (version >= *current && (1..=MAX_INSTALLER_BYTES).contains(&asset.size))
                .then_some((version, release, asset))
        })
        .max_by(|(left, ..), (right, ..)| left.cmp(right))
        .map(|(_, release, asset)| (release, asset))
}

async fn download(client: &Client, url: Url, size: u64, path: &Path) -> Result<(), AppError> {
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| download_error())?;
    let mut file = tokio::fs::File::create_new(path)
        .await
        .map_err(|_| disk_error())?;
    let mut received = 0;
    while let Some(chunk) = response.chunk().await.map_err(|_| download_error())? {
        received += chunk.len() as u64;
        if received > size {
            return Err(download_error());
        }
        file.write_all(&chunk).await.map_err(|_| disk_error())?;
    }
    if received != size {
        return Err(download_error());
    }
    file.flush().await.map_err(|_| disk_error())
}

fn native_architecture() -> Result<&'static str, AppError> {
    let mut process = 0;
    let mut native = 0;
    if unsafe { IsWow64Process2(GetCurrentProcess(), &mut process, &mut native) } == 0 {
        return Err(issue(
            ErrorCode::NetworkUnavailable,
            "tunInstallerArchitecture",
            true,
        ));
    }
    match native {
        IMAGE_FILE_MACHINE_AMD64 => Ok("x64"),
        IMAGE_FILE_MACHINE_ARM64 => Ok("arm64"),
        _ => Err(no_release()),
    }
}

fn issue(code: ErrorCode, field: &str, retryable: bool) -> AppError {
    AppError {
        field: Some(field.into()),
        retryable,
        ..AppError::new(code)
    }
}

fn no_release() -> AppError {
    issue(
        ErrorCode::UnsupportedConfig,
        "tunInstallerUnavailable",
        true,
    )
}

fn download_error() -> AppError {
    issue(ErrorCode::NetworkUnavailable, "tunInstallerDownload", true)
}

fn disk_error() -> AppError {
    issue(ErrorCode::PermissionDenied, "tunInstallerDisk", true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_the_latest_signed_tun_setup_for_each_native_architecture() {
        let release = Release {
            tag_name: "rewrite-preview".into(),
            assets: [
                "FlClashX-0.9.4-windows-amd64-setup.exe",
                "FlClashX-0.1.9-windows-x64-TUN-publisher-verified-setup.exe",
                "FlClashX-0.1.8-windows-x64-TUN-unsigned-qa-setup.exe",
                "FlClashX-0.1.10-windows-x64-TUN-signed-setup.exe",
                "FlClashX-0.1.2-windows-x64-TUN-signed-setup.exe",
                "FlClashX-0.1.1-windows-arm64-TUN-signed-setup.exe",
            ]
            .into_iter()
            .map(|name| Asset {
                name: name.into(),
                size: 1_024,
                digest: None,
            })
            .collect(),
        };
        let releases = [release];
        let current = Version::new(0, 1, 1);
        let (_, x64) = select_installer(&releases, "x64", &current).unwrap();
        let (_, arm64) = select_installer(&releases, "arm64", &current).unwrap();
        assert_eq!(x64.name, "FlClashX-0.1.10-windows-x64-TUN-signed-setup.exe");
        assert_eq!(
            arm64.name,
            "FlClashX-0.1.1-windows-arm64-TUN-signed-setup.exe"
        );
        assert!(select_installer(&releases, "arm64", &Version::new(0, 1, 2)).is_none());
    }
}
