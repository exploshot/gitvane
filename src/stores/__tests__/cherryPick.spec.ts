import { createPinia, disposePinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { CHERRY_PICK_COPY } from '@/constants/cherryPick'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useCherryPickStore } from '@/stores/cherryPick'
import { useConflictStore } from '@/stores/conflict'
import { useMessagesStore } from '@/stores/messages'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useToastStore } from '@/stores/toasts'

const commands = vi.hoisted(() => ({
  cherryPickCommits: vi.fn(), continueCherryPick: vi.fn(), abortCherryPick: vi.fn(),
  skipCherryPick: vi.fn(), cherryPickInProgress: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const PATH = '/cherry-pick'
const OTHER_PATH = '/other'
const SHA = 'a'.repeat(40)
let pinia: ReturnType<typeof createPinia>

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>(release => { resolve = release })
  return { promise, resolve }
}

function setup() {
  const repository = useRepositoryStore()
  repository.$patch({ repoPath: PATH, loadState: 'ready' })
  const refresh = vi.spyOn(repository, 'refreshRepository').mockResolvedValue(true)
  const conflicts = vi.spyOn(useConflictStore(), 'loadConflicts').mockResolvedValue()
  const shell = useShellStore()
  shell.navigate({ view: 'repository', surface: 'graph' })
  return { repository, refresh, conflicts, shell, store: useCherryPickStore(), tasks: useBackgroundTasksStore() }
}

beforeEach(() => {
  vi.resetAllMocks()
  pinia = createPinia()
  setActivePinia(pinia)
  commands.cherryPickInProgress.mockResolvedValue({ status: 'ok', data: false })
  commands.cherryPickCommits.mockResolvedValue({ status: 'ok', data: { commitOid: SHA } })
})

afterEach(() => { disposePinia(pinia) })

describe('cherry-pick operations', () => {
  it('tracks the pick in Background jobs and refreshes after a clean result', async () => {
    const { store, tasks, refresh } = setup()
    const gate = deferred<{ status: 'ok'; data: { commitOid: string } }>()
    commands.cherryPickCommits.mockReturnValueOnce(gate.promise)
    const running = store.run(PATH, 'pick', [SHA])
    expect(tasks.tasks.length).toBeGreaterThan(0)
    expect(tasks.tasks.some(task => task.subject === CHERRY_PICK_COPY.actions.pick && task.repoPath === PATH)).toBe(true)
    expect(store.sessionFor(PATH).pending).toBe(true)
    gate.resolve({ status: 'ok', data: { commitOid: SHA } })
    expect(await running).toBe(true)
    expect(commands.cherryPickCommits).toHaveBeenCalledWith(PATH, [SHA])
    expect(refresh).toHaveBeenCalledTimes(1)
    expect(store.sessionFor(PATH).inProgress).toBe(false)
    expect(store.sessionFor(PATH).pending).toBe(false)
    expect(tasks.tasks).toHaveLength(0)
  })

  it('refreshes conflicts after failure and reports the error only in the message centre', async () => {
    const { store, tasks, refresh, conflicts, shell } = setup()
    commands.cherryPickCommits.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'Pick conflicts' } })
    commands.cherryPickInProgress.mockResolvedValueOnce({ status: 'ok', data: true })
    expect(await store.run(PATH, 'pick', [SHA])).toBe(false)
    expect(refresh).toHaveBeenCalledTimes(1)
    expect(conflicts).toHaveBeenCalledWith(PATH, null)
    expect(store.sessionFor(PATH).inProgress).toBe(true)
    expect(shell.repositorySurface).toBe('conflicts')
    const messages = useMessagesStore().items
    expect(messages.length).toBeGreaterThan(0)
    expect(messages.some(message => message.severity === 'error' && message.text === 'Pick conflicts')).toBe(true)
    expect(tasks.failures.length).toBeGreaterThan(0)
    expect(useToastStore().items).toHaveLength(0)
  })

  it.each(['continue', 'abort', 'skip'] as const)('refreshes native recovery after %s', async action => {
    const { store, refresh } = setup()
    store.sessionFor(PATH).inProgress = true
    const command = action === 'continue' ? commands.continueCherryPick
      : action === 'abort' ? commands.abortCherryPick : commands.skipCherryPick
    command.mockResolvedValueOnce({ status: 'ok', data: { commitOid: SHA } })
    expect(await store.run(PATH, action)).toBe(true)
    expect(command).toHaveBeenCalledWith(PATH)
    expect(refresh).toHaveBeenCalledTimes(1)
    expect(commands.cherryPickInProgress).toHaveBeenCalledWith(PATH)
    expect(store.sessionFor(PATH).inProgress).toBe(false)
  })

  it('recovers a paused operation even after a transport rejection', async () => {
    const { store, refresh, conflicts } = setup()
    commands.cherryPickCommits.mockRejectedValueOnce(new Error('Transport failed'))
    commands.cherryPickInProgress.mockResolvedValueOnce({ status: 'ok', data: true })
    expect(await store.run(PATH, 'pick', [SHA])).toBe(false)
    expect(refresh).toHaveBeenCalledTimes(1)
    expect(conflicts).toHaveBeenCalledWith(PATH, null)
    const messages = useMessagesStore().items
    expect(messages.length).toBeGreaterThan(0)
    expect(messages.some(message => message.text === 'Transport failed')).toBe(true)
  })

  it('does not refresh or navigate another repository after an in-flight pick', async () => {
    const { store, repository, refresh, conflicts, shell } = setup()
    const gate = deferred<{ status: 'error'; error: { code: 'git'; message: string } }>()
    commands.cherryPickCommits.mockReturnValueOnce(gate.promise)
    commands.cherryPickInProgress.mockResolvedValueOnce({ status: 'ok', data: true })
    const running = store.run(PATH, 'pick', [SHA])
    repository.repoPath = OTHER_PATH
    gate.resolve({ status: 'error', error: { code: 'git', message: 'Pick conflicts' } })
    await running
    expect(commands.cherryPickCommits).toHaveBeenCalledTimes(1)
    expect(refresh).not.toHaveBeenCalled()
    expect(conflicts).not.toHaveBeenCalled()
    expect(shell.repositorySurface).toBe('graph')
  })

  it('ignores a recovery read superseded by a mutation', async () => {
    const { store } = setup()
    const gate = deferred<{ status: 'ok'; data: boolean }>()
    commands.cherryPickInProgress.mockReturnValueOnce(gate.promise)
    const recovery = store.recover(PATH)
    await store.run(PATH, 'pick', [SHA])
    gate.resolve({ status: 'ok', data: true })
    await recovery
    expect(commands.cherryPickInProgress).toHaveBeenCalledTimes(2)
    expect(store.sessionFor(PATH).inProgress).toBe(false)
    expect(store.sessionFor(PATH).ready).toBe(true)
  })

  it('refuses malformed recovery data and publishes a message', async () => {
    const { store } = setup()
    commands.cherryPickInProgress.mockResolvedValueOnce({ status: 'ok', data: 'true' })
    await store.recover(PATH)
    expect(store.sessionFor(PATH).ready).toBe(false)
    const messages = useMessagesStore().items
    expect(messages.length).toBeGreaterThan(0)
    expect(messages.some(message => message.text === CHERRY_PICK_COPY.invalidRecovery)).toBe(true)
  })
})
