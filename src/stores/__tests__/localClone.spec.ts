import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick, watchEffect } from 'vue'

import type { LocalCloneProgressEvent } from '@/types/generated/bindings'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'

const commands = vi.hoisted(() => ({
  startLocalClone: vi.fn(), cancelLocalClone: vi.fn(), pickCloneDestination: vi.fn(),
}))
const recent = vi.hoisted(() => ({ recordRepository: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
vi.mock('@/stores/recentRepositories', () => ({ useRecentRepositories: () => recent }))

const { MAX_PENDING_EVENTS_PER_JOB, MAX_PENDING_JOB_IDS, MAX_RETAINED_TERMINAL_JOBS, useLocalCloneStore } = await import('@/stores/localClone')

const JOB = 'local-clone-fixture-one'
const OTHER_JOB = 'local-clone-fixture-two'
const DRAFT = { url: 'https://example.com/org/repo.git', destination: '/srv/repo' }

function event(overrides: Partial<LocalCloneProgressEvent> = {}): LocalCloneProgressEvent {
  return {
    jobId: JOB,
    update: { kind: 'progress', value: { stage: 'counting', completedUnits: 1, totalUnits: 10 } },
    ...overrides,
  }
}

beforeEach(() => {
  vi.resetAllMocks()
  setActivePinia(createPinia())
})

it('publishes each active destination picker failure once and ignores a stale response', async () => {
  const store = useLocalCloneStore()
  const messages = useMessagesStore()
  commands.pickCloneDestination.mockResolvedValueOnce({ status: 'error',
    error: { code: 'repo', message: 'Folder unavailable' } })
    .mockRejectedValueOnce(new Error('Picker closed'))
    .mockResolvedValueOnce({ status: 'error', error: { code: 'repo', message: 'Stale failure' } })
  expect(await store.pickDestination(() => true)).toBeNull()
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]).toMatchObject({ text: 'Folder unavailable', count: 1 })
  expect(await store.pickDestination(() => true)).toBeNull()
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]).toMatchObject({ text: 'Picker closed', count: 2 })
  expect(await store.pickDestination(() => false)).toBeNull()
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]?.count).toBe(2)
})

it('adds a completed GUI clone to recent repositories', async () => {
  commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
  const store = useLocalCloneStore()
  await store.startClone(DRAFT)
  store.applyProgressEvent(event({ update: { kind: 'finished', value: {
    type: 'succeeded', headOid: null, destination: DRAFT.destination,
  } } }))
  expect(recent.recordRepository).toHaveBeenCalledOnce()
  expect(recent.recordRepository).toHaveBeenCalledWith(DRAFT.destination)
})

it('tracks local clone progress and retains its finished Background jobs outcome', async () => {
  commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
  const store = useLocalCloneStore()
  const tasks = useBackgroundTasksStore()
  await store.startClone(DRAFT)
  expect(tasks.tasks).toHaveLength(1)
  expect(tasks.tasks[0]).toMatchObject({ kind: 'clone', phase: 'running', subject: DRAFT.destination })
  store.applyProgressEvent(event({ update: { kind: 'progress', value: { stage: 'receiving', completedUnits: 3, totalUnits: 9 } } }))
  expect(tasks.tasks[0]?.progress).toEqual({ completed: 3, total: 9 })
  store.applyProgressEvent(event({ update: { kind: 'finished', value: { type: 'succeeded', headOid: null, destination: DRAFT.destination } } }))
  expect(tasks.tasks).toHaveLength(1)
  expect(tasks.tasks[0]?.outcome).toBe('finished')
})

