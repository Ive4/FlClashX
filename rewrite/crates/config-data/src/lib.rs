#![forbid(unsafe_code)]

pub mod document;
pub mod profile_script;

mod credentials;
mod drafts;
mod imports;
mod legacy_archive;
mod migration;
mod profiles;
mod refresh;
mod refresh_workers;
mod requests;
pub mod rule_provider_file;
mod saved_script;
mod script_draft;
mod sources;
mod subscription_settings;
use meow_common::subscription_userinfo;

pub use drafts::RuleProviderFileRequest;
pub use imports::{
    ImportOptions, ImportOutcome, ImportStatus, LocalProxy, LocalProxyKind, clipboard_items,
};
pub use legacy_archive::{LegacyArchive, LegacyArchiveFormat, LegacyArchiveOmissions};
pub use migration::{LegacyAgeMigration, LegacyAgePreview, LegacyAgeProfile, LegacyAgeReceipt};
pub use profiles::{CachedProfile, ProfileMetadata, ProfileStore, RemoteSubscription, SourceKind};
pub use refresh::{RefreshOutcome, RefreshSchedule, RefreshStatus};
pub use sources::{
    Download, DownloadRequest, DownloadSettings, GrantedFile, ImportIdentity, MAX_PROFILE_BYTES,
    ProfileCodec, ProfileCounts, ProfileIo, SourceAccessError, SubscriptionRoute,
};
pub use subscription_userinfo::{HEADER as SUBSCRIPTION_USERINFO_HEADER, SubscriptionUserinfo};
