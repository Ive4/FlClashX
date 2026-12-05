use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{self, Read},
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, Weak},
    time::{Duration, Instant},
};

use flclash_config_data::{
    Download, DownloadRequest, DownloadSettings, GrantedFile, ImportIdentity, ProfileIo,
    SUBSCRIPTION_USERINFO_HEADER, SourceAccessError, SubscriptionRoute,
};
use flclash_config_data::{
    LegacyAgeMigration, LegacyArchive, ProfileCodec,
    profile_script::MAX_SCRIPT_BYTES,
    rule_provider_file::{MAX_RULE_PROVIDER_FILE_BYTES, MAX_RULE_PROVIDER_INPUT_BYTES},
};
use flclash_contracts::config::RuleProviderFileTarget;
use flclash_contracts::model::{AppError, CredentialRef, ErrorCode, FileGrant, ProfileId};
use flclash_desktop_host::AttachmentCredential;
use reqwest::header::{AUTHORIZATION, CONTENT_DISPOSITION, LOCATION};
use same_file::Handle;
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::subscription_proxy::SubscriptionProxy;

pub trait ProfileDialogs: Send + Sync {
    fn select_profile_file(&self) -> Option<PathBuf>;
    fn select_application(&self) -> Option<PathBuf> {
        None
    }
    #[cfg(windows)]
    fn select_qr_image(&self) -> Option<PathBuf> {
        None
    }
    fn select_script_file(&self, _save: bool) -> Option<PathBuf> {
        self.select_profile_file()
    }
    fn select_rule_provider_file(&self) -> Option<PathBuf> {
        self.select_profile_file()
    }
    fn select_identity(&self, index: usize) -> Result<ImportIdentity, SourceAccessError>;
    fn select_rule_provider_identity(&self) -> Result<Zeroizing<String>, SourceAccessError> {
        match self.select_identity(0)? {
            ImportIdentity::New(identity) => Ok(identity),
            ImportIdentity::Existing(_) => Err(SourceAccessError::PermissionDenied),
        }
    }
    fn select_log_export(&self) -> Option<PathBuf> {
        None
    }
    fn select_backup_export(&self) -> Option<PathBuf> {
        None
    }
    fn select_profile_export(&self, _name: &str, _extension: &str) -> Option<PathBuf> {
        None
    }
    #[cfg(windows)]
    fn copy_subscription_link(&self, _link: &str) -> Result<(), AppError> {
        Err(AppError::new(ErrorCode::UnsupportedConfig))
    }
}

pub struct SystemProfileDialogs;

impl ProfileDialogs for SystemProfileDialogs {
    fn select_profile_file(&self) -> Option<PathBuf> {
        rfd::FileDialog::new()
            .set_title("选择配置文件或旧版数据库和备份")
            .pick_file()
    }

    fn select_application(&self) -> Option<PathBuf> {
        let dialog = rfd::FileDialog::new().set_title("选择应用程序");
        #[cfg(windows)]
        let dialog = dialog.add_filter("应用程序", &["exe"]);
        dialog.pick_file()
    }

    #[cfg(windows)]
    fn select_qr_image(&self) -> Option<PathBuf> {
        rfd::FileDialog::new()
            .set_title("选择二维码图片")
            .add_filter("图片", &["png", "jpg", "jpeg", "bmp", "webp"])
            .pick_file()
    }

    fn select_script_file(&self, save: bool) -> Option<PathBuf> {
        rfd::FileDialog::new()
            .set_title(if save {
                "选择要保存到此订阅的 JavaScript 脚本"
            } else {
                "选择 JavaScript 脚本"
            })
            .add_filter("JavaScript", &["js"])
            .pick_file()
    }

    fn select_rule_provider_file(&self) -> Option<PathBuf> {
        rfd::FileDialog::new()
            .set_title("授权订阅读取一个本地 CIDR 规则文件")
            .add_filter("CIDR 文本或 age 加密规则", &["txt", "list", "age", "armor"])
            .pick_file()
    }