describe('useLocalCloneStore startClone', () => {
  it('adds a buffered successful clone to recent repositories', async () => {
    let resolveStart: (value: { status: 'ok'; data: { jobId: string; destination: string } }) => void = () => {}
    commands.startLocalClone.mockImplementation(() => new Promise(resolve => { resolveStart = resolve }))
    const store = useLocalCloneStore()
    const startPromise = store.startClone(DRAFT)
    store.applyProgressEvent(event({ update: { kind: 'finished', value: {
      type: 'succeeded', headOid: null, destination: DRAFT.destination,
    } } }))
    resolveStart({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    expect(await startPromise).toBe(JOB)
    expect(store.jobFor(JOB)?.status).toBe('succeeded')
    expect(recent.recordRepository).toHaveBeenCalledOnce()
    expect(recent.recordRepository).toHaveBeenCalledWith(DRAFT.destination)
  })

  it('caps terminal jobs completed before each start response', async () => {
    const store = useLocalCloneStore()
    const jobCount = MAX_RETAINED_TERMINAL_JOBS + 2
    for (let index = 0; index < jobCount; index += 1) {
      const jobId = `buffered-terminal-${index}`
      let resolveStart: (value: { status: 'ok'; data: { jobId: string; destination: string } }) => void = () => {}
      commands.startLocalClone.mockImplementationOnce(() => new Promise(resolve => { resolveStart = resolve }))
      const startPromise = store.startClone(DRAFT)
      store.applyProgressEvent(event({
        jobId,
        update: { kind: 'finished', value: { type: 'succeeded', headOid: null, destination: DRAFT.destination } },
      }))
      resolveStart({ status: 'ok', data: { jobId, destination: DRAFT.destination } })
      expect(await startPromise).toBe(jobId)
    }
    expect(Object.values(store.jobs).length).toBeGreaterThan(0)
    expect(Object.values(store.jobs)).toHaveLength(MAX_RETAINED_TERMINAL_JOBS)
    expect(store.jobFor('buffered-terminal-0')).toBeNull()
    expect(store.jobFor(`buffered-terminal-${jobCount - 1}`)?.status).toBe('succeeded')
  })

  it('starts a job keyed by the returned job id on success', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const store = useLocalCloneStore()
    const jobId = await store.startClone(DRAFT)
    expect(jobId).toBe(JOB)
    expect(store.jobFor(JOB)).toMatchObject({ jobId: JOB, url: DRAFT.url, status: 'starting' })
    expect(commands.startLocalClone).toHaveBeenCalledWith(expect.objectContaining({ url: DRAFT.url, destination: DRAFT.destination }))
  })

  it('records the typed refusal on an IPC error and starts no job', async () => {
    const error = {
      code: 'remote_clone', message: 'local clone consent was declined',
      remoteClone: { schemaVersion: 1, code: 'consentDeclined' },
    }
    commands.startLocalClone.mockResolvedValue({ status: 'error', error })
    const store = useLocalCloneStore()
    const jobId = await store.startClone(DRAFT)
    expect(jobId).toBeNull()
    expect(useMessagesStore().items.filter(item => item.key === JSON.stringify(['clone:local-start', DRAFT.url, DRAFT.destination]))).toHaveLength(1)
    expect(store.jobFor(JOB)).toBeNull()
  })

  it('publishes a thrown IPC rejection once', async () => {
    commands.startLocalClone.mockRejectedValue(new Error('ipc channel closed'))
    const store = useLocalCloneStore()
    const jobId = await store.startClone(DRAFT)
    expect(jobId).toBeNull()
    const entries = useMessagesStore().items.filter(item => item.key === JSON.stringify(['clone:local-start', DRAFT.url, DRAFT.destination]))
    expect(entries).toHaveLength(1)
    expect(entries[0]?.count).toBe(1)
  })

  it('dismisses only the retried local clone start failure after admission', async () => {
    commands.startLocalClone.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'first failed' } })
      .mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'second failed' } })
      .mockResolvedValueOnce({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const store = useLocalCloneStore()
    const other = { ...DRAFT, destination: '/other' }
    await store.startClone(DRAFT)
    await store.startClone(other)
    expect(await store.startClone(DRAFT)).toBe(JOB)
    expect(useMessagesStore().items.map(item => item.key)).toEqual([JSON.stringify(['clone:local-start', other.url, other.destination])])
  })

  it('applies a buffered event through the reference read back from the reactive container, so a watcher observes it', async () => {
    const store = useLocalCloneStore()
    const observed: string[] = []
    const scope = effectScope()
    scope.run(() => {
      watchEffect(() => { observed.push(store.jobFor(JOB)?.status ?? 'absent') })
    })
    await nextTick()
    expect(observed).toEqual(['absent'])

    let resolveStart: (value: { status: 'ok'; data: { jobId: string; destination: string } }) => void = () => {}
    commands.startLocalClone.mockImplementation(() => new Promise(resolve => { resolveStart = resolve }))
    const startPromise = store.startClone(DRAFT)
    store.applyProgressEvent(event({
      update: { kind: 'finished', value: { type: 'failed', failure: 'destinationConflict', detail: 'buffered before start resolved' } },
    }))
    resolveStart({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    await startPromise
    await nextTick()

    expect(observed.at(-1)).toBe('failed')
    scope.stop()

    const held = store.jobFor(JOB)
    expect(held).not.toBeNull()
    if (held === null) return
    const laterObserved: string[] = []
    const laterScope = effectScope()
    laterScope.run(() => {
      watchEffect(() => { laterObserved.push(store.jobFor(JOB)?.stage ?? 'unset') })
    })
    await nextTick()
    held.stage = 'checkingOut'
    await nextTick()
    expect(laterObserved.at(-1)).toBe('checkingOut')
    laterScope.stop()
  })

  it('applies a failure event that arrives before the start promise resolves', async () => {
    let resolveStart: (value: { status: 'ok'; data: { jobId: string; destination: string } }) => void = () => {}
    commands.startLocalClone.mockImplementation(
      () => new Promise(resolve => { resolveStart = resolve }),
    )
    const store = useLocalCloneStore()
    const startPromise = store.startClone(DRAFT)
    store.applyProgressEvent(event({
      update: { kind: 'finished', value: { type: 'failed', failure: 'destinationConflict', detail: 'already exists' } },
    }))
    resolveStart({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const jobId = await startPromise
    expect(jobId).toBe(JOB)
    const job = store.jobFor(JOB)
    expect(job?.status).toBe('failed')
    expect(job?.failure).toBe('destinationConflict')
    expect(job?.failureDetail).toBe('already exists')
  })
})

describe('useLocalCloneStore cancelClone', () => {
  it('publishes cancellation and completion failures for both running jobs', async () => {
    commands.startLocalClone
      .mockResolvedValueOnce({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
      .mockResolvedValueOnce({ status: 'ok', data: { jobId: OTHER_JOB, destination: DRAFT.destination } })
    const cancellation = { code: 'git', message: 'Cancellation failed' }
    commands.cancelLocalClone.mockResolvedValue({ status: 'error', error: cancellation })
    const store = useLocalCloneStore()
    expect(await store.startClone(DRAFT)).toBe(JOB)
    expect(await store.startClone(DRAFT)).toBe(OTHER_JOB)
    expect(Object.values(store.jobs)).toHaveLength(2)

    expect(await store.cancelClone(JOB)).toBe(false)
    expect(await store.cancelClone(OTHER_JOB)).toBe(false)
    for (const jobId of [JOB, OTHER_JOB]) {
      store.applyProgressEvent(event({ jobId, update: { kind: 'finished', value: {
        type: 'failed', failure: 'destinationConflict', detail: 'destination exists',
      } } }))
    }

    const messages = useMessagesStore().items
    expect(messages).toHaveLength(4)
    for (const jobId of [JOB, OTHER_JOB]) {
      expect(messages.filter(item => item.key === JSON.stringify(['clone-cancel', 'local', jobId]) && item.count === 1)).toHaveLength(1)
      expect(messages.filter(item => item.identity.kind === 'clone' && item.identity.subject.includes(jobId) && item.count === 1)).toHaveLength(1)
    }
  })

  it('publishes a rejected cancellation message', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    commands.cancelLocalClone.mockRejectedValue({ code: 'git', message: 'Local cancellation timed out' })
    const store = useLocalCloneStore()
    await store.startClone(DRAFT)
    expect(await store.cancelClone(JOB)).toBe(false)
    expect(useMessagesStore().items).toEqual([expect.objectContaining({ text: 'Local cancellation timed out', count: 1 })])
    expect(store.jobFor(JOB)?.status).toBe('starting')
  })
  it('marks the job cancelling when the backend accepts the cancel request', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    commands.cancelLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, accepted: true } })
    const store = useLocalCloneStore()
    await store.startClone(DRAFT)
    const accepted = await store.cancelClone(JOB)
    expect(accepted).toBe(true)
    expect(store.jobFor(JOB)?.status).toBe('cancelling')
    expect(commands.cancelLocalClone).toHaveBeenCalledWith(JOB)
  })

  it('keeps an accepted cancellation through later progress until completion', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    commands.cancelLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, accepted: true } })
    const store = useLocalCloneStore()
    await store.startClone(DRAFT)
    expect(await store.cancelClone(JOB)).toBe(true)

    store.applyProgressEvent(event({ update: { kind: 'progress', value: {
      stage: 'receiving', completedUnits: 3, totalUnits: 9,
    } } }))
    expect(store.jobFor(JOB)).toMatchObject({ status: 'cancelling', stage: 'receiving', completedUnits: 3, totalUnits: 9 })
    expect(await store.cancelClone(JOB)).toBe(false)
    expect(commands.cancelLocalClone).toHaveBeenCalledOnce()

    store.applyProgressEvent(event({ update: { kind: 'finished', value: { type: 'cancelled' } } }))
    expect(store.jobFor(JOB)?.status).toBe('cancelled')
  })

  it('ignores a late acceptance after the tracked job is replaced', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    let resolveCancel: (value: { status: 'ok'; data: { jobId: string; accepted: boolean } }) => void = () => {}
    commands.cancelLocalClone.mockImplementation(() => new Promise(resolve => { resolveCancel = resolve }))
    const store = useLocalCloneStore()
    await store.startClone(DRAFT)
    const pending = store.cancelClone(JOB)
    const original = store.jobs[JOB]
    if (original === undefined) throw new Error('local clone fixture is missing')
    store.jobs[JOB] = { ...original, status: 'running' }
    resolveCancel({ status: 'ok', data: { jobId: JOB, accepted: true } })
    expect(await pending).toBe(false)
    expect(store.jobFor(JOB)?.status).toBe('running')
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('ignores a late cancellation error after the tracked job is replaced', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    let resolveCancel: (value: { status: 'error'; error: { code: 'git'; message: string } }) => void = () => {}
    commands.cancelLocalClone.mockImplementation(() => new Promise(resolve => { resolveCancel = resolve }))
    const store = useLocalCloneStore()
    await store.startClone(DRAFT)
    const pending = store.cancelClone(JOB)
    const original = store.jobs[JOB]
    if (original === undefined) throw new Error('local clone fixture is missing')
    store.jobs[JOB] = { ...original, status: 'running' }
    resolveCancel({ status: 'error', error: { code: 'git', message: 'Local cancellation timed out' } })
    expect(await pending).toBe(false)
    expect(store.jobFor(JOB)?.status).toBe('running')
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('preserves a terminal completion received while cancellation is pending', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    let resolveCancel: (value: { status: 'ok'; data: { jobId: string; accepted: boolean } }) => void = () => {}
    commands.cancelLocalClone.mockImplementation(() => new Promise(resolve => { resolveCancel = resolve }))
    const store = useLocalCloneStore()
    await store.startClone(DRAFT)
    const cancelPromise = store.cancelClone(JOB)
    store.applyProgressEvent(event({ update: { kind: 'finished', value: { type: 'succeeded', headOid: null, destination: DRAFT.destination } } }))
    resolveCancel({ status: 'ok', data: { jobId: JOB, accepted: true } })
    expect(await cancelPromise).toBe(false)
    expect(store.jobFor(JOB)?.status).toBe('succeeded')
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it.each(['terminal', 'replaced'] as const)('ignores a late %s cancellation refusal', async state => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    let resolveCancel: (value: { status: 'ok'; data: { jobId: string; accepted: boolean } }) => void = () => {}
    commands.cancelLocalClone.mockImplementation(() => new Promise(resolve => { resolveCancel = resolve }))
    const store = useLocalCloneStore()
    await store.startClone(DRAFT)
    const cancelPromise = store.cancelClone(JOB)
    if (state === 'terminal') {
      store.applyProgressEvent(event({ update: { kind: 'finished', value: { type: 'cancelled' } } }))
    } else {
      const job = store.jobFor(JOB)
      if (job === null) throw new Error('Clone job missing')
      store.jobs[JOB] = { ...job }
    }
    resolveCancel({ status: 'ok', data: { jobId: JOB, accepted: false } })

    expect(await cancelPromise).toBe(false)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('ignores a cancellation rejection after the job finishes', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    let rejectCancel: (reason: unknown) => void = () => {}
    commands.cancelLocalClone.mockImplementation(() => new Promise((_resolve, reject) => { rejectCancel = reject }))
    const store = useLocalCloneStore()
    await store.startClone(DRAFT)
    const pending = store.cancelClone(JOB)
    store.applyProgressEvent(event({ update: { kind: 'finished', value: { type: 'cancelled' } } }))
    rejectCancel({ code: 'git', message: 'Late cancellation failure' })

    expect(await pending).toBe(false)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('leaves the job unchanged when the backend rejects the cancel request', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    commands.cancelLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, accepted: false } })
    const store = useLocalCloneStore()
    await store.startClone(DRAFT)
    const accepted = await store.cancelClone(JOB)
    expect(accepted).toBe(false)
    expect(store.jobFor(JOB)?.status).toBe('starting')
  })

  it('is a no-op for an unknown job id', async () => {
    const store = useLocalCloneStore()
    const accepted = await store.cancelClone('unknown-job-id-here')
    expect(accepted).toBe(false)
    expect(commands.cancelLocalClone).not.toHaveBeenCalled()
  })

  it('is a no-op once the job already reached a terminal status', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const store = useLocalCloneStore()
    await store.startClone(DRAFT)
    store.applyProgressEvent(event({ update: { kind: 'finished', value: { type: 'cancelled' } } }))
    const accepted = await store.cancelClone(JOB)
    expect(accepted).toBe(false)
    expect(commands.cancelLocalClone).not.toHaveBeenCalled()
  })
})

