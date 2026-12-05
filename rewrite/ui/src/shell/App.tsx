import { useCallback, useState } from 'react';
import { BrowserRouter, Navigate, Route, Routes, useParams } from 'react-router';

import type { AppClient } from '../api/bridge';
import type { ApplyReceipt, SessionId } from '../api/generated';
import { ConnectionDetailsPage } from '../home/ConnectionDetailsPage';
import { HomePage } from '../home/HomePage';
import { useConnection } from '../home/use-connection';
import { NodesPage } from '../nodes/NodesPage';
import { CreateProfilePage } from '../profiles/CreateProfilePage';
import { ImportPage } from '../profiles/ImportPage';
import { ProfilesPage } from '../profiles/ProfilesPage';
import { RecordDetails, RecordsPage } from '../records/RecordsPage';
import { ApplicationProxySettings, ApplicationRulesPage } from '../settings/ApplicationRouting';
import { AppearanceSettings, ConnectionSettings, HostAppearance, SettingsPage } from '../settings/SettingsPage';
import { LegacyRestorePage } from '../settings/LegacyRestorePage';
import { LocalBackupPage } from '../settings/LocalBackupPage';
import { NetworkOverridesPage } from '../settings/NetworkOverridesPage';
import { ProfileResourcesPage } from '../settings/ProfileResourcesPage';
import { UpdatePage } from '../settings/UpdatePage';
import { WebDavBackupPage } from '../settings/WebDavBackupPage';
import { SnippetBackupPage } from '../settings/SnippetBackupPage';
import { AppShell } from './AppShell';
import { Disclaimer, hasAcceptedDisclaimer } from './Disclaimer';
import { RouteStatus } from './RouteStatus';
import { useRuntimeFeed } from './runtime-feed';

type AppProps = { client: AppClient; invalidEvents?: EventTarget };

function RecordRoute(props: { client: AppClient; session: SessionId | null; enabled: boolean }) {
  const { id } = useParams();
  return id ? <RecordDetails key={id} {...props} id={id} /> : <Navigate replace to="/records" />;
}

function MainRoutes({ client, invalidEvents }: AppProps) {
  const { feed, retry, getLiveSnapshot } = useRuntimeFeed(client, invalidEvents);
  const [appearanceRevision, setAppearanceRevision] = useState(0);
  const onThemeSaved = useCallback(() => setAppearanceRevision((value) => value + 1), []);
  const [tunChange, setTunChange] = useState<{ session: SessionId; receipt: ApplyReceipt }>();
  const connection = useConnection(client, {
    snapshot: feed.kind === 'live' ? feed.snapshot : null,
    readGeneration: feed.readGeneration,
    getLiveSnapshot,
    refresh: retry,
  });
  const snapshot = feed.snapshot;
  const session = snapshot?.cursor.sessionId ?? null;
  const state = snapshot?.state;
  const capabilities = snapshot?.capabilities;
  const enabled = feed.kind === 'live';
  const ready = state?.core.status === 'ready';
  const view = { client, session, enabled };
  const reconnect = tunChange?.session === session ? tunChange.receipt : undefined;
  const onTunReconnect = useCallback((receipt: ApplyReceipt | undefined) => {
    const live = getLiveSnapshot();
    if (!session || (live && live.cursor.sessionId !== session)) return;
    setTunChange((previous) => receipt ? { session, receipt } : previous?.session === session ? undefined : previous);
  }, [getLiveSnapshot, session]);

  return (
    <>
      <HostAppearance {...view} refresh={appearanceRevision} />
      <Routes>
        <Route path="/" element={<Navigate replace to="/home" />} />
        <Route path="/home" element={<HomePage
          client={client} feed={feed} connection={connection} retry={retry}
          reconnect={reconnect} onTunReconnect={onTunReconnect}
        />} />
        <Route path="/home/connection" element={<ConnectionDetailsPage feed={feed} />} />
        <Route path="/profiles" element={<ProfilesPage key={session} {...view} config={state?.config}
          subscriber={feed.readGeneration} canCopyLink={!!capabilities?.subscriptionLinkCopy}
          canShareQr={!!capabilities?.subscriptionQrShare} />} />
        <Route path="/profiles/import" element={<ImportPage
          key={session} client={client} enabled={enabled} canScanQr={!!capabilities?.qrCameraImport}
          canReadQrImage={!!capabilities?.qrImageImport}
        />} />
        <Route path="/profiles/import/local-proxy" element={<CreateProfilePage
          key={session} client={client} enabled={enabled} kind="localProxy"
        />} />
        <Route path="/profiles/import/custom" element={<CreateProfilePage
          key={session} client={client} enabled={enabled} kind="custom"
        />} />
        <Route path="/nodes" element={<NodesPage
          key={session} {...view} ready={ready}
          runningRevision={state?.config.runningRevision ?? null}
          primaryId={state?.config.primaryProfile ?? null}
        />} />
        <Route path="/records" element={<RecordsPage key={session} {...view} />} />
        <Route path="/records/:id" element={<RecordRoute key={session} {...view} />} />
        <Route path="/settings" element={<SettingsPage {...view} capabilities={capabilities} />} />
        <Route path="/settings/connection" element={<ConnectionSettings
          key={session} {...view} mode={state?.core.mode} ready={ready}
          tun={state?.takeover.tun ?? 'unsupported'} supportsTun={!!capabilities?.tun}
          tunUnavailable={capabilities?.tunUnavailable}
          reconnect={reconnect} onTunReconnect={onTunReconnect}
        />} />
        <Route path="/settings/network" element={<NetworkOverridesPage key={session} {...view} config={state?.config} />} />
        <Route path="/settings/resources" element={<ProfileResourcesPage key={session} {...view} subscriber={feed.readGeneration} />} />
        <Route path="/settings/applications" element={<ApplicationProxySettings key={session} {...view} capabilities={capabilities} />} />
        <Route path="/settings/rules" element={<ApplicationRulesPage
          key={session} {...view} capabilities={capabilities} config={state?.config} />} />
        <Route path="/settings/appearance" element={<AppearanceSettings
          key={session} {...view} onThemeSaved={onThemeSaved}
        />} />
        <Route path="/settings/legacy-restore" element={<LegacyRestorePage
          key={enabled ? session : null} client={client} enabled={enabled} onThemeSaved={onThemeSaved}
        />} />
        <Route path="/settings/local-backup" element={<LocalBackupPage key={session} {...view} />} />
        <Route path="/settings/webdav" element={<WebDavBackupPage key={session} {...view} onThemeSaved={onThemeSaved} />} />
        {(['github', 'gitee'] as const).map((provider) => (
          <Route key={provider} path={`/settings/${provider}`} element={<SnippetBackupPage
            key={`${session}/${provider}`} {...view} provider={provider} onThemeSaved={onThemeSaved}
          />} />
        ))}
        <Route path="/settings/update" element={<UpdatePage key={session} client={client} enabled={enabled} />} />
        <Route path="/settings/about" element={<Disclaimer client={client} />} />
        <Route path="*" element={<RouteStatus title="页面不可用" message="无法打开此页面。" destination="/home" action="返回首页" />} />
      </Routes>
    </>
  );
}

export function App(props: AppProps) {
  const [accepted, setAccepted] = useState(hasAcceptedDisclaimer);

  return (
    <BrowserRouter>
      {accepted ? <AppShell><MainRoutes {...props} /></AppShell> : (
        <AppShell navigation={false}>
          <Disclaimer client={props.client} onAccept={() => setAccepted(true)} />
        </AppShell>
      )}
    </BrowserRouter>
  );
}