    fn select_log_export(&self) -> Option<PathBuf> {
        rfd::FileDialog::new()
            .set_title("导出诊断日志")
            .set_file_name("FlClashX-diagnostics.jsonl")
            .add_filter("JSON Lines", &["jsonl"])
            .save_file()
    }

    fn select_backup_export(&self) -> Option<PathBuf> {
        rfd::FileDialog::new()
            .set_title("导出本地备份")
            .set_file_name("FlClashX-backup.zip")
            .add_filter("ZIP", &["zip"])
            .save_file()
    }

    fn select_profile_export(&self, name: &str, extension: &str) -> Option<PathBuf> {
        rfd::FileDialog::new()
            .set_title("导出配置")
            .set_file_name(name)
            .add_filter(match extension { "age" => "age 加密配置", "txt" => "节点列表", _ => "YAML 配置" }, &[extension])
            .save_file()
    }

    #[cfg(windows)]
    fn copy_subscription_link(&self, link: &str) -> Result<(), AppError> {
        crate::windows_clipboard::copy(link)
    }

    fn select_identity(&self, index: usize) -> Result<ImportIdentity, SourceAccessError> {
        pick_age_identity(format!("Select age identity for item {}", index + 1))
            .map(ImportIdentity::New)
    }

    fn select_rule_provider_identity(&self) -> Result<Zeroizing<String>, SourceAccessError> {
        pick_age_identity("选择 CIDR 规则文件的 age 身份")
    }
}

pub(crate) const MAX_AGE_IDENTITY_BYTES: usize = 64 * 1024;

fn pick_age_identity(title: impl Into<String>) -> Result<Zeroizing<String>, SourceAccessError> {
    let path = rfd::FileDialog::new()
        .set_title(title)
        .pick_file()
        .ok_or(SourceAccessError::PermissionDenied)?;
    let file = File::open(path).map_err(|_| SourceAccessError::PermissionDenied)?;
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return Err(SourceAccessError::Invalid);
    }
    let mut secret = Zeroizing::new(String::new());
    file.take(MAX_AGE_IDENTITY_BYTES as u64 + 1)
        .read_to_string(&mut secret)
        .map_err(|_| SourceAccessError::Invalid)?;
    if secret.len() > MAX_AGE_IDENTITY_BYTES {
        return Err(SourceAccessError::Invalid);
    }
    Ok(secret)
}

#[derive(Default)]
pub(crate) struct NativeProfileIo {
    settings: OnceLock<Weak<flclash_config_data::ProfileStore>>,
    subscription_proxy: OnceLock<Weak<SubscriptionProxy>>,
    grants: Mutex<VecDeque<Grant>>,
}

struct Grant {
    token: FileGrant,
    file: Arc<File>,
    name: String,
    issued: Instant,
    legacy: Option<Arc<LegacyFile>>,
    purpose: GrantPurpose,
}

#[derive(Eq, PartialEq)]
enum GrantPurpose {
    Profile,
    Script {
        viewer: Option<AttachmentCredential>,
        save_for: Option<ProfileId>,
    },
    RuleProvider {
        viewer: AttachmentCredential,
        target: RuleProviderFileTarget,
    },
}

struct LegacyFile {
    root: PathBuf,
    directory: Handle,
    database: Handle,
}

fn grant_error() -> AppError {
    AppError {
        field: Some("fileGrant".into()),
        ..AppError::new(ErrorCode::ValidationFailed)
    }
}

impl LegacyFile {
    fn capture(path: &std::path::Path, file: &File) -> Option<Self> {
        let root = path.parent()?.canonicalize().ok()?;
        let database = Handle::from_file(file.try_clone().ok()?).ok()?;
        let directory = Handle::from_path(&root).ok()?;
        let binding = Self {
            root,
            directory,
            database,
        };
        binding.verify().ok()?;
        Some(binding)
    }

    fn verify(&self) -> Result<(), AppError> {
        let path = self.root.join("database.sqlite");
        if fs::canonicalize(&path).ok().as_ref() != Some(&path)
            || Handle::from_path(&self.root).ok().as_ref() != Some(&self.directory)
            || Handle::from_path(&path).ok().as_ref() != Some(&self.database)
        {
            return Err(grant_error());
        }
        Ok(())
    }
}

