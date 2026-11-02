import type { IconName } from '@/constants/shell'
import { pluralize } from '@/utils/pluralize'
import { PR_AUTO_SYNC_COPY } from '@/constants/pullRequestAutoSync'
import { UI_LOCALE } from '@/constants/locale'
import type { AgentSettingsStatus } from '@/types/generated/bindings'

export type SettingsSectionId =
  | 'general'
  | 'appearance'
  | 'keyboard'
  | 'engine'
  | 'signing'
  | 'worktrees'
  | 'accounts'
  | 'agents'
  | 'providers'
  | 'sandboxing'
  | 'storage'
  | 'performance'
  | 'about'

export type SettingsGroupId = 'application' | 'git' | 'connections' | 'orchestration' | 'system'

export interface SettingsSection {
  id: SettingsSectionId
  label: string
  group: SettingsGroupId
}

export const SETTINGS_GROUPS = [
  { id: 'application', label: 'Application' },
  { id: 'git', label: 'Git' },
  { id: 'connections', label: 'Connections' },
  { id: 'orchestration', label: 'Orchestration' },
  { id: 'system', label: 'System' },
] as const satisfies readonly { id: SettingsGroupId; label: string }[]

export const SETTINGS_SECTIONS = [
  { id: 'general', label: 'General', group: 'application' },
  { id: 'appearance', label: 'Appearance', group: 'application' },
  { id: 'keyboard', label: 'Keyboard', group: 'application' },
  { id: 'engine', label: 'Engine & remotes', group: 'git' },
  { id: 'signing', label: 'Commit signing', group: 'git' },
  { id: 'worktrees', label: 'Worktrees', group: 'git' },
  { id: 'accounts', label: 'Git host accounts', group: 'connections' },
  { id: 'agents', label: 'Agents & MCP', group: 'orchestration' },
  { id: 'providers', label: 'Model providers', group: 'orchestration' },
  { id: 'sandboxing', label: 'Sandboxing', group: 'orchestration' },
  { id: 'storage', label: 'Storage & cache', group: 'system' },
  { id: 'performance', label: 'Performance', group: 'system' },
  { id: 'about', label: 'About', group: 'system' },
] as const satisfies readonly SettingsSection[]

export const DEFAULT_SETTINGS_SECTION: SettingsSectionId = 'general'

export const SETTINGS_ICON: IconName = 'settings'

export const SETTINGS_SHORTCUT_KEY = ','

export const FIRST_PERSIST_GENERATION = 0
export const FIRST_SESSION_COUNT_SEQUENCE = 0
export const MIN_UI_FONT_SIZE_PX = 12
export const MAX_UI_FONT_SIZE_PX = 18
export const DEFAULT_UI_FONT_SIZE_PX = 13
export const MIN_INTERFACE_SCALE_PERCENT = 80
export const MAX_INTERFACE_SCALE_PERCENT = 200
export const DEFAULT_INTERFACE_SCALE_PERCENT = 100
export const INTERFACE_SCALE_STEP_PERCENT = 10
export const INTERFACE_SCALE_EVENT = 'gc-interface-scale'

