import type { MultiplanUnavailableKind } from '@/constants/multiplanRepository'
import type { RepositoryUnavailableReason as RepositoryUnavailableView } from '@/constants/repositoryUnavailable'

export const MULTIPLAN_REPOSITORY_UNAVAILABLE = {
  notOpenedLocally: 'repository',
  missing: 'path',
  invalidRepository: 'repository',
  permissionDenied: 'path',
  remoteHostUnreachable: 'repository',
} as const satisfies Record<MultiplanUnavailableKind, RepositoryUnavailableView>

export const MULTIPLAN_TAB = 'multiplan'
export const MULTIPLAN_SECTIONS = ['multiplan', 'dependencies'] as const
export const MULTIPLAN_COPY = {
  control: 'Multiplan approval',
  selectPr: 'Select a PR',
  loadAction: 'Load multiplan approval',
  decisionSummary: 'Decision summary',
  noDecisions: 'No decisions recorded',
  unanswered: 'No current answer',
  steps: 'Implementation steps',
  verification: 'Verification checks',
  confirm: 'I approve this plan, verification checks, and the decisions shown above.',
  approvalStates: { pending: 'Pending approval', changed: 'Changed — review and approve again', approved: 'Approved' },
  prKey: 'PR key',
  revision: 'Multiplan revision',
  contentHash: 'Content being approved',
  targetBranch: 'Target branch',
  approveAction: 'Approve PR',
  startAction: 'Start approved build',
  refreshAction: 'Refresh queued builds',
  build: (key: string) => `Build ${key}`,
  approve: (key: string) => `Approve ${key}`,
  failure: 'Multiplan build failed',
  title: 'Multiplan',
  dependencies: 'Dependencies',
  select: 'Multiplan',
  empty: 'No multiplans',
  create: 'Create empty multiplan',
  createFromStack: 'Create multiplan from stack',
  stack: 'Stack',
  noStacks: 'No stacks available',
  nearby: 'Not in this multiplan',
  nearbyEmpty: 'No nearby open PRs',
  nearbySearch: 'Key, title or repository',
  add: 'Add to multiplan',
  repositoryFilter: 'Repository',
  allRepositories: 'All repositories',
  addSelected: (count: number) => `Add selected (${count})`,
  addSelectedNone: 'Select at least one PR to add',
  addSelectedBusy: 'Another multiplan change is in progress',
  selectCandidate: (key: string) => `Select ${key}`,
  bulkAdd: 'Add selected PRs',
  createNameRequired: 'Enter a multiplan name to create it',
  approveNeedsPr: 'Select a PR to approve',
  approveCycle: 'Resolve the blocking cycle before approving',
  approveNeedsConfirmation: 'Tick the confirmation to approve',
  approveAlready: 'This PR is already approved',
  approveBranch: (prefix: string) => `Target branch must start with ${prefix}`,
  approveUnavailable: 'The repository is unavailable',
  name: 'Multiplan name',
  refresh: 'Refresh',
  loading: 'Load multiplan',
  saving: 'Save multiplan',
  failed: 'Multiplan operation failed',
  invalidSelection: 'The selected multiplan PR is unavailable.',
  invalidQuestion: 'The selected question is unavailable. Refresh the multiplan.',
  invalidSnapshot: 'The multiplan snapshot is invalid.',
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

export const MULTIPLAN_GUIDE_STORAGE_KEY = 'gc.multiplan.guideDismissed'

export const MULTIPLAN_GUIDE = {
  persistenceFailed: 'Could not save the guidance preference',
  title: 'How multiplans work',
  help: 'How multiplans work',
  hide: 'Hide guidance',
  steps: [
    { id: 'add', heading: 'Add PRs', detail: 'Open the Multiplan tab and use Not in this multiplan to add open PRs from your connected repositories.' },
    { id: 'dependencies', heading: 'Set dependencies', detail: 'Open the Dependencies tab to see which PRs block others. Resolve any blocking cycle before approving.' },
    { id: 'approve', heading: 'Approve', detail: 'Select a PR, answer its open questions, then use Multiplan approval to approve the plan and verification checks. A changed PR needs a new approval.' },
    { id: 'window', heading: 'Build window', detail: 'Approved PRs build only inside the build window. Set its time zone, hours and days in the header; outside it, approved PRs wait as ready to build.' },
  ],
} as const

export const MULTIPLAN_WINDOW_DEFAULT_START = '23:00'
export const MULTIPLAN_WINDOW_DEFAULT_DAYS = [0, 1, 2, 3, 4, 5, 6]