impl NativeProfileIo {
    pub fn attach_settings(&self, store: &Arc<flclash_config_data::ProfileStore>) {
        self.settings
            .set(Arc::downgrade(store))
            .expect("profile store attached once");
    }

    pub(crate) fn attach_subscription_proxy(&self, proxy: &Arc<SubscriptionProxy>) {
        assert!(self.subscription_proxy.set(Arc::downgrade(proxy)).is_ok());
    }

    pub fn grant(&self, path: PathBuf) -> Result<FileGrant, SourceAccessError> {
        self.grant_file(path, GrantPurpose::Profile)
    }

    pub(crate) fn grant_rule_provider(
        &self,
        path: PathBuf,
        viewer: AttachmentCredential,
        target: RuleProviderFileTarget,
    ) -> Result<FileGrant, AppError> {
        self.grant_file(path, GrantPurpose::RuleProvider { viewer, target })
            .map_err(|_| grant_error())
    }

    pub(crate) fn rule_provider_file(
        &self,
        token: &FileGrant,
        viewer: AttachmentCredential,
        target: &RuleProviderFileTarget,
    ) -> Result<Arc<File>, AppError> {
        let mut grants = self.grants.lock().unwrap();
        grants.retain(|grant| grant.issued.elapsed() < Duration::from_secs(600));
        let purpose = GrantPurpose::RuleProvider {
            viewer,
            target: target.clone(),
        };
        let grant = grants
            .iter()
            .find(|grant| &grant.token == token && grant.purpose == purpose)
            .ok_or_else(grant_error)?;
        Ok(grant.file.clone())
    }

    pub(crate) fn read_rule_provider_file(file: Arc<File>) -> Result<Zeroizing<Vec<u8>>, AppError> {
        let mut bytes = Zeroizing::new(Vec::new());
        FileReader { file, offset: 0 }
            .take(MAX_RULE_PROVIDER_INPUT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| grant_error())?;
        let limit = if flclash_profile_codec::is_age_payload(&bytes) {
            MAX_RULE_PROVIDER_INPUT_BYTES
        } else {
            MAX_RULE_PROVIDER_FILE_BYTES
        };
        if bytes.len() > limit {
            return Err(grant_error());
        }
        Ok(bytes)
    }

    pub(crate) fn release_file_grant(&self, token: &FileGrant) {
        self.grants.lock().unwrap().retain(|grant| &grant.token != token);
    }

