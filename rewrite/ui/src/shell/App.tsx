import { useState } from 'react';
import { BrowserRouter, Navigate, Route, Routes } from 'react-router';

import type { AppClient } from '../api/bridge';
import { ConnectionDetailsPage } from '../home/ConnectionDetailsPage';
import { HomePage } from '../home/HomePage';
import { useConnection } from '../home/use-connection';
import { AppShell } from './AppShell';
import { Disclaimer, hasAcceptedDisclaimer } from './Disclaimer';
import { RouteStatus } from './RouteStatus';
import { useRuntimeFeed } from './runtime-feed';

type AppProps = { client: AppClient; invalidEvents?: EventTarget };

function MainRoutes({ client, invalidEvents }: AppProps) {
  const { feed, retry, getLiveSnapshot } = useRuntimeFeed(client, invalidEvents);
  const connection = useConnection(client, {
    snapshot: feed.kind === 'live' ? feed.snapshot : null,
    getLiveSnapshot,
    refresh: retry,
  });

  return (
    <AppShell>
      <Routes>
        <Route path="/" element={<Navigate replace to="/home" />} />
        <Route path="/home" element={<HomePage client={client} feed={feed} connection={connection} retry={retry} />} />
        <Route path="/home/connection" element={<ConnectionDetailsPage feed={feed} />} />
        <Route path="/profiles" element={<RouteStatus title="订阅" message="订阅管理暂不可用。" destination="/profiles/import" action="添加订阅" />} />
        <Route path="/profiles/import" element={<RouteStatus title="添加订阅" message="当前版本暂无法导入订阅。" destination="/profiles" action="返回订阅" />} />
        <Route path="/nodes" element={<RouteStatus title="节点选择" message="当前版本暂无法切换节点。你可以在首页查看宿主确认的节点。" destination="/home" action="返回首页" />} />
        <Route path="/records" element={<RouteStatus title="记录" message="完整记录暂不可用。你可以在首页查看最近连接。" destination="/home" action="返回首页" />} />
        <Route path="/records/:id" element={<RouteStatus title="记录详情" message="当前版本暂无法查看单条连接的详情。" destination="/records" action="返回记录" />} />
        <Route path="/settings" element={<RouteStatus title="设置" message="设置项暂不可用。" destination="/settings/about" action="免责声明" />} />
        <Route path="/settings/about" element={<Disclaimer client={client} />} />
        <Route path="*" element={<RouteStatus title="页面不可用" message="无法打开此页面。" destination="/home" action="返回首页" />} />
      </Routes>
    </AppShell>
  );
}

export function App(props: AppProps) {
  const [accepted, setAccepted] = useState(hasAcceptedDisclaimer);

  return (
    <BrowserRouter>
      {accepted ? <MainRoutes {...props} /> : (
        <AppShell navigation={false}>
          <Disclaimer client={props.client} onAccept={() => setAccepted(true)} />
        </AppShell>
      )}
    </BrowserRouter>
  );
}
