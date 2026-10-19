import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, expectTypeOf, it, vi } from 'vitest'

import { REMOTE_CLONE_REFUSAL_COPY, remoteCloneErrorMessage } from '@/constants/remoteClone'
import { REMOTE_PROTOCOL_VERSION } from '@/constants/remoteProtocol'
import type { CloneProgressFrame, RemoteCloneFailureCode } from '@/types/generated/bindings'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'

const commands = vi.hoisted(() => ({
  startRemoteClone: vi.fn(), cancelRemoteClone: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const {
  MAX_PENDING_REMOTE_FRAMES_PER_JOB,
  MAX_PENDING_REMOTE_JOB_IDS,
  MAX_RETAINED_TERMINAL_REMOTE_JOBS,
  useRemoteCloneStore,
} = await import('@/stores/remoteClone')

const SESSION = 'session_a_1234567'
const INCARNATION = 'incarnation_12345'
const JOB = 'clone-job-fixture-one'
const OTHER_JOB = 'clone-job-fixture-two'
const DRAFT = { url: 'https://example.com/org/repo.git', destination: '/srv/repo' }

const KNOWN_REFUSAL_CODES = [
  'invalidSchemaVersion',
  'invalidUrl',
  'embeddedCredentials',
  'unsupportedTransport',
  'invalidDestination',
  'invalidFrame',
  'staleSequence',
  'stageRegressed',
  'jobCapacity',
  'terminalAlreadyDelivered',
  'unknownJob',
  'consentDeclined',
] as const

function frame(overrides: Partial<CloneProgressFrame> = {}): CloneProgressFrame {
  return {
    jsonrpc: '2.0', protocolVersion: REMOTE_PROTOCOL_VERSION, method: 'clone.progress',
    sessionId: SESSION, incarnation: INCARNATION, jobId: JOB, sequence: '1',
    update: { kind: 'progress', value: { stage: 'counting', completedUnits: 1, totalUnits: 10 } },
    ...overrides,
  }
}

beforeEach(() => {
  vi.resetAllMocks()
  setActivePinia(createPinia())
})

describe('useRemoteCloneStore remoteConnectReturnIntent', () => {
  it('records and consumes exactly one pending return, clearing it either way', () => {
    const clones = useRemoteCloneStore()
    expect(clones.remoteConnectReturnIntent).toBeNull()
    expect(clones.consumeRemoteConnectReturn()).toBe(false)
    clones.requestRemoteConnectReturn()
    expect(clones.remoteConnectReturnIntent).not.toBeNull()
    expect(clones.consumeRemoteConnectReturn()).toBe(true)
    expect(clones.remoteConnectReturnIntent).toBeNull()
    expect(clones.consumeRemoteConnectReturn()).toBe(false)
  })
})

describe('useRemoteCloneStore startClone', () => {
  it('tracks remote clone progress in Background jobs and reports failures', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const store = useRemoteCloneStore()
    const tasks = useBackgroundTasksStore()
    await store.startClone(SESSION, INCARNATION, DRAFT)
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]).toMatchObject({ kind: 'clone', phase: 'running' })
    store.applyProgressFrame(frame({ sequence: '1', update: { kind: 'progress', value: { stage: 'receiving', completedUnits: 3, totalUnits: 9 } } }))
    expect(tasks.tasks[0]?.progress).toEqual({ completed: 3, total: 9 })
    store.applyProgressFrame(frame({ sequence: '2', update: { kind: 'finished', value: { type: 'failed', failure: 'gitFailed', detail: 'worker failed' } } }))
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.outcome).toBe('failed')
    expect(tasks.failures).toMatchObject([{ kind: 'clone', message: 'The remote git clone process failed.', detail: 'worker failed' }])
  })

  it('starts a job keyed by the returned job id on success', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const store = useRemoteCloneStore()
    const jobId = await store.startClone(SESSION, INCARNATION, DRAFT)
    expect(jobId).toBe(JOB)
    expect(store.jobFor(JOB)).toMatchObject({ jobId: JOB, sessionId: SESSION, incarnation: INCARNATION, status: 'starting' })
  })

  it('records the typed refusal on an IPC error and starts no job', async () => {
    const error = {
      code: 'remote_clone', message: 'clone url is malformed or unsafe',
      remoteClone: { schemaVersion: 1, code: 'invalidUrl' },
    }
    commands.startRemoteClone.mockResolvedValue({ status: 'error', error })
    const store = useRemoteCloneStore()
    const jobId = await store.startClone(SESSION, INCARNATION, DRAFT)
    expect(jobId).toBeNull()
    expect(useMessagesStore().items.filter(item => item.key === JSON.stringify(['clone:remote-start', SESSION, INCARNATION, DRAFT.url, DRAFT.destination]))).toHaveLength(1)
    expect(store.jobFor(JOB)).toBeNull()
  })

  it('replays a matching completion frame received before start returns', async () => {
    let resolveStart: (value: { status: 'ok'; data: { jobId: string; destination: string } }) => void = () => {}
    commands.startRemoteClone.mockImplementation(() => new Promise(resolve => { resolveStart = resolve }))
    const store = useRemoteCloneStore()
    const startPromise = store.startClone(SESSION, INCARNATION, DRAFT)
    store.applyProgressFrame(frame({ sequence: '1', update: { kind: 'finished', value: { type: 'succeeded', headOid: null, destination: DRAFT.destination } } }))
    resolveStart({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    expect(await startPromise).toBe(JOB)
    expect(store.jobFor(JOB)?.status).toBe('succeeded')
  })

  it('bounds remote frames buffered while start is pending', () => {
    let resolveStart: (value: { status: 'ok'; data: { jobId: string; destination: string } }) => void = () => {}
    commands.startRemoteClone.mockImplementation(() => new Promise(resolve => { resolveStart = resolve }))
    const store = useRemoteCloneStore()
    const startPromise = store.startClone(SESSION, INCARNATION, DRAFT)
    for (let index = 0; index < MAX_PENDING_REMOTE_FRAMES_PER_JOB + 1; index += 1) {
      store.applyProgressFrame(frame({ sequence: String(index + 1) }))
    }
    const bufferedFrames = store.pendingFrames[JOB]
    expect(bufferedFrames?.length ?? 0).toBeGreaterThan(0)
    expect(bufferedFrames).toHaveLength(MAX_PENDING_REMOTE_FRAMES_PER_JOB)
    resolveStart({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    return startPromise
  })

  it('retains completion after the pending frame buffer fills', async () => {
    let resolveStart: (value: { status: 'ok'; data: { jobId: string; destination: string } }) => void = () => {}
    commands.startRemoteClone.mockImplementation(() => new Promise(resolve => { resolveStart = resolve }))
    const store = useRemoteCloneStore()
    const startPromise = store.startClone(SESSION, INCARNATION, DRAFT)
    for (let index = 0; index < MAX_PENDING_REMOTE_FRAMES_PER_JOB; index += 1) {
      store.applyProgressFrame(frame({ sequence: String(index + 1) }))
    }
    store.applyProgressFrame(frame({
      sequence: String(MAX_PENDING_REMOTE_FRAMES_PER_JOB + 1),
      update: { kind: 'finished', value: { type: 'succeeded', headOid: null, destination: DRAFT.destination } },
    }))
    resolveStart({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    expect(await startPromise).toBe(JOB)
    expect(store.jobFor(JOB)?.status).toBe('succeeded')
  })

  it('ignores frames from another session while a start is pending', async () => {
    let resolveStart: (value: { status: 'ok'; data: { jobId: string; destination: string } }) => void = () => {}
    commands.startRemoteClone.mockImplementation(() => new Promise(resolve => { resolveStart = resolve }))
    const store = useRemoteCloneStore()
    const startPromise = store.startClone(SESSION, INCARNATION, DRAFT)
    store.applyProgressFrame(frame({ sessionId: 'other-session', jobId: 'other-job' }))
    expect(Object.keys(store.pendingFrames)).toHaveLength(0)
    store.applyProgressFrame(frame({ update: { kind: 'finished', value: { type: 'succeeded', headOid: null, destination: DRAFT.destination } } }))
    expect(Object.keys(store.pendingFrames).length).toBeGreaterThan(0)
    resolveStart({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    expect(await startPromise).toBe(JOB)
    expect(store.jobFor(JOB)?.status).toBe('succeeded')
  })

  it('bounds remote job ids buffered while start is pending', () => {
    let resolveStart: (value: { status: 'ok'; data: { jobId: string; destination: string } }) => void = () => {}
    commands.startRemoteClone.mockImplementation(() => new Promise(resolve => { resolveStart = resolve }))
    const store = useRemoteCloneStore()
    const startPromise = store.startClone(SESSION, INCARNATION, DRAFT)
    const jobIds = Array.from({ length: MAX_PENDING_REMOTE_JOB_IDS + 1 }, (_, index) => `pending-remote-${index}`)
    expect(jobIds.length).toBeGreaterThan(0)
    for (const jobId of jobIds) store.applyProgressFrame(frame({ jobId }))
    expect(Object.keys(store.pendingFrames)).toHaveLength(MAX_PENDING_REMOTE_JOB_IDS)
    resolveStart({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    return startPromise
  })
})

describe('useRemoteCloneStore cancelClone', () => {
  it('publishes cancellation and completion failures for both running jobs', async () => {
    commands.startRemoteClone
      .mockResolvedValueOnce({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
      .mockResolvedValueOnce({ status: 'ok', data: { jobId: OTHER_JOB, destination: DRAFT.destination } })
    const cancellation = { code: 'git', message: 'Cancellation failed' }
    commands.cancelRemoteClone.mockResolvedValue({ status: 'error', error: cancellation })
    const store = useRemoteCloneStore()
    expect(await store.startClone(SESSION, INCARNATION, DRAFT)).toBe(JOB)
    expect(await store.startClone(SESSION, INCARNATION, DRAFT)).toBe(OTHER_JOB)
    expect(Object.values(store.jobs)).toHaveLength(2)

    expect(await store.cancelClone(JOB)).toBe(false)
    expect(await store.cancelClone(OTHER_JOB)).toBe(false)
    for (const jobId of [JOB, OTHER_JOB]) {
      store.applyProgressFrame(frame({ jobId, update: { kind: 'finished', value: {
        type: 'failed', failure: 'hostUnreachable', detail: 'connection reset',
      } } }))
    }

    const messages = useMessagesStore().items
    expect(messages).toHaveLength(4)
    for (const jobId of [JOB, OTHER_JOB]) {
      expect(messages.filter(item => item.key === JSON.stringify(['clone-cancel', 'remote', jobId]) && item.count === 1)).toHaveLength(1)
      expect(messages.filter(item => item.identity.kind === 'clone' && item.identity.subject.includes(jobId) && item.count === 1)).toHaveLength(1)
    }
  })

  it('preserves completion received while cancellation is pending', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    let resolveCancel: (value: { status: 'ok'; data: { jobId: string; accepted: boolean } }) => void = () => {}
    commands.cancelRemoteClone.mockImplementation(() => new Promise(resolve => { resolveCancel = resolve }))
    const store = useRemoteCloneStore()
    await store.startClone(SESSION, INCARNATION, DRAFT)
    const cancelPromise = store.cancelClone(JOB)
    store.applyProgressFrame(frame({ sequence: '1', update: { kind: 'finished', value: { type: 'succeeded', headOid: null, destination: DRAFT.destination } } }))
    resolveCancel({ status: 'ok', data: { jobId: JOB, accepted: true } })
    expect(await cancelPromise).toBe(false)
    expect(store.jobFor(JOB)?.status).toBe('succeeded')
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('ignores a failed cancellation response after the job finishes', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    let rejectCancel!: (reason: unknown) => void
    commands.cancelRemoteClone.mockImplementation(() => new Promise((_resolve, reject) => { rejectCancel = reject }))
    const store = useRemoteCloneStore()
    await store.startClone(SESSION, INCARNATION, DRAFT)
    const pending = store.cancelClone(JOB)
    store.applyProgressFrame(frame({ update: { kind: 'finished', value: { type: 'succeeded', headOid: null, destination: DRAFT.destination } } }))
    rejectCancel({ code: 'git', message: 'Late cancellation failure' })
    expect(await pending).toBe(false)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('ignores a failed cancellation response after the job is replaced', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    let finishCancel!: (value: { status: 'error'; error: { code: string; message: string } }) => void
    commands.cancelRemoteClone.mockImplementation(() => new Promise(resolve => { finishCancel = resolve }))
    const store = useRemoteCloneStore()
    await store.startClone(SESSION, INCARNATION, DRAFT)
    const pending = store.cancelClone(JOB)
    const original = store.jobs[JOB]
    if (original === undefined) throw new Error('Job missing')
    store.jobs[JOB] = { ...original }
    finishCancel({ status: 'error', error: { code: 'git', message: 'Replaced cancellation failure' } })
    expect(await pending).toBe(false)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('ignores an accepted cancellation response after the job is replaced', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    let finishCancel!: (value: { status: 'ok'; data: { jobId: string; accepted: boolean } }) => void
    commands.cancelRemoteClone.mockImplementation(() => new Promise(resolve => { finishCancel = resolve }))
    const store = useRemoteCloneStore()
    await store.startClone(SESSION, INCARNATION, DRAFT)
    const pending = store.cancelClone(JOB)
    const original = store.jobs[JOB]
    if (original === undefined) throw new Error('Job missing')
    store.jobs[JOB] = { ...original, status: 'running' }
    finishCancel({ status: 'ok', data: { jobId: JOB, accepted: true } })
    expect(await pending).toBe(false)
    expect(store.jobFor(JOB)?.status).toBe('running')
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('publishes a rejected cancellation message', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    commands.cancelRemoteClone.mockRejectedValue({ code: 'git', message: 'Remote cancellation timed out' })
    const store = useRemoteCloneStore()
    await store.startClone(SESSION, INCARNATION, DRAFT)
    expect(await store.cancelClone(JOB)).toBe(false)
    expect(useMessagesStore().items).toEqual([expect.objectContaining({ text: 'Remote cancellation timed out', count: 1 })])
    expect(store.jobFor(JOB)?.status).toBe('starting')
  })
  it('marks the job cancelling when the backend accepts the cancel request', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    commands.cancelRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, accepted: true } })
    const store = useRemoteCloneStore()
    await store.startClone(SESSION, INCARNATION, DRAFT)
    const accepted = await store.cancelClone(JOB)
    expect(accepted).toBe(true)
    expect(store.jobFor(JOB)?.status).toBe('cancelling')
  })

  it('keeps an accepted cancellation through later progress until completion', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    commands.cancelRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, accepted: true } })
    const store = useRemoteCloneStore()
    await store.startClone(SESSION, INCARNATION, DRAFT)
    expect(await store.cancelClone(JOB)).toBe(true)

    store.applyProgressFrame(frame({ sequence: '1', update: { kind: 'progress', value: {
      stage: 'receiving', completedUnits: 3, totalUnits: 9,
    } } }))
    expect(store.jobFor(JOB)).toMatchObject({ status: 'cancelling', stage: 'receiving', completedUnits: 3, totalUnits: 9 })
    expect(await store.cancelClone(JOB)).toBe(false)
    expect(commands.cancelRemoteClone).toHaveBeenCalledOnce()

    store.applyProgressFrame(frame({ sequence: '2', update: { kind: 'finished', value: { type: 'cancelled' } } }))
    expect(store.jobFor(JOB)?.status).toBe('cancelled')
  })

  it('leaves the job unchanged when the backend rejects the cancel request', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    commands.cancelRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, accepted: false } })
    const store = useRemoteCloneStore()
    await store.startClone(SESSION, INCARNATION, DRAFT)
    const accepted = await store.cancelClone(JOB)
    expect(accepted).toBe(false)
    expect(store.jobFor(JOB)?.status).toBe('starting')
  })

  it('is a no-op for an unknown job id', async () => {
    const store = useRemoteCloneStore()
    const accepted = await store.cancelClone('unknown-job-id-here')
    expect(accepted).toBe(false)
    expect(commands.cancelRemoteClone).not.toHaveBeenCalled()
  })

  it('is a no-op once the job already reached a terminal status', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const store = useRemoteCloneStore()
    await store.startClone(SESSION, INCARNATION, DRAFT)
    store.applyProgressFrame(frame({ sequence: '1', update: { kind: 'finished', value: { type: 'cancelled' } } }))
    const accepted = await store.cancelClone(JOB)
    expect(accepted).toBe(false)
    expect(commands.cancelRemoteClone).not.toHaveBeenCalled()
  })
})