    pub(crate) fn grant_script(
        &self,
        path: PathBuf,
        viewer: Option<AttachmentCredential>,
        save_for: Option<ProfileId>,
    ) -> Result<FileGrant, AppError> {
        if !path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("js"))
        {
            return Err(script_file_error());
        }
        self.grant_file(path, GrantPurpose::Script { viewer, save_for })
            .map_err(|error| match error {
                SourceAccessError::PermissionDenied => AppError {
                    code: ErrorCode::PermissionDenied,
                    ..script_file_error()
                },
                _ => script_file_error(),
            })
    }

    fn grant_file(
        &self,
        path: PathBuf,
        purpose: GrantPurpose,
    ) -> Result<FileGrant, SourceAccessError> {
        let file = File::open(&path).map_err(|_| SourceAccessError::PermissionDenied)?;
        if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
            return Err(SourceAccessError::Invalid);
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Profile");
        let legacy = (purpose == GrantPurpose::Profile && name == "database.sqlite")
            .then(|| LegacyFile::capture(&path, &file))
            .flatten()
            .map(Arc::new);
        let token = FileGrant(Uuid::new_v4());
        let mut grants = self.grants.lock().unwrap();
        if grants.len() >= 64 {
            grants.pop_front();
        }
        grants.push_back(Grant {
            token: token.clone(),
            legacy,
            file: Arc::new(file),
            name: name.into(),
            issued: Instant::now(),
            purpose,
        });
        Ok(token)
    }

    pub(crate) fn take_script(
        &self,
        token: &FileGrant,
        viewer: Option<AttachmentCredential>,
        save_for: Option<&ProfileId>,
    ) -> Result<String, AppError> {
        let file = {
            let mut grants = self.grants.lock().unwrap();
            grants.retain(|grant| grant.issued.elapsed() < Duration::from_secs(600));
            let purpose = GrantPurpose::Script {
                viewer,
                save_for: save_for.cloned(),
            };
            let index = grants
                .iter()
                .position(|grant| &grant.token == token && grant.purpose == purpose)
                .ok_or_else(script_file_error)?;
            grants.remove(index).expect("existing script grant").file
        };
        let mut script = String::new();
        FileReader { file, offset: 0 }
            .take(MAX_SCRIPT_BYTES as u64 + 1)
            .read_to_string(&mut script)
            .map_err(|_| script_file_error())?;
        if script.len() > MAX_SCRIPT_BYTES {
            return Err(script_file_error());
        }
        Ok(script)
    }

    pub(crate) fn stage_legacy(
        &self,
        token: &FileGrant,
        codec: ProfileCodec,
        include_profiles: bool,
    ) -> Result<LegacyAgeMigration, AppError> {
        let (file, binding) = {
            let mut grants = self.grants.lock().unwrap();
            grants.retain(|grant| grant.issued.elapsed() < Duration::from_secs(600));
            let grant = grants
                .iter()
                .find(|grant| &grant.token == token && grant.purpose == GrantPurpose::Profile)
                .ok_or_else(grant_error)?;
            if grant.name == "database.sqlite" && grant.legacy.is_none() {
                return Err(grant_error());
            }
            (grant.file.clone(), grant.legacy.clone())
        };
        let Some(binding) = binding else {
            let before = file.metadata().map_err(|_| grant_error())?;
            let archive = LegacyArchive::read_selected(
                FileReader {
                    file: file.clone(),
                    offset: 0,
                },
                include_profiles,
            )?;
            let after = file.metadata().map_err(|_| grant_error())?;
            if before.len() != after.len() || before.modified().ok() != after.modified().ok() {
                return Err(grant_error());
            }
            return if include_profiles {
                LegacyAgeMigration::stage_archive(&archive, codec)
            } else {
                LegacyAgeMigration::stage_archive_settings(&archive)
            };
        };
        if !include_profiles {
            return Err(AppError {
                field: Some("legacySettingsArchive".into()),
                ..AppError::new(ErrorCode::UnsupportedConfig)
            });
        }
        binding.verify()?;
        let snapshot = LegacyAgeMigration::stage_selected(
            &binding.root,
            file.try_clone().map_err(|_| grant_error())?,
            codec,
        )?;
        binding.verify()?;
        Ok(snapshot)
    }
}

fn script_file_error() -> AppError {
    AppError {
        field: Some("scriptFile".into()),
        ..AppError::new(ErrorCode::ValidationFailed)
    }
}

struct FileReader {
    file: Arc<File>,
    offset: u64,
}

impl Read for FileReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        #[cfg(windows)]
        let count = std::os::windows::fs::FileExt::seek_read(&*self.file, buf, self.offset)?;
        #[cfg(unix)]
        let count = std::os::unix::fs::FileExt::read_at(&*self.file, buf, self.offset)?;
        self.offset += count as u64;
        Ok(count)
    }
}

fn entry(reference: &CredentialRef) -> Result<keyring::Entry, SourceAccessError> {
    keyring::Entry::new("FlClashX.Profile", &reference.0.to_string())
        .map_err(|_| SourceAccessError::PermissionDenied)
}

#[cfg(windows)]
fn confirm_new_credential(
    expected: &str,
    mut read: impl FnMut() -> keyring::Result<String>,
    rollback: impl FnOnce(),
) -> Result<(), SourceAccessError> {
    let mut retry_delays = [5, 10, 20, 40].into_iter();
    loop {
        match read().map(Zeroizing::new) {
            Ok(value) if value.as_str() == expected => return Ok(()),
            Err(keyring::Error::NoEntry) => {
                let Some(delay) = retry_delays.next() else {
                    break;
                };
                std::thread::sleep(Duration::from_millis(delay));
            }
            Err(keyring::Error::BadEncoding(bytes)) => {
                drop(Zeroizing::new(bytes));
                break;
            }
            _ => break,
        }
    }
    rollback();
    Err(SourceAccessError::PermissionDenied)
}

