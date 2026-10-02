import { describe, expect, it } from 'vitest'

import {
  EXPLORER_EXPANSION_MAX_KEY_BYTES,
  EXPLORER_EXPANSION_MAX_SERIALIZED_BYTES,
} from '@/constants/explorer'
import { isExplorerExpansionMap, normalizeExplorerExpansions } from '@/composables/explorerExpansion'

describe('explorer expansion maps', () => {
  it('drops oldest collapsed entries to keep near-maximum ref keys within the view-state budget', () => {
    const entries = Array.from({ length: 65 }, (_, index) => {
      const prefix = `ref:${index}:`
      return [`${prefix}${'x'.repeat(EXPLORER_EXPANSION_MAX_KEY_BYTES - prefix.length)}`, false] as const
    })
    const expansions = Object.fromEntries(entries)
    const normalized = normalizeExplorerExpansions(expansions)

    expect(isExplorerExpansionMap(expansions)).toBe(false)
    expect(new TextEncoder().encode(JSON.stringify(normalized)).length)
      .toBeLessThanOrEqual(EXPLORER_EXPANSION_MAX_SERIALIZED_BYTES)
    expect(Object.keys(normalized)).not.toContain(entries[0]![0])
    expect(normalized[entries[entries.length - 1]![0]]).toBe(false)
  })
})
