export type ShellView = 'home' | 'repository' | 'pullRequests' | 'review' | 'agents' | 'settings'
export type IconName = 'home' | 'repository' | 'pullRequests' | 'agents' | 'search' | 'settings' | 'folder' | 'branch' | 'clone' | 'check' | 'clock' | 'failed' | 'remote' | 'tag' | 'stash' | 'worktree' | 'merge' | 'plus' | 'file' | 'warning' | 'chevron' | 'copy' | 'close' | 'spinner' | 'chevronDown' | 'chevronUp' | 'chevronLeft' | 'chevronRight' | 'chevronsLeft' | 'chevronsRight' | 'x' | 'maximize2' | 'minimize2' | 'panelRightClose' | 'panelRightOpen' | 'messageSquare' | 'messageSquarePlus' | 'zoomIn' | 'zoomOut' | 'scanSearch' | 'layers' | 'filter' | 'filePlus' | 'fileMinus' | 'fileDiff' | 'fileSymlink' | 'eye' | 'eyeOff' | 'checkCheck' | 'circleDot' | 'moreHorizontal' | 'externalLink' | 'keyboard' | 'gripVertical'
export type StatusTone = 'running' | 'passed' | 'failed' | 'draft' | 'neutral'
export type AgentTone = 'feature' | 'reviewer' | 'conflict'

export const RECENT_REPOSITORIES_KEY = 'gitvane.recentRepositories.v1'
export const RECENT_REPOSITORIES_LIMIT = 9
export const RECENT_REPOSITORIES_PREVIEW = 3
export const MORNING_END_HOUR = 12
export const AFTERNOON_END_HOUR = 18
export const CLOCK_REFRESH_MS = 60_000
export const DATE_FORMAT = { weekday: 'long', day: 'numeric', month: 'long' } as const
export const OPENED_DATE_FORMAT = { day: 'numeric', month: 'short' } as const
export const HOUR_LOCALE = 'en'
export const HOUR_FORMAT = { hour: 'numeric', hourCycle: 'h23' } as const

export interface RailDestination {
  view: ShellView
  icon: IconName
  blockedBy: string | null
}

export const RAIL_DESTINATIONS = [
  { view: 'home', icon: 'home', blockedBy: null },
  { view: 'repository', icon: 'repository', blockedBy: null },
  { view: 'pullRequests', icon: 'pullRequests', blockedBy: null },
  { view: 'agents', icon: 'agents', blockedBy: 'NGG-46' },
] as const satisfies readonly RailDestination[]

export const NAVIGATION_HISTORY_LIMIT = 50

export const NAVIGATION_RAIL_TOP_INSET_CLASS = 'pt-gc-34'
export const NAVIGATION_RAIL_BASE_TOP_INSET_CLASS = 'pt-gc-10'

export const MACOS_PLATFORM_TOKENS: readonly string[] = ['darwin', 'macos']
export const UNKNOWN_HOST_RESERVES_CHROME_INSET = true

export const TOPBAR_DRAG_REGION_CLASSES = 'grow shrink-0 self-stretch min-w-gc-56'

export const NAVIGATION_COPY = {
  back: 'Go back',
  forward: 'Go forward',
} as const

export const NAVIGATION_HISTORY_BUTTON_CLASSES = 'flex h-gc-30 w-gc-30 items-center justify-center rounded-gc-8 text-tx3 hover:bg-elev focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed disabled:opacity-dimmed'

export const SECTION_LABEL_CLASSES = 'text-gc-10_5 font-semibold uppercase tracking-gc-section text-tx3'

export const BUTTON_SIZES = {
  default: 'h-gc-34 gap-gc-7 rounded-gc-8 px-gc-15 text-gc-13',
  row: 'h-gc-19 gap-gc-4 rounded-gc-4 px-gc-7 text-gc-10_5',
} as const

export const BUTTON_VARIANTS = {
  primary: 'border-transparent bg-ac text-on-accent',
  secondary: 'border-bd bg-elev text-tx2',
  ghost: 'border-transparent bg-transparent text-tx2',
} as const

export const STATUS_TONES = {
  running: 'bg-running text-amber',
  passed: 'bg-passed text-green',
  failed: 'bg-failed text-red',
  draft: 'bg-elev2 text-tx3',
  neutral: 'bg-elev2 text-tx2',
} as const

export const AGENT_TONES = {
  feature: 'bg-agent-feature',
  reviewer: 'bg-agent-reviewer',
  conflict: 'bg-agent-conflict',
} as const

export const IDENTITY_SIZES = {
  small: 'h-gc-24 w-gc-24 rounded-gc-7 text-gc-9',
  large: 'h-gc-38 w-gc-38 rounded-gc-10 text-gc-13',
} as const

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
