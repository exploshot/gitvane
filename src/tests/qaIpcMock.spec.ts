// @vitest-environment node
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { beforeEach, describe, expect, it } from 'vitest'

import { registeredCommandNames } from '@/tests/support/rustCommandNames'

import { control, fixtures, internals, noFixtureMessage } from '../../qa/ipc-mock'
import viteConfig from '../../vite.config'

const ROOT = process.cwd()
const REGISTRY_PATH = 'src-tauri/src/lib.rs'
const QA_MOCK_COMMAND_COUNT_FLOOR = 20
const NON_SPECTA_FIXTURE_KEYS = new Set(['plugin:dialog|open'])
const QA_PLUGIN_NAME = 'ngg-qa-ipc'

function isIpcErrorLike(value: unknown): value is { code: string; message: string } {
  return typeof value === 'object' && value !== null &&
    typeof (value as Record<string, unknown>).code === 'string' &&
    typeof (value as Record<string, unknown>).message === 'string'
}

function missingCoverage(registered: string[], covered: string[]): string[] {
  const coveredSet = new Set(covered)
  return registered.filter((name) => !coveredSet.has(name))
}

async function hasLiteralFixture(name: string): Promise<boolean> {
  if (!Object.hasOwn(fixtures, name)) return false
  const value = await internals.invoke(name)
  return value !== undefined
}

describe('qa/ipc-mock.ts fixture-table coverage', () => {
  beforeEach(() => {
    control.reset()
  })

  it('fails fast instead of passing on an empty or malformed collect_commands! parse', () => {
    expect(() => registeredCommandNames('')).toThrow('expected exactly one collect_commands!')
    expect(() => registeredCommandNames('fn main() {}')).toThrow('expected exactly one collect_commands!')
  })

  it('parses collect_commands! over a population floor independent of the parsed count', () => {
    const source = readFileSync(resolve(ROOT, REGISTRY_PATH), 'utf8')
    const registered = registeredCommandNames(source)
    expect(registered.length).toBeGreaterThanOrEqual(QA_MOCK_COMMAND_COUNT_FLOOR)
    expect(new Set(registered).size).toBe(registered.length)
  })

  it('every literal fixture key names a command actually registered in collect_commands!', () => {
    const source = readFileSync(resolve(ROOT, REGISTRY_PATH), 'utf8')
    const registered = registeredCommandNames(source)
    const specificFixtureKeys = Object.keys(fixtures).filter((key) => !NON_SPECTA_FIXTURE_KEYS.has(key))
    for (const key of specificFixtureKeys) expect(registered).toContain(key)
  })

  it('resolves every registered command to a literal, defined fixture entry', async () => {
    const source = readFileSync(resolve(ROOT, REGISTRY_PATH), 'utf8')
    const registered = registeredCommandNames(source)
    const covered: string[] = []
    for (const name of registered) if (await hasLiteralFixture(name)) covered.push(name)
    expect(missingCoverage(registered, covered)).toEqual([])
    expect(covered.length).toBe(registered.length)
  })

  it('has no fixture keys beyond the registered commands and the dialog plugin', () => {
    const source = readFileSync(resolve(ROOT, REGISTRY_PATH), 'utf8')
    const registered = new Set(registeredCommandNames(source))
    const specificFixtureKeys = Object.keys(fixtures).filter((key) => !NON_SPECTA_FIXTURE_KEYS.has(key))
    expect(specificFixtureKeys.filter((key) => !registered.has(key))).toEqual([])
    expect(specificFixtureKeys.length).toBe(registered.size)
  })

  it('reports a deliberately omitted command by name instead of passing silently', () => {
    const registered = ['get_commit_graph', 'list_branches', 'a_deliberately_omitted_command']
    const covered = ['get_commit_graph', 'list_branches']
    expect(missingCoverage(registered, covered)).toEqual(['a_deliberately_omitted_command'])
  })

  it('rejects a command with no fixture using a typed error naming it, never a silent default', async () => {
    const result = await internals.invoke('a_command_with_no_fixture').catch((error: unknown) => error)
    expect(isIpcErrorLike(result)).toBe(true)
    expect((result as { message: string }).message).toBe(noFixtureMessage('a_command_with_no_fixture'))
  })

  it('exposes a switch that forces a chosen command to reject with a typed IpcError', async () => {
    control.fail('get_commit_graph')
    const result = await internals.invoke('get_commit_graph').catch((error: unknown) => error)
    expect(isIpcErrorLike(result)).toBe(true)
    control.reset()
    await expect(internals.invoke('get_commit_graph')).resolves.toBeDefined()
  })
})

function flattenPlugins(value: unknown): unknown[] {
  if (Array.isArray(value)) return value.flatMap(flattenPlugins)
  if (value === null || value === undefined || value === false) return []
  return [value]
}

function pluginNames(config: { plugins?: unknown }): string[] {
  return flattenPlugins(config.plugins)
    .filter((plugin): plugin is { name: unknown } => typeof plugin === 'object' && plugin !== null && 'name' in plugin)
    .map((plugin) => plugin.name)
    .filter((name): name is string => typeof name === 'string')
}

async function resolveViteConfig(env: { command: 'build' | 'serve'; mode: string }) {
  if (typeof viteConfig !== 'function') {
    throw new Error('NGG-62: expected vite.config.ts default export to be a config function')
  }
  return viteConfig(env)
}

describe('the QA IPC mock is unreachable from a production build', () => {
  it('injects the QA plugin only when serving in qa mode', async () => {
    const serveQa = await resolveViteConfig({ command: 'serve', mode: 'qa' })
    expect(pluginNames(serveQa)).toContain(QA_PLUGIN_NAME)
  })

  it('excludes the QA plugin from every build-mode config, including a qa-mode build', async () => {
    const buildProduction = await resolveViteConfig({ command: 'build', mode: 'production' })
    const buildQa = await resolveViteConfig({ command: 'build', mode: 'qa' })
    expect(pluginNames(buildProduction)).not.toContain(QA_PLUGIN_NAME)
    expect(pluginNames(buildQa)).not.toContain(QA_PLUGIN_NAME)
  })

  it('excludes the QA plugin from normal dev serving', async () => {
    const serveDev = await resolveViteConfig({ command: 'serve', mode: 'development' })
    expect(pluginNames(serveDev)).not.toContain(QA_PLUGIN_NAME)
  })
})
