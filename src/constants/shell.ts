import { isTauri } from '@tauri-apps/api/core'
import { REMOTE_RECENT_URI_MAX_BYTES } from '@/constants/remoteConnect'

export type ShellView = 'home' | 'repository' | 'pullRequests' | 'review' | 'agents' | 'settings'
export type IconName = 'home' | 'repository' | 'pullRequests' | 'agents' | 'search' | 'settings' | 'folder' | 'branch' | 'clone' | 'check' | 'clock' | 'failed' | 'remote' | 'tag' | 'stash' | 'worktree' | 'merge' | 'plus' | 'file' | 'warning' | 'chevron' | 'copy' | 'close' | 'spinner' | 'pencil' | 'chevronDown' | 'chevronUp' | 'chevronLeft' | 'chevronRight' | 'chevronsLeft' | 'chevronsRight' | 'x' | 'maximize2' | 'minimize2' | 'panelRightClose' | 'panelRightOpen' | 'messageSquare' | 'messageSquarePlus' | 'zoomIn' | 'zoomOut' | 'scanSearch' | 'layers' | 'filter' | 'filePlus' | 'fileMinus' | 'fileDiff' | 'fileSymlink' | 'eye' | 'eyeOff' | 'checkCheck' | 'circleDot' | 'moreHorizontal' | 'externalLink' | 'keyboard' | 'gripVertical' | 'listOrdered' | 'gitCompare' | 'undo' | 'redo' | 'refresh' | 'palette' | 'key' | 'globe' | 'shield' | 'database' | 'gauge' | 'info' | 'pin'
export type StatusTone = 'neutral' | 'accent' | 'success' | 'warning' | 'danger' | 'info'
export type StatusPillSize = 'sm' | 'md'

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
export const RECENT_REPOSITORY_PATH_MAX_BYTES = REMOTE_RECENT_URI_MAX_BYTES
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

export const SECTION_LABEL_CLASSES = 'text-gc-10_5 font-semibold uppercase tracking-gc-section text-tx3'
export const SECTION_PANEL_CLASSES = 'text-gc-13 font-semibold text-tx'
export const COUNT_BADGE_CLASSES = {
  muted: 'shrink-0 rounded-gc-4 bg-elev px-gc-4 text-gc-10 font-medium tracking-normal text-tx3',
  accent: 'shrink-0 rounded-gc-4 bg-acbg px-gc-4 text-gc-10 font-medium tracking-normal text-ac2',
} as const

export const LIST_ROW_DENSITIES = {
  compact: 'min-h-gc-28 gap-gc-6 px-gc-8 py-gc-4 text-gc-11_5',
  comfortable: 'min-h-gc-40 gap-gc-8 px-gc-12 py-gc-8 text-gc-12_5',
} as const

export const LIST_ROW_BASE_CLASSES = 'group flex w-full min-w-0 border-b border-bd2 text-left text-tx hover:bg-elev disabled:cursor-not-allowed disabled:opacity-dimmed aria-disabled:cursor-not-allowed aria-disabled:opacity-dimmed'
export const LIST_ROW_LAYOUTS = {
  inline: 'items-center',
  stacked: 'flex-col items-stretch justify-center',
} as const

export const LIST_ROW_SELECTED_CLASSES = 'bg-acbg text-tx hover:bg-acbg'

export const TOOLBAR_DENSITY_CLASSES = {
  compact: 'h-gc-32 gap-gc-8 px-gc-8',
  comfortable: 'h-gc-40 gap-gc-12 px-gc-12',
} as const