export const SETTINGS_COPY = {
  prAutoSyncLabel: PR_AUTO_SYNC_COPY.label,
  prAutoSyncHint: PR_AUTO_SYNC_COPY.description,
  title: 'Settings',
  retrySession: 'Retry workspace session',
  back: 'Close settings',
  open: 'Open settings',
  loading: 'Loading settings…',
  saving: 'Saving…',
  saveFailed: 'Could not save the setting.',
  loadFailed: 'Could not load settings.',
  storeFailed: 'Could not load storage details.',
  identityFailed: 'Could not load application details.',
  restoreSessionLabel: 'Restore the previous session on launch',
  restoreSessionHint: 'Reopens the tabs that were open when GitVane last closed.',
  densityLabel: 'Interface density',
  densityHint: 'Adjusts the shell, tab strip, navigation rail and settings row spacing.',
  themeLabel: 'Color theme',
  themeHint: 'Choose a light or dark appearance, or follow your system preference.',
  accentLabel: 'Accent colour',
  accentHint: 'Colours used for selection, focus and actions.',
  fontSizeLabel: 'UI font size',
  fontSizeHint: `Adjust interface text from ${MIN_UI_FONT_SIZE_PX} to ${MAX_UI_FONT_SIZE_PX} pixels.`,
  interfaceScaleLabel: 'Interface scale',
  interfaceScaleHint: `Scale the entire interface from ${MIN_INTERFACE_SCALE_PERCENT}% to ${MAX_INTERFACE_SCALE_PERCENT}%.`,
  contentWidthLabel: 'Content width',
  contentWidthHint: 'Choose a full-width or narrower reading layout.',
  previewTitle: 'Appearance preview',
  previewText: 'Review changes in a layout that feels comfortable to read.',
  previewAction: 'Preview action',
  keyboardHint: 'Select a shortcut and press a key combination to change it.',
  sessionSaveSource: 'Workspace session save',
  sessionSaveFailed: 'Could not save the workspace session.',
  sessionRestoreSource: 'Workspace session restore',
  sessionRestoreFailed: 'Could not restore the workspace session.',
  sessionInvalid: 'The saved workspace session contains an invalid tab.',
  sessionRestoredTabUnavailable: 'A restored repository tab is unavailable.',
  sessionReadFailed: 'Could not read the saved session for Settings',
  retrySessionRead: 'Retry reading saved session',
  unavailableTitle: 'Not available yet',
  unknownSection: 'Settings section unavailable',
  unknownSectionReason: 'This settings section is not registered.',
  unavailableReason: 'This feature is coming soon.',
  soonBadge: 'Soon',
  storeFile: 'Cache file',
  storeSchema: 'Schema version',
  storeGraphRows: 'Commit graph cache rows',
  storeViewRows: 'Worktree view state rows',
  storeSettingsRows: 'Settings rows',
  storeSessionRows: 'Saved session records',
  aboutName: 'Application',
  aboutVersion: 'Version',
} as const

export const SETTINGS_TOAST_KEYS = {
  load: 'settings-load',
  save: 'settings-save',
  identityRead: 'settings-identity-read',
  sessionSave: 'settings-session-save',
  sessionRestore: 'settings-session-restore',
  sessionRead: 'settings-session-read',
  agentStatus: 'settings-agent-status',
} as const

export const SETTINGS_VALIDATION_MESSAGE_IDENTITY = {
  numeric: (section: 'performance' | 'sandboxing', key: string) => `settings-validation:${section}:${key}`,
  agents: 'settings-validation:agents',
  keyboard: (id: string) => `settings-validation:keyboard:${id}`,
} as const

export const NUMERIC_SETTING_COPY = {
  reset: 'Reset to default',
  invalid: 'Enter a valid number.',
  rangeHint: (minimum: string, maximum: string, defaultValue: string) => `${minimum}–${maximum} · default ${defaultValue}`,
} as const

export const NUMERIC_SETTING_UNITS = {
  bytes: { singular: 'B', plural: 'B' },
  mebibytes: { singular: 'MiB', plural: 'MiB' },
  gibibytes: { singular: 'GiB', plural: 'GiB' },
  seconds: { singular: 's', plural: 's' },
  minutes: { singular: 'min', plural: 'min' },
  hours: { singular: 'h', plural: 'h' },
  milliseconds: { singular: 'ms', plural: 'ms' },
  cores: { singular: 'core', plural: 'cores' },
  count: { singular: '', plural: '' },
} as const
export const NUMERIC_SETTING_GROUPING_LOCALE = 'en-US'

