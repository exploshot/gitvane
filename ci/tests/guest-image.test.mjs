import assert from 'node:assert/strict'
import { test } from 'node:test'
import { GUEST_ARCHITECTURES, GuestArchitectureRefusal, selectGuestArchitecture } from '../src/guest_arch.ts'

test('guest architecture inventory has exactly two Linux architectures', () => {
  const architectures = Object.keys(GUEST_ARCHITECTURES)
  assert.equal(architectures.length, 2)
  assert.deepEqual(architectures.sort(), ['aarch64-linux', 'x86_64-linux'])
})

test('guest architecture defaults to the engine machine', () => {
  assert.equal(selectGuestArchitecture('', 'x86_64'), 'x86_64-linux')
  assert.equal(selectGuestArchitecture('', 'aarch64'), 'aarch64-linux')
})

test('guest architecture mismatch is a typed refusal', () => {
  assert.throws(() => selectGuestArchitecture('aarch64-linux', 'x86_64'), GuestArchitectureRefusal)
  assert.throws(() => selectGuestArchitecture('x86_64-linux', 'aarch64'), GuestArchitectureRefusal)
  assert.throws(() => selectGuestArchitecture('x86_64-darwin', 'x86_64'), GuestArchitectureRefusal)
  assert.throws(() => selectGuestArchitecture('', 'unknown'), GuestArchitectureRefusal)
})
