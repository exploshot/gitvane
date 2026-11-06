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

export const SELECT_LISTENER_ATTR = /^on(?!Change$)/
export const SELECT_FRAME_ATTRS: readonly string[] = ['class', 'style']
export const SELECT_SHARED_NAME_ATTRS: readonly string[] = ['aria-label', 'aria-labelledby', 'aria-describedby']

export const SELECT_UI_SUFFIX = {
  trigger: '.trigger',
  popup: '.popup',
} as const