export const AGENT_SETTINGS_MIN_CONCURRENCY = 1
export const AGENT_SETTINGS_MAX_CONCURRENCY = 16
export const AGENT_SETTINGS_DEFAULT_CONCURRENCY = 4
export const AGENT_MODEL_MAX_BYTES = 256
export const AGENT_CONCURRENCY_CONTROL_ID = 'agent-concurrency'
export const SANDBOX_MIN_CPU = 1
export const SANDBOX_MAX_CPU = 8
export const SANDBOX_DEFAULT_CPU = 2
export const SANDBOX_MIN_MEMORY_BYTES = 512 * 1024 * 1024
export const SANDBOX_MAX_MEMORY_BYTES = 8 * 1024 * 1024 * 1024
export const SANDBOX_DEFAULT_MEMORY_BYTES = 1024 * 1024 * 1024
export const SANDBOX_MIN_RUNTIME_SECONDS = 1
export const SANDBOX_MAX_RUNTIME_SECONDS = 24 * 60 * 60
export const SANDBOX_DEFAULT_RUNTIME_SECONDS = 3600
export const SANDBOX_MIN_OUTPUT_BYTES = 1
export const SANDBOX_MAX_OUTPUT_BYTES = 1024 * 1024 * 1024
export const SANDBOX_DEFAULT_OUTPUT_BYTES = 64 * 1024 * 1024
export const AGENT_CLI_OPTIONS = [
  { value: 'codex', label: 'Codex' },
  { value: 'claudeCode', label: 'Claude Code' },
] as const
export const AGENT_CLI_LABELS = { codex: 'Codex', claudeCode: 'Claude Code' } as const
export const AGENT_NETWORK_OPTIONS = [
  { value: 'off', label: 'Off' },
  { value: 'allowlist', label: 'Allowlist' },
] as const
export const AGENT_NETWORK_LABELS = { off: 'Off', allowlist: 'Allowlist' } as const
export const AGENT_SETTINGS_COPY = {
  cliGroup: 'Default agent CLI by role',
  modelGroup: 'Default model by CLI',
  codexModel: 'Codex model', claudeCodeModel: 'Claude Code model',
  modelHint: 'Set a model ID before starting an agent run.',
  modelPlaceholder: 'Model ID',
  invalidModel: `Enter a model ID of at most ${AGENT_MODEL_MAX_BYTES} bytes without control characters.`,
  reviewer: 'Reviewer', feature: 'Feature', conflict: 'Conflict',
  concurrencyGroup: 'Agent scheduler',
  concurrency: 'Maximum concurrent agents',
  concurrencyHint: 'Applies to queued runs and flow authors.',
  mcpGroup: 'MCP endpoint', endpoint: 'Endpoint',
  endpointUnavailable: 'No persistent MCP endpoint is available.',
  endpointAvailable: 'Available for local agent tools.',
  available: 'Available', unavailable: 'Unavailable',
  installed: 'Installed on host', missing: 'Not installed on host',
  guestInstalled: 'Guest layer installed', guestMissing: 'Guest layer not installed',
  statusFailed: 'Could not read agent runtime state.',
  invalidValue: 'The value is outside the supported range.',
  liveGroup: 'Agent defaults', liveConcurrency: 'Concurrent agents',
  liveRole: (role: string, cli: string) => `${role} · ${cli}`,
} as const
export const SANDBOX_SETTINGS_COPY = {
  backendGroup: 'Isolation', backend: 'Preferred backend', microVm: 'MicroVM',
  effective: 'Effective backend', osSandbox: 'OS sandbox', unavailable: 'Unavailable',
  osSandboxFallback: 'OS sandbox (fallback)',
  osSandboxHint: 'An active repository must opt in to OS sandbox agents.',
  networkGroup: 'Network', network: 'Agent network policy',
  networkHint: 'The OS sandbox always blocks network. The microVM uses the configured provider allowlist.',
  limitsGroup: 'MicroVM resource limits', cpu: 'CPU cores', memory: 'Memory',
  runtime: 'Wall-clock limit', output: 'Output limit',
  processRuntime: 'The wall-clock limit also applies to OS-sandboxed agent processes.',
  liveGroup: 'Effective isolation', liveNetwork: 'Network policy', liveLimits: 'Resource limits',
  fallbackSummary: (reason: string) => `${reason.replace(/\.$/, '')} · OS sandbox active`,
  networkOff: 'Off (OS sandbox)',
  liveLimit: (label: string, value: string) => `${label}: ${value}`,
} as const
export const SANDBOX_FALLBACK_REASONS: Readonly<Record<string, string>> = {
  missingKvm: 'KVM is unavailable on this host.',
  missingEntitlement: 'Virtualization entitlement is unavailable on this host.',
  userNamespaceDenied: 'User namespaces are denied on this host.',
  insufficientIsolation: 'The host does not meet the microVM isolation requirements.',
  socketPathTooLong: 'The microVM runtime path is too long for Unix sockets.',
  guestLayerUnavailable: 'A required guest layer is unavailable.',
  missingGuestImage: 'The packaged guest image is unavailable.',
  invalidGuestDigest: 'The packaged guest image does not match this build.',
  wrongArchitecture: 'The packaged guest image architecture does not match this host.',
  runnerUnavailable: 'The microVM runner or packaged resources are unavailable.',
  missingSidecar: 'The packaged Linux microVM sidecar is unavailable.',
  missingLaunchProfile: 'The selected agent CLI launch profile is unavailable.',
  missingModel: 'Select an agent model for the chosen CLI.',
  invalidGuestProtocol: 'The guest launch profile does not match the selected agent CLI.',
  guestImageUnreadable: 'The packaged guest image cannot be read.',
  scratchCacheLimit: 'The microVM scratch cache limit is exceeded.',
}

