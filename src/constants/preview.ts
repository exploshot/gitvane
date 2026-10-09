import type { PreviewFailure, PreviewUnavailable } from '@/types/generated/bindings'

const PREVIEW_CAPACITY_UNAVAILABLE = 'No preview VM slot is available. Stop an existing preview before starting this side.'

export const PREVIEW_POLL_MS = 2_000
export const PREVIEW_LOG_CHAR_LIMIT = 16_384
export const PREVIEW_PANEL_DEFAULT_WIDTH_PX = 440
export const PREVIEW_PANEL_MIN_WIDTH_PX = 320
export const PREVIEW_PANEL_MAX_VIEWPORT_FRACTION = 0.65
export const PREVIEW_RESIZE_STEP_PX = 24
export const PREVIEW_VIEWPORT_THROTTLE_MS = 80
export const PREVIEW_TABLET_WIDTH_PX = 768
export const PREVIEW_MOBILE_WIDTH_PX = 390
export const PREVIEW_COMPARISON_WIDTH_PX = 960
export const PREVIEW_COMPARISON_VM_MEMORY_BYTES = 1024 * 1024 * 1024
export const PREVIEW_COMPARISON_HOST_MEMORY_FRACTION = 0.25
export const PREVIEW_COMPARISON_CONCURRENT_SESSIONS = 2
export const PREVIEW_COMPARISON_ON_DEMAND_SESSIONS = 1

export const PREVIEW_COPY = {
  action: 'Preview',
  title: 'Application preview',
  close: 'Close preview',
  retry: 'Retry',
  stop: 'Stop',
  start: 'Start preview',
  revision: 'Review revision',
  sessionRevision: 'Preview revision',
  configuration: 'Configuration',
  identity: 'Environment',
  image: 'Image',
  toolchain: 'Toolchain',
  projectRoot: 'Project root',
  installCommand: 'Install command',
  serviceCommand: 'Service command',
  readinessRoute: 'Readiness route',
  requirements: 'Data and service requirements',
  seededRequirement: (name: string) => `${name} (seed data)`,
  current: 'Current revision',
  stale: 'Preview belongs to an older revision',
  loading: 'Loading preview information',
  noConfiguration: 'This review has no preview configuration.',
  authorization: 'Preview configuration needs local authorization.',
  capacity: PREVIEW_CAPACITY_UNAVAILABLE,
  unsupported: 'This configuration does not support a browser preview.',
  browserUnavailable: 'The embedded preview browser is unavailable.',
  endpointUnavailable: 'The preview endpoint is unavailable.',
  noSession: 'No preview session is running.',
  logs: 'Build and runtime logs',
  dropped: (count: number) => `${count} earlier log bytes omitted`,
  resize: 'Resize preview panel',
  back: 'Back',
  forward: 'Forward',
  reload: 'Reload',
  address: 'Preview address',
  route: 'Route',
  openRoute: 'Open route',
  routeNotFoundByProbe: (route: string) => `An unauthenticated check did not find ${route}. Navigation was attempted.`,
  routeUnknown: 'Route availability is unknown. Navigation was attempted.',
  routeUnavailable: 'Route availability could not be checked on this side.',
  viewport: 'Viewport',
  desktop: 'Desktop',
  tablet: 'Tablet',
  mobile: 'Mobile',
  stopped: 'Preview stopped',
  running: 'Guest ready',
  error: 'Preview information could not be loaded.',
  failure: (reason: PreviewFailure) => `Preview failed during ${reason}.`,
  unavailableReason: (reason: PreviewUnavailable) => reason === 'capacity'
    ? PREVIEW_CAPACITY_UNAVAILABLE : `Preview unavailable: ${reason}.`,
  before: 'Before',
  after: 'After',
  identicalRevisions: 'Identical revisions',
  sharedSession: 'Before and After point to the same commit. One preview session is available.',
  sideBySide: 'Side by side',
  beforeOnly: 'Before only',
  afterOnly: 'After only',
  stopBefore: 'Stop Before',
  stopAfter: 'Stop After',
  compare: 'Compare revisions',
  baseAbsent: 'The base revision is unavailable for this pull request.',
  stalePair: 'The pull request revisions changed. These previews remain labeled with their original commits.',
  refreshPair: 'Use current revisions',
  onDemand: 'This device has room for one preview VM at a time. Stop one side before starting the other.',
  configurationSource: (revision: string) => `Before configuration copied from After ${revision}.`,
  copyConfiguration: 'Use After configuration for Before',
  overwriteTitle: 'Replace Before configuration?',
  overwriteDescription: 'The existing Before configuration and local authorization will be replaced with After settings.',
  cancelOverwrite: 'Keep Before configuration',
  confirmOverwrite: 'Replace configuration',
  copyConfigurationFailed: 'Before configuration could not be prepared.',
  configurationDifference: 'The sides use different preview configurations.',
  configurationMatch: 'Both sides use the same preview configuration.',
  configurationApprovalDifference: 'Both sides use the same preview configuration but have different local approval.',
  dataDifference: 'Configured seed data may differ between revisions.',
  independentState: 'Routes and viewport can be matched. Events, sign-in, and backend state are separate.',
  syncRoute: 'Open route on both sides',
  routeToSync: 'Route on both sides',
} as const
