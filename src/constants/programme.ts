export const PROGRAMME_COPY = {
  control: 'Programme approval',
  programmeId: 'Programme ID',
  prKey: 'PR key',
  revision: 'Programme revision',
  contentHash: 'Approved content hash',
  targetBranch: 'Target branch',
  approveAction: 'Approve PR',
  startAction: 'Start approved build',
  refreshAction: 'Refresh queued builds',
  build: (key: string) => `Build ${key}`,
  approve: (key: string) => `Approve ${key}`,
  failure: 'Programme build failed',
} as const