export const SANDBOX_GUEST_IMAGE_PROBE_FAILURES = {
  permissionDenied: 'Permission denied while reading the packaged guest image.',
  notADirectory: 'A packaged guest image path is not a directory.',
  invalidInput: 'The packaged guest image path is invalid.',
  interrupted: 'Reading the packaged guest image was interrupted.',
  timedOut: 'Reading the packaged guest image timed out.',
  unsupported: 'Reading the packaged guest image is unsupported on this host.',
  outOfMemory: 'The host ran out of memory while reading the packaged guest image.',
  other: 'Reading the packaged guest image failed.',
}

const SANDBOX_LAUNCH_EXECUTABLE_UNREADABLE = 'The selected agent CLI cannot be read.'
const SANDBOX_LAUNCH_PATH_DISCOVERY_FAILED = 'The selected agent CLI path could not be discovered.'
const SANDBOX_SCRATCH_CACHE_LIMIT_REASON = 'The guest image cache cannot fit the requested scratch space.'
const SANDBOX_UNKNOWN_FALLBACK_REASON = 'MicroVM isolation is unavailable on this host.'

export function sandboxFallbackReason(reason: AgentSettingsStatus['fallbackReason']): string | null {
  if (reason === null) return null
  if (typeof reason === 'string') return SANDBOX_FALLBACK_REASONS[reason] ?? SANDBOX_UNKNOWN_FALLBACK_REASON
  if ('guestImageUnreadable' in reason) return SANDBOX_GUEST_IMAGE_PROBE_FAILURES[reason.guestImageUnreadable]
  if ('launchPathDiscoveryFailed' in reason) return SANDBOX_LAUNCH_PATH_DISCOVERY_FAILED
  if ('launchExecutableUnreadable' in reason) return SANDBOX_LAUNCH_EXECUTABLE_UNREADABLE
  if ('scratchCacheLimit' in reason) return SANDBOX_SCRATCH_CACHE_LIMIT_REASON
  return SANDBOX_UNKNOWN_FALLBACK_REASON
}

function isLaunchProfileRefusal(reason: AgentSettingsStatus['fallbackReason']): boolean {
  if (reason === 'missingLaunchProfile' || reason === 'invalidGuestProtocol') return true
  return reason !== null && typeof reason === 'object'
    && ('launchPathDiscoveryFailed' in reason || 'launchExecutableUnreadable' in reason)
}

export function isLocalTaskLaunchRefusal(
  status: Pick<AgentSettingsStatus, 'effectiveBackend' | 'fallbackReason'>,
): boolean {
  if (isLaunchProfileRefusal(status.fallbackReason)) return true
  return status.fallbackReason === 'missingGuestImage' && status.effectiveBackend === null
}

export const GUEST_LAYER_ROWS = [
  { name: 'base', label: 'Base image' },
  { name: 'codex', label: 'Codex' },
  { name: 'claude-code', label: 'Claude Code' },
  { name: 'rust-toolchain', label: 'Rust toolchain' },
] as const

export const GUEST_LAYER_JOB_KEYS = {
  status: 'guest-layer-status',
  fetch: 'guest-layer-fetch',
  remove: 'guest-layer-remove',
  removeAll: 'guest-layer-remove:all',
  prune: 'guest-layer-prune',
} as const

export const GUEST_LAYER_COPY = {
  group: 'Guest image',
  refresh: 'Refresh layers',
  fetch: 'Fetch',
  update: 'Update',
  remove: 'Remove',
  removeAll: 'Remove all',
  prune: 'Free unused cache',
  version: 'Version',
  shipped: 'Shipped size',
  installedSize: 'Installed size',
  digest: 'Pinned digest',
  unknown: 'Unavailable',
  bytes: (value: number) => `${value.toLocaleString(UI_LOCALE)} B`,
  state: {
    absent: 'Absent',
    fetching: 'Fetching',
    installed: 'Installed',
    digestMismatch: 'Digest mismatch',
    unavailable: 'Unavailable',
  },
  loading: 'Reading guest layers',
  fetchJob: (name: string) => `Fetching ${name}`,
  removeJob: (name: string) => `Removing ${name}`,
  removeAllJob: 'Removing all guest layers',
  pruneJob: 'Freeing unused guest cache',
} as const

