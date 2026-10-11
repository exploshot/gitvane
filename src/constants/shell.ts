import { isTauri } from '@tauri-apps/api/core'

export type ShellView = 'home' | 'repository' | 'pullRequests' | 'review' | 'agents' | 'settings'
export type IconName = 'home' | 'repository' | 'pullRequests' | 'agents' | 'search' | 'settings' | 'folder' | 'branch' | 'clone' | 'check' | 'clock' | 'failed' | 'remote' | 'tag' | 'stash' | 'worktree' | 'merge' | 'plus' | 'file' | 'warning' | 'chevron' | 'copy' | 'close' | 'spinner' | 'pencil' | 'chevronDown' | 'chevronUp' | 'chevronLeft' | 'chevronRight' | 'chevronsLeft' | 'chevronsRight' | 'x' | 'maximize2' | 'minimize2' | 'panelRightClose' | 'panelRightOpen' | 'messageSquare' | 'messageSquarePlus' | 'zoomIn' | 'zoomOut' | 'scanSearch' | 'layers' | 'filter' | 'filePlus' | 'fileMinus' | 'fileDiff' | 'fileSymlink' | 'eye' | 'eyeOff' | 'checkCheck' | 'circleDot' | 'moreHorizontal' | 'externalLink' | 'keyboard' | 'gripVertical' | 'listOrdered' | 'gitCompare' | 'undo' | 'redo' | 'palette' | 'key' | 'globe' | 'shield' | 'database' | 'gauge' | 'info'
export type StatusTone = 'running' | 'passed' | 'failed' | 'draft' | 'neutral'

declare global {
  interface Window {
    __GITVANE_E2E_PROFILE__?: boolean
  }
}

const E2E_RECENT_REPOSITORIES_KEY = 'gitvane.recentRepositories.e2e.v1'
const DEVELOPMENT_RECENT_REPOSITORIES_KEY = 'gitvane.recentRepositories.dev.v1'
const RELEASE_RECENT_REPOSITORIES_KEY = 'gitvane.recentRepositories.v1'

export function recentRepositoriesKey(development: boolean, e2eProfile: boolean | undefined, tauri: boolean): string | null {
  if (tauri && e2eProfile === undefined) return null
  if (development) return e2eProfile === true ? E2E_RECENT_REPOSITORIES_KEY : DEVELOPMENT_RECENT_REPOSITORIES_KEY
  return e2eProfile === true ? E2E_RECENT_REPOSITORIES_KEY : RELEASE_RECENT_REPOSITORIES_KEY
}

export function currentRecentRepositoriesKey(): string | null {
  return recentRepositoriesKey(import.meta.env.DEV,
    typeof window === 'undefined' ? undefined : window.__GITVANE_E2E_PROFILE__, isTauri())
}

export type RecentRepositoryProfile = 'release' | 'development' | 'e2e'

export function currentRecentRepositoriesProfile(): RecentRepositoryProfile | null {
  const key = currentRecentRepositoriesKey()
  if (key === null) return null
  if (key === E2E_RECENT_REPOSITORIES_KEY) return 'e2e'
  return key === DEVELOPMENT_RECENT_REPOSITORIES_KEY ? 'development' : 'release'
}

export const RECENT_REPOSITORIES_LIMIT = 9
export const RECENT_REPOSITORY_PENDING_LIMIT = RECENT_REPOSITORIES_LIMIT * 2
export const RECENT_REPOSITORY_PATH_MAX_BYTES = 4096
export const RECENT_REPOSITORIES_PREVIEW = RECENT_REPOSITORIES_LIMIT
export const MORNING_END_HOUR = 12
export const AFTERNOON_END_HOUR = 18
export const CLOCK_REFRESH_MS = 60_000
export const DATE_FORMAT = { weekday: 'long', day: 'numeric', month: 'long' } as const
export const OPENED_DATE_FORMAT = { day: 'numeric', month: 'short' } as const
export const HOUR_FORMAT = { hour: 'numeric', hourCycle: 'h23' } as const

export interface RailDestination {
  view: ShellView
  icon: IconName
}

export const RAIL_DESTINATIONS = [
  { view: 'home', icon: 'home' },
  { view: 'repository', icon: 'repository' },
  { view: 'pullRequests', icon: 'pullRequests' },
  { view: 'agents', icon: 'agents' },
] as const satisfies readonly RailDestination[]

export const NAVIGATION_HISTORY_LIMIT = 50

export const NAVIGATION_RAIL_TOP_INSET_CLASS = 'pt-gc-34'
export const NAVIGATION_RAIL_BASE_TOP_INSET_CLASS = 'pt-gc-10'

export const MACOS_PLATFORM_TOKENS: readonly string[] = ['darwin', 'macos']
export const UNKNOWN_HOST_RESERVES_CHROME_INSET = true

export const TOPBAR_DRAG_REGION_CLASSES = 'grow shrink self-stretch min-w-0'

export const NAVIGATION_COPY = {
  back: 'Go back',
  forward: 'Go forward',
} as const

export const NAVIGATION_HISTORY_BUTTON_CLASSES = 'flex h-gc-32 w-gc-32 items-center justify-center rounded-gc-7 text-tx2 hover:bg-elev focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed disabled:opacity-dimmed'

export const SECTION_LABEL_CLASSES = 'text-gc-10_5 font-semibold uppercase tracking-gc-section text-tx3'

export const BUTTON_SIZES = {
  default: 'h-gc-34 gap-gc-7 rounded-gc-8 px-gc-15 text-gc-13',
  row: 'h-gc-19 gap-gc-4 rounded-gc-4 px-gc-7 text-gc-10_5',
  sm: 'h-gc-28 gap-gc-4 rounded-gc-6 px-gc-8 text-gc-11',
  content: 'h-auto gap-gc-4 rounded-gc-4 px-0 text-inherit',
} as const

export const BUTTON_VARIANTS = {
  primary: 'border-transparent bg-ac text-on-accent',
  secondary: 'border-bd bg-elev text-tx2',
  ghost: 'border-transparent bg-transparent text-tx2',
  danger: 'border-red bg-failed text-red hover:bg-red hover:text-white',
} as const

export const STATUS_TONES = {
  running: 'bg-running text-amber',
  passed: 'bg-passed text-green',
  failed: 'bg-failed text-red',
  draft: 'bg-elev2 text-tx3',
  neutral: 'bg-elev2 text-tx2',
} as const

export const MIN_HIT_TARGET_CLASSES = 'inline-flex h-gc-24 w-gc-24 shrink-0 items-center justify-center'

export const ICON_SIZES = {
  chip: 'h-gc-10 w-gc-10',
  tiny: 'h-gc-11 w-gc-11',
  branch: 'h-gc-12 w-gc-12',
  status: 'h-gc-13 w-gc-13',
  nav: 'h-gc-14 w-gc-14',
  control: 'h-gc-15 w-gc-15',
  default: 'h-gc-16 w-gc-16',
  row: 'h-gc-17 w-gc-17',
  card: 'h-gc-18 w-gc-18',
  utility: 'h-gc-19 w-gc-19',
  rail: 'h-gc-20 w-gc-20',
} as const
