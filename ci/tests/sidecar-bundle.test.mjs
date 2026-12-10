import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { GUEST_ARCHITECTURES, selectGuestArchitecture } from '../src/guest_arch.ts'

const source = readFileSync(new URL('../src/sidecar_bundle.ts', import.meta.url), 'utf8')
const entrypoint = readFileSync(new URL('../src/index.ts', import.meta.url), 'utf8')

test('sidecar bundle uses the two native Linux architectures', () => {
  const architectures = Object.keys(GUEST_ARCHITECTURES)
  assert.equal(architectures.length, 2)
  assert.equal(selectGuestArchitecture('', 'linux/amd64'), 'x86_64-linux')
  assert.equal(selectGuestArchitecture('', 'linux/arm64'), 'aarch64-linux')
  assert.match(source, /selectGuestArchitecture\(requestedArch, await dag\.defaultPlatform\(\)\)/)
})

test('sidecar nix config disables syscall filtering for emulated builds', () => {
  const config = source.match(/^export const NIX_CONFIG = '([^']+)'$/m)
  assert.ok(config)
  assert.match(config[1], /(?:^|\\n)filter-syscalls = false(?:\\n|$)/)
  assert.match(source, /\.withEnvVariable\('NIX_CONFIG', NIX_CONFIG\)/)
})

test('every sidecar nix build prints build logs', () => {
  const buildCommands = [...source.matchAll(/\bnix build[^\n]*/g)].map(([command]) => command)
  assert.equal(buildCommands.length, 2)
  for (const command of buildCommands) {
    assert.match(command, /(?:^|\s)--print-build-logs(?:\s|$)/)
  }
})

test('sidecar bundle entrypoint and manifest wiring are declared', () => {
  const declared = source.match(/for name in ([a-z-]+(?: [a-z-]+)+); do/)
  assert.ok(declared)
  const names = declared[1].split(' ')
  assert.equal(names.length, 2)
  assert.deepEqual(names, ['cloud-hypervisor', 'virtiofsd'])
  assert.match(entrypoint, /async sidecarBundle\(/)
  assert.match(entrypoint, /return sidecarBundle\(source, arch\)/)
  assert.match(source, /manifest\.json/)
  assert.match(source, /sha256sum/)
  assert.doesNotMatch(source, /passt/)
})