export const THEME_DOCUMENT_ATTRIBUTE = 'gcTheme'
export const THEME_PREFERENCE_DOCUMENT_ATTRIBUTE = 'gcThemePreference'
export const ACCENT_DOCUMENT_ATTRIBUTE = 'gcAccent'
export const CONTENT_WIDTH_DOCUMENT_ATTRIBUTE = 'gcContentWidth'
export const UI_FONT_SIZE_TOKEN = '--gc-ui-font-size'
export const UI_FONT_OFFSET_TOKEN = '--gc-ui-font-offset'
export const THEME_OPTIONS = [
  { value: 'system', label: 'System' },
  { value: 'light', label: 'Light' },
  { value: 'dark', label: 'Dark' },
] as const

export const DENSITY_OPTIONS = [
  { value: 'compact', label: 'Compact' },
  { value: 'comfortable', label: 'Comfortable' },
  { value: 'spacious', label: 'Spacious' },
] as const

export const ACCENT_OPTIONS = [
  { value: 'violet', label: 'Violet' },
  { value: 'blue', label: 'Blue' },
  { value: 'teal', label: 'Teal' },
  { value: 'rose', label: 'Rose' },
  { value: 'amber', label: 'Amber' },
] as const

export const CONTENT_WIDTH_OPTIONS = [
  { value: 'fluid', label: 'Fluid' },
  { value: 'readable', label: 'Readable' },
] as const

export const DENSITY_DOCUMENT_ATTRIBUTE = 'gcDensity'

export const SETTINGS_DESCRIPTIONS = {
  general: 'Choose how GitVane opens and restores your workspace.',
  appearance: 'Adjust the colours, type and spacing of the interface.',
  keyboard: 'Keyboard shortcuts available throughout GitVane.',
  engine: 'Configure branch integration, inspect remotes and review deployment approvals.',
  signing: 'Configure the identity used to sign commits.',
  worktrees: 'Manage defaults for isolated repository worktrees.',
  accounts: 'Connect or disconnect GitHub and GitLab accounts used for repository issues and pull requests.',
  agents: 'Choose agent CLIs, concurrency and inspect MCP availability.',
  providers: 'Manage model providers and their connections.',
  sandboxing: 'Configure the boundaries for agent execution.',
  storage: 'Inspect the local cache database and its current record counts.',
  performance: 'Adjust history loading and repository refresh intervals.',
  about: 'The application identity reported by this installation.',
} as const satisfies Record<SettingsSectionId, string>

export const SETTINGS_SECTION_ICONS = {
  general: 'settings', appearance: 'palette', keyboard: 'keyboard', engine: 'branch',
  signing: 'key', worktrees: 'worktree', accounts: 'globe', agents: 'agents', providers: 'layers',
  sandboxing: 'shield', storage: 'database', performance: 'gauge', about: 'info',
} as const satisfies Record<SettingsSectionId, IconName>

const SESSION_TAB_COUNT_NONE = 0

export const SETTINGS_DETAIL_COPY = {
  search: 'Search settings', noResults: 'No matching sections.',
  identityUnavailable: 'Cache details unavailable.',
  identityReason: 'The cache database has not returned its details.',
  liveEffect: 'Live effect',
  storeSnapshot: 'Counts reflect the latest read of the cache database.', refresh: 'Refresh cache details',
  session: 'Session restore', enabled: 'Enabled', disabled: 'Disabled',
  sessionEffectUnavailable: 'Saved session details are unavailable.',
  sessionTabsEffect: (count: number) => count === SESSION_TAB_COUNT_NONE
    ? 'No tabs will be restored on the next launch.'
    : `${pluralize(count, 'tab')} will be restored on the next launch.`,
  sessionOffEffect: 'The next launch will start without reopening the saved workspace.',
  density: 'Current density', densityEffect: 'Applied to the shell, tabs, navigation and settings.',
  theme: 'Current theme', themeEffect: 'Applied across the entire interface.',
  accent: 'Current accent',
  fontSize: 'Current font size',
  interfaceScale: 'Current interface scale',
  contentWidth: 'Current content width',
  shortcuts: 'Available shortcuts', keyboardEffect: 'Shortcuts can be changed in Settings.',
  performanceEffect: 'Current performance',
  storeRecords: 'Cache records', application: 'This installation',
  disk: 'Disk usage unavailable', diskReason: 'The store reports record counts, not disk usage in bytes.',
  applicationUnavailable: 'Application identity has not been returned.',
  preferences: 'Preferences', shortcutsGroup: 'Keyboard shortcuts', storeGroup: 'Cache database',
  settingsUnavailable: 'Current settings have not been loaded. Retry by reopening Settings.',
} as const

