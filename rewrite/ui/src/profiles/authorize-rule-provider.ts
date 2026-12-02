import { newRequestId, type AppClient } from '../api/bridge';
import type { RuleProviderFileTarget } from '../api/generated';

export async function authorizeRuleProvider(client: AppClient, target: RuleProviderFileTarget, current: () => boolean) {
  const selected = await client.write({
    requestId: newRequestId(), action: { kind: 'native', action: { kind: 'selectRuleProviderFile', target } },
  });
  if (!current() || selected.kind !== 'native' || selected.reply.kind !== 'file' || !selected.reply.grant) return false;
  const saved = await client.write({
    requestId: newRequestId(), action: { kind: 'profiles', action: {
      kind: 'saveRuleProviderFile', target, grant: selected.reply.grant,
    } },
  });
  return current() && saved.kind === 'profiles' && saved.reply.kind === 'saveDraft';
}
