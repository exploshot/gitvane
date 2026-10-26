import type { ProviderCapability, ProviderCompatibilityVerdict } from '@/types/generated/bindings'
import { SECONDS_PER_MINUTE } from '@/constants/time'

export const PROVIDER_COPY = {
  gitLabVerdictSource: 'Pull request inbox',
  gitLabVerdictUnavailable: 'GitLab per-reviewer review verdicts are not yet synced.',
  accountMenu: 'Connected Git host account',
  accountMenuFor: (login: string) => `Connected Git host account: ${login}`,
  manageAccounts: 'Manage Git host accounts',
  accountInitials: (login: string) => login.slice(0, 2).toUpperCase(),
  accountWebOrigin: (origin: string) => {
    const url = new URL(origin)
    const path = url.pathname.replace(/\/$/, '')
    return `${url.origin}${path}`
  },
  unavailableAccount: 'Saved account unavailable',
  accountRestoreFailed: 'Could not restore this saved account.',
  retryAccounts: 'Retry saved accounts',
  restoringAccounts: 'Restoring saved accounts…',
  title: 'Pull requests', connectTitle: 'Connect an account', connect: 'Connect account',
  loading: 'Connecting…',
  github: 'GitHub', gitlab: 'GitLab', cloud: 'Cloud', selfHosted: 'Self-hosted',
  provider: 'Provider', hosting: 'Hosting', apiOrigin: 'API URL', webOrigin: 'Web URL',
  token: 'Access token', tokenKind: 'Token type', personal: 'Personal access token', oauth: 'OAuth access token',
  tokenHelp: 'Use a token with repository read access and permission to submit reviews. Tokens are saved in the OS keychain.',
  transport: 'Connection options', proxy: 'Proxy URL', ca: 'Trusted CA certificate (PEM)',
  account: 'Account', addAccount: 'Add account', disconnect: 'Disconnect',
  noAccounts: 'Connect a GitHub or GitLab account to load repository issues and pull requests.',
  refresh: 'Refresh', back: 'Back to requests', more: 'Load more',
  files: 'Files changed', comments: 'Review comments', checks: 'Checks',
  checkFailure: (name: string, outcome: string) => `${name}: ${outcome}`,
  description: 'Description',
  noComments: 'No review comments.', noChecks: 'No checks reported for this head.',
  otherChecks: 'Other checks', providerStatusChecks: 'Provider status checks', ciTrends: 'CI trends',
  checkCount: (count: number) => `${count} checks`,
  checkStateCount: (state: string, count: number) => `${count} ${state}`,
  checkDuration: (seconds: number) => seconds < SECONDS_PER_MINUTE ? `${seconds}s` : `${Math.floor(seconds / SECONDS_PER_MINUTE)}m ${seconds % SECONDS_PER_MINUTE}s`,
  checkFinished: (date: string) => `Finished ${date}`,
  openJobLog: 'Open job log', closeJobLog: 'Close job log', jobLogLoading: 'Loading job log…',
  jobLogFailed: 'Could not load the job log.', jobLogMismatch: 'The provider returned a different job log.',
  jobLogUnavailable: 'Job log unavailable',
  jobLogTruncated: 'This log was truncated by the provider.',
  draft: 'Draft', fork: 'From a fork', resolved: 'Resolved', outdated: 'Outdated',
  review: 'Submit a review', reviewBody: 'Review comment', comment: 'Comment', approve: 'Approve', requestChanges: 'Request changes',
  submit: 'Submit review', submitting: 'Submitting…', confirmed: 'Review submitted',
  uncertain: 'Submission not confirmed. Check the provider before retrying.',
  gitlabApproval: 'GitLab approvals do not include a comment. Submit your comment separately before approving.',
  openProvider: 'Open in provider', closeConnect: 'Close connection form',
  connectFailed: 'Could not connect the account.', operationFailed: 'Provider operation failed.',
  operationFailedTitle: 'Provider operation failed',
  pageLimit: 'The page limit was reached. Narrow the selection or open the provider.',
  reviewUnavailable: 'This account does not have permission for that review action.',
  emptyReview: 'Enter a review comment.', head: 'Head',
  closed: 'closed', merged: 'merged', locked: 'locked', open: 'open',
  signInGithub: 'Sign in with GitHub', signInGitlab: 'Sign in with GitLab',
  signInMismatch: 'The sign-in response belongs to another attempt. Retry or cancel this sign-in.',
  signInTitle: 'Sign in', signInHelp: 'GitVane opens your browser to authorise this device. Tokens are saved in the OS keychain.',
  signInOpening: 'Opening your browser…', signInWaiting: 'Waiting for your approval…',
  signInExchanging: 'Finishing sign-in…', signInConnected: 'Account connected.',
  signInCancelled: 'Sign-in cancelled.', signInCancel: 'Cancel sign-in',
  signInCode: 'Enter this code in your browser', signInLink: 'Verification page',
  signInCopyCode: 'Copy code',
  signInCodeHelp: 'GitHub asks for this one-time code. GitVane never shows your access token.',
  signInBrowserFailed: 'GitVane could not open your browser. Open the verification page manually.',
  signInUnavailable: 'Sign-in is not configured in this build.',
  signInUnavailableHelp: 'This build has no public OAuth client identifier. Set it before building, then reopen this dialog.',
  signInScopes: 'Requested permissions', signInReadOnly: 'Read-only (no review comments or approvals)',
  signInFull: 'Full review access', signInScopeLabel: 'GitLab access level',
  signInExpires: 'Expires in', signInSeconds: 's',
  signInOpenVerification: 'Open verification page',
  signInCopied: 'Copied — paste it in the browser.',
  signInCopyFailed: 'Could not copy the code automatically. Copy it manually.',
  signInExpired: 'This code expired.', signInRetry: 'Get a new code',
  signInAccountInUse: 'This account is already signed in. Disconnect it before signing in again.',
  advanced: 'Advanced: connect with a token',
  compatibilityVerdict: {
    compatible: (minimum: string) => `Supported (minimum ${minimum})`,
    belowMinimum: (minimum: string) => `Below the supported minimum ${minimum}`,
    unverified: (minimum: string) => `Version not disclosed; minimum ${minimum} not verified`,
  } satisfies Record<ProviderCompatibilityVerdict, (minimum: string) => string>,
  unavailableCapabilities: 'Not available on this server: ',
  capabilitySeparator: ', ',
} as const

