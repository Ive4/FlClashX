use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use flclash_config_data::{LegacyAgeMigration, ProfileStore};
use flclash_contracts::{
    backup::{
        ApplicationRuleSyncMode, BackupLocation, ConflictPolicy, RestorePreview, RestorePreviewId,
        RestoreReceipt, RestoreRequest, RestoreScope,
    },
    model::{AppError, ErrorCode, ProfileRevision, RequestId},
};
use uuid::Uuid;

use crate::{composition::profile_codec, profile_io::NativeProfileIo};

const PREVIEW_TTL: Duration = Duration::from_secs(300);

#[derive(Default)]
pub(crate) struct LegacyRestores(Mutex<Option<Pending>>);

struct Pending {
    id: RestorePreviewId,
    expires: Instant,
    migration: LegacyAgeMigration,
    revision: ProfileRevision,
    timer: tokio::task::JoinHandle<()>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.timer.abort();
    }
}

fn supported(scope: &RestoreScope, policy: ConflictPolicy) -> Result<(), AppError> {
    if scope.profiles
        && !scope.settings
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
        revision: ProfileRevision,
        source: BackupLocation,
        scope: RestoreScope,
        policy: ConflictPolicy,
    ) -> Result<RestorePreview, AppError> {
        supported(&scope, policy)?;
        let BackupLocation::LocalFile { grant } = source else {
            return Err(AppError::new(ErrorCode::UnsupportedConfig));
        };
        self.0.lock().unwrap().take();
        let migration = io.stage_legacy(&grant, profile_codec())?;
        let staged = migration.preview();
        let preview_id = RestorePreviewId(Uuid::new_v4());
        let mut compatible_profile_ids = Vec::new();
        let mut issues = Vec::new();
        for profile in staged.profiles {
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
            tokio::time::sleep_until(expires.into()).await;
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
            migration,
            revision,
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
        if let Some(receipt) = store.legacy_restore_receipt(&id, request)? {
            return Ok(receipt);
        }
        let mut slot = self.0.lock().unwrap();
        let pending = slot
            .as_ref()
            .filter(|p| p.id == request.preview_id && p.expires > Instant::now())
            .ok_or_else(stale_preview)?;
        let receipt = store.restore_legacy_age_profiles(
            id,
            request,
            &pending.migration,
            &pending.revision,
        )?;
        slot.take();
        Ok(receipt)
    }
}
