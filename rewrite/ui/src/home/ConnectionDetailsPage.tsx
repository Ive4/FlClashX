import { Link } from 'react-router';

import { Button } from '../components/ui/button';
import { BrandLogo } from '../components/ui';
import { Card } from '../components/ui/card';
import { PageTitle } from '../shell/AppShell';
import { errorMessage } from '../shell/errors';
import type { RuntimeFeed } from '../shell/runtime-feed';
import { modeLabels, takeoverItems, takeoverLabels, takeoverStatusLabels } from './connection-state';

export function ConnectionDetailsPage({ feed }: { feed: RuntimeFeed }) {
  const snapshot = feed.snapshot;
  const issues = snapshot?.state.config.latestApply?.issues ?? [];
  const error = snapshot?.state.phase.kind === 'failed' ? snapshot.state.phase.error : null;
  const takeover = snapshot ? takeoverItems(snapshot) : [];
  const activeTakeover = takeover
    .filter(({ name, status }) => name !== 'localListener' && status === 'on')
    .map(({ name }) => takeoverLabels[name]);
  const partial = feed.kind === 'live' && activeTakeover.length > 0
    && takeover.some(({ name, status }) => name !== 'localListener' && status === 'failed');

  return (
    <>
      <PageTitle>连接详情</PageTitle>
      <div className="ios-stack">
        {feed.kind === 'offline' && <p className="text-error" role="alert">宿主暂不可用，以下为上次读取的数据。</p>}
        {snapshot && (
          <Card className="space-y-3 px-4 py-3">
            <div className="flex items-center gap-3">
              <BrandLogo />
              <h2 className="text-xl font-semibold">网络接管</h2>
            </div>
            <p className="text-muted">{modeLabels[snapshot.state.core.mode]}</p>
            <dl className="divide-y divide-divider">
              {takeover.map(({ name, status }) => (
                <div key={name} className="flex flex-wrap justify-between gap-2 py-2">
                  <dt>{takeoverLabels[name]}</dt>
                  <dd className={status === 'failed' ? 'font-semibold text-error' : 'text-muted'}>
                    {takeoverStatusLabels[status]}
                  </dd>
                </div>
              ))}
            </dl>
            {partial && (
              <div className="space-y-1 text-muted">
                <p>请检查接管失败项的系统授权，再从首页关闭并重新打开连接。</p>
                <p>关闭连接会同时停止已生效的 {activeTakeover.join('、')}。</p>
              </div>
            )}
            {error && <p className="text-error">{errorMessage(error)}</p>}
          </Card>
        )}
        {issues.length > 0 && (
          <Card className="space-y-2 px-4 py-3">
            <h2 className="text-xl font-semibold">配置生效错误</h2>
            <ul className="list-inside list-disc text-error">
              {[...new Set(issues.map(errorMessage))].map((message) => <li key={message}>{message}</li>)}
            </ul>
          </Card>
        )}
        <Card className="space-y-2 px-4 py-3">
          <h2 className="text-xl font-semibold">出站 IP 与服务探测</h2>
          <p className="text-muted">当前宿主暂未提供探测数据。</p>
        </Card>
        <Button asChild variant="outline"><Link to="/home">返回首页</Link></Button>
      </div>
    </>
  );
}
