// @vitest-environment node
import { WORKER_FIXTURE_ORIGIN, WORKER_FIXTURE_PROFILE } from '../../qa/worker-ipc-fixture'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { beforeEach, describe, expect, it } from 'vitest'

import type { AdvisoryCorpusSyncOutcome, JobId, Stack, StashEntry, StashListing, SyncAdvisoryCorpusRequest } from '@/types/generated/bindings'

import { QA_COMMAND_UNAVAILABLE } from '@/constants/qa'
import { isStackListingPayload } from '@/composables/useStackPlan'
import { isRepositoryChangeToken } from '@/constants/repositoryRefresh'
import { registeredCommandNames } from '@/tests/support/rustSource'

import { control, fixtures, internals, noFixtureMessage } from '../../qa/ipc-mock'
import viteConfig from '../../vite.config'

const ROOT = process.cwd()
const REGISTRY_PATH = 'src-tauri/src/lib.rs'
const STORE_SCHEMA_PATH = 'crates/store/src/schema.rs'
const QA_REGISTERED_COMMAND_COUNT = 455
const QA_INSIGHT_COMMAND_COUNT = 9
const QA_PLUGIN_NAME = 'ngg-qa-ipc'
const QA_STACK_REPO = '/qa/gitvane'
const STASH_REPO = '/qa/stash-fixture'
const STASH_JOB = { queryKey: 'qa-stash-list', sequence: 1 } satisfies JobId
const STASH_SAVE = { message: 'Review fixture', includeUntracked: false, keepIndex: false }
const QA_ADVISORY_SYNC_REQUEST = { ecosystems: ['npm'], budgetBytes: 1024, force: false } satisfies SyncAdvisoryCorpusRequest

async function saveStash(repoPath = STASH_REPO): Promise<StashEntry> {
  return await internals.invoke('save_stash', { repoPath, request: STASH_SAVE }) as StashEntry
}

async function listStashes(repoPath = STASH_REPO): Promise<StashListing> {
  return await internals.invoke('list_stashes', { repoPath, job: STASH_JOB }) as StashListing
}

function isIpcErrorLike(value: unknown): value is { code: string; message: string } {
  return typeof value === 'object' && value !== null &&
    typeof (value as Record<string, unknown>).code === 'string' &&
    typeof (value as Record<string, unknown>).message === 'string'
}

function missingCoverage(registered: string[], covered: string[]): string[] {
  const coveredSet = new Set(covered)
  return registered.filter((name) => !coveredSet.has(name))
}

function registeredCommands(): string[] {
  const source = readFileSync(resolve(ROOT, REGISTRY_PATH), 'utf8')
  const registered = registeredCommandNames(source)
  expect(registered.length).toBe(QA_REGISTERED_COMMAND_COUNT)
  return registered
}

function storeSchemaVersion(): number {
  const source = readFileSync(resolve(ROOT, STORE_SCHEMA_PATH), 'utf8')
  const match = source.match(/pub const SCHEMA_VERSION: u32 = (\d+);/)
  if (!match) throw new Error('Missing store schema version')
  return Number(match[1])
}

