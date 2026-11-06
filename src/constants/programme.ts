import type { RepositoryUnavailableReason } from '@/types/generated/bindings'
import type { RepositoryUnavailableReason as RepositoryUnavailableView } from '@/constants/repositoryUnavailable'

export const PROGRAMME_REPOSITORY_UNAVAILABLE = {
  missing: 'path',
  invalidRepository: 'repository',
  permissionDenied: 'path',
} as const satisfies Record<RepositoryUnavailableReason, RepositoryUnavailableView>

export const PROGRAMME_TAB = 'programme'
export const PROGRAMME_SECTIONS = ['programme', 'dependencies'] as const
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
  title: 'Programme',
  dependencies: 'Dependencies',
  select: 'Programme',
  empty: 'No programmes',
  create: 'Create empty programme',
  createFromStack: 'Create programme from stack',
  stack: 'Stack',
  noStacks: 'No stacks available',
  nearby: 'Not in this programme',
  nearbyEmpty: 'No nearby open PRs',
  nearbySearch: 'Key, title or repository',
  add: 'Add to programme',
  unavailable: 'Repository unavailable',
  name: 'Programme name',
  refresh: 'Refresh',
  loading: 'Load programme',
  saving: 'Save programme',
  failed: 'Programme operation failed',
  invalidSelection: 'The selected programme PR is unavailable.',
  invalidQuestion: 'The selected question is unavailable. Refresh the programme.',
  invalidSnapshot: 'The programme snapshot is invalid.',
  cycle: 'Blocking cycle',
  window: 'Build window',
  zone: 'Time zone',
  start: 'Start',
  end: 'End',
  days: 'Days',
  enabled: 'Enabled',
  save: 'Save',
  cancel: 'Cancel',
  noWindow: 'No build window',
  weekdays: ['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'],
  totals: (prs: number, repositories: number, approvals: number) => `${prs} PRs · ${repositories} repositories · ${approvals} approved`,
} as const

export const PROGRAMME_GUIDE = {
  title: 'How programmes work',
  help: 'How programmes work',
  hide: 'Hide guidance',
  steps: [
    { id: 'add', heading: 'Add PRs', detail: 'Open the Programme tab and use Not in this programme to add open PRs from your connected repositories.' },
    { id: 'dependencies', heading: 'Set dependencies', detail: 'Open the Dependencies tab to see which PRs block others. Resolve any blocking cycle before approving.' },
    { id: 'approve', heading: 'Approve', detail: 'Select a PR, answer its open questions, then use Programme approval to approve the plan and verification checks. A changed PR needs a new approval.' },
    { id: 'window', heading: 'Build window', detail: 'Approved PRs build only inside the build window. Set its time zone, hours and days in the header; outside it, approved PRs wait as ready to build.' },
  ],
} as const

export const PROGRAMME_WINDOW_DEFAULT_START = '23:00'
export const PROGRAMME_WINDOW_DEFAULT_DAYS = [0, 1, 2, 3, 4, 5, 6]
