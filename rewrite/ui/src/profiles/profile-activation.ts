import type { ActiveConfig, AppError, ApplyReceipt, ProfileId, ReadRequest } from '../api/generated';

export const profileListRequest = { kind: 'profiles', query: { kind: 'list' } } satisfies ReadRequest;

export function currentProfileId(config?: ActiveConfig): ProfileId | undefined {
  if (!config?.runningRevision) return;
  const { activeSourceIds, primaryProfile } = config;
  return primaryProfile && activeSourceIds.includes(primaryProfile) ? primaryProfile : activeSourceIds[0];
}

export function skippedProfileIssues(receipt?: ApplyReceipt | null): Map<ProfileId, AppError> {
  const skipped = new Map<ProfileId, AppError>();
  if (!receipt || receipt.savedRevision !== receipt.runningRevision || !receipt.issues.length) return skipped;
  const activeIds = new Set(receipt.activeSourceIds);
  for (const issue of receipt.issues) {
    const id = issue.profile_id;
    if (id && !activeIds.has(id) && !skipped.has(id)) skipped.set(id, issue);
  }
  return skipped;
}