export const BUTTON_SIZES = {
  default: 'h-gc-34 gap-gc-7 rounded-gc-8 px-gc-15 text-gc-13 font-semibold',
  row: 'h-gc-19 gap-gc-4 rounded-gc-4 px-gc-7 text-gc-10_5 font-semibold',
  sm: 'h-gc-28 gap-gc-4 rounded-gc-6 px-gc-8 text-gc-11 font-semibold',
  content: 'h-auto gap-gc-4 rounded-gc-4 px-0 text-inherit font-semibold',
  compact: 'min-h-gc-30 gap-gc-6 rounded-gc-8 px-gc-12 py-gc-4 text-gc-12_5 font-medium',
  toolbar: 'h-full gap-gc-7 rounded-none px-gc-12 text-gc-13 font-medium',
  icon: 'h-gc-32 w-gc-32 rounded-gc-7 px-0 text-gc-13 font-semibold',
  text: 'h-auto gap-gc-4 rounded-gc-4 px-0 font-normal',
  iconSmall: 'h-gc-24 w-gc-24 rounded-gc-4 px-0 text-gc-11 font-semibold',
  iconAction: 'h-gc-26 w-gc-26 rounded-gc-4 px-0 text-gc-11 font-semibold',
  micro: 'h-auto gap-gc-4 rounded-gc-4 px-0 text-gc-10 font-normal',
  context: 'h-gc-24 min-w-gc-24 gap-gc-4 rounded-gc-4 px-gc-4 text-gc-11 font-normal',
  inline: 'h-auto gap-gc-4 rounded-gc-3 px-gc-7 py-gc-3 text-gc-12 font-normal',
  control: 'h-auto gap-gc-4 rounded-gc-4 px-gc-8 py-gc-4 font-normal',
  menuFooter: 'h-auto gap-gc-8 rounded-gc-4 p-gc-8 font-semibold',
  tinyIcon: 'h-gc-18 w-gc-18 rounded-gc-3 px-0 text-gc-15 font-normal',
  roundIcon: 'h-gc-18 w-gc-18 rounded-full px-0 text-gc-11 font-semibold',
  roundStep: 'h-gc-28 w-gc-28 rounded-full px-0 text-gc-12 font-semibold',
  wrapped: 'h-auto min-h-gc-28 gap-gc-4 rounded-gc-4 px-gc-7 py-gc-4 text-gc-12 font-semibold whitespace-normal',
  action: 'h-auto gap-gc-6 rounded-gc-6 px-gc-10 py-gc-6 text-gc-11_5 font-semibold',
  trigger: 'h-auto gap-gc-6 rounded-gc-3 px-gc-4 font-semibold',
  switcher: 'h-auto min-w-gc-120 max-w-gc-180 gap-gc-6 rounded-gc-4 px-gc-4 py-gc-4 font-semibold',
  textSm: 'h-auto gap-gc-4 rounded-gc-4 px-0 text-gc-12 font-normal',
  textXs: 'h-auto gap-gc-4 rounded-gc-4 px-0 text-gc-11_5 font-normal',
  textStrong: 'h-auto gap-gc-4 rounded-gc-4 px-0 text-gc-12 font-semibold',
} as const

export const BUTTON_VARIANTS = {
  primary: 'border-transparent bg-ac text-on-accent',
  secondary: 'border-bd bg-elev text-tx2 hover:bg-elev2',
  ghost: 'border-transparent bg-transparent text-tx2',
  danger: 'border-red bg-failed text-red hover:bg-red hover:text-white',
  dangerGhost: 'border-transparent bg-transparent text-red',
  toolbar: 'border-transparent bg-transparent text-tx hover:bg-elev2',
  icon: 'border-transparent bg-transparent text-tx2 hover:bg-elev',
  successOutline: 'border-current bg-transparent text-green disabled:border-bd disabled:text-tx3',
  dangerOutline: 'border-current bg-transparent text-red disabled:border-bd disabled:text-tx3',
  accent: 'border-transparent bg-transparent text-ac',
  link: 'border-transparent bg-transparent text-ac underline',
  mutedIcon: 'border-transparent bg-transparent text-tx3 hover:bg-elev hover:text-tx',
  surface: 'border-bd bg-panel text-tx hover:bg-elev',
  muted: 'border-transparent bg-transparent text-tx3 hover:bg-elev2 hover:text-tx',
  subtle: 'border-transparent bg-transparent text-inherit hover:bg-acbg',
  quiet: 'border-transparent bg-transparent text-inherit hover:bg-elev',
  repository: 'border-transparent bg-transparent text-inherit hover:bg-acbg hover:text-ac2',
  roundSurface: 'border-bd2 bg-panel text-tx2',
  raised: 'border-bd2 bg-elev2 text-tx',
  outlineHover: 'border-bd bg-elev text-tx2 hover:border-ac hover:text-tx',
  outlineAccent: 'border-bd bg-transparent text-ac2 hover:bg-elev',
  iconSoft: 'border-transparent bg-transparent text-tx2 hover:bg-elev2 hover:text-tx',
  softLink: 'border-transparent bg-transparent text-ac2 underline',
  trigger: 'border-transparent bg-transparent text-tx2 hover:text-tx',
  accentSoft: 'border-transparent bg-transparent text-ac2',
} as const

export const STATUS_TONES = {
  neutral: 'border-bd bg-elev2 text-tx2',
  accent: 'border-ac bg-acbg text-ac2',
  success: 'border-green bg-passed text-green',
  warning: 'border-amber bg-running text-amber',
  danger: 'border-red bg-failed text-red',
  info: 'border-ref-blue-edge bg-ref-blue text-blue',
} as const

export const STATUS_PILL_SIZES = {
  sm: 'h-gc-19 px-gc-7 text-gc-10_5',
  md: 'h-gc-24 px-gc-9 text-gc-11_5',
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