describe('useLocalCloneStore applyProgressEvent', () => {
  it('applies progress updates to the tracked job', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const store = useLocalCloneStore()
    await store.startClone(DRAFT)
    store.applyProgressEvent(event({ update: { kind: 'progress', value: { stage: 'counting', completedUnits: 2, totalUnits: 10 } } }))
    store.applyProgressEvent(event({ update: { kind: 'progress', value: { stage: 'receiving', completedUnits: 6, totalUnits: 10 } } }))
    const job = store.jobFor(JOB)
    expect(job?.status).toBe('running')
    expect(job?.stage).toBe('receiving')
    expect(job?.completedUnits).toBe(6)
  })

  it('drops an unknown job event when no start is in flight', () => {
    const store = useLocalCloneStore()
    store.applyProgressEvent(event({ jobId: 'no-such-job-exists-x' }))
    expect(store.jobFor('no-such-job-exists-x')).toBeNull()
    expect(store.pendingEvents).toEqual({})
  })

  it('caps buffered events per job while a start is pending', () => {
    let resolveStart: (value: { status: 'ok'; data: { jobId: string; destination: string } }) => void = () => {}
    commands.startLocalClone.mockImplementation(() => new Promise(resolve => { resolveStart = resolve }))
    const store = useLocalCloneStore()
    const startPromise = store.startClone(DRAFT)
    const eventCount = MAX_PENDING_EVENTS_PER_JOB + 1
    for (let index = 0; index < eventCount; index += 1) store.applyProgressEvent(event())
    expect(store.pendingEvents[JOB]).toHaveLength(MAX_PENDING_EVENTS_PER_JOB)
    resolveStart({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    return startPromise
  })

  it('replays multiple buffered events in arrival order', async () => {
    let resolveStart: (value: { status: 'ok'; data: { jobId: string; destination: string } }) => void = () => {}
    commands.startLocalClone.mockImplementation(() => new Promise(resolve => { resolveStart = resolve }))
    const store = useLocalCloneStore()
    const stages: (string | null)[] = []
    const scope = effectScope()
    scope.run(() => {
      watchEffect(() => {
        const stage = store.jobFor(JOB)?.stage ?? null
        if (stages.at(-1) !== stage) stages.push(stage)
      }, { flush: 'sync' })
    })
    const startPromise = store.startClone(DRAFT)
    store.applyProgressEvent(event({ update: { kind: 'progress', value: { stage: 'counting', completedUnits: 2, totalUnits: 10 } } }))
    store.applyProgressEvent(event({ update: { kind: 'progress', value: { stage: 'receiving', completedUnits: 6, totalUnits: 10 } } }))
    resolveStart({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    await startPromise
    scope.stop()
    expect(stages).toEqual([null, 'counting', 'receiving'])
    expect(store.jobFor(JOB)?.completedUnits).toBe(6)
  })

  it('caps the number of buffered job ids while a start is pending', () => {
    let resolveStart: (value: { status: 'ok'; data: { jobId: string; destination: string } }) => void = () => {}
    commands.startLocalClone.mockImplementation(() => new Promise(resolve => { resolveStart = resolve }))
    const store = useLocalCloneStore()
    const startPromise = store.startClone(DRAFT)
    const jobIds = Array.from({ length: MAX_PENDING_JOB_IDS + 1 }, (_, index) => `pending-job-${index}`)
    expect(jobIds).toHaveLength(MAX_PENDING_JOB_IDS + 1)
    for (const jobId of jobIds) store.applyProgressEvent(event({ jobId }))
    expect(Object.keys(store.pendingEvents)).toHaveLength(MAX_PENDING_JOB_IDS)
    expect(Object.values(store.pendingEvents).every(events => events.length === 1)).toBe(true)
    resolveStart({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    return startPromise
  })

  it('drops every event after the job reaches a terminal update', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const store = useLocalCloneStore()
    await store.startClone(DRAFT)
    store.applyProgressEvent(event({ update: { kind: 'finished', value: { type: 'succeeded', headOid: null, destination: DRAFT.destination } } }))
    store.applyProgressEvent(event({ update: { kind: 'progress', value: { stage: 'checkingOut', completedUnits: 9, totalUnits: 10 } } }))
    const job = store.jobFor(JOB)
    expect(job?.status).toBe('succeeded')
    expect(job?.completedUnits).toBe(0)
  })

  it('records the head oid and destination on success', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const store = useLocalCloneStore()
    await store.startClone(DRAFT)
    const headOid = 'a'.repeat(40)
    store.applyProgressEvent(event({ update: { kind: 'finished', value: { type: 'succeeded', headOid, destination: '/srv/repo-final' } } }))
    const job = store.jobFor(JOB)
    expect(job?.status).toBe('succeeded')
    expect(job?.headOid).toBe(headOid)
    expect(job?.destination).toBe('/srv/repo-final')
  })

  it('records a cancelled completion', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const store = useLocalCloneStore()
    await store.startClone(DRAFT)
    store.applyProgressEvent(event({ update: { kind: 'finished', value: { type: 'cancelled' } } }))
    expect(store.jobFor(JOB)?.status).toBe('cancelled')
  })

  it('records the failure code and detail on a failed completion', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const store = useLocalCloneStore()
    await store.startClone(DRAFT)
    store.applyProgressEvent(event({
      update: { kind: 'finished', value: { type: 'failed', failure: 'destinationConflict', detail: 'already exists' } },
    }))
    const job = store.jobFor(JOB)
    expect(job?.status).toBe('failed')
    expect(job?.failure).toBe('destinationConflict')
    expect(job?.failureDetail).toBe('already exists')
  })

  it('caps retained terminal jobs while keeping the newest completion', () => {
    const store = useLocalCloneStore()
    const jobCount = MAX_RETAINED_TERMINAL_JOBS + 2
    for (let index = 0; index < jobCount; index += 1) {
      const jobId = `terminal-job-${index}`
      store.jobs[jobId] = {
        jobId, url: DRAFT.url, destination: DRAFT.destination,
        status: 'starting', stage: null, completedUnits: 0, totalUnits: null,
        headOid: null, failure: null, failureDetail: null,
      }
      store.applyProgressEvent(event({
        jobId,
        update: { kind: 'finished', value: { type: 'succeeded', headOid: null, destination: DRAFT.destination } },
      }))
    }
    const retainedJobs = Object.values(store.jobs)
    expect(retainedJobs.length).toBeGreaterThan(0)
    expect(retainedJobs).toHaveLength(MAX_RETAINED_TERMINAL_JOBS)
    expect(store.jobFor(`terminal-job-${jobCount - 1}`)?.status).toBe('succeeded')
    expect(store.jobFor('terminal-job-0')).toBeNull()
  })
})
