import { useState } from 'react';
import { Link } from 'react-router';

import { newRequestId, type AppClient } from '../api/bridge';
import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { BrandLogo } from '../components/ui';
import { PageTitle } from './AppShell';
import { errorMessage } from './errors';

const storageKey = 'flclashx.disclaimer';
const version = '1';

export function hasAcceptedDisclaimer() {
  try {
    return localStorage.getItem(storageKey) === version;
  } catch {
    return false;
  }
}

export function Disclaimer({ client, onAccept }: { client: AppClient; onAccept?: () => void }) {
  const [error, setError] = useState<string>();
  const [exiting, setExiting] = useState(false);

  function accept() {
    try {
      localStorage.setItem(storageKey, version);
    } catch {
      setError('无法在此设备保存确认，请检查存储权限。');
      return;
    }
    onAccept?.();
  }

  async function exit() {
    setError(undefined);
    setExiting(true);
    try {
      await client.write({ requestId: newRequestId(), action: { kind: 'native', action: { kind: 'exit' } } });
    } catch (reason) {
      setError(`${errorMessage(reason)}。你可以关闭此窗口退出。`);
    } finally {
      setExiting(false);
    }
  }

  return (
    <>
      <PageTitle>免责声明</PageTitle>
      <Card className="space-y-4 p-4">
        <BrandLogo variant="wordmark" alt="FClash" />
        <p className="text-muted">版本 {version}</p>
        <section className="space-y-1">
          <h2 className="text-xl font-semibold">软件性质</h2>
          <p>FClash 是开源网络代理客户端，提供配置管理、规则分流与流量转发。本软件自身不提供代理服务器、节点、订阅或网络接入服务。</p>
        </section>
        <section className="space-y-1">
          <h2 className="text-xl font-semibold">使用与第三方配置</h2>
          <p>请依法使用。你需要自行判断所导入订阅、节点和配置的来源及安全性，并对使用行为及其后果负责。</p>
        </section>
        <section className="space-y-1">
          <h2 className="text-xl font-semibold">担保与许可</h2>
          <p>软件按现状提供。软件的使用、修改与分发适用 GPL-3.0，第三方组件遵循各自的许可。</p>
        </section>
        {error && <p role="alert" className="text-error">{error}</p>}
        {onAccept ? (
          <div className="flex flex-wrap gap-2">
            <Button onClick={accept} disabled={exiting}>同意并继续</Button>
            <Button variant="outline" onClick={() => void exit()} disabled={exiting}>退出应用</Button>
          </div>
        ) : <Button asChild variant="outline"><Link to="/settings">返回设置</Link></Button>}
      </Card>
    </>
  );
}
