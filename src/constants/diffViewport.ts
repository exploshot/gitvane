export const DIFF_VIEWPORT = {
  rowHeight: 24,
  headerRows: 1,
  overscanRows: 8,
  stickyMinimumHunks: 2,
  initialHeight: 480,
  indexBatchSize: 1024,
  yieldDelay: 0,
  externalScrollTolerancePx: 1,
} as const

export const DIFF_VIEWPORT_COPY = {
  preparing: 'Preparing diff view…',
  region: 'Diff content',
  file: 'File',
} as const
