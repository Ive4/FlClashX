import { useMemo, useState } from 'react';

import type { AppClient } from '../api/bridge';
import type { ProfileSummary, ReadRequest, SessionId } from '../api/generated';
import { isAppError } from '../api/generated.validators';
import { Button, DocumentPreview, IosSheet } from '../components/ui';
import { profileSourceError } from '../shell/errors';
import { useAppRead } from '../shell/use-app-read';

export function ProfilePreviewSheet({ client, profile, session, enabled, onClose }: {
  client: AppClient;
  profile: ProfileSummary;
  session: SessionId;
  enabled: boolean;
  onClose: () => void;
}) {
  const { id, draftRevision } = profile;
  const request = useMemo<ReadRequest>(() => ({
    kind: 'profiles', query: { kind: 'preview', id, revision: draftRevision },
  }), [id, draftRevision]);
  const [refresh, setRefresh] = useState(0);
  const response = useAppRead(client, request, session, { enabled, refresh });
  const preview = response.kind === 'success' && response.reply.kind === 'profiles' && response.reply.reply.kind === 'preview'
    ? response.reply.reply.preview : undefined;
  const error = response.kind === 'error' ? response.error : null;
  const conflicted = isAppError(error) && error.code === 'version_conflict';
  return (
    <IosSheet title="运行配置预览" onClose={onClose}>
      <DocumentPreview format="YAML" title={profile.label}>
        {preview ? <>
          <p className="ios-detail">根据此订阅和当前设置生成。凭据和链接已隐藏。</p>
          <textarea aria-label="生成后的配置" className="ios-field resize-y font-mono" rows={12} wrap="soft"
            spellCheck={false} readOnly value={preview.redactedYaml} />
          {preview.issues.map((issue, index) => <p className="text-error wrap-anywhere" key={index}>
            {profileSourceError(issue)}
          </p>)}
        </> : response.kind === 'error' ? <>
          <p role="alert" className="text-error">{conflicted ? '订阅已变化，请关闭并重新打开预览。'
            : isAppError(error) && error.field === 'previewBusy' ? '正在生成另一份预览，请重试。'
              : profileSourceError(error)}</p>
          {!conflicted && <Button variant="outline" disabled={!enabled} onClick={() => setRefresh((value) => value + 1)}>重试</Button>}
        </> : <p className="ios-detail" role="status">{enabled ? '正在生成预览' : '已断开宿主连接'}</p>}
      </DocumentPreview>
    </IosSheet>
  );
}