export const ENGINE_FETCH_DEFAULTS = { prune: false, downloadTags: true } as const

export const BRANCH_INTEGRATION_OPTIONS = [
  { value: 'fastForwardOrMerge', label: 'Fast-forward when possible, otherwise merge' },
  { value: 'merge', label: 'Merge' },
  { value: 'rebase', label: 'Rebase' },
] as const

export const BRANCH_INTEGRATION_COPY = {
  group: 'Branch integration',
  defaultOperation: 'Default drop operation',
  choiceMenu: 'Show operation menu when dropping a branch',
  choiceHint: 'When off, the default operation runs immediately. The result includes a reflog undo path.',
} as const

export const SETTINGS_ENGINE_COPY = {
  repositoryGroup: 'Active repository',
  remotesGroup: 'Configured remotes',
  operationGroup: 'Fetch and push',
  resultGroup: 'Last operation',
  repository: 'Repository',
  path: 'Path',
  branch: 'Current branch',
  detached: 'Detached HEAD',
  detachedHint: 'Check out a local branch before pushing.',
  noRepository: 'No repository is open',
  noRepositoryHint: 'Open a repository to inspect its remotes and run fetch or push.',
  loading: 'Loading remotes…',
  branchLoading: 'Loading branches…', repositoryUnavailable: 'Repository unavailable',
  retry: 'Retry loading remotes',
  noRemotes: 'This repository has no configured remotes.',
  noRemotesHint: 'Use Git to add, edit or remove remotes.',
  remote: 'Remote',
  chooseRemote: 'Choose a remote',
  optionsNote: 'These options apply to the next operation only. They are not saved.',
  prune: 'Prune deleted remote references on this fetch',
  tags: 'Download tags with this fetch',
  fetch: 'Fetch from remote',
  push: 'Push current branch',
  pushHint: 'Pushes the current branch under the same name on the selected remote. Force push is not available.',
  working: 'Working…',
  fetchResult: 'Fetched references',
  fetchNoUpdates: 'The fetch returned no updated references.',
  pushResult: 'Pushed branch',
  localOid: 'Local commit',
  advertisedOid: 'Advertised remote commit',
  remoteOid: 'Remote commit after push',
  advertisedUnknown: 'The remote advertised no commit for this branch.',
  refFrom: 'from',
  refTo: 'to',
  liveScope: 'Fetch and push apply to this repository and its current branch.',
  liveNoRepository: 'No repository is open, so remote operations are unavailable.',
} as const

