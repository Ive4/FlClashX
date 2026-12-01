use super::*;
use flclash_desktop_host::{AttachRequest, BackgroundHost, DetachDisposition, TrayAction};

fn attach_request(host: &BackgroundHost, client: u128) -> AttachRequest {
    AttachRequest {
        expected: host.status().window,
        client_id: Uuid::from_u128(client),
    }
}

#[tokio::test(start_paused = true)]
async fn close_and_reopen_keeps_core_session() {
    let f = fixture(boot(), 1, false);
    f.host.request(id(1), HostIntent::Start).await.unwrap();
    let background = BackgroundHost::new(f.host.clone());
    let first = background.attach(attach_request(&background, 10)).unwrap();
    let hidden = background.detach(first.window, true);
    assert_eq!(hidden.disposition, DetachDisposition::Detached);
    assert!(!hidden.status.attached);
    assert_ne!(hidden.status.window, first.window);

    let reopened = background.attach(attach_request(&background, 11)).unwrap();
    assert_eq!(reopened.core_pid, first.core_pid);
    assert!(reopened.core_pid.is_some());
    assert_eq!(reopened.cursor, first.cursor);
    assert_ne!(reopened.window, first.window);
    assert_eq!(f.processes.spawned.load(Relaxed), 1);
    assert_eq!(f.takeover.starts.load(Relaxed), 1);
}

#[tokio::test(start_paused = true)]
async fn tray_failure_keeps_window_active() {
    let f = fixture(boot(), 1, false);
    f.host.request(id(1), HostIntent::Start).await.unwrap();
    let background = BackgroundHost::new(f.host.clone());
    let attach = attach_request(&background, 10);
    let first = background.attach(attach.clone()).unwrap();
    let closed = background.detach(first.window, false);
    assert_eq!(closed.disposition, DetachDisposition::TrayUnavailable);
    assert!(closed.status.attached);
    assert_eq!(closed.status.window, first.window);
    assert_eq!(background.attach(attach).unwrap(), first);
    assert_eq!(
        background
            .attach(attach_request(&background, 11))
            .unwrap_err()
            .code,
        ErrorCode::VersionConflict
    );
    assert_eq!(f.host.snapshot().state.phase, RuntimePhase::Running {});
}

#[tokio::test(start_paused = true)]
async fn stale_tray_exit_cannot_close_new_client() {
    let f = fixture(boot(), 1, false);
    f.host.request(id(1), HostIntent::Start).await.unwrap();
    let background = BackgroundHost::new(f.host.clone());
    let original = background.attach(attach_request(&background, 10)).unwrap();
    let closed = background.detach(original.window, true);
    let stale_window_action = TrayAction {
        window: original.window,
        fence: closed.status.fence.clone(),
        request_id: id(2),
        intent: HostIntent::Exit,
    };
    assert_eq!(
        background
            .action(stale_window_action)
            .await
            .unwrap()
            .disposition,
        IntentDisposition::Superseded
    );
    let stale = TrayAction {
        window: closed.status.window,
        fence: closed.status.fence,
        request_id: id(3),
        intent: HostIntent::Exit,
    };

    let reopened = background.attach(attach_request(&background, 11)).unwrap();
    let stale_receipt = background.action(stale).await.unwrap();
    assert_eq!(stale_receipt.disposition, IntentDisposition::Superseded);
    assert_eq!(stale_receipt.cursor, reopened.cursor);
    assert_eq!(f.host.snapshot().state.phase, RuntimePhase::Running {});
    assert_eq!(f.processes.spawned.load(Relaxed), 1);

    let current = background.status();
    let action = TrayAction {
        window: current.window,
        fence: current.fence,
        request_id: id(4),
        intent: HostIntent::Exit,
    };
    let exit = background.action(action.clone()).await.unwrap();
    assert_eq!(exit.disposition, IntentDisposition::Applied);
    assert_eq!(background.action(action).await.unwrap(), exit);
    assert!(f.host.process_lease().is_none());
    assert_eq!(
        background
            .attach(attach_request(&background, 12))
            .unwrap_err()
            .code,
        ErrorCode::StaleSession
    );
}

