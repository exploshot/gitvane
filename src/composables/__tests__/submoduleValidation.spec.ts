import { describe, expect, it } from 'vitest'
import { isSubmoduleListing, isSubtreeListing, isValidSubtreePrefix } from '@/composables/submoduleValidation'
import { listing, subtreeListing } from '@/composables/__tests__/submoduleFixtures'

describe('submodule validation', () => {
  it('rejects duplicate paths and escaping subtree prefixes', () => {
    const payload = listing()
    expect(payload.entries.length).toBeGreaterThan(0)
    expect(isSubmoduleListing(payload)).toBe(true)
    expect(isSubmoduleListing({ ...payload, entries: [...payload.entries, payload.entries[0]] })).toBe(false)
    expect(isValidSubtreePrefix('vendor/child')).toBe(true)
    expect(isValidSubtreePrefix('vendor/../child')).toBe(false)
    expect(isSubtreeListing(subtreeListing({ entries: [] }))).toBe(true)
  })
})