export const MODEL_PROVIDER_COPY = {
  connectHeading: 'Connect an account',
  connectedHeading: 'Connected accounts',
  connectDescriptionClaude: 'Use your Claude Pro or Max subscription',
  connectDescriptionCodex: 'Use your ChatGPT subscription',
  cliFound: (name: string) => `${name} CLI found`,
  cliMissing: (name: string) => `${name} CLI not found`,
  cliInstallGuidance: 'Install the CLI, then refresh this page.',
  claudeInstallCommand: 'npm install -g @anthropic-ai/claude-code',
  codexInstallCommand: 'npm install -g @openai/codex',
  connect: 'Connect',
  waitingForBrowser: 'Waiting for browser sign-in…',
  cancelSignIn: 'Cancel',
  noAccounts: 'No accounts connected yet.',
  addOther: 'Add API key or local endpoint',
  connectionType: 'Connection type',
  enabledLabel: 'Enabled',
  accountActions: 'Account actions',
  signInAgain: 'Sign in again',
  maxParallelRuns: 'Max parallel runs',
  cliMissingStatus: 'CLI missing',
  signingInStatus: 'Signing in…',
  availableStatus: 'Available',
  terminalCommandHelp: 'Run this command in a terminal to sign in.',
  copyFailed: 'Could not copy the command.',
  accountMeta: (lane: string, tool: string) => `${lane} · ${tool}`,
  closeDetails: 'Close',
  saveChanges: 'Save',
  load: 'Loading model providers…',
  loadFailed: 'Could not load model provider accounts.',
  eventsUnavailable: 'Live agent run events are unavailable. Account status will refresh periodically.',
  retry: 'Retry loading accounts',
  capacity: 'Eligible capacity now',
  coolingCapacity: 'Capacity cooling down',
  disabled: 'Disabled',
  disabledRunning: (count: number) => `Disabled for new work · ${count} running`,
  running: (count: number) => `${count} running`,
  cooling: (time: string) => `Cooling down until ${time}`,
  coolingEstimated: (time: string) => `Cooling down · estimated reset ${time}`,
  toolClaude: 'Claude Code',
  toolCodex: 'Codex',
  laneSubscription: 'Subscription',
  laneApiKey: 'API key',
  laneLocal: 'Local',
  markClaude: 'CC',
  markCodex: 'CX',
  changeFailed: 'Could not change this account. Refresh and try again.',
  invalidChange: 'This change was refused. Refresh accounts and check for active work before retrying.',
  invalidConcurrency: 'Concurrency must be a positive whole number.',
  accountLabel: 'Account label',
  tool: 'Tool',
  credentialReference: 'Keychain handle',
  credentialReferenceHelp: 'Use a keychain reference such as keychain:account-name. No API key is entered here.',
  endpoint: 'Local endpoint URL',
  endpointHelp: 'Enter the HTTPS endpoint exposed by your local inference service.',
  invalidEndpoint: 'Enter an HTTPS endpoint URL.',
  otherConnections: 'Other connection types',
  signIn: 'Sign in',
  signingIn: (tool: string) => `Signing in to ${tool}…`,
  loginFailed: 'Could not sign in. Try again or sign in from a terminal.',
  terminalSignIn: 'Sign in from a terminal',
  rename: 'Rename account',
  saveLabel: 'Save label',
  copyCommand: 'Copy command',
  saveAccount: 'Add account',
  moveUp: 'Move account up',
  moveDown: 'Move account down',
  remove: 'Remove account',
  confirmRemove: 'Confirm removal',
  cancelRemove: 'Cancel removal',
  removalHelp: 'Removing this account deletes its pool registration. Vendor credentials and profile files remain.',
  signedOut: 'Signed out',
  signedIn: 'Signed in',
  unreachable: 'Unreachable',
  accountStatusUnavailable: 'Unavailable',
} as const

export const MODEL_PROVIDER_MIN_CONCURRENCY = 1
export const MODEL_PROVIDER_ENDPOINT_PREFIX = 'https://'
export const MODEL_PROVIDER_REFRESH_INTERVAL_MS = 5_000
export const MODEL_PROVIDER_LOGIN_POLL_INTERVAL_MS = 500
export const AGENT_RUN_LIFECYCLE_EVENT = 'agent-run-lifecycle-event'

export const MODEL_PROVIDER_OTHER_LANES = [
  { value: 'apiKey', label: MODEL_PROVIDER_COPY.laneApiKey },
  { value: 'local', label: MODEL_PROVIDER_COPY.laneLocal },
] as const

export const MODEL_PROVIDER_TILES = [
  { tool: 'claude_code', name: MODEL_PROVIDER_COPY.toolClaude, description: MODEL_PROVIDER_COPY.connectDescriptionClaude, program: 'claude', installCommand: MODEL_PROVIDER_COPY.claudeInstallCommand },
  { tool: 'codex', name: MODEL_PROVIDER_COPY.toolCodex, description: MODEL_PROVIDER_COPY.connectDescriptionCodex, program: 'codex', installCommand: MODEL_PROVIDER_COPY.codexInstallCommand },
] as const

export const MODEL_PROVIDER_TOOL_LABELS = {
  claude_code: MODEL_PROVIDER_COPY.toolClaude,
  codex: MODEL_PROVIDER_COPY.toolCodex,
} as const

