use crate::{CoreRpc, RpcError, compile};
use async_trait::async_trait;
use flclash_contracts::{
    config::{ApplyEffect, ApplyReceipt, ProfileInputs},
    model::{AppError, ErrorCode, Mode, ProfileRevision},
    ports::{CorePort, PreparedConfig},
    runtime::CoreSnapshot,
};
use serde::Deserialize;
use serde_json::{Value, json};

pub struct RustCoreClient<R> {
    rpc: R,
}

impl<R: CoreRpc> RustCoreClient<R> {
    pub fn new(rpc: R) -> Self {
        Self { rpc }
    }

    /// Apply the host's User-Agent before the Core calculates Provider cache identities.
    pub async fn prepare_with_provider_user_agent(
        &self,
        inputs: ProfileInputs,
        user_agent: &str,
    ) -> Result<PreparedConfig, AppError> {
        compile::prepare(&self.rpc, inputs, Some(user_agent)).await
    }

    /// Recover the last committed config after the host initializes a new Core.
    pub async fn recover(&self) -> Result<CoreSnapshot, AppError> {
        let recovered = self
            .rpc
            .call("setupConfig", json!({"rewrite":{"recover":true}}))
            .await
            .map_err(AppError::from)?;
        if recovered != true {
            return Err(RpcError::Protocol.into());
        }
        self.snapshot().await
    }

    /// Apply a mode-only settings change against the same revision as a full activation.
    pub async fn update_config(
        &self,
        expected: ProfileRevision,
        candidate: PreparedConfig,
    ) -> Result<ApplyReceipt, AppError> {
        self.commit("updateConfig", Some(expected), candidate, false)
            .await
    }

    pub async fn set_mode(&self, revision: &ProfileRevision, mode: Mode) -> Result<Mode, AppError> {
        let reply = self
            .rpc
            .call("setRewriteMode", json!({"revision":revision,"mode":mode}))
            .await?;
        let observed = serde_json::from_value(reply).map_err(|_| RpcError::Protocol)?;
        if observed != mode {
            return Err(RpcError::Protocol.into());
        }
        Ok(observed)
    }

    pub async fn activate_provisionally(
        &self,
        expected: ProfileRevision,
        candidate: PreparedConfig,
    ) -> Result<ApplyReceipt, AppError> {
        self.commit("setupConfig", Some(expected), candidate, true)
            .await
    }

    pub async fn rollback_activation(&self, revision: &ProfileRevision) -> Result<(), AppError> {
        let response = self
            .rpc
            .call("rollbackRewriteActivation", json!({"revision":revision}))
            .await?;
        if response != true {
            return Err(RpcError::Protocol.into());
        }
        Ok(())
    }

    async fn commit(
        &self,
        method: &'static str,
        expected: Option<ProfileRevision>,
        candidate: PreparedConfig,
        retain_previous: bool,
    ) -> Result<ApplyReceipt, AppError> {
        let document: Value = serde_json::from_str(&candidate.compiled_content)
            .map_err(|_| compile::error(ErrorCode::ValidationFailed, "compiledContent"))?;
        if !document.is_object() {
            return Err(compile::error(
                ErrorCode::ValidationFailed,
                "compiledContent",
            ));
        }
        let mut request = json!({"rewrite":{
            "expected":expected,
            "revision":candidate.revision,
            "document":document
        }});
        if retain_previous {
            request["rewrite"]["retainPrevious"] = true.into();
        }
        let response = self
            .rpc
            .call(method, request)
            .await
            .map_err(AppError::from)?;
        let reply: CommitReply =
            serde_json::from_value(response).map_err(|_| RpcError::Protocol)?;
        if reply.running_revision != candidate.revision {
            return Err(RpcError::Protocol.into());
        }
        Ok(ApplyReceipt {
            saved_revision: candidate.revision,
            running_revision: Some(reply.running_revision),
            active_source_ids: candidate.active_source_ids,
            issues: candidate.issues,
            effect: reply.effect,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommitReply {
    running_revision: ProfileRevision,
    effect: ApplyEffect,
}

#[async_trait]
impl<R: CoreRpc> CorePort for RustCoreClient<R> {
    async fn prepare(&self, inputs: ProfileInputs) -> Result<PreparedConfig, AppError> {
        compile::prepare(&self.rpc, inputs, None).await
    }

    async fn activate(
        &self,
        expected: Option<ProfileRevision>,
        candidate: PreparedConfig,
    ) -> Result<ApplyReceipt, AppError> {
        self.commit("setupConfig", expected, candidate, false).await
    }

    async fn snapshot(&self) -> Result<CoreSnapshot, AppError> {
        let reply = self.rpc.call("getConfigSnapshot", Value::Null).await?;
        serde_json::from_value(reply).map_err(|_| RpcError::Protocol.into())
    }
}
