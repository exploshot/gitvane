import { LAYER } from '@/constants/layers'

export const SELECT_GEOMETRY = {
  layer: LAYER.listbox,
} as const

export const SELECT_TIMING = {
  typeaheadResetMs: 600,
} as const

export const SELECT_KEYS = {
  next: 'ArrowDown',
  previous: 'ArrowUp',
  first: 'Home',
  last: 'End',
  confirm: 'Enter',
  space: ' ',
  dismiss: 'Escape',
  leave: 'Tab',
} as const

export const SELECT_NO_INDEX = -1
