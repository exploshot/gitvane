import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

const SOURCE = readFileSync(new URL('../../../ci/src/index.ts', import.meta.url), 'utf8')
const MIN_CARGO_TARGET_NAMES = 13
const METHOD_START = '  private cargoTargetVolume(name: string): string {'
const METHOD_END = '\n  }\n'
const CARGO_TARGET_MOUNT = '.withMountedCache(CARGO_TARGET_PATH, dag.cacheVolume(this.cargoTargetVolume(cacheVolume)), options)'
const STRUCTURE = fileURLToPath(new URL('./cargo_cache_structure.py', import.meta.url))
const SHARED_VOLUMES = ['CARGO_REGISTRY_VOLUME', 'CARGO_GIT_VOLUME', 'CARGO_DENY_HOME_VOLUME']
const SLOTS = ['a', 'b']
const ENGINE_SHARED_NAMES = ['ngg-cargo-target-rust-1.98.0-sharded-tests-snapshot-v1']
const CARGO_CACHE_PREFIX = 'ngg-cargo-target-rust-1.98.0'
const DAEMON_CACHE_PREFIX = 'ngg-daemon'
const CARGO_RELEASE_DEFAULT_PROFILE = 'release-default'
const DAEMON_RELEASE_CACHE = 'rust-1.98-daemon-release'
const DAEMON_TEST_CACHE = 'rust-1.98-test'
const DAEMON_CHECK_CACHE = 'rust-1.98-check'
const MUSL_LINT_TARGET = 'x86_64-unknown-linux-musl'
const nativeTarget = 'fixture-native'
const target = 'fixture-target'
const arch = 'fixture-arch'
const EXPECTED_DEFAULT_NAMES = [
  'ngg-cargo-target-rust-1.98.0-default',
  'ngg-cargo-target-rust-1.98.0-fast-clippy',
  'ngg-cargo-target-rust-1.98.0-guest-pins',
  'ngg-cargo-target-rust-1.98.0-sharded-tests-snapshot-v1',
  'ngg-cargo-target-rust-1.98.0-cli-build',
  'ngg-cargo-target-rust-1.98.0-gpui-release-default',
  'ngg-cargo-target-rust-1.98.0-macos-build',
  'ngg-cargo-target-rust-1.98.0-microvm-measurement-fixture-target',
  'ngg-cargo-target-rust-1.98.0-test-binaries-fixture-arch',
  'ngg-daemon-fixture-native-fixture-native-rust-1.98-daemon-release',
  'ngg-daemon-fixture-native-fixture-target-rust-1.98-daemon-release',
  'ngg-daemon-x86_64-unknown-linux-musl-rust-1.98-check',
  'ngg-daemon-fixture-target-rust-1.98-test',
]
const EXPECTED_TARGET_MOUNTS = 1

test('all cargo target names retain their default and isolate each slot', () => {
  const [templates, mountedTargets] = JSON.parse(execFileSync('python3', [STRUCTURE], { encoding: 'utf8' }))
  assert.ok(templates.length >= MIN_CARGO_TARGET_NAMES)
  assert.equal(new Set(templates).size, templates.length)
  assert.ok(SOURCE.includes("const RUST_TOOLCHAIN = '1.98.0'"))
  assert.ok(SOURCE.includes("const CARGO_CACHE_PREFIX = `ngg-cargo-target-${RUST_IMAGE.split('-')[0].replace(':', '-')}`"))
  assert.ok(SOURCE.includes("const DAEMON_CACHE_PREFIX = 'ngg-daemon'"))
  assert.ok(SOURCE.includes("const DAEMON_RELEASE_CACHE = `rust-1.98-${DAEMON_RELEASE_PROFILE}`"))
  assert.ok(SOURCE.includes("const DAEMON_RELEASE_PROFILE = 'daemon-release'"))
  assert.ok(SOURCE.includes("const DAEMON_TEST_CACHE = 'rust-1.98-test'"))
  assert.ok(SOURCE.includes("const DAEMON_CHECK_CACHE = 'rust-1.98-check'"))
  assert.ok(SOURCE.includes("const MUSL_LINT_TARGET = 'x86_64-unknown-linux-musl'"))

  const start = SOURCE.indexOf(METHOD_START)
  assert.ok(start >= 0)
  const bodyStart = start + METHOD_START.length
  const end = SOURCE.indexOf(METHOD_END, bodyStart)
  assert.ok(end > bodyStart)
  const volumeName = new Function('ENGINE_SHARED_VOLUMES', 'name', SOURCE.slice(bodyStart, end))
  const slotted = (cacheSlot, name) => volumeName.call({ cacheSlot }, new Set(ENGINE_SHARED_NAMES), name)
  assert.ok(SOURCE.includes('const ENGINE_SHARED_VOLUMES = new Set([CARGO_SHARDED_TEST_VOLUME])'))
  assert.match(SOURCE, /@func\(\)\s+cacheSlot: string\s+@func\(\)\s+engineSlots: number\s+@func\(\)\s+engineMemoryBytes: number\s+@func\(\)\s+engineLeased: boolean\s+constructor\(cacheSlot: string = '', engineSlots: number = AUTO_SIZING, engineMemoryBytes: number = AUTO_SIZING, engineLeased: boolean = false\) \{\s+if \([^\n]+\) throw new Error\([^\n]+\)\s+if \([^\n]+\) throw new Error\([^\n]+\)\s+if \([^\n]+\) throw new Error\([^\n]+\)\s+this\.cacheSlot = cacheSlot\s+this\.engineSlots = engineSlots\s+this\.engineMemoryBytes = engineMemoryBytes\s+this\.engineLeased = engineLeased\s+\}/)
  assert.equal(mountedTargets, EXPECTED_TARGET_MOUNTS)
  assert.ok(SOURCE.includes(CARGO_TARGET_MOUNT))

  const templateValues = { CARGO_CACHE_PREFIX, CARGO_RELEASE_DEFAULT_PROFILE, DAEMON_CACHE_PREFIX, DAEMON_RELEASE_CACHE, DAEMON_TEST_CACHE, DAEMON_CHECK_CACHE, MUSL_LINT_TARGET, nativeTarget, target, arch }
  const names = templates.map(template =>
    new Function(...Object.keys(templateValues), `return ${template}`)(...Object.values(templateValues)))
  assert.deepEqual([...names].sort(), [...EXPECTED_DEFAULT_NAMES].sort())
  for (const name of names) {
    assert.equal(slotted('', name), name)
    for (const slot of SLOTS) {
      assert.equal(slotted(slot, name), ENGINE_SHARED_NAMES.includes(name) ? name : `${name}-slot-${slot}`)
    }
  }
  for (const shared of SHARED_VOLUMES) {
    assert.ok(SOURCE.includes(`dag.cacheVolume(${shared})`))
  }
})
