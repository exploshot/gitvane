import type { PreviewFailure, PreviewUnavailable } from '@/types/generated/bindings'

export const PREVIEW_POLL_MS = 2_000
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
  source: 'Source',
  sourceFile: 'Checked-in .gitvane/preview.yaml or .yml at this revision',
  sourceDetected: 'Detected from files at this revision',
  rejection: (reason: string) => `Preview configuration rejected: ${reason}.`,
  draft: 'Edit detected proposal JSON',
  saveDraft: 'Save draft',
  unsavedDraft: 'Save the edited draft before approving or starting it.',
  configurationChanged: 'Preview configuration changed in another window. Review and save this draft again.',
  exportDraft: 'Export .gitvane/preview.yaml',
  exportName: '.gitvane/preview.yaml',
  exported: 'Exported to .gitvane/preview.yaml in this worktree.',
  approve: 'Approve locally',
  invalidDraft: 'The edited preview proposal is invalid.',
  approvalFailed: 'Preview approval is unavailable.',
  exportFailed: 'Preview configuration export is unavailable.',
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
} as const
