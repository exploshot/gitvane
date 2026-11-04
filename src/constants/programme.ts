import type { RepositoryUnavailableReason } from '@/types/generated/bindings'
import type { RepositoryUnavailableReason as RepositoryUnavailableView } from '@/constants/repositoryUnavailable'

export const PROGRAMME_REPOSITORY_UNAVAILABLE = {
  missing: 'path',
  invalidRepository: 'repository',
  permissionDenied: 'path',
} as const satisfies Record<RepositoryUnavailableReason, RepositoryUnavailableView>

export const PROGRAMME_COPY = {
  control: 'Programme approval',
  programme: 'Programme',
  selectProgramme: 'Select a programme',
  selectPr: 'Select a PR',
  listAction: 'Load programmes',
  loadAction: 'Load programme approval',
  decisionSummary: 'Decision summary',
  noDecisions: 'No decisions recorded',
  unanswered: 'No current answer',
  steps: 'Implementation steps',
  verification: 'Verification checks',
  confirm: 'I approve this plan, verification checks, and the decisions shown above.',
  approvalStates: { pending: 'Pending approval', changed: 'Changed — review and approve again', approved: 'Approved' },
  prKey: 'PR key',
  revision: 'Programme revision',
  contentHash: 'Content being approved',
  targetBranch: 'Target branch',
  approveAction: 'Approve PR',
  startAction: 'Start approved build',
  refreshAction: 'Refresh queued builds',
  build: (key: string) => `Build ${key}`,
  approve: (key: string) => `Approve ${key}`,
  failure: 'Programme build failed',
} as const