async function hasLiteralFixture(name: string): Promise<boolean> {
  if (!Object.hasOwn(fixtures, name)) return false
  let args: Record<string, unknown> | undefined
  if (name === 'list_stashes') args = { repoPath: STASH_REPO, job: STASH_JOB }
  if (name === 'canonicalize_repository_path') args = { path: STASH_REPO }
  if (name === 'save_stash') args = { repoPath: STASH_REPO, request: STASH_SAVE }
  if (name === 'set_tool_approval_scope') args = { scope: 'global' }
  if (name === 'update_stack') args = { repoPath: QA_STACK_REPO, stack: await internals.invoke('get_stack') }
  if (name === 'set_review_nodes_expanded') args = { request: { nodeIds: [{ kind: 'file', fileId: 'qa-file' }], expanded: true } }
  if (name === 'sync_advisory_corpus') args = { request: QA_ADVISORY_SYNC_REQUEST }
  if (name === 'apply_stash' || name === 'pop_stash' || name === 'drop_stash') {
    const entry = await saveStash()
    args = { repoPath: STASH_REPO, request: { index: entry.index, oid: entry.oid, reinstateIndex: false } }
  }
  if (name === 'subscribe_remote_worker_output' || name === 'launch_remote_worker' || name === 'acknowledge_remote_worker_output') {
    await internals.invoke('close_window')
    args = { output: { onmessage: () => undefined } }
    if (name !== 'subscribe_remote_worker_output') {
      const subscription = await internals.invoke('subscribe_remote_worker_output', args) as { id: number }
      args = name === 'launch_remote_worker'
        ? { repoPath: WORKER_FIXTURE_ORIGIN.endpoint, profileId: WORKER_FIXTURE_PROFILE, taskId: 'qa-task', input: 'qa input' }
        : { subscription: subscription.id, delivered: 0 }
    }
  }
  try {
    const value = await internals.invoke(name, args)
    return value !== undefined
  } catch (error) {
    return isIpcErrorLike(error)
  }
}