describe('useRemoteCloneStore terminal retention', () => {
  it('caps retained terminal jobs while keeping the newest completion', () => {
    const store = useRemoteCloneStore()
    const jobCount = MAX_RETAINED_TERMINAL_REMOTE_JOBS + 2
    for (let index = 0; index < jobCount; index += 1) {
      const jobId = `terminal-remote-job-${index}`
      store.jobs[jobId] = {
        jobId, sessionId: SESSION, incarnation: INCARNATION,
        url: DRAFT.url, destination: DRAFT.destination,
        status: 'starting', stage: null, completedUnits: 0, totalUnits: null,
        headOid: null, failure: null, failureDetail: null, lastSequence: 0,
      }
      store.applyProgressFrame(frame({
        jobId,
        update: { kind: 'finished', value: { type: 'succeeded', headOid: null, destination: DRAFT.destination } },
      }))
    }
    const retainedJobs = Object.values(store.jobs)
    expect(retainedJobs.length).toBeGreaterThan(0)
    expect(retainedJobs).toHaveLength(MAX_RETAINED_TERMINAL_REMOTE_JOBS)
    expect(store.jobFor(`terminal-remote-job-${jobCount - 1}`)?.status).toBe('succeeded')
    expect(store.jobFor('terminal-remote-job-0')).toBeNull()
  })

  it('retains the last job to finish when completions reverse creation order', () => {
    const store = useRemoteCloneStore()
    const jobCount = MAX_RETAINED_TERMINAL_REMOTE_JOBS + 1
    const jobIds = Array.from({ length: jobCount }, (_, index) => `reverse-terminal-job-${index}`)
    for (const jobId of jobIds) {
      store.jobs[jobId] = {
        jobId, sessionId: SESSION, incarnation: INCARNATION,
        url: DRAFT.url, destination: DRAFT.destination,
        status: 'running', stage: null, completedUnits: 0, totalUnits: null,
        headOid: null, failure: null, failureDetail: null, lastSequence: 0,
      }
    }
    for (const jobId of jobIds.slice(1)) {
      store.applyProgressFrame(frame({
        jobId,
        update: { kind: 'finished', value: { type: 'succeeded', headOid: null, destination: DRAFT.destination } },
      }))
    }
    const oldestJobId = jobIds[0]
    expect(oldestJobId).toBeDefined()
    store.applyProgressFrame(frame({
      jobId: oldestJobId,
      update: { kind: 'finished', value: { type: 'succeeded', headOid: null, destination: DRAFT.destination } },
    }))
    const retainedJobs = Object.values(store.jobs)
    expect(retainedJobs.length).toBeGreaterThan(0)
    expect(retainedJobs).toHaveLength(MAX_RETAINED_TERMINAL_REMOTE_JOBS)
    expect(store.jobFor(oldestJobId ?? '')?.status).toBe('succeeded')
    expect(store.jobFor(jobIds[1] ?? '')).toBeNull()
  })
})

