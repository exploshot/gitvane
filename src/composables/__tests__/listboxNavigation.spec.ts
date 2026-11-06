import { h } from 'vue'
import { describe, expect, it } from 'vitest'

import {
  advanceTypeahead,
  collectSlotChoices,
  firstEnabledIndex,
  lastEnabledIndex,
  listboxOptionId,
  stepEnabledIndex,
  typeaheadIndex,
} from '@/composables/listboxNavigation'
import type { ListboxChoice } from '@/composables/listboxNavigation'
import { SELECT_NO_INDEX } from '@/constants/select'

const choices: ListboxChoice[] = [
  { value: 'a', label: 'Apple', disabled: true },
  { value: 'b', label: 'Banana', disabled: false },
  { value: 'c', label: 'Blueberry', disabled: false },
  { value: 'd', label: 'Cherry', disabled: true },
]

describe('listbox navigation', () => {
  it('finds enabled boundaries and reports none when every choice is disabled', () => {
    expect(firstEnabledIndex(choices)).toBe(1)
    expect(lastEnabledIndex(choices)).toBe(2)
    const blocked = choices.map(choice => ({ ...choice, disabled: true }))
    expect(firstEnabledIndex(blocked)).toBe(SELECT_NO_INDEX)
    expect(lastEnabledIndex(blocked)).toBe(SELECT_NO_INDEX)
  })

  it('steps over disabled choices without wrapping', () => {
    expect(stepEnabledIndex(choices, SELECT_NO_INDEX, 1)).toBe(1)
    expect(stepEnabledIndex(choices, SELECT_NO_INDEX, -1)).toBe(2)
    expect(stepEnabledIndex(choices, 1, 1)).toBe(2)
    expect(stepEnabledIndex(choices, 2, 1)).toBe(2)
    expect(stepEnabledIndex(choices, 1, -1)).toBe(1)
  })

  it('builds stable option ids', () => {
    expect(listboxOptionId('lb', 3)).toBe('lb-option-3')
  })

  it('extends the typeahead query inside the reset window and restarts after it', () => {
    const first = advanceTypeahead({ query: '', at: 0 }, 'b', 100, 600)
    expect(first).toEqual({ query: 'b', at: 100 })
    expect(advanceTypeahead(first, 'l', 500, 600)).toEqual({ query: 'bl', at: 500 })
    expect(advanceTypeahead(first, 'c', 900, 600)).toEqual({ query: 'c', at: 900 })
  })

  it('matches typeahead by prefix, skips disabled choices and cycles repeated characters', () => {
    expect(typeaheadIndex(choices, SELECT_NO_INDEX, 'b')).toBe(1)
    expect(typeaheadIndex(choices, 1, 'bl')).toBe(2)
    expect(typeaheadIndex(choices, 1, 'bb')).toBe(2)
    expect(typeaheadIndex(choices, 2, 'bb')).toBe(1)
    expect(typeaheadIndex(choices, 1, 'a')).toBe(SELECT_NO_INDEX)
    expect(typeaheadIndex(choices, 1, 'zz')).toBe(SELECT_NO_INDEX)
    expect(typeaheadIndex(choices, 1, '')).toBe(SELECT_NO_INDEX)
  })

  it('collects choices from nested slot option vnodes', () => {
    const nodes = [
      h('option', { value: 'x' }, 'Ex'),
      [h('option', { value: 'y', disabled: '' }, 'Why')],
      h('option', {}, 'Zed'),
      h('span', 'ignored'),
    ]
    expect(collectSlotChoices(nodes)).toEqual([
      { value: 'x', label: 'Ex', disabled: false },
      { value: 'y', label: 'Why', disabled: true },
      { value: 'Zed', label: 'Zed', disabled: false },
    ])
  })
})
