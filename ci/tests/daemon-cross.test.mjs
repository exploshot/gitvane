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
const { CacheVolume, Container, Directory } = await import(pathToFileURL(join(sdkRoot, 'dist/src/api/client.gen.js')).href)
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
      const value = query.includes('"--capacity"') ? JSON.stringify({ cpu_count: 6, memory_bytes: 12528943104 })
        : query.includes('"--probe"') ? '{}'
          : 'fixture-id'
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
  '@dagger.io/dagger': { CacheSharingMode: { Locked: 'LOCKED' }, Container, Directory, dag, argument: noopDecorator, func: noopDecorator, object: noopDecorator },
  './failure-probe.js': {},
  './guest_image.js': {},
  './nix_package.js': {},
  './sidecar_bundle.js': {},
  './resource-sizing.js': { AUTO_SIZING: 0, sizeReleaseBuild: () => 2, sizeRustTestThreads: () => 2 },
  './verify-lane-names.js': {},
  './verify-lanes.js': {},
  './sharded_cargo_paths.json': { default: {} },
}
const exports = {}
new Function('require', 'exports', compiled)((name) => {
  assert.ok(Object.hasOwn(modules, name), name)
  return modules[name]
}, exports)

test('arm64 to x86_64 daemon build serializes native builder, cross builder, runtime, and validator', async () => {
  const bundle = await new exports.Ci('', 1).daemonBuild(new Directory(context().select('directory')), 'x86_64-unknown-linux-musl', undefined, '38cdc59638cdc59638cdc59638cdc59638cdc596')
  assert.ok(bundle instanceof Directory)
  assert.ok(queries.length > 0)
  const has = fragment => queries.some(query => query.includes(fragment))
  const nativeTarget = 'aarch64-unknown-linux-musl'
  const crossTarget = 'x86_64-unknown-linux-musl'
  const wrapper = '#!/bin/sh\nexec cargo-zigbuild zig cc -- -target x86_64-linux-musl "$@"\n'
  const wrapperCreation = queries.find(query => query.includes('withNewFile (path: "zigcc-musl",contents: ' + JSON.stringify(wrapper) + ')'))
  assert.ok(wrapperCreation)
  assert.equal(parse(wrapperCreation).definitions[0].selectionSet.selections[0].name.value, 'directory')
  assert.ok(wrapperCreation.includes('file (path: "zigcc-musl")'))
  assert.ok(has('withFile (path: "/opt/zig/zigcc-musl",source: '))
  const nonDirectoryNewFileQueries = queries.filter(query => query.includes('withNewFile') && parse(query).definitions[0].selectionSet.selections[0].name.value !== 'directory')
  assert.equal(nonDirectoryNewFileQueries.length, 0)
  assert.ok(has('"--bin","verify_daemon_bundle","--target","' + nativeTarget + '"'))
  assert.ok(has('"--target","' + nativeTarget + '","cargo-zigbuild"'))
  assert.ok(has('"zigbuild","--locked","--profile","daemon-release","-p","gitvane-daemon","--bins","--target","' + crossTarget + '"'))
  assert.ok(has('container (platform: "linux/amd64")'))
  assert.ok(has('"--probe"'))
  assert.ok(has('withEnvVariable (name: "GITVANE_BUILD_COMMIT",value: "38cdc59638"'))
  assert.ok(has('container (platform: "linux/arm64")'))
  assert.ok(has('withDirectory (path: "/staged-bundle"'))
  assert.ok(has('"cp","-R","/staged-bundle","/bundle"'))
  assert.ok(has('"python3","/daemon_bundle.py","/bundle"'))
  assert.ok(has('withFile (path: "/verify_daemon_bundle"'))
  assert.ok(has('file (path: "/opt/daemon/verify_daemon_bundle")'))
  assert.ok(queries.every(query => !query.includes('[object Object]')))
})

test('daemon build refuses malformed commit input', async () => {
  await assert.rejects(new exports.Ci('', 1).daemonBuild(new Directory(context().select('directory')), 'x86_64-unknown-linux-musl', undefined, 'bad-commit'), /source revision/)
})