describe('useRemoteCloneStore applyProgressFrame sequencing', () => {
  it('applies progress frames delivered in order', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const store = useRemoteCloneStore()
    await store.startClone(SESSION, INCARNATION, DRAFT)
    store.applyProgressFrame(frame({ sequence: '1', update: { kind: 'progress', value: { stage: 'counting', completedUnits: 2, totalUnits: 10 } } }))
    store.applyProgressFrame(frame({ sequence: '2', update: { kind: 'progress', value: { stage: 'receiving', completedUnits: 6, totalUnits: 10 } } }))
    const job = store.jobFor(JOB)
    expect(job?.status).toBe('running')
    expect(job?.stage).toBe('receiving')
    expect(job?.completedUnits).toBe(6)
  })

  it('drops a stale or duplicate sequence', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const store = useRemoteCloneStore()
    await store.startClone(SESSION, INCARNATION, DRAFT)
    store.applyProgressFrame(frame({ sequence: '2', update: { kind: 'progress', value: { stage: 'receiving', completedUnits: 6, totalUnits: 10 } } }))
    store.applyProgressFrame(frame({ sequence: '2', update: { kind: 'progress', value: { stage: 'resolving', completedUnits: 8, totalUnits: 10 } } }))
    store.applyProgressFrame(frame({ sequence: '1', update: { kind: 'progress', value: { stage: 'starting', completedUnits: 0, totalUnits: null } } }))
    const job = store.jobFor(JOB)
    expect(job?.stage).toBe('receiving')
    expect(job?.completedUnits).toBe(6)
  })

  it('drops a frame for an unknown job or a mismatched session/incarnation', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const store = useRemoteCloneStore()
    await store.startClone(SESSION, INCARNATION, DRAFT)
    store.applyProgressFrame(frame({ jobId: 'no-such-job-exists-x', sequence: '1' }))
    store.applyProgressFrame(frame({ incarnation: 'wrong-incarnation-1', sequence: '1' }))
    expect(store.jobFor(JOB)?.status).toBe('starting')
    expect(store.jobFor('no-such-job-exists-x')).toBeNull()
  })

  it('drops every frame after the job reaches a terminal update', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const store = useRemoteCloneStore()
    await store.startClone(SESSION, INCARNATION, DRAFT)
    store.applyProgressFrame(frame({ sequence: '1', update: { kind: 'finished', value: { type: 'succeeded', headOid: null, destination: DRAFT.destination } } }))
    store.applyProgressFrame(frame({ sequence: '2', update: { kind: 'progress', value: { stage: 'checkingOut', completedUnits: 9, totalUnits: 10 } } }))
    const job = store.jobFor(JOB)
    expect(job?.status).toBe('succeeded')
    expect(job?.completedUnits).toBe(0)
  })
})

