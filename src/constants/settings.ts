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
  densityLabel: 'Settings row density',
  densityHint: 'Row spacing in this view. A shell-wide density pass is not implemented yet (NGG-130).',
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

export const DENSITY_SPACING_CLASSES = {
  comfortable: 'gap-gc-14 py-gc-10',
  compact: 'gap-gc-7 py-gc-4',
} as const

export const SETTINGS_PANEL_CLASSES = 'flex h-full min-h-0 w-full flex-col bg-bg text-tx'
export const SETTINGS_HEADER_CLASSES = 'flex shrink-0 items-center gap-gc-12 border-b border-bd px-gc-24 py-gc-16'
export const SETTINGS_BODY_CLASSES = 'flex min-h-0 grow'
export const SETTINGS_NAV_CLASSES = 'flex w-[var(--gc-settings-nav-width)] shrink-0 flex-col gap-gc-16 overflow-y-auto overflow-x-hidden border-r border-bd bg-panel p-gc-12'
export const SETTINGS_NAV_GROUP_CLASSES = 'flex flex-col'
export const SETTINGS_NAV_GROUP_LABEL_CLASSES = 'px-gc-7 py-gc-4 text-gc-10_5 text-tx3'
export const SETTINGS_NAV_ITEM_CLASSES = 'rounded-gc-6 px-gc-12 py-gc-8 text-left text-gc-13 text-tx2 hover:bg-elev focus-visible:outline focus-visible:outline-ac'
export const SETTINGS_NAV_ITEM_ACTIVE_CLASSES = 'bg-acbg text-ac2'
export const SETTINGS_NAV_ITEM_BLOCKED_CLASSES = 'opacity-dimmed'
export const SETTINGS_CONTENT_CLASSES = 'flex min-w-0 w-full max-w-[var(--gc-settings-content-width)] flex-col overflow-y-auto px-gc-32 py-gc-24'
export const SETTINGS_ROW_CLASSES = 'flex items-center justify-between gap-gc-24 border-b border-bd'
export const SETTINGS_LABEL_CLASSES = 'text-gc-13 font-medium text-tx'
export const SETTINGS_HINT_CLASSES = 'text-gc-12 text-tx2'
export const SETTINGS_VALUE_CLASSES = 'text-gc-13 text-tx2 tabular-nums'
export const SETTINGS_KEYS_CLASSES = 'font-mono text-gc-13 text-tx2'
export const SETTINGS_ALERTS_CLASSES = 'shrink-0 space-y-gc-8 border-b border-bd px-gc-24 py-gc-12'
export const SETTINGS_ERROR_CLASSES = 'break-words rounded-gc-8 bg-failed px-gc-7 py-gc-4 text-gc-12 text-red'
export const SETTINGS_UNAVAILABLE_CLASSES = 'flex flex-col gap-gc-4 py-gc-10'
export const SETTINGS_UNAVAILABLE_TITLE_CLASSES = 'text-gc-13 text-tx2'
