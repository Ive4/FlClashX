import { useMemo, useRef } from 'react';

import type { AppClient } from '../api/bridge';
import type { ProfileSummary, ReadRequest, SessionId } from '../api/generated';
import { IosSheet } from '../components/ui/ios-sheet';
import { useAppRead } from '../shell/use-app-read';
import { GroupsForm } from './ProfileGroupsSheet';
import { ProfileRuleProvidersForm } from './ProfileRuleProvidersForm';
import { ProfileRulesForm } from './ProfileRulesForm';

export const profileSections = {
  groups: '编辑代理组',
  rules: '编辑规则',
  subRules: '编辑子规则',
  ruleProviders: '编辑规则提供者',
} as const;
export type ProfileSection = keyof typeof profileSections;
export const profileSectionOrder = ['groups', 'rules', 'subRules', 'ruleProviders'] satisfies ProfileSection[];

export function ProfileStructuredSheet({ client, profile, section, session, enabled, onSaved, onClose }: {
  client: AppClient; profile: ProfileSummary; session: SessionId; enabled: boolean;
  section: ProfileSection; onSaved: () => void; onClose: () => void;
}) {
  const request = useMemo<ReadRequest>(() => ({ kind: 'profiles', query: { kind: 'detail', id: profile.id } }), [profile.id]);
  const read = useAppRead(client, request, `${session}:${profile.id}`, { enabled });
  const detail = read.kind === 'success' && read.reply.kind === 'profiles' && read.reply.reply.kind === 'detail'
    ? read.reply.reply.detail : null;
  const busy = useRef(false);
  let content;
  if (detail && detail.draft.format === 'yaml' && !detail.issues.length) {
    const props = { client, enabled, detail, onSaved, onBusy: (value: boolean) => { busy.current = value; } };
    const key = detail.summary.draftRevision;
    switch (section) {
      case 'groups': content = <GroupsForm key={key} {...props} />; break;
      case 'ruleProviders': content = <ProfileRuleProvidersForm key={key} {...props} />; break;
      case 'rules':
      case 'subRules': content = <ProfileRulesForm key={key} scope={section} {...props} />; break;
    }
  } else {
    content = detail || read.kind === 'error'
      ? <p role="alert" className="text-error">无法读取可编辑的 YAML 配置。</p>
      : <p role="status" className="ios-detail">{enabled ? '正在读取配置' : '宿主暂不可用'}</p>;
  }
  return <IosSheet title={profileSections[section]} onClose={() => { if (!busy.current) onClose(); }}>{content}</IosSheet>;
}
