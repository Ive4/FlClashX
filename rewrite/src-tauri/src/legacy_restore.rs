use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use flclash_config_data::{LegacyAgeMigration, ProfileStore};
use flclash_contracts::{
    backup::{
        ApplicationRuleSyncMode, BackupLocation, ConflictPolicy, RestorePreview, RestorePreviewId,
        RestoreReceipt, RestoreRequest, RestoreScope,
    },
    model::{AppError, ErrorCode, ProfileRevision, RequestId},
};
use tokio::time::Instant;
use uuid::Uuid;

use crate::{composition::profile_codec, profile_io::NativeProfileIo};

const PREVIEW_TTL: Duration = Duration::from_secs(300);

#[derive(Default)]
pub(crate) struct LegacyRestores(Mutex<Option<Pending>>);

struct Pending {
    id: RestorePreviewId,
    expires: Instant,
    migration: Arc<LegacyAgeMigration>,
    profile_revision: Option<ProfileRevision>,
    settings_revision: Option<ProfileRevision>,
    scope: RestoreScope,
    policy: ConflictPolicy,
    timer: tokio::task::JoinHandle<()>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.timer.abort();
    }
}

fn supported(scope: &RestoreScope, policy: ConflictPolicy) -> Result<(), AppError> {
    if (scope.profiles || scope.settings)
        && !scope.application_rules
        && policy == ConflictPolicy::KeepExisting
    {
        Ok(())
    } else {
        Err(AppError::new(ErrorCode::UnsupportedConfig))
    }
}

fn stale_preview() -> AppError {
    AppError {
        field: Some("previewId".into()),
        retryable: true,
        ..AppError::new(ErrorCode::VersionConflict)
    }
}

impl LegacyRestores {
    pub fn preview(
        self: &Arc<Self>,
        io: &NativeProfileIo,
        store: &ProfileStore,
        source: BackupLocation,
        scope: RestoreScope,
        policy: ConflictPolicy,
    ) -> Result<RestorePreview, AppError> {
        supported(&scope, policy)?;
        let BackupLocation::LocalFile { grant } = source else {
            return Err(AppError::new(ErrorCode::UnsupportedConfig));
        };
        self.0.lock().unwrap().take();
        let migration = io.stage_legacy(&grant, profile_codec(), scope.profiles)?;
        let mut issues = migration.archive_issues(scope.settings);
        let settings_revision = if scope.settings {
            migration.validate_archive_settings()?;
            let settings = store.settings()?;
            issues.extend(migration.archive_theme_preview(settings.appearance.theme));
            Some(settings.revision)
        } else {
            None
        };
        let profile_revision = scope
            .profiles
            .then(|| {
                store
                    .profile_config_revisions()
                    .map(|revisions| revisions.0)
            })
            .transpose()?;
        let preview_id = RestorePreviewId(Uuid::new_v4());
        let mut compatible_profile_ids = Vec::new();
        if scope.settings && migration.archive_disables_subscription_tls_check() {
            issues.push(AppError {
                field: Some("legacyCertificateConsent".into()),
                ..AppError::new(ErrorCode::PermissionDenied)
            });
        }
        for profile in migration
            .preview()
            .profiles
            .into_iter()
            .filter(|_| scope.profiles)
        {
            if profile.needs_age_identity {
                issues.push(AppError {
                    field: Some("ageCredential".into()),
                    profile_id: Some(profile.id.clone()),
                    ..AppError::new(ErrorCode::PermissionDenied)
                });
            }
            compatible_profile_ids.push(profile.id);
        }
        let id = preview_id.clone();
        let expires = Instant::now() + PREVIEW_TTL;
        let slot = Arc::downgrade(self);
        let timer = tokio::spawn(async move {
            tokio::time::sleep_until(expires).await;
            if let Some(slot) = slot.upgrade() {
                let mut pending = slot.0.lock().unwrap();
                if pending.as_ref().is_some_and(|current| current.id == id) {
                    pending.take();
                }
            }
        });
        *self.0.lock().unwrap() = Some(Pending {
            id: preview_id.clone(),
            expires,
            migration: Arc::new(migration),
            profile_revision,
            settings_revision,
            scope: scope.clone(),
            policy,
            timer,
        });
        Ok(RestorePreview {
            preview_id,
            scope,
            policy,
            compatible_profile_ids,
            issues,
            available_rule_sync_modes: vec![ApplicationRuleSyncMode::LocalOnly],
            retained_destination_rules: 0,
        })
    }

    pub fn ensure_current(&self, id: &RestorePreviewId) -> Result<(), AppError> {
        self.current(&self.0.lock().unwrap(), id).map(|_| ())
    }

    fn current<'a>(
        &self,
        slot: &'a Option<Pending>,
        id: &RestorePreviewId,
    ) -> Result<&'a Pending, AppError> {
        slot.as_ref()
            .filter(|p| &p.id == id && p.expires > Instant::now())
            .ok_or_else(stale_preview)
    }

    pub fn restore(
        &self,
        store: &ProfileStore,
        id: RequestId,
        request: &RestoreRequest,
    ) -> Result<RestoreReceipt, AppError> {
        supported(&request.scope, request.policy)?;
        if request.application_rule_sync_mode != ApplicationRuleSyncMode::LocalOnly {
            return Err(AppError::new(ErrorCode::UnsupportedConfig));
        }
        let (migration, profile_revision, settings_revision) = {
            let slot = self.0.lock().unwrap();
            let pending = self.current(&slot, &request.preview_id)?;
            if pending.scope != request.scope || pending.policy != request.policy {
                return Err(stale_preview());
            }
            (
                pending.migration.clone(),
                pending.profile_revision.clone(),
                pending.settings_revision.clone(),
            )
        };
        let receipt = store.restore_legacy_age_profiles(
            id,
            request,
            &migration,
            profile_revision.as_ref(),
            settings_revision.as_ref(),
        )?;
        self.0.lock().unwrap().take();
        Ok(receipt)
    }
}
