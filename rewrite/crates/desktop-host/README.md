# Desktop host

## Port settlement

`CorePort::snapshot`, `CorePort::prepare` and `PermissionPort::authorize` can be dropped while pending. Observe or prepare in these calls. Core activation and platform writes belong in `CorePort::activate` and `TakeoverPort::reconcile` respectively.

Adapters should normally settle mutations within five seconds. Windows TUN takeover has a 24-second budget for starting the adapter and applying network settings. A return, including an error, must settle every write from the call. An adapter that forwards writes to a child or Helper must wait for acknowledgement or fence the outstanding work before returning. The host uses the same worker for activation, takeover and cleanup. At the budget limit it reports a retryable error, retains the in-flight operation and lease, and follows the latest intent once the write settles. A stuck adapter therefore leaves ownership unconfirmed. The runtime must stay alive through terminal cleanup.

Restoring default takeover requirements must be idempotent. A successful restoration and confirmed child exit allow the host to close. The lease retains a positive exit confirmation even if further polling would report an error.

## Start confirmation

A Start can reuse the running lease after the host checks outstanding process and network observations. An observation can arrive after a platform write but before its reply. The host checks the latest observation before publishing takeover and completing Start. An error polling the child leaves its status unknown. Replacement requires a confirmed exit after the host restores takeover. A retained request replay returns its original receipt and cursor.

An admitted running intent and its joined requests normally share a 12-second deadline. On Windows, selecting TUN extends the same admission to 45 seconds for elevation and adapter startup. The private IPC reply timeout is 48 seconds on Windows and 15 seconds elsewhere. Authorization, preparation, takeover retries, and a known-good fallback share the start budget. Expiry returns a retryable `startDeadline` error. The host waits for any active write to settle before cleanup and keeps the lease until exit is confirmed. A superseded attempt leaves uncommitted observations for the next intent to check. Its receipt cannot publish readiness for a newer intent.

During background maintenance, a newer network observation schedules another reconciliation. Consecutive successful reconciliations retain the running lease. A takeover failure or confirmed child exit still fails the session and runs cleanup.

## Private IPC replay

Get a `RequestFence` from `LocalEndpoint::request_fence` for a new command and retain the fence, random request UUID and intent together. Pass the same three values to `submit` when retrying after an uncertain response or reconnect. The fence contains the host session and a monotonically increasing epoch. The host admits fresh commands in the current epoch and retains replies from that epoch and the previous one. It rotates after 256 admissions. An exact retained retry replays its receipt or error, a conflicting intent fails validation, and a retired submission returns `StaleSession`. A fresh Stop or Exit uses the current epoch, including after a failed Stop. Exit remains terminal as the windows rotate.

Random UUIDs carry no ordering information. The epoch belongs to the submission identity. Fetching a new epoch for an uncertain retry can turn it into a fresh command after the old record is evicted. Keep the original epoch or treat the retry as stale. For trusted local callers, `DesktopHost::request_new` chooses a fresh UUID and admits it in the current window atomically. Use `request_fenced` if the caller needs to retry a specific submission. The bare `DesktopHost::request` and legacy IPC `Request` are scoped to the initial epoch. They replay retained IDs and reject an ambiguous bare ID after that epoch stops admitting. The I0 browser envelope stays unchanged. A native bridge must retain the submission identity for any browser retry it offers across reattachment.

## Private IPC snapshots

Each snapshot uses one authenticated connection and one captured `AppSnapshot`. Payloads within 256 KiB use the original reply. Larger ones carry the captured cursor and total length in a header, followed by ordered frames of at most 256 KiB. The whole transfer uses a single deadline and a 4 MiB payload cap. The client verifies the assembled cursor. A reconnect after an interruption requests a fresh, complete snapshot with its own cursor.

## Native controls

Enable `native-controls` on Windows or macOS. Own `NativeTray` and `NativeShortcuts` on the host's native event loop and keep them alive across window attachment and detachment. They are thread-affine. On macOS construct, update and drop them on the main thread. Build the tray after the loop starts and use `NativeTray::detach` to transition only while the icon is available.

Forward native menu IDs to `NativeTray::menu_event` and left-button releases to `NativeTray::icon_click`. With Tauri, use its existing `RunEvent::MenuEvent` and `RunEvent::TrayIconEvent`. Each rendered menu has its own IDs and window token. A menu rebuild retires all IDs from the replaced menu.

Obtain `NativeShortcuts::event_source` and call its `capture` directly inside the application's `GlobalHotKeyEvent::set_event_handler` callback. The source captures the window, replay fence and host state at the native callback. For mode cycling, it can take the last confirmed mode with its Core lease. Forward the resulting `NativeShortcutEvent` to the existing event loop and call `NativeShortcuts::shortcut_event` there. Keep the thread-affine registry on the loop.

Call `refresh` after attachment transitions and confirmed host or runtime changes. Supply the lease identity obtained before reading the confirmed Core mode and groups. Call `configure` on preference or diagnostic-mode changes and report failures by configured binding ID. The macOS registrar rejects accelerators that require the media event tap. Volume accelerators use Carbon registration. Close the shortcut owner on terminal host exit.

Submit a lifecycle `NativeInvocation` through `BackgroundHost::native_action` and retain the original invocation for retries. A fresh admission checks the route, window and diagnostic state in the host. Retained requests replay the original outcome. Check `is_current` at shell or runtime admission and pass the typed command through the corresponding owner.
