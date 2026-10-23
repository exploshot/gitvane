import assert from 'node:assert/strict'
import { test } from 'node:test'
import { GUEST_ARCHITECTURES, GuestArchitectureRefusal, selectGuestArchitecture, selectNativeGuestArchitecture } from '../src/guest_arch.ts'

test('guest architecture inventory has exactly two Linux architectures', () => {
  const architectures = Object.keys(GUEST_ARCHITECTURES)
  assert.equal(architectures.length, 2)
  assert.deepEqual(architectures.sort(), ['aarch64-linux', 'x86_64-linux'])
})

test('guest architecture defaults to the engine platform', () => {
  assert.equal(selectGuestArchitecture('', 'linux/amd64'), 'x86_64-linux')
  assert.equal(selectGuestArchitecture('', 'linux/arm64'), 'aarch64-linux')
})

test('a requested guest architecture must match the engine', () => {
  assert.equal(selectNativeGuestArchitecture('aarch64-linux', 'linux/arm64'), 'aarch64-linux')
  assert.equal(selectNativeGuestArchitecture('x86_64-linux', 'linux/amd64'), 'x86_64-linux')
  assert.throws(() => selectNativeGuestArchitecture('aarch64-linux', 'linux/amd64'), GuestArchitectureRefusal)
  assert.throws(() => selectNativeGuestArchitecture('x86_64-linux', 'linux/arm64'), GuestArchitectureRefusal)
  assert.equal(selectGuestArchitecture('aarch64-linux', 'linux/amd64'), 'aarch64-linux')
})

test('unsupported guest or engine architecture is a typed refusal', () => {
  assert.throws(() => selectGuestArchitecture('x86_64-darwin', 'linux/amd64'), GuestArchitectureRefusal)
  assert.throws(() => selectGuestArchitecture('', 'linux/riscv64'), GuestArchitectureRefusal)
  assert.throws(() => selectNativeGuestArchitecture('x86_64-darwin', 'linux/amd64'), GuestArchitectureRefusal)
})
