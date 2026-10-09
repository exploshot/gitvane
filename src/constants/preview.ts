import type { PreviewFailure, PreviewUnavailable } from '@/types/generated/bindings'

export const PREVIEW_POLL_MS = 2_000
export const PREVIEW_ADAPTER_PROTOCOL_VERSION = 1
export const PREVIEW_LOG_CHAR_LIMIT = 16_384
export const PREVIEW_PANEL_DEFAULT_WIDTH_PX = 440
export const PREVIEW_PANEL_MIN_WIDTH_PX = 320
export const PREVIEW_PANEL_MAX_VIEWPORT_FRACTION = 0.65
export const PREVIEW_RESIZE_STEP_PX = 24
export const PREVIEW_VIEWPORT_THROTTLE_MS = 80
export const PREVIEW_TABLET_WIDTH_PX = 768
export const PREVIEW_MOBILE_WIDTH_PX = 390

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
  current: 'Current revision',
  stale: 'Preview belongs to an older revision',
  loading: 'Loading preview information',
  noConfiguration: 'This review has no preview configuration.',
  authorization: 'Preview configuration needs local authorization.',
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
  viewport: 'Viewport',
  desktop: 'Desktop',
  tablet: 'Tablet',
  mobile: 'Mobile',
  stopped: 'Preview stopped',
  running: 'Guest ready',
  error: 'Preview information could not be loaded.',
  failure: (reason: PreviewFailure) => `Preview failed during ${reason}.`,
  unavailableReason: (reason: PreviewUnavailable) => `Preview unavailable: ${reason}.`,
  adapter: 'Source mapping',
  adapterProtocol: (version: number) => `Development adapter protocol v${version}`,
  adapterAbsent: 'No development adapter is connected. Manual navigation is available.',
  adapterUnavailable: 'Source mapping is unavailable. Manual navigation is available.',
  adapterUnsupported: 'This adapter version, capability set, or build mode is unsupported. Manual navigation is available.',
  adapterError: 'The development adapter reported an error. Manual navigation is available.',
  adapterReady: (name: string, version: string) => `${name} ${version}`,
  adapterSsr: 'SSR and hydration mappings cover mounted client instances only.',
  adapterProduction: 'Production builds without source metadata cannot provide source mapping.',
  adapterNoFocus: 'This adapter does not support focusing a rendered instance.',
  adapterEmpty: 'No rendered instances are reported.',
  adapterNoChangedInstances: 'The current page reports rendered instances, but none matches a changed Svelte file.',
  adapterChangedFilesUnavailable: 'Changed files are unavailable. Manual navigation is available.',
  adapterSourceNotReported: (path: string) => `${path}: no rendered instance is reported on the current page. Manual navigation is available.`,
  adapterRoutes: 'Route hints',
  adapterRoutesHint: 'Routes are hints; reachability is not guaranteed.',
  adapterFocus: 'Focus instance',
  adapterSource: (path: string, line: number, column: number) => `${path}:${line}:${column}`,
} as const
