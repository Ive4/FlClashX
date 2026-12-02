use std::{io, time::Duration};

use flclash_contracts::model::{AppError, ErrorCode, Sequence, SessionId};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::{TunTarget, issue};

pub(crate) const VERSION: u16 = 1;
pub(crate) const DEADLINE: Duration = Duration::from_secs(3);
const MAX_FRAME: usize = 4096;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    pub version: u16,
    pub action: Action,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    Probe {},
    AuthorizeTun {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        core_pid: Option<std::num::NonZeroU32>,
    },
    Reconcile {
        session: SessionId,
        sequence: Sequence,
        target: Option<TunTarget>,
    },
}

pub(crate) type Reply = Result<(), AppError>;

pub(crate) struct Cursor {
    pub process: (u32, u64),
    pub session: SessionId,
    pub sequence: Sequence,
    pub target: Option<TunTarget>,
}

impl Cursor {
    pub(crate) fn check_owner(&self, process: (u32, u64), session: &SessionId) -> Reply {
        if self.process != process || self.session != *session {
            return Err(issue(ErrorCode::StaleSession, "helper", false));
        }
        Ok(())
    }

    pub(crate) fn check(&self, next: &Self) -> Reply {
        self.check_owner(next.process, &next.session)?;
        if next.sequence < self.sequence {
            return Err(issue(ErrorCode::StaleSession, "helper", false));
        }
        if next.sequence == self.sequence && next.target != self.target {
            return Err(issue(ErrorCode::VersionConflict, "helper", false));
        }
        Ok(())
    }
}

pub(crate) async fn read_frame<T: DeserializeOwned>(
    stream: &mut (impl AsyncRead + Unpin),
) -> io::Result<T> {
    let length = stream.read_u32_le().await? as usize;
    if !(1..=MAX_FRAME).contains(&length) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut frame = vec![0; length];
    stream.read_exact(&mut frame).await?;
    serde_json::from_slice(&frame).map_err(|_| io::ErrorKind::InvalidData.into())
}

pub(crate) async fn write_frame<T: Serialize>(
    stream: &mut (impl AsyncWrite + Unpin),
    value: &T,
) -> io::Result<()> {
    let frame = serde_json::to_vec(value).map_err(io::Error::other)?;
    if frame.len() > MAX_FRAME {
        return Err(io::ErrorKind::InvalidData.into());
    }
    stream.write_u32_le(frame.len() as u32).await?;
    stream.write_all(&frame).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{io::duplex, time::timeout};
    use uuid::Uuid;

    #[test]
    fn only_the_same_process_and_session_can_retry_or_advance_a_helper_command() {
        let bound = Cursor {
            process: (10, 100),
            session: SessionId(Uuid::from_u128(1)),
            sequence: Sequence("9".into()),
            target: Some(TunTarget {
                core_pid: 20,
                adapter: Uuid::from_u128(2),
                resolver: None,
            }),
        };
        let mut next = Cursor {
            process: bound.process,
            session: bound.session.clone(),
            sequence: bound.sequence.clone(),
            target: None,
        };
        assert_eq!(
            bound.check(&next).unwrap_err().code,
            ErrorCode::VersionConflict
        );
        next.sequence = Sequence("8".into());
        assert_eq!(
            bound.check(&next).unwrap_err().code,
            ErrorCode::StaleSession
        );
        next.sequence = Sequence("10".into());
        next.process.1 += 1;
        assert_eq!(
            bound.check(&next).unwrap_err().code,
            ErrorCode::StaleSession
        );
        next.process.1 -= 1;
        next.session = SessionId(Uuid::from_u128(3));
        assert_eq!(
            bound.check(&next).unwrap_err().code,
            ErrorCode::StaleSession
        );
        next.session = bound.session.clone();
        bound.check(&next).unwrap();
    }

    #[tokio::test]
    async fn helper_rejects_oversized_frames_before_reading_the_body() {
        let (mut client, mut server) = duplex(16);
        client.write_u32_le(4097).await.unwrap();
        let error = timeout(DEADLINE, read_frame::<Request>(&mut server))
            .await
            .unwrap()
            .err()
            .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn helper_reads_tun_authorization_with_or_without_a_core_process() {
        let (mut client, mut server) = duplex(512);
        let session = SessionId(Uuid::from_u128(1));
        for core_pid in [None, std::num::NonZeroU32::new(77)] {
            write_frame(
                &mut client,
                &Request {
                    version: VERSION,
                    action: Action::AuthorizeTun {
                        session: session.clone(),
                        core_pid,
                    },
                },
            )
            .await
            .unwrap();
            let request = read_frame::<Request>(&mut server).await.unwrap();
            assert_eq!(request.version, VERSION);
            assert!(matches!(request.action, Action::AuthorizeTun { session: received, core_pid: pid }
                if received == session && pid == core_pid));
        }
    }

    #[tokio::test]
    async fn helper_wire_rejects_claimed_sender_and_returns_a_typed_receipt() {
        let (mut client, mut server) = duplex(512);
        write_frame(
            &mut client,
            &serde_json::json!({
                "version": VERSION, "action": {"kind": "probe", "owner": "S-1-5-18"}
            }),
        )
        .await
        .unwrap();
        assert!(read_frame::<Request>(&mut server).await.is_err());
        write_frame(
            &mut client,
            &Request {
                version: VERSION,
                action: Action::Probe {},
            },
        )
        .await
        .unwrap();
        assert!(matches!(
            read_frame::<Request>(&mut server).await.unwrap().action,
            Action::Probe {}
        ));
        write_frame::<Reply>(
            &mut server,
            &Err(AppError::new(
                flclash_contracts::model::ErrorCode::PermissionDenied,
            )),
        )
        .await
        .unwrap();
        assert_eq!(
            read_frame::<Reply>(&mut client)
                .await
                .unwrap()
                .unwrap_err()
                .code,
            flclash_contracts::model::ErrorCode::PermissionDenied,
        );
    }
}
