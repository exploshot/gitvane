export const MODAL_COPY = {
  close: 'Close',
} as const

export const MODAL_FOCUSABLE_SELECTOR = [
  'a[href]',
  'button:not(:disabled)',
  'input:not(:disabled)',
  'select:not(:disabled)',
  'textarea:not(:disabled)',
  '[tabindex]:not([tabindex="-1"])',
].join(',')

export const MODAL_FIRST_INDEX = 0
export const MODAL_EMPTY_COUNT = 0
export const MODAL_LAYER = 1000

export const MODAL_ROOT_SELECTOR = '[role="dialog"],[role="alertdialog"]'
