# Profile store host integration

`ProfileStore` owns subscription rows, cache revisions and request receipts in
the host's private SQLite directory. The host supplies `ProfileIo` and a
`ProfileCodec` that uses the Core parser, semantic validator, age decoder and
share-link decoder.

## Downloads and credentials

- Back `ProfileIo::store_credential` with platform secure storage. Allocate a
  fresh, immutable `CredentialRef` and return it after the secret write is
  durable. `resolve_credential` must be able to read that reference after a
  restart. The default methods reject authenticated imports until the host
  supplies this adapter. Keep these records distinct from the age identities
  read through `age_identity`.
- Implement `discard_credential` as best-effort removal of an uncommitted entry.
  The store calls it after validation or download failure, a losing concurrent
  import, or a failed SQLite transaction. A process exit between the secret
  write and SQLite commit can leave an unreferenced entry in secure storage. Any
  cleanup of these entries or replaced credentials must account for references
  in the database and in-flight workers.
- Subscription URLs in new rows omit userinfo. An opaque reference supplies it
  for Basic authentication. The canonical endpoint and a userinfo fingerprint
  distinguish URLs for separate accounts on the same endpoint. Treat the
  database and its fingerprints as private. Keep authorization on the original
  origin through redirects, enforce the timeout through body EOF, and apply
  the given UA, route, certificate policy and size limit.
- Use `remote` to edit settings while keeping the existing credential on the
  same origin. Use `RemoteSubscription::new` to replace the URL and its
  authentication together. Use `share_url` only for an explicit copy or QR
  action because the reconstructed URL can include credentials and private
  query parameters.
- Build `ProfileInputs` with `inputs(target_revision, overrides, application_rules)`
  on a host worker. The first enabled ID is the primary profile. Cached enabled
  sources follow catalogue order, and enabled IDs without a cache reach Core
  for a source-specific diagnostic.
- `inputs` captures the cache revisions together before calling the credential
  adapter. It shares the source rendering used by `config_source`, which
  resolves typed proxy passwords and decrypts age sources in memory. Use `cache` and
  `cache_at` for source inspection and export. A typed proxy cache contains a
  password placeholder. Received YAML, proxy lists and earlier cache revisions
  retain their bytes and may contain provider or legacy secrets in plaintext.
  Keep them private and omit them from logs and automatic diagnostics.

## Draft editing

- Read the editor seed and revision with `detail`. Read saved versions with
  `draft_at`. Use the cache APIs for the downloaded source revisions.
- Pass the bridge's original `RequestId` to `save_draft_request` on a blocking
  worker. It persists the draft revision and receipt together. An exact retry
  returns the committed summary, even if a more recent edit exists. Reload
  `detail` to obtain the current editor state.

## Refresh workers

- After the host attaches, enqueue `refresh_missing_enabled` on a blocking
  worker. Run it again to retry interrupted or failed recovery. It considers
  enabled remote profiles with no cache, including subscriptions with automatic
  refresh disabled.
- Keep the SQLite file and its sibling `<database>.refresh` directory on the same
  private local filesystem. Use the same database path across store handles,
  and keep the directory in place while workers are running. SQLite records
  ownership and OS file locks determine whether a worker is live. A crashed
  worker can be replaced on the next attach or retry as soon as its lock is
  released. Stop previous-version workers before upgrading the database.
- Call `refresh_due` once per scheduled poll from a blocking worker. The legacy
  host schedules the next poll 20 minutes after the preceding poll completes.
  Eligibility is measured from the last successful refresh, so a failed source
  remains eligible at the next poll.
- Pass the original `RequestId` and target payload for a refresh retry.
  `Deferred` means the same request is still active and can be retried with
  that ID. Completed slots replay durable receipts. Failed slots may run again.
  A different payload or operation with the same ID is a version conflict.

## File authorization

An expired file grant returns `PermissionDenied` for `fileGrant`. The host
should reopen the picker and submit the replacement grant with a new
`RequestId`. Other successful entries in the first batch remain available.

The Tauri command, platform secure-store, download, picker and worker scheduler
bindings are pending. This crate uses the existing shared contracts.
