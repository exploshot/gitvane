import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick, watchEffect } from 'vue'

import type { LocalCloneProgressEvent } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  startLocalClone: vi.fn(), cancelLocalClone: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const { MAX_PENDING_EVENTS_PER_JOB, MAX_PENDING_JOB_IDS, useLocalCloneStore } = await import('@/stores/localClone')

const JOB = 'local-clone-fixture-one'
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

describe('useLocalCloneStore startClone', () => {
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
    expect(store.startError).toEqual(error)
    expect(store.jobFor(JOB)).toBeNull()
  })

  it('surfaces a thrown IPC rejection as a start error', async () => {
    commands.startLocalClone.mockRejectedValue(new Error('ipc channel closed'))
    const store = useLocalCloneStore()
    const jobId = await store.startClone(DRAFT)
    expect(jobId).toBeNull()
    expect(store.startError).toEqual({ code: 'ipc', message: 'ipc channel closed' })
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
  it('retains a rejected cancellation message for the modal', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    commands.cancelLocalClone.mockRejectedValue({ code: 'git', message: 'Local cancellation timed out' })
    const store = useLocalCloneStore()
    await store.startClone(DRAFT)
    expect(await store.cancelClone(JOB)).toBe(false)
    expect(store.cancelErrorFor(JOB)?.message).toBe('Local cancellation timed out')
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
})