describe('useRemoteCloneStore applyProgressFrame terminal completions', () => {
  it('records the head oid and destination on success', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const store = useRemoteCloneStore()
    await store.startClone(SESSION, INCARNATION, DRAFT)
    const headOid = 'a'.repeat(40)
    store.applyProgressFrame(frame({ sequence: '1', update: { kind: 'finished', value: { type: 'succeeded', headOid, destination: '/srv/repo-final' } } }))
    const job = store.jobFor(JOB)
    expect(job?.status).toBe('succeeded')
    expect(job?.headOid).toBe(headOid)
    expect(job?.destination).toBe('/srv/repo-final')
  })

  it('records a cancelled completion', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const store = useRemoteCloneStore()
    await store.startClone(SESSION, INCARNATION, DRAFT)
    store.applyProgressFrame(frame({ sequence: '1', update: { kind: 'finished', value: { type: 'cancelled' } } }))
    expect(store.jobFor(JOB)?.status).toBe('cancelled')
  })

  it('records the failure code and detail on a failed completion', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const store = useRemoteCloneStore()
    await store.startClone(SESSION, INCARNATION, DRAFT)
    store.applyProgressFrame(frame({
      sequence: '1', update: { kind: 'finished', value: { type: 'failed', failure: 'hostUnreachable', detail: 'connection reset' } },
    }))
    const job = store.jobFor(JOB)
    expect(job?.status).toBe('failed')
    expect(job?.failure).toBe('hostUnreachable')
    expect(job?.failureDetail).toBe('connection reset')
  })
})

describe('remoteCloneErrorMessage refusal mapping', () => {
  it('uses the generated refusal code type without an added key union', () => {
    expectTypeOf(REMOTE_CLONE_REFUSAL_COPY).toEqualTypeOf<Record<RemoteCloneFailureCode, string>>()
  })

  it('maps every known RemoteCloneFailureCode to non-blank copy', () => {
    expect(KNOWN_REFUSAL_CODES.length).toBe(12)
    for (const code of KNOWN_REFUSAL_CODES) {
      expect(Object.hasOwn(REMOTE_CLONE_REFUSAL_COPY, code)).toBe(true)
      expect(remoteCloneErrorMessage(code, 'fallback message').length).toBeGreaterThan(0)
    }
  })

  it('falls back to the raw backend message for an unmapped or absent code, never blank', () => {
    expect(remoteCloneErrorMessage('codeAddedAfterThisFrontendShipped', 'fallback message')).toBe('fallback message')
    expect(remoteCloneErrorMessage(undefined, 'fallback message')).toBe('fallback message')
  })
})