export const PROVIDER_CAPABILITY_LABELS = {
  repositoryDiscovery: 'repository discovery',
  changeRequestList: 'pull or merge request listing',
  changeRequestSync: 'pull or merge request cloud sync page',
  changeRequestDetail: 'pull or merge request detail',
  changeRequestDiff: 'pull or merge request diff',
  forkRelationship: 'fork relationship',
  draftChangeRequest: 'draft pull or merge request',
  reviewThreads: 'inline review threads',
  reviewSummaries: 'review summaries',
  reviewSubmission: 'review submission',
  inlineComment: 'inline comment',
  approvals: 'approval rules',
  checkRuns: 'check runs',
  commitStatuses: 'commit statuses',
  pipelines: 'pipelines',
  serverVersionReport: 'server version report',
  jobLogs: 'job logs',
  teamMembership: 'viewer team membership',
  nativeStacks: 'native stacked pull request API',
} as const satisfies Record<ProviderCapability, string>

export const PROVIDER_ACCOUNT_LOAD_TOAST_KEY = 'provider-accounts-load'

export const PROVIDER_BRAND_COLORS = {
  gitHub: 'currentColor',
  gitLab: '#fc6d26',
} as const

export const PROVIDER_ENDPOINTS = {
  gitHub: { api: 'https://api.github.com', web: 'https://github.com' },
  gitLab: { api: 'https://gitlab.com/api/v4', web: 'https://gitlab.com' },
} as const

export const PROVIDER_PAGE_LIMIT = 20
export const PROVIDER_JOB_LOG_UNAVAILABLE_CODE = 'provider_job_log_unavailable'
export const PROVIDER_FAILURE_CHECK_OUTCOMES = new Set(['failure', 'failed', 'timed_out', 'action_required', 'error'])
export const PROVIDER_CHECK_STATE_ORDER = ['failure', 'pending', 'success', 'skipped', 'cancelled'] as const

export const PROVIDER_SIGN_IN_POLL = {
  defaultSeconds: 5,
  minimumSeconds: 1,
  maximumSeconds: 60,
} as const

export const PROVIDER_SIGN_IN_ACTIVE = ['idle', 'opening', 'waiting', 'exchanging'] as const

export const PROVIDER_SIGN_IN_COUNTDOWN_TICK_MS = 1000
export const PROVIDER_SIGN_IN_CODE_COPY_TASK_KEY = 'copy-sign-in-code'
export const PROVIDER_ACCOUNTS_RESTORED_EVENT = 'provider-accounts-restored'
