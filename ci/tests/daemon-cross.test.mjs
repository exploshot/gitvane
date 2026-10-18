import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, join } from 'node:path'
import { test } from 'node:test'
import { fileURLToPath, pathToFileURL } from 'node:url'

const require = createRequire(import.meta.url)
const sdkRoot = process.env.NGG_CI_SDK_FIXTURE ?? dirname(dirname(dirname(fileURLToPath(import.meta.resolve('@dagger.io/dagger')))))
const typescriptPath = process.env.NGG_CI_TYPESCRIPT_FIXTURE ?? require.resolve('typescript')
const typescript = require(typescriptPath)
const { Container } = await import(pathToFileURL(join(sdkRoot, 'dist/src/api/client.gen.js')).href)
const { Context } = await import(pathToFileURL(join(sdkRoot, 'dist/src/common/context.js')).href)
const { buildQuery } = await import(pathToFileURL(join(sdkRoot, 'dist/src/common/graphql/compute_query.js')).href)
const source = readFileSync(new URL('../src/index.ts', import.meta.url), 'utf8')
const compiled = typescript.transpileModule(source, {
  compilerOptions: {
    experimentalDecorators: true,
    module: typescript.ModuleKind.CommonJS,
    target: typescript.ScriptTarget.ES2022,
  },
}).outputText
const noopDecorator = () => () => {}
const modules = {
  '@dagger.io/dagger': { Container, argument: noopDecorator, func: noopDecorator, object: noopDecorator },
  './failure-probe.js': {},
  './guest_image.js': {},
  './sidecar_bundle.js': {},
  './resource-sizing.js': {},
  './verify-lane-names.js': {},
  './verify-lanes.js': {},
  './sharded_cargo_paths.json': { default: {} },
}
const exports = {}
new Function('require', 'exports', compiled)((name) => {
  assert.ok(Object.hasOwn(modules, name), name)
  return modules[name]
}, exports)

test('arm64 to x86_64 daemon cross path serializes the compiler wrapper as a GraphQL string', () => {
  const base = new Container(new Context().select('container', { platform: 'linux/arm64' }))
  const container = new exports.Ci().muslCrossContainer(base, 'aarch64-unknown-linux-musl', 'x86_64-unknown-linux-musl')
  const operations = container._ctx._queryTree.filter(({ operation }) => operation === 'withNewFile')
  assert.equal(operations.length, 1)
  assert.equal(typeof operations[0].args.contents, 'string')
  const query = buildQuery([...container._ctx._queryTree, { operation: 'id' }])
  const wrapper = '#!/bin/sh\nexec cargo-zigbuild zig cc -- -target x86_64-linux-musl "$@"\n'
  assert.ok(query.includes(`withNewFile (path: "/opt/zig/zigcc-musl",contents: ${JSON.stringify(wrapper)})`))
})
