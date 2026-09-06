import type { IconName } from '@/constants/shell'

export type SettingsSectionId =
  | 'general'
  | 'appearance'
  | 'keyboard'
  | 'engine'
  | 'signing'
  | 'worktrees'
  | 'agents'
  | 'providers'
  | 'sandboxing'
  | 'storage'
  | 'performance'
  | 'about'

export type SettingsGroupId = 'application' | 'git' | 'orchestration' | 'system'

export interface SettingsSection {
  id: SettingsSectionId
  label: string
  group: SettingsGroupId
  blockedBy: string | null
}

export const SETTINGS_GROUPS = [
  { id: 'application', label: 'Application' },
  { id: 'git', label: 'Git' },
  { id: 'orchestration', label: 'Orchestration' },
  { id: 'system', label: 'System' },
] as const satisfies readonly { id: SettingsGroupId; label: string }[]

export const SETTINGS_SECTIONS = [
  { id: 'general', label: 'General', group: 'application', blockedBy: null },
  { id: 'appearance', label: 'Appearance', group: 'application', blockedBy: null },
  { id: 'keyboard', label: 'Keyboard', group: 'application', blockedBy: null },
  { id: 'engine', label: 'Engine & remotes', group: 'git', blockedBy: 'NGG-141' },
  { id: 'signing', label: 'Commit signing', group: 'git', blockedBy: 'NGG-131' },
  { id: 'worktrees', label: 'Worktrees', group: 'git', blockedBy: 'NGG-133' },
  { id: 'agents', label: 'Agents & MCP', group: 'orchestration', blockedBy: 'NGG-46' },
  { id: 'providers', label: 'Model providers', group: 'orchestration', blockedBy: 'NGG-39' },
  { id: 'sandboxing', label: 'Sandboxing', group: 'orchestration', blockedBy: 'NGG-68' },
  { id: 'storage', label: 'Storage & cache', group: 'system', blockedBy: null },
  { id: 'performance', label: 'Performance', group: 'system', blockedBy: 'NGG-37' },
  { id: 'about', label: 'About', group: 'system', blockedBy: null },
] as const satisfies readonly SettingsSection[]

export const DEFAULT_SETTINGS_SECTION: SettingsSectionId = 'general'

export const SETTINGS_ICON: IconName = 'settings'

export const SETTINGS_SHORTCUT_KEY = ','

export const SETTINGS_SHORTCUTS = [
  { id: 'openSettings', label: 'Open settings', keys: '⌘, / Ctrl+,' },
] as const satisfies readonly { id: string; label: string; keys: string }[]

export const FIRST_PERSIST_GENERATION = 0

export const SETTINGS_COPY = {
  title: 'Settings',
  retrySession: 'Retry session recovery',
  back: 'Close settings',
  open: 'Open settings',
  loading: 'Loading settings…',
  saving: 'Saving…',
  saveFailed: 'Could not save the setting.',
  loadFailed: 'Could not load settings.',
  storeFailed: 'Could not read the durable store.',
  identityFailed: 'Could not read the application identity.',
  restoreSessionLabel: 'Restore the previous session on launch',
  restoreSessionHint: 'Reopens the tabs that were open when GitVane last closed.',
  densityLabel: 'Interface density',
  densityHint: 'Adjusts the shell, tab strip, navigation rail and settings row spacing.',
  keyboardHint: 'Every shortcut GitVane currently binds. Rebinding is not implemented yet (NGG-157).',
  sessionSaveFailed: 'Could not save the workspace session.',
  sessionLoadFailed: 'Could not read the saved workspace session.',
  sessionTabUnavailable: 'Restored tab is unavailable —',
  sessionUnavailable: 'unavailable',
  unavailableTitle: 'Not available yet',
  unavailableReason: 'The subsystem this section configures is not implemented. Tracked by',
  storeFile: 'Store file',
  storeSchema: 'Schema version',
  storeGraphRows: 'Commit graph cache rows',
  storeViewRows: 'Worktree view state rows',
  storeSettingsRows: 'Settings rows',
  storeSessionRows: 'Session rows',
  aboutName: 'Application',
  aboutVersion: 'Version',
  persistedNote: 'Changes persist immediately.',
} as const