impl ProfileIo for NativeProfileIo {
    fn download_settings(&self, _: &Url) -> Result<DownloadSettings, SourceAccessError> {
        match self.settings.get() {
            Some(store) => store
                .upgrade()
                .ok_or(SourceAccessError::Unavailable)?
                .subscription_download_settings()
                .map_err(|_| SourceAccessError::Unavailable),
            None => Ok(DownloadSettings::direct(
                flclash_contracts::config::SubscriptionUserAgent::Default
                    .header_value()
                    .into(),
            )),
        }
    }

    fn download(&self, request: DownloadRequest<'_>) -> Result<Download, SourceAccessError> {
        if request.settings.route != SubscriptionRoute::Direct
            || !request.url.username().is_empty()
            || request.url.password().is_some()
        {
            return Err(SourceAccessError::Invalid);
        }
        let proxy = self
            .subscription_proxy
            .get()
            .map(|proxy| proxy.upgrade().ok_or(SourceAccessError::Unavailable))
            .transpose()?;
        tauri::async_runtime::block_on(async {
            tokio::time::timeout(
                request.timeout,
                download_subscription(request, proxy.as_deref()),
            )
            .await
            .map_err(|_| SourceAccessError::Unavailable)?
        })
    }

    fn open_grant(&self, token: &FileGrant) -> Result<GrantedFile, SourceAccessError> {
        let mut grants = self.grants.lock().unwrap();
        grants.retain(|grant| grant.issued.elapsed() < Duration::from_secs(600));
        let grant = grants
            .iter()
            .find(|grant| &grant.token == token && grant.purpose == GrantPurpose::Profile)
            .ok_or(SourceAccessError::Expired)?;
        Ok(GrantedFile {
            display_name: grant.name.clone(),
            body: Box::new(FileReader {
                file: grant.file.clone(),
                offset: 0,
            }),
        })
    }

    fn age_identity(
        &self,
        reference: &CredentialRef,
    ) -> Result<Zeroizing<String>, SourceAccessError> {
        self.resolve_credential(reference)
    }

    fn store_credential(&self, value: &str) -> Result<CredentialRef, SourceAccessError> {
        let reference = CredentialRef(Uuid::new_v4());
        self.store_credential_at(&reference, value)?;
        Ok(reference)
    }

    fn store_credential_at(
        &self,
        reference: &CredentialRef,
        value: &str,
    ) -> Result<(), SourceAccessError> {
        #[cfg(windows)]
        let _vault =
            crate::lock_windows_profile_vault().map_err(|_| SourceAccessError::PermissionDenied)?;
        let entry = entry(reference)?;
        entry
            .set_password(value)
            .map_err(|_| SourceAccessError::PermissionDenied)?;
        #[cfg(windows)]
        confirm_new_credential(
            value,
            || entry.get_password(),
            || {
                let _ = entry.delete_credential();
            },
        )?;
        Ok(())
    }

    fn resolve_credential(
        &self,
        reference: &CredentialRef,
    ) -> Result<Zeroizing<String>, SourceAccessError> {
        #[cfg(windows)]
        let _vault =
            crate::lock_windows_profile_vault().map_err(|_| SourceAccessError::PermissionDenied)?;
        entry(reference)?
            .get_password()
            .map(Zeroizing::new)
            .map_err(|_| SourceAccessError::PermissionDenied)
    }

    fn remove_credential(&self, reference: &CredentialRef) -> Result<(), SourceAccessError> {
        #[cfg(windows)]
        let _vault =
            crate::lock_windows_profile_vault().map_err(|_| SourceAccessError::PermissionDenied)?;
        match entry(reference)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(SourceAccessError::PermissionDenied),
        }
    }
}

