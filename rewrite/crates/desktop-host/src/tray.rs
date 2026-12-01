use crate::{
    AttachRequest, AttachedSession, AttachmentCredential, BackgroundStatus, DesktopHost,
    DetachReceipt, HostIntent, HostReceipt, RequestFence, WindowToken,
};
use flclash_contracts::model::{AppError, RequestId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrayAction {
    pub window: WindowToken,
    pub fence: RequestFence,
    pub request_id: RequestId,
    pub intent: HostIntent,
}

#[derive(Clone)]
pub struct BackgroundHost {
    host: DesktopHost,
}

impl BackgroundHost {
    pub fn new(host: DesktopHost) -> Self {
        Self { host }
    }

    pub(crate) fn desktop_host(&self) -> &DesktopHost {
        &self.host
    }

    pub fn status(&self) -> BackgroundStatus {
        self.host.background_status()
    }

    pub fn attach(&self, request: AttachRequest) -> Result<AttachedSession, AppError> {
        self.host.attach_window(request)
    }

    pub fn authorizes_viewer(&self, credential: AttachmentCredential) -> bool {
        self.host.authorizes_viewer(credential)
    }

    pub fn detach(&self, window: WindowToken, tray_ready: bool) -> DetachReceipt {
        self.host.detach_window(window, tray_ready)
    }

    /// Submit a native tray action while attached or detached.
    pub async fn action(&self, action: TrayAction) -> Result<HostReceipt, AppError> {
        self.host.tray_action(action, None).await
    }

    #[cfg(any(
        test,
        all(feature = "native-controls", any(target_os = "macos", windows))
    ))]
    pub async fn native_action(
        &self,
        invocation: &crate::native_controls::NativeInvocation,
    ) -> Result<HostReceipt, AppError> {
        self.host.native_action(invocation).await
    }

    pub(crate) async fn attached_action(
        &self,
        action: TrayAction,
        credential: AttachmentCredential,
    ) -> Result<HostReceipt, AppError> {
        self.host.tray_action(action, Some(credential)).await
    }
}
