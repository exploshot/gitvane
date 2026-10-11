import { describe, expect, it } from 'vitest'
import { SHORT_OID_LENGTH, shortOid } from '@/constants/oid'

describe('shortOid', () => {
  it('uses the shared prefix length without changing shorter IDs', () => {
    const oid = 'a'.repeat(SHORT_OID_LENGTH + 1)
    expect(shortOid(oid)).toBe('a'.repeat(SHORT_OID_LENGTH))
    expect(shortOid(oid, 'compact')).toBe('a'.repeat(SHORT_OID_LENGTH - 1))
    expect(shortOid('abc')).toBe('abc')
  })
})