async fn download_subscription(
    request: DownloadRequest<'_>,
    proxy: Option<&SubscriptionProxy>,
) -> Result<Download, SourceAccessError> {
    let mut url = request.url.clone();
    let mut authorization = request.authorization;
    for _ in 0..=10 {
        let relay = match proxy {
            Some(proxy) => proxy.relay(&url).await?,
            None => None,
        };
        let mut client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .danger_accept_invalid_certs(!request.settings.check_certificate)
            .user_agent(&request.settings.user_agent);
        if let Some(relay) = &relay {
            client = client.proxy(relay.proxy());
        }
        let client = client.build().map_err(|_| SourceAccessError::Unavailable)?;
        let mut get = client.get(url.clone());
        if let Some(value) = authorization {
            get = get.header(AUTHORIZATION, value);
        }
        let mut response = get
            .send()
            .await
            .map_err(|_| SourceAccessError::Unavailable)?;
        if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or(SourceAccessError::Invalid)?;
            let next = url.join(location).map_err(|_| SourceAccessError::Invalid)?;
            if !matches!(next.scheme(), "http" | "https")
                || !next.username().is_empty()
                || next.password().is_some()
                || (url.scheme() == "https" && next.scheme() != "https")
            {
                return Err(SourceAccessError::Invalid);
            }
            if url.origin() != next.origin() {
                authorization = None;
            }
            url = next;
            continue;
        }
        if !response.status().is_success() {
            return Err(SourceAccessError::Unavailable);
        }
        if response
            .content_length()
            .is_some_and(|len| len > request.max_bytes as u64)
        {
            return Err(SourceAccessError::Invalid);
        }
        let header = |name| {
            response
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let disposition = header(CONTENT_DISPOSITION.as_str());
        let profile_title = response
            .headers()
            .get("profile-title")
            .and_then(|value| std::str::from_utf8(value.as_bytes()).ok())
            .map(str::to_owned);
        let subscription_userinfo = header(SUBSCRIPTION_USERINFO_HEADER);
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| SourceAccessError::Unavailable)?
        {
            if chunk.len() > request.max_bytes - bytes.len() {
                return Err(SourceAccessError::Invalid);
            }
            bytes.extend_from_slice(&chunk);
        }
        return Ok(Download {
            body: Box::new(io::Cursor::new(bytes)),
            disposition,
            profile_title,
            subscription_userinfo,
        });
    }
    Err(SourceAccessError::Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_grants_are_single_use_and_owned_by_the_selecting_attachment() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("selected.js");
        fs::write(&path, "function main(profile) { return profile; }").unwrap();
        let io = NativeProfileIo::default();
        let owner = Uuid::new_v4().to_string().parse().unwrap();
        let other = Uuid::new_v4().to_string().parse().unwrap();
        let script = io.grant_script(path.clone(), Some(owner), None).unwrap();
        assert!(io.open_grant(&script).is_err());
        assert_eq!(
            io.take_script(&script, Some(other), None)
                .unwrap_err()
                .field
                .as_deref(),
            Some("scriptFile")
        );
        assert!(
            io.take_script(&script, Some(owner), None)
                .unwrap()
                .starts_with("function main")
        );
        assert!(io.take_script(&script, Some(owner), None).is_err());
        let generic = io.grant(path).unwrap();
        assert!(io.take_script(&generic, Some(owner), None).is_err());
        assert!(io.open_grant(&generic).is_ok());
    }
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    #[cfg(windows)]
    #[test]
    fn new_credential_confirmation_retries_until_the_exact_value_is_visible() {
        let mut reads = 0;
        let mut rolled_back = false;
        let verified = confirm_new_credential(
            "fixture-value",
            || {
                reads += 1;
                if reads < 3 {
                    Err(keyring::Error::NoEntry)
                } else {
                    Ok("fixture-value".into())
                }
            },
            || rolled_back = true,
        );
        assert_eq!(verified, Ok(()));
        assert_eq!(reads, 3);
        assert!(!rolled_back);
    }

    #[cfg(windows)]
    #[test]
    fn new_credential_confirmation_stops_after_five_misses_and_rolls_back() {
        let mut reads = 0;
        let mut rolled_back = false;
        let verified = confirm_new_credential(
            "fixture-value",
            || {
                reads += 1;
                Err(keyring::Error::NoEntry)
            },
            || rolled_back = true,
        );
        assert_eq!(verified, Err(SourceAccessError::PermissionDenied));
        assert_eq!(reads, 5);
        assert!(rolled_back);
    }

    #[cfg(windows)]
    #[test]
    fn new_credential_confirmation_rolls_back_a_mismatch_or_invalid_encoding() {
        for result in [
            Ok("another-value".into()),
            Err(keyring::Error::BadEncoding(vec![0xff])),
        ] {
            let mut result = Some(result);
            let mut rolled_back = false;
            let verified = confirm_new_credential(
                "fixture-value",
                || result.take().expect("only missing entries are retried"),
                || rolled_back = true,
            );
            assert_eq!(verified, Err(SourceAccessError::PermissionDenied));
            assert!(rolled_back);
        }
    }

    fn server(
        serve: impl FnOnce(std::net::TcpStream, Vec<String>) + Send + 'static,
    ) -> (Url, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let worker = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let headers = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect();
            serve(stream, headers);
        });
        (
            Url::parse(&format!("http://{address}/source")).unwrap(),
            worker,
        )
    }

    fn fetch(
        url: &Url,
        settings: &DownloadSettings,
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<Download, SourceAccessError> {
        NativeProfileIo::default().download(DownloadRequest {
            url,
            authorization: Some("Basic dGVzdA=="),
            settings,
            timeout,
            max_bytes,
        })
    }

    #[test]
    fn cross_origin_redirect_removes_authorization_and_preserves_response_metadata() {
        let (destination, second) = server(|mut stream, headers| {
            assert!(
                !headers
                    .iter()
                    .any(|line| line.to_ascii_lowercase().starts_with("authorization:"))
            );
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nContent-Disposition: attachment; filename=test\r\nProfile-Title: base64:SGFyYm9y\r\nSubscription-Userinfo: total=12\r\n\r\nyml").unwrap();
        });
        let (origin, first) = server(move |mut stream, headers| {
            assert!(
                headers
                    .iter()
                    .any(|line| line.eq_ignore_ascii_case("Authorization: Basic dGVzdA=="))
            );
            assert!(
                headers
                    .iter()
                    .any(|line| line.eq_ignore_ascii_case("User-Agent: subscription-test"))
            );
            write!(
                stream,
                "HTTP/1.1 302 Found\r\nLocation: {destination}\r\nContent-Length: 0\r\n\r\n"
            )
            .unwrap();
        });
        let settings = DownloadSettings::direct("subscription-test".into());
        let mut response = fetch(&origin, &settings, 3, Duration::from_secs(4)).unwrap();
        assert_eq!(response.subscription_userinfo.as_deref(), Some("total=12"));
        assert_eq!(response.profile_title.as_deref(), Some("base64:SGFyYm9y"));
        assert_eq!(
            response.disposition.as_deref(),
            Some("attachment; filename=test")
        );
        let mut body = Vec::new();
        response.body.read_to_end(&mut body).unwrap();
        assert_eq!(body, b"yml");
        first.join().unwrap();
        second.join().unwrap();
    }

    #[test]
    fn body_limit_applies_without_content_length_and_deadline_includes_body_eof() {
        let settings = DownloadSettings::direct("subscription-test".into());
        let (url, worker) = server(|mut stream, _| {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nyaml\r\n0\r\n\r\n"
            )
            .unwrap();
        });
        assert!(matches!(
            fetch(&url, &settings, 3, Duration::from_secs(4)),
            Err(SourceAccessError::Invalid)
        ));
        worker.join().unwrap();
        let (url, worker) = server(|mut stream, _| {
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\na").unwrap();
            thread::sleep(Duration::from_millis(350));
            let _ = stream.write_all(b"b");
        });
        assert!(matches!(
            fetch(&url, &settings, 2, Duration::from_millis(200)),
            Err(SourceAccessError::Unavailable)
        ));
        worker.join().unwrap();
        let mut unsupported_route = settings;
        unsupported_route.route = SubscriptionRoute::ApplicationProxy {
            port: 1,
            credential: None,
        };
        assert!(matches!(
            fetch(&url, &unsupported_route, 2, Duration::from_secs(4)),
            Err(SourceAccessError::Invalid)
        ));
    }
}