#[tokio::test(start_paused = true)]
async fn stale_window_callbacks_cannot_detach_or_reattach_after_reopen() {
    let f = fixture(boot(), 0, false);
    let background = BackgroundHost::new(f.host.clone());
    let old_claim = attach_request(&background, 10);
    let original = background.attach(old_claim.clone()).unwrap();
    let detached = background.detach(original.window, true);
    assert_eq!(detached.disposition, DetachDisposition::Detached);
    let duplicate = background.detach(original.window, true);
    assert_eq!(duplicate.disposition, DetachDisposition::Superseded);
    assert_eq!(duplicate.status, detached.status);
    let reopened = background.attach(attach_request(&background, 11)).unwrap();
    let stale = background.detach(original.window, true);
    assert_eq!(stale.disposition, DetachDisposition::Superseded);
    assert_eq!(stale.status.window, reopened.window);
    assert!(stale.status.attached);
    assert_eq!(
        background.attach(old_claim.clone()).unwrap_err().code,
        ErrorCode::VersionConflict
    );

    background.detach(reopened.window, true);
    assert_eq!(
        background.attach(old_claim).unwrap_err().code,
        ErrorCode::VersionConflict
    );
}

#[tokio::test(start_paused = true)]
async fn detached_tray_exit_latches_before_cleanup_and_remains_retryable() {
    let f = fixture(boot(), 1, false);
    f.host.request(id(1), HostIntent::Start).await.unwrap();
    let background = BackgroundHost::new(f.host.clone());
    let first = background.attach(attach_request(&background, 10)).unwrap();
    let hidden = background.detach(first.window, true).status;
    let exit = TrayAction {
        window: hidden.window,
        fence: hidden.fence,
        request_id: id(2),
        intent: HostIntent::Exit,
    };

    f.processes.may_exit.store(false, Relaxed);
    *f.takeover.stall_at.lock().unwrap() = Some(false);
    let pending = tokio::spawn({
        let background = background.clone();
        let exit = exit.clone();
        async move { background.action(exit).await }
    });
    f.takeover.gate.entered.notified().await;
    assert_eq!(
        background
            .attach(attach_request(&background, 11))
            .unwrap_err()
            .code,
        ErrorCode::StaleSession
    );
    f.takeover.gate.release.notify_one();

    let failure = pending.await.unwrap().unwrap_err();
    assert!(failure.retryable);
    assert!(!f.host.is_closed());
    assert!(f.host.process_lease().is_some());
    f.processes.may_exit.store(true, Relaxed);
    settled(|| f.host.is_closed()).await;
    assert!(!f.takeover.enabled.load(Relaxed));
    assert!(f.host.process_lease().is_none());
    assert_eq!(background.action(exit.clone()).await.unwrap_err(), failure);
    assert_eq!(
        background
            .action(TrayAction {
                request_id: id(3),
                ..exit
            })
            .await
            .unwrap()
            .disposition,
        IntentDisposition::Coalesced
    );
}