describe('qa/ipc-mock.ts fixture-table coverage', () => {
  it('returns typed unavailable outcomes for repository insights without a QA repository', async () => {
    const registered = registeredCommands()
    const insightCommands = registered.filter(name => [
      'get_repository_pr_insights', 'get_repository_activity', 'get_ci_insights',
      'get_repository_coupling', 'get_file_hotspots', 'get_ownership_gaps', 'get_graph_date_map',
      'get_graph_date_selection', 'get_graph_heat_range',
    ].includes(name))
    expect(insightCommands).toHaveLength(QA_INSIGHT_COMMAND_COUNT)
    for (const command of insightCommands) {
      await expect(internals.invoke(command)).rejects.toMatchObject({ code: 'ipc', message: QA_COMMAND_UNAVAILABLE })
    }
  })

  it('covers changelog with a typed unavailable result without a QA repository', async () => {
    const registered = registeredCommands()
    expect(registered).toContain('get_changelog')
    await expect(internals.invoke('get_changelog', {
      repoPath: QA_STACK_REPO, fromRef: 'main', toRef: 'HEAD',
    })).rejects.toMatchObject({ code: 'ipc', message: QA_COMMAND_UNAVAILABLE })
  })

  it('covers agent egress host approval with typed unavailable results without a QA repository', async () => {
    const registered = registeredCommands()
    const approvalCommands = ['get_agent_egress_host_approval', 'approve_agent_egress_hosts']
    for (const command of approvalCommands) {
      expect(registered).toContain(command)
      await expect(internals.invoke(command)).rejects.toMatchObject({ code: 'ipc', message: QA_COMMAND_UNAVAILABLE })
    }
  })

  it.each([
    'cherry_pick_commits', 'continue_cherry_pick', 'abort_cherry_pick',
    'skip_cherry_pick', 'cherry_pick_in_progress',
  ])('covers %s with a typed unavailable result without a QA repository', async command => {
    expect(registeredCommands()).toContain(command)
    expect(Object.hasOwn(fixtures, command)).toBe(true)
    const args = command === 'cherry_pick_commits'
      ? { repoPath: QA_STACK_REPO, revisions: ['HEAD'] }
      : { repoPath: QA_STACK_REPO }
    await expect(internals.invoke(command, args)).rejects.toMatchObject({
      code: 'ipc', message: QA_COMMAND_UNAVAILABLE,
    })
  })

  it.each([
    'multiplan_show', 'multiplan_list', 'multiplan_create', 'multiplan_next',
    'multiplan_approve', 'multiplan_mark_read', 'multiplan_window_get', 'multiplan_window_set',
    'multiplan_create_from_stack', 'multiplan_nearby', 'multiplan_add_provider', 'put_local_check_definition',
    'list_local_check_definitions', 'remove_local_check_definition',
  ])('covers %s with a typed unavailable result without QA state', async command => {
    expect(registeredCommands()).toContain(command)
    expect(Object.hasOwn(fixtures, command)).toBe(true)
    await expect(internals.invoke(command)).rejects.toMatchObject({
      code: 'ipc', message: QA_COMMAND_UNAVAILABLE,
    })
  })

  it('keeps repository settings scoped to each QA repository', async () => {
    control.reset()
    expect(await internals.invoke('get_repository_settings', { repoPath: QA_STACK_REPO })).toEqual({
      structuralMergeEnabled: true,
      osSandboxAgentsEnabled: false,
    })
    expect(await internals.invoke('set_repository_settings', {
      repoPath: QA_STACK_REPO, structuralMergeEnabled: false,
    })).toEqual({ structuralMergeEnabled: false, osSandboxAgentsEnabled: false })
    expect(await internals.invoke('set_os_sandbox_agents_enabled', {
      repoPath: QA_STACK_REPO, enabled: true,
    })).toEqual({ structuralMergeEnabled: false, osSandboxAgentsEnabled: true })
    expect(await internals.invoke('get_repository_settings', { repoPath: QA_STACK_REPO })).toEqual({
      structuralMergeEnabled: false,
      osSandboxAgentsEnabled: true,
    })
    expect(await internals.invoke('get_repository_settings', { repoPath: STASH_REPO })).toEqual({
      structuralMergeEnabled: true,
      osSandboxAgentsEnabled: false,
    })
    expect(await internals.invoke('set_repository_settings', {
      repoPath: QA_STACK_REPO, structuralMergeEnabled: true,
    })).toEqual({ structuralMergeEnabled: true, osSandboxAgentsEnabled: true })
    control.reset()
    expect(await internals.invoke('get_repository_settings', { repoPath: QA_STACK_REPO })).toEqual({
      structuralMergeEnabled: true,
      osSandboxAgentsEnabled: false,
    })
  })

  it('covers bus conversations and conflict agent drafts with empty QA state', async () => {
    const inbox = await internals.invoke('list_bus_inbox')
    expect(inbox).toEqual({ rows: [], nextSeq: 0, hasMore: false })
    expect(await internals.invoke('conflict_agent_available')).toBeNull()
    expect(await internals.invoke('get_conflict_agent_draft')).toBeNull()
    await expect(internals.invoke('discard_conflict_agent_proposal')).rejects.toMatchObject({ code: 'ipc' })
    expect(Object.hasOwn(fixtures, 'get_conflict_agent_bundle')).toBe(true)
    expect(Object.hasOwn(fixtures, 'dispatch_conflict_agent')).toBe(true)
    expect(Object.hasOwn(fixtures, 'get_conflict_agent_proposal')).toBe(true)
    expect(Object.hasOwn(fixtures, 'accept_conflict_agent_proposal')).toBe(true)
  })

  it('returns Rust-shaped outcomes for the newly covered IPC commands', async () => {
    expect(await internals.invoke('get_host_platform')).toBe('linux')
    expect(await internals.invoke('list_flow_executions', { flowId: 'qa-flow' })).toEqual([])
    expect(await internals.invoke('get_flow_execution_for_run', { runId: 'qa-run' })).toBeNull()
    expect(await internals.invoke('get_agent_run_stats', { repositoryPath: QA_STACK_REPO })).toEqual({
      state: 'repositoryUnavailable',
    })
    expect(await internals.invoke('get_message_insights', { repoPath: QA_STACK_REPO, message: null })).toMatchObject({
      availability: 'unavailable', unavailableReason: 'repository', historyComplete: false,
    })
    expect(await internals.invoke('get_history_size')).toEqual({
      status: 'unavailable', data: { reason: 'repository' },
    })
    expect(await internals.invoke('get_preview_adapter')).toEqual({
      status: 'unavailable', adapterName: null, adapterVersion: null, buildMode: null,
      capabilities: [], instances: [], routeCandidates: [],
    })
    expect(await internals.invoke('read_preview_configuration_source')).toEqual({
      kind: 'unavailable', value: 'repository',
    })
    expect(await internals.invoke('write_preview_configuration')).toEqual({
      kind: 'unavailable', value: 'repository',
    })
    const identity = await internals.invoke('get_store_identity') as { schemaVersion: number }
    expect(identity.schemaVersion).toBe(storeSchemaVersion())
  })

  it('returns typed unavailable local agent review fixtures', async () => {
    await expect(internals.invoke('get_local_agent_review_capability')).resolves.toBe(false)
    await expect(internals.invoke('start_local_agent_review')).resolves.toEqual({ kind: 'unavailable', data: 'repositoryUnavailable' })
    await expect(internals.invoke('list_local_agent_reviews')).resolves.toEqual({ kind: 'unavailable', data: 'repositoryUnavailable' })
    await expect(internals.invoke('settle_local_agent_suggestion')).resolves.toEqual({ kind: 'unavailable', data: 'repositoryUnavailable' })
    await expect(internals.invoke('get_agent_author_artifact')).resolves.toEqual({ kind: 'Unavailable', data: { reason: 'WorktreeMissing' } })
  })

  it('refuses Author publish without a QA repository', async () => {
    await expect(internals.invoke('publish_agent_author', {
      runId: '00000000000000000000000000000001', repositoryPath: QA_STACK_REPO,
    })).rejects.toMatchObject({ code: 'ipc', message: QA_COMMAND_UNAVAILABLE })
  })

  it('returns a typed advisory sync outcome for the requested ecosystem', async () => {
    const outcome = await internals.invoke('sync_advisory_corpus', {
      request: QA_ADVISORY_SYNC_REQUEST,
    }) as AdvisoryCorpusSyncOutcome
    expect(outcome.imported).toEqual(['npm'])
    expect(outcome.failures).toEqual([])
    expect(outcome.ecosystems).toHaveLength(1)
    expect(outcome.ecosystems[0]?.status.provenance.freshness).toBe('fresh')
  })

  it('probes the advisory sync fixture with a valid request', async () => {
    await expect(hasLiteralFixture('sync_advisory_corpus')).resolves.toBe(true)
  })

  it('reports a typed unavailable mapping without fabricating a provider repository', async () => {
    await expect(internals.invoke('map_linked_provider_repository')).rejects.toMatchObject({
      code: 'ipc', message: QA_COMMAND_UNAVAILABLE,
    })
  })

  it.each(['inspect_context_target', 'get_file_history', 'get_file_blame'])(
    'reports a typed unavailable result for %s without a QA repository', async command => {
      await expect(internals.invoke(command, { repoPath: '/missing' })).rejects.toMatchObject({
        code: 'ipc', message: QA_COMMAND_UNAVAILABLE,
      })
    },
  )

  it('reconciles every branch in the QA stack with a typed in-sync outcome', async () => {
    const stack = await internals.invoke('get_stack') as Stack
    expect(stack.nodes).toHaveLength(1)
    await expect(internals.invoke('reconcile_stack', { repoPath: QA_STACK_REPO, stack })).resolves.toEqual(
      stack.nodes.map((node) => ({ branchName: node.branchName, outcome: { kind: 'inSync' } })),
    )
    control.fail('reconcile_stack')
    await expect(internals.invoke('reconcile_stack', { repoPath: QA_STACK_REPO, stack })).rejects.toMatchObject({ code: 'ipc' })
  })

  it('returns a valid stack listing from the QA IPC mock', async () => {
    const listing = await internals.invoke('list_stacks_for_repository', { repoPath: QA_STACK_REPO })
    expect(isStackListingPayload(listing)).toBe(true)
  })

  it('opens the selected QA repository and returns a valid change token', async () => {
    const selected = await internals.invoke('open_repository')
    expect(selected).toEqual({ kind: 'local', path: QA_STACK_REPO })
    const token = await internals.invoke('get_repository_change_token', { repoPath: QA_STACK_REPO })
    expect(isRepositoryChangeToken(token)).toBe(true)

    control.dialogPath = '/qa/another-repository'
    expect(await internals.invoke('open_repository')).toEqual({ kind: 'local', path: '/qa/another-repository' })
    control.dialogPath = null
    expect(await internals.invoke('open_repository')).toBeNull()
  })

  it('returns a picked clone folder or typed cancel without opening a repository', async () => {
    control.dialogPath = '/qa/clone-parent'
    expect(await internals.invoke('pick_clone_destination')).toBe('/qa/clone-parent')
    control.dialogPath = null
    expect(await internals.invoke('pick_clone_destination')).toBeNull()
  })

  it('models a private bounded worker channel and cumulative ACKs without retaining task input', async () => {
    control.reset()
    const received: unknown[] = []
    const first = await internals.invoke('subscribe_remote_worker_output', { output: { onmessage: (frame: unknown) => received.push(frame) } }) as { id: number; unacknowledgedLimit: number }
    const launch = await internals.invoke('launch_remote_worker', { repoPath: WORKER_FIXTURE_ORIGIN.endpoint, profileId: WORKER_FIXTURE_PROFILE, taskId: 'qa-task', input: 'private-worker-task' }) as { leaseId: string }
    let sent = 0
    for (let sequence = 1; sequence <= first.unacknowledgedLimit; sequence++) {
      control.workerOutput({ origin: WORKER_FIXTURE_ORIGIN, leaseId: launch.leaseId, sequence, update: { kind: 'chunk', stream: 'stdout', text: 'fixture output' } })
      sent++
    }
    expect(sent).toBeGreaterThan(0)
    expect(received).toHaveLength(sent)
    expect(() => control.workerOutput({ origin: WORKER_FIXTURE_ORIGIN, leaseId: launch.leaseId, sequence: sent + 1, update: { kind: 'finished', outcome: { kind: 'exited', code: 0 } } })).toThrow()
    await expect(internals.invoke('acknowledge_remote_worker_output', { subscription: first.id, delivered: sent + 1 })).rejects.toMatchObject({ code: 'validation' })
    await internals.invoke('acknowledge_remote_worker_output', { subscription: first.id, delivered: sent })
    control.workerOutput({ origin: WORKER_FIXTURE_ORIGIN, leaseId: launch.leaseId, sequence: sent + 1, update: { kind: 'finished', outcome: { kind: 'exited', code: 0 } } })
    expect(received).toHaveLength(sent + 1)
    expect(JSON.stringify(control.log)).not.toContain('private-worker-task')
    await internals.invoke('close_window')
    const next = await internals.invoke('subscribe_remote_worker_output', { output: { onmessage: () => undefined } }) as { id: number }
    expect(next.id).not.toBe(first.id)
    await expect(internals.invoke('acknowledge_remote_worker_output', { subscription: first.id, delivered: sent })).rejects.toMatchObject({ code: 'validation' })
  })

  beforeEach(() => {
    control.reset()
  })

  it('fails fast instead of passing on an empty or malformed collect_commands! parse', () => {
    expect(() => registeredCommandNames('')).toThrow('expected exactly one collect_commands!')
    expect(() => registeredCommandNames('fn main() {}')).toThrow('expected exactly one collect_commands!')
  })

  it('parses collect_commands! over a population floor independent of the parsed count', () => {
    const registered = registeredCommands()
    expect(new Set(registered).size).toBe(registered.length)
  })

  it('every literal fixture key names a command actually registered in collect_commands!', () => {
    const registered = registeredCommands()
    const specificFixtureKeys = Object.keys(fixtures)
    for (const key of specificFixtureKeys) expect(registered).toContain(key)
  })

  it('provides a defined outcome for every registered command fixture', async () => {
    const registered = registeredCommands()
    const covered: string[] = []
    for (const name of registered) if (await hasLiteralFixture(name)) covered.push(name)
    expect(missingCoverage(registered, covered)).toEqual([])
    expect(covered.length).toBe(registered.length)
  })

  it('has no fixture keys beyond the registered commands', () => {
    const registered = new Set(registeredCommands())
    const specificFixtureKeys = Object.keys(fixtures)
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

describe('QA stash fixtures', () => {
  beforeEach(() => control.reset())

  it('lists saved stashes newest first and retains the entry after apply', async () => {
    expect(await listStashes()).toEqual({ entries: [] })
    const older = await saveStash()
    const newer = await saveStash()
    expect(newer.oid).not.toBe(older.oid)
    const listing = await listStashes()
    expect(listing.entries).toHaveLength(2)
    expect(listing.entries.map(({ index, oid }) => ({ index, oid }))).toEqual([
      { index: 0, oid: newer.oid }, { index: 1, oid: older.oid },
    ])
    expect(newer).toMatchObject({ message: STASH_SAVE.message, untrackedParentOid: null })
    await expect(internals.invoke('apply_stash', {
      repoPath: STASH_REPO, request: { index: 1, oid: older.oid, reinstateIndex: true },
    })).resolves.toEqual(listing)
    expect(await listStashes()).toEqual(listing)
  })

  it('pops and drops only the requested identity and reindexes remaining entries', async () => {
    const older = await saveStash()
    const newer = await saveStash()
    const popped = await internals.invoke('pop_stash', {
      repoPath: STASH_REPO, request: { index: 0, oid: newer.oid, reinstateIndex: false },
    }) as StashListing
    expect(popped.entries).toHaveLength(1)
    expect(popped.entries[0]).toMatchObject({ index: 0, oid: older.oid })
    await expect(internals.invoke('drop_stash', {
      repoPath: STASH_REPO, request: { index: 0, oid: older.oid },
    })).resolves.toEqual({ entries: [] })
  })

  it('refuses stale identity and malformed requests without changing the list', async () => {
    const older = await saveStash()
    await saveStash()
    const listing = await listStashes()
    const mutations = ['apply_stash', 'pop_stash', 'drop_stash']
    expect(mutations).toHaveLength(3)
    for (const command of mutations) {
      await expect(internals.invoke(command, {
        repoPath: STASH_REPO, request: { index: 0, oid: older.oid, reinstateIndex: false },
      })).rejects.toMatchObject({ code: 'validation' })
      expect(await listStashes()).toEqual(listing)
    }
    await expect(internals.invoke('save_stash', {
      repoPath: STASH_REPO, request: { message: 'Missing flags' },
    })).rejects.toMatchObject({ code: 'validation' })
    expect(await listStashes()).toEqual(listing)
  })

  it('isolates repositories, snapshots and forced errors, and clears state on reset', async () => {
    await saveStash()
    expect(await listStashes('/qa/other-repository')).toEqual({ entries: [] })
    const listing = await listStashes()
    expect(listing.entries).toHaveLength(1)
    listing.entries.length = 0
    expect((await listStashes()).entries).toHaveLength(1)
    control.fail('pop_stash')
    const entry = (await listStashes()).entries[0]
    await expect(internals.invoke('pop_stash', {
      repoPath: STASH_REPO, request: { index: 0, oid: entry.oid, reinstateIndex: false },
    })).rejects.toMatchObject({ code: 'ipc' })
    expect((await listStashes()).entries).toHaveLength(1)
    control.reset()
    expect(await listStashes()).toEqual({ entries: [] })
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

describe('QA credential logging', () => {
  beforeEach(() => control.reset())
  it.each([
    ['connect_provider', { request: { token: 'private-provider-test-token' } }],
    ['connect_issue_tracker', { accessToken: 'private-tracker-test-token' }],
  ] as const)('redacts credential arguments for %s', async (command, args) => {
    await internals.invoke(command, args)
    expect(control.log).toEqual([{ command, args: { credentialsRedacted: true } }])
    expect(JSON.stringify(control.log)).not.toContain('private-')
  })
})
