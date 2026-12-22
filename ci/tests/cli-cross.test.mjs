import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, join } from 'node:path'
import { test } from 'node:test'
import { fileURLToPath, pathToFileURL } from 'node:url'

const require = createRequire(import.meta.url)
const sdkRoot = process.env.NGG_CI_SDK_FIXTURE ?? dirname(dirname(dirname(fileURLToPath(import.meta.resolve('@dagger.io/dagger')))))
const typescriptPath = process.env.NGG_CI_TYPESCRIPT_FIXTURE ?? require.resolve('typescript')
const graphqlPath = process.env.NGG_CI_GRAPHQL_FIXTURE ?? require.resolve('graphql')
const typescript = require(typescriptPath)
const { parse } = require(graphqlPath)
const { CacheVolume, Container, Directory, File } = await import(pathToFileURL(join(sdkRoot, 'dist/src/api/client.gen.js')).href)
const { Context } = await import(pathToFileURL(join(sdkRoot, 'dist/src/common/context.js')).href)
const source = readFileSync(process.env.NGG_CI_SOURCE_FIXTURE ?? new URL('../src/index.ts', import.meta.url), 'utf8')
const compiled = typescript.transpileModule(source, {
  compilerOptions: {
    experimentalDecorators: true,
    module: typescript.ModuleKind.CommonJS,
    target: typescript.ScriptTarget.ES2022,
  },
}).outputText
const noopDecorator = () => () => {}
const queries = []
const response = (selectionSet, value) => {
  const selected = selectionSet.selections[0]
  if (selected.kind === 'InlineFragment') return response(selected.selectionSet, value)
  return { [selected.name.value]: selected.selectionSet ? response(selected.selectionSet, value) : value }
}
const connection = {
  getGQLClient: () => ({
    request: async query => {
      const tree = parse(query)
      queries.push(query)
      const value = query.includes('"--capacity"') ? JSON.stringify({ cpu_count: 6, memory_bytes: 12528943104 }) : 'fixture-id'
      return response(tree.definitions[0].selectionSet, value)
    },
  }),
}
const context = () => new Context([], connection)
const dag = {
  container: options => new Container(context().select('container', options)),
  directory: () => new Directory(context().select('directory')),
  cacheVolume: key => new CacheVolume(context().select('cacheVolume', { key })),
  defaultPlatform: async () => 'linux/arm64',
}
const modules = {
  '@dagger.io/dagger': { CacheSharingMode: { Locked: 'LOCKED' }, Container, Directory, File, dag, argument: noopDecorator, func: noopDecorator, object: noopDecorator },
  './failure-probe.js': {},
  './guest_image.js': {},
  './nix_package.js': {},
  './sidecar_bundle.js': {},
  './resource-sizing.js': { AUTO_SIZING: 0, sizeGate: () => ({ cargoJobs: 2 }), sizeRustTestThreads: () => 2 },
  './verify-lane-names.js': {},
  './verify-lanes.js': {},
  './sharded_cargo_paths.json': { default: {} },
}
const exports = {}
new Function('require', 'exports', compiled)((name) => {
  assert.ok(Object.hasOwn(modules, name), name)
  return modules[name]
}, exports)

const build = async (target, devGuestPins) => {
  queries.length = 0
  const bundle = await new exports.Ci('', 1).cliBuildLinux(new Directory(context().select('directory')), target, '', devGuestPins)
  assert.ok(bundle instanceof Directory)
  const probeQueries = queries.length
  await bundle.id()
  assert.ok(queries.length > probeQueries)
  return queries.slice()
}

test('arm64 engine cross-builds static x86_64 musl gv and helper', async () => {
  const recorded = await build('x86_64-unknown-linux-musl')
  const has = fragment => recorded.some(query => query.includes(fragment))
  const wrapper = '#!/bin/sh\nexec cargo-zigbuild zig cc -- -target x86_64-linux-musl "$@"\n'
  const wrapperCreation = recorded.find(query => query.includes('withNewFile (path: "zigcc-musl",contents: ' + JSON.stringify(wrapper) + ')'))
  assert.ok(wrapperCreation)
  assert.equal(parse(wrapperCreation).definitions[0].selectionSet.selections[0].name.value, 'directory')
  assert.ok(wrapperCreation.includes('file (path: "zigcc-musl")'))
  assert.ok(has('withFile (path: "/opt/zig/zigcc-musl",source: '))
  const nonDirectoryNewFileQueries = recorded.filter(query => query.includes('withNewFile') && parse(query).definitions[0].selectionSet.selections[0].name.value !== 'directory')
  assert.equal(nonDirectoryNewFileQueries.length, 0)
  assert.ok(has('"--target","aarch64-unknown-linux-musl","cargo-zigbuild"'))
  assert.ok(has('"zigbuild","--locked","-p","gitvane-cli","-p","git-engine","--bins","--target","x86_64-unknown-linux-musl","--features","gitvane-cli/musl-cross"'))
  assert.ok(has('statically linked'))
  assert.ok(has('container (platform: "linux/amd64")'))
  assert.ok(has('/bundle/gv --version | sed'))
  assert.ok(has('test -s /bundle/schema'))
  assert.ok(has('withFile (path: "schema",source: '))
  assert.ok(has('withFile (path: "/bundle/gv",source: '))
  assert.ok(has('"/cli-output/gv"'))
  assert.ok(has('"/cli-output/gitvane-structural-helper"'))
  assert.ok(recorded.every(query => !query.includes('Requested gv target must match')))
})

test('arm64 engine retains the native GNU gv and helper build path', async () => {
  const recorded = await build('aarch64-unknown-linux-gnu')
  const has = fragment => recorded.some(query => query.includes(fragment))
  assert.ok(has('host: aarch64-unknown-linux-gnu'))
  assert.ok(has('"build","--locked","-p","gitvane-cli","--bin","gv","--target","aarch64-unknown-linux-gnu"'))
  assert.ok(has('"build","--locked","-p","git-engine","--bin","gitvane-structural-helper","--target","aarch64-unknown-linux-gnu"'))
  assert.ok(has('"/cli-output/gv"'))
  assert.ok(has('"/cli-output/gitvane-structural-helper"'))
  assert.ok(recorded.every(query => !query.includes('"zigbuild"')))
})


test('CLI builders mount and forward optional guest pins for musl and GNU only when supplied', async () => {
  const pins = new File(context().select('file', { path: 'fixture-guest-pins.txt' }))
  for (const target of ['x86_64-unknown-linux-musl', 'aarch64-unknown-linux-musl', 'aarch64-unknown-linux-gnu']) {
    const normal = await build(target)
    assert.ok(normal.length > 0)
    assert.ok(normal.every(query => !query.includes('/opt/gitvane-dev-guest-pins.txt')))
    const dev = await build(target, pins)
    assert.ok(dev.length > 0)
    assert.ok(dev.some(query => query.includes('withMountedFile (path: "/opt/gitvane-dev-guest-pins.txt",source: ')))
    assert.ok(dev.some(query => query.includes('name: "GITVANE_DEV_GUEST_IMAGE_PINS",value: "/opt/gitvane-dev-guest-pins.txt"')))
  }
})

test('GNU CLI export records a nonempty probed schema beside gv', async () => {
  const recorded = await build('aarch64-unknown-linux-gnu')
  assert.ok(recorded.length > 0)
  assert.ok(recorded.some(query => query.includes('/cli-output/gv --version | sed')
    && query.includes('> /cli-output/schema && test -s /cli-output/schema')))
})