#[tokio::test]
async fn authenticated_clients_reconnect_without_bypassing_window_ownership() {
    use flclash_desktop_host::ipc::{BackgroundReply, BackgroundRequest};

    let f = fixture(boot(), 1, false);
    f.host.request(id(1), HostIntent::Start).await.unwrap();
    let background = BackgroundHost::new(f.host.clone());
    let server = IpcServer::listen_background(background.clone())
        .await
        .unwrap();
    let endpoint = server.endpoint();
    let wrong = LocalEndpoint::from_private_handoff(endpoint.address(), [0; 32]).unwrap();
    assert!(
        wrong
            .background_exchange(&BackgroundRequest::Status)
            .await
            .is_err()
    );

    let BackgroundReply::Status { status } = endpoint
        .background_exchange(&BackgroundRequest::Status)
        .await
        .unwrap()
    else {
        panic!("expected the current window status");
    };
    let original_claim = BackgroundRequest::Attach {
        request: AttachRequest {
            expected: status.window,
            client_id: Uuid::new_v4(),
        },
    };
    let BackgroundReply::Attached { session: original } =
        endpoint.background_exchange(&original_claim).await.unwrap()
    else {
        panic!("expected the first attachment");
    };
    let hidden = background.detach(original.window, true);
    let next_client =
        LocalEndpoint::from_private_handoff(endpoint.address(), endpoint.private_token()).unwrap();
    let next_claim = BackgroundRequest::Attach {
        request: AttachRequest {
            expected: hidden.status.window,
            client_id: Uuid::new_v4(),
        },
    };
    let BackgroundReply::Attached { session: reopened } =
        next_client.background_exchange(&next_claim).await.unwrap()
    else {
        panic!("expected to reattach");
    };
    assert_eq!(reopened.core_pid, original.core_pid);
    assert_eq!(reopened.cursor, original.cursor);
    assert_ne!(reopened.window, original.window);
    assert_ne!(reopened.credential, original.credential);
    assert_eq!(f.processes.spawned.load(Relaxed), 1);
    assert_eq!(
        next_client.background_exchange(&next_claim).await.unwrap(),
        BackgroundReply::Attached {
            session: reopened.clone()
        }
    );
    assert_eq!(
        endpoint.background_exchange(&original_claim).await.unwrap(),
        BackgroundReply::Error {
            error: AppError::new(ErrorCode::VersionConflict),
        }
    );

    let BackgroundReply::Status { status: current } = endpoint
        .background_exchange(&BackgroundRequest::Status)
        .await
        .unwrap()
    else {
        panic!("expected the current window status");
    };
    assert!(current.attached);
    assert_eq!(current.window, reopened.window);
    assert_eq!(
        endpoint
            .background_exchange(&BackgroundRequest::Action {
                action: TrayAction {
                    window: current.window,
                    fence: current.fence,
                    request_id: id(6),
                    intent: HostIntent::Exit,
                },
                credential: original.credential,
            })
            .await
            .unwrap(),
        BackgroundReply::Error {
            error: AppError::new(ErrorCode::PermissionDenied),
        }
    );
    assert_eq!(f.host.snapshot().state.phase, RuntimePhase::Running {});

    let old_exit = TrayAction {
        window: original.window,
        fence: hidden.status.fence.clone(),
        request_id: id(2),
        intent: HostIntent::Exit,
    };
    assert!(matches!(
        next_client
            .background_exchange(&BackgroundRequest::Action {
                action: old_exit,
                credential: reopened.credential,
            })
            .await
            .unwrap(),
        BackgroundReply::Receipt { receipt }
            if receipt.disposition == IntentDisposition::Superseded
    ));
    assert_eq!(
        next_client
            .submit(
                &next_client.request_fence().await.unwrap(),
                id(3),
                HostIntent::Exit
            )
            .await
            .unwrap(),
        IpcReply::Error {
            error: AppError::new(ErrorCode::PermissionDenied),
        }
    );
    assert_eq!(
        next_client
            .exchange(&IpcRequest::Request {
                session_id: reopened.cursor.session_id,
                request_id: id(4),
                intent: HostIntent::Exit,
            })
            .await
            .unwrap(),
        IpcReply::Error {
            error: AppError::new(ErrorCode::PermissionDenied),
        }
    );
    assert_eq!(f.host.snapshot().state.phase, RuntimePhase::Running {});

    for _ in 0..1024 {
        if background.status().fence != hidden.status.fence {
            break;
        }
        f.host.request_new(HostIntent::Start).await.unwrap();
    }
    let current = background.status();
    assert_ne!(current.fence, hidden.status.fence);
    let exit_id = id(5);
    let exit = TrayAction {
        window: reopened.window,
        fence: hidden.status.fence,
        request_id: exit_id.clone(),
        intent: HostIntent::Exit,
    };
    assert!(matches!(
        next_client
            .background_exchange(&BackgroundRequest::Action {
                action: exit.clone(),
                credential: reopened.credential,
            })
            .await
            .unwrap(),
        BackgroundReply::Error { error } if error.code == ErrorCode::StaleSession
    ));
    assert_eq!(f.host.snapshot().state.phase, RuntimePhase::Running {});

    let request = BackgroundRequest::Action {
        action: TrayAction {
            fence: current.fence,
            ..exit
        },
        credential: reopened.credential,
    };
    let applied = next_client.background_exchange(&request).await.unwrap();
    assert!(matches!(
        &applied,
        BackgroundReply::Receipt { receipt }
            if receipt.disposition == IntentDisposition::Applied && receipt.request_id == exit_id
    ));
    assert_eq!(
        next_client.background_exchange(&request).await.unwrap(),
        applied
    );
    assert!(f.host.is_closed());
}
