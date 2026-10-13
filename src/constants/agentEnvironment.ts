export const AGENT_ENVIRONMENT_SNAPSHOT_KEY_PATTERN = /^[0-9a-f]{64}$/

export const AGENT_ENVIRONMENT_COPY = {
  title: 'Agent environment',
  configured: 'Configured',
  unconfigured: 'No agent.yaml at the current revision',
  cached: 'Snapshot ready',
  uncached: 'Setup required on the next task',
  snapshotKey: 'Snapshot key',
  cache: (entries: number, bytes: number, budget: number) => `${entries} snapshots · ${bytes} / ${budget} bytes`,
  refresh: 'Refresh',
  rebuild: 'Rebuild on next task',
  prune: 'Prune snapshots',
  loadFailed: 'Could not load the agent environment.',
  rebuildFailed: 'Could not invalidate the agent environment snapshot.',
  pruneFailed: 'Could not prune agent environment snapshots.',
  invalidResponse: 'Invalid agent environment response.',
  progressLoad: 'Loading agent environment',
  progressRebuild: 'Invalidating agent environment snapshot',
  progressPrune: 'Pruning agent environment snapshots',
} as const