export const MODEL_POOL_SUBSCRIPTION_VENDOR_LABELS: Readonly<Record<string, string>> = {
  anthropic: MODEL_PROVIDER_TOOL_LABELS.claude_code,
  openai: MODEL_PROVIDER_TOOL_LABELS.codex,
}

export const MODEL_PROVIDER_TOOL_MARKS = {
  claude_code: MODEL_PROVIDER_COPY.markClaude,
  codex: MODEL_PROVIDER_COPY.markCodex,
} as const

export const MODEL_PROVIDER_LANE_LABELS = {
  subscription: MODEL_PROVIDER_COPY.laneSubscription,
  apiKey: MODEL_PROVIDER_COPY.laneApiKey,
  local: MODEL_PROVIDER_COPY.laneLocal,
} as const

export const MODEL_PROVIDER_TIME_OPTIONS: Intl.DateTimeFormatOptions = {
  hour: '2-digit',
  minute: '2-digit',
  hourCycle: 'h23',
}

export const SETTINGS_STORE_FIELDS = [
  { key: 'fileName', label: SETTINGS_COPY.storeFile },
  { key: 'schemaVersion', label: SETTINGS_COPY.storeSchema },
  { key: 'commitGraphCacheRows', label: SETTINGS_COPY.storeGraphRows },
  { key: 'worktreeViewStateRows', label: SETTINGS_COPY.storeViewRows },
  { key: 'appSettingsRows', label: SETTINGS_COPY.storeSettingsRows },
  { key: 'workspaceSessionRows', label: SETTINGS_COPY.storeSessionRows },
] as const

export const WORKTREE_SETTINGS_COPY = {
  group: 'New worktrees', parent: 'Default parent directory', parentHint: 'Absolute path; {repo} and {branch} are replaced when a worktree is created.',
  prefix: 'Branch name prefix', prefixHint: 'Prepended to new worktree branch names.',
  prune: 'Prune stale worktrees when opening a repository', pruneHint: 'Runs as a background job.',
  pruneJob: 'Pruning stale worktrees', pruneFailed: 'Could not prune stale worktrees.',
  parentPlaceholder: 'Repository parent · e.g. /Worktrees/{repo}',
  prefixPlaceholder: 'No prefix · e.g. feature/',
} as const

export const SIGNING_COPY = {
  group: 'Global Git signing', effectiveGroup: 'Active repository', noRepository: 'Open a repository to inspect effective values.',
  format: 'Signing format', key: 'Signing key', keyHint: 'OpenPGP or X.509 key ID, or SSH public key file path.',
  commits: 'Sign commits by default', tags: 'Sign tags by default',
  gpgProgram: 'GPG program override', sshProgram: 'SSH signing program override',
  keyPlaceholder: 'e.g. ~/.ssh/id_ed25519.pub',
  gpgProgramPlaceholder: 'Uses gpg from PATH',
  sshProgramPlaceholder: 'Uses Git default SSH signer',
  loadFailed: 'Could not load Git signing configuration.', saveFailed: 'Could not save Git signing configuration.',
  unset: 'Unset', source: (value: string, level: string | null) => `${value} · ${level ?? 'default'}`,
} as const
export const SIGNING_KEYS = {
  format: 'gpg.format', key: 'user.signingkey', commits: 'commit.gpgsign', tags: 'tag.gpgsign',
  gpgProgram: 'gpg.program', sshProgram: 'gpg.ssh.program', load: 'signing-load', save: 'signing-save',
} as const
export const SIGNING_FORMAT_OPTIONS = [
  { value: 'openpgp', label: 'OpenPGP' }, { value: 'ssh', label: 'SSH' }, { value: 'x509', label: 'X.509' },
] as const
export const SIGNING_EFFECTIVE_FIELDS = [
  { key: 'format', label: SIGNING_COPY.format },
  { key: 'key', label: SIGNING_COPY.key },
  { key: 'commitSign', label: SIGNING_COPY.commits },
  { key: 'tagSign', label: SIGNING_COPY.tags },
  { key: 'gpgProgram', label: SIGNING_COPY.gpgProgram },
  { key: 'sshProgram', label: SIGNING_COPY.sshProgram },
] as const
export const WORKTREE_SETTINGS_EFFECT_COPY = {
  group: 'New worktree defaults', parent: 'Parent directory', prefix: 'Branch prefix', prune: 'Prune on open',
  repositoryParent: 'Repository parent', noPrefix: 'None',
} as const
