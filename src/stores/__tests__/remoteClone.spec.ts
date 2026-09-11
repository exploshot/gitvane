import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import type { CloneProgressFrame } from '@/composables/remoteCloneEvents'
import { REMOTE_CLONE_REFUSAL_MESSAGE_COPY, remoteCloneErrorMessage } from '@/constants/remoteClone'

const commands = vi.hoisted(() => ({
  startRemoteClone: vi.fn(), cancelRemoteClone: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const { useRemoteCloneStore } = await import('@/stores/remoteClone')

const SESSION = 'session_a_1234567'
const INCARNATION = 'incarnation_12345'
const JOB = 'clone-job-fixture-one'
const DRAFT = { url: 'https://example.com/org/repo.git', destination: '/srv/repo' }

const KNOWN_REFUSAL_MESSAGES = [
  'clone schema version is not supported',
  'clone url is malformed or unsafe',
  'clone url transport is not supported',
  'clone destination is malformed or unsafe',
  'clone progress frame is malformed',
  'clone progress sequence is stale or discontinuous',
  'clone progress stage moved backwards',
  'clone job capacity for this session is exhausted',
  'clone job already delivered its terminal update',
] as const

function frame(overrides: Partial<CloneProgressFrame> = {}): CloneProgressFrame {
  return {
    jsonrpc: '2.0', protocolVersion: 2, method: 'clone.progress',
    sessionId: SESSION, incarnation: INCARNATION, jobId: JOB, sequence: '1',
    update: { kind: 'progress', value: { stage: 'counting', completedUnits: 1, totalUnits: 10 } },
    ...overrides,
  }
}

beforeEach(() => {
  vi.resetAllMocks()
  setActivePinia(createPinia())
})

describe('useRemoteCloneStore startClone', () => {
  it('starts a job keyed by the returned job id on success', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    const store = useRemoteCloneStore()
    const jobId = await store.startClone(SESSION, INCARNATION, DRAFT)
    expect(jobId).toBe(JOB)
    expect(store.jobFor(JOB)).toMatchObject({ jobId: JOB, sessionId: SESSION, incarnation: INCARNATION, status: 'starting' })
  })

  it('records the typed refusal on an IPC error and starts no job', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'error', error: { code: 'remote_clone', message: 'clone url is malformed or unsafe' } })
    const store = useRemoteCloneStore()
    const jobId = await store.startClone(SESSION, INCARNATION, DRAFT)
    expect(jobId).toBeNull()
    expect(store.startError).toEqual({ code: 'remote_clone', message: 'clone url is malformed or unsafe' })
    expect(store.jobFor(JOB)).toBeNull()
  })
})

describe('useRemoteCloneStore cancelClone', () => {
  it('marks the job cancelling when the backend accepts the cancel request', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DRAFT.destination } })
    commands.cancelRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, accepted: true } })
    const store = useRemoteCloneStore()
    await store.startClone(SESSION, INCARNATION, DRAFT)
    const accepted = await store.cancelClone(JOB)
    expect(accepted).toBe(true)
    expect(store.jobFor(JOB)?.status).toBe('cancelling')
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
  it('maps every known RemoteCloneRefusal display message to non-blank copy', () => {
    expect(KNOWN_REFUSAL_MESSAGES.length).toBe(9)
    for (const message of KNOWN_REFUSAL_MESSAGES) {
      expect(Object.hasOwn(REMOTE_CLONE_REFUSAL_MESSAGE_COPY, message)).toBe(true)
      expect(remoteCloneErrorMessage(message).length).toBeGreaterThan(0)
    }
  })

  it('falls back to the raw backend message for an unmapped refusal, never blank', () => {
    const unmapped = 'clone refusal variant added after this frontend shipped'
    expect(remoteCloneErrorMessage(unmapped)).toBe(unmapped)
  })
})
