export const DIFF_VIEWPORT = {
  rowHeight: 24,
  headerRows: 2,
  overscanRows: 8,
  initialHeight: 480,
  indexBatchSize: 1024,
  yieldDelay: 0,
  splitMinimumWidth: 700,
  splitGutterWidth: 60,
} as const

export const DIFF_VIEWPORT_COPY = {
  preparing: 'Preparing diff view…',
  region: 'Diff content',
  file: 'File',
} as const