export const DENSITY_OPTIONS = [
  { value: 'comfortable', label: 'Comfortable' },
  { value: 'compact', label: 'Compact' },
] as const

export const DENSITY_DOCUMENT_ATTRIBUTE = 'gcDensity'

export const SETTINGS_DESCRIPTIONS = {
  general: 'Choose how GitVane opens and restores your workspace.',
  appearance: 'Adjust the spacing of the interface. Changes are visible immediately.',
  keyboard: 'Keyboard shortcuts available throughout GitVane.',
  engine: 'Configure Git operations and remote connections.',
  signing: 'Configure the identity used to sign commits.',
  worktrees: 'Manage defaults for isolated repository worktrees.',
  agents: 'Configure concurrent agents and their Model Context Protocol connections.',
  providers: 'Manage model providers and their connections.',
  sandboxing: 'Configure the boundaries for agent execution.',
  storage: 'Inspect the durable store and its current record counts.',
  performance: 'Inspect application performance and resource usage.',
  about: 'The application identity reported by this installation.',
} as const satisfies Record<SettingsSectionId, string>

export const SETTINGS_SECTION_ICONS = {
  general: 'clock', appearance: 'settings', keyboard: 'file', engine: 'branch',
  signing: 'check', worktrees: 'worktree', agents: 'agents', providers: 'remote',
  sandboxing: 'warning', storage: 'stash', performance: 'clock', about: 'home',
} as const satisfies Record<SettingsSectionId, IconName>

export const SETTINGS_DETAIL_COPY = {
  search: 'Search settings', noResults: 'No matching sections.',
  storedIn: 'Stored in', schema: 'Schema', identityUnavailable: 'Store identity unavailable.',
  identityReason: 'The durable store has not returned its identity.',
  migrationUnavailable: 'Migration date is not reported by the store.',
  liveEffect: 'Live effect', immediate: 'Changes take effect immediately and persist automatically.',
  storeSnapshot: 'Store counts reflect the latest identity read.', refresh: 'Refresh store identity',
  session: 'Session restore', enabled: 'Enabled', disabled: 'Disabled',
  sessionEffect: 'The next launch will restore the saved workspace tabs.',
  sessionOffEffect: 'The next launch will start without reopening the saved workspace.',
  density: 'Current density', densityEffect: 'Applied to the shell, tabs, navigation and settings.',
  shortcuts: 'Available shortcuts', keyboardEffect: 'Shortcut rebinding is not available yet (NGG-157).',
  storeRecords: 'Durable records', application: 'This installation',
  telemetry: 'Runtime data unavailable', telemetryReason: 'This section has no connected telemetry source yet.',
  disk: 'Disk usage unavailable', diskReason: 'The store reports record counts, not disk usage in bytes.',
  applicationUnavailable: 'Application identity has not been returned.',
  preferences: 'Preferences', shortcutsGroup: 'Keyboard shortcuts', storeGroup: 'Store identity',
  unavailableGroup: 'Availability',
  settingsUnavailable: 'Current settings have not been loaded. Retry by reopening Settings.',
} as const

export const SETTINGS_STORE_FIELDS = [
  { key: 'fileName', label: SETTINGS_COPY.storeFile },
  { key: 'schemaVersion', label: SETTINGS_COPY.storeSchema },
  { key: 'commitGraphCacheRows', label: SETTINGS_COPY.storeGraphRows },
  { key: 'worktreeViewStateRows', label: SETTINGS_COPY.storeViewRows },
  { key: 'appSettingsRows', label: SETTINGS_COPY.storeSettingsRows },
  { key: 'workspaceSessionRows', label: SETTINGS_COPY.storeSessionRows },
] as const
