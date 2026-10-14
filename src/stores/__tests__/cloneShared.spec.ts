import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { applyCloneUpdate, buildCloneRequest, cancelCloneJob, TERMINAL_STATUSES } from '@/stores/cloneShared'
import { LOCAL_CLONE_COPY } from '@/constants/localClone'
import { REMOTE_CLONE_COPY } from '@/constants/remoteClone'
import type { CloneProgressJob } from '@/stores/remoteClone'
import { useMessagesStore } from '@/stores/messages'
import type { IpcError } from '@/types/generated/bindings'
import {
  REMOTE_CLONE_DEFAULT_CREDENTIAL_MODE,
  REMOTE_CLONE_DEFAULT_DEPTH_MODE,
  REMOTE_CLONE_SCHEMA_VERSION,
} from '@/constants/remoteClone'

function job(): CloneProgressJob & { headOid: string | null } {
  return {
    jobId: 'job', url: 'https://example.com/repo.git', destination: '/tmp/repo',
    status: 'starting', stage: null, completedUnits: 0, totalUnits: null,
    headOid: null, failure: null, failureDetail: null,
  }
}

beforeEach(() => setActivePinia(createPinia()))

describe('clone shared logic', () => {
  it('builds the request with the shared defaults', () => {
    expect(buildCloneRequest({ url: 'https://example.com/repo.git', destination: '/tmp/repo' })).toEqual({
      schemaVersion: REMOTE_CLONE_SCHEMA_VERSION,
      url: 'https://example.com/repo.git',
      destination: '/tmp/repo',
      credentialMode: REMOTE_CLONE_DEFAULT_CREDENTIAL_MODE,
      depthMode: REMOTE_CLONE_DEFAULT_DEPTH_MODE,
    })
  })

  it('applies progress and terminal updates', () => {
    const current = job()
    applyCloneUpdate(current, { kind: 'progress', value: { stage: 'receiving', completedUnits: 2, totalUnits: 4 } })
    expect(current).toMatchObject({ status: 'running', stage: 'receiving', completedUnits: 2, totalUnits: 4 })
    applyCloneUpdate(current, { kind: 'finished', value: { type: 'succeeded', destination: '/tmp/complete', headOid: null } })
    expect(current).toMatchObject({ status: 'succeeded', destination: '/tmp/complete', headOid: null })
    expect(TERMINAL_STATUSES).toContain(current.status)
  })

  it('retains failure details', () => {
    const current = job()
    applyCloneUpdate(current, { kind: 'finished', value: { type: 'failed', failure: 'gitFailed', detail: 'transport failed' } })
    expect(current).toMatchObject({ status: 'failed', failure: 'gitFailed', failureDetail: 'transport failed' })
  })

  it('marks accepted cancellations and clears prior errors and busy state', async () => {
    const current = job()
    const cancelling = { [current.jobId]: false }
    const cancelErrors: Record<string, IpcError> = { [current.jobId]: { code: 'ipc', message: 'previous failure' } }
    const call = vi.fn().mockResolvedValue({ status: 'ok', data: { accepted: true } })
    const accepted = await cancelCloneJob({
      jobId: current.jobId, job: current, cancelling, cancelErrors, scope: 'remote',
      failureLabel: REMOTE_CLONE_COPY.cancelFailed,
      call,
      isCurrent: candidate => candidate === current,
    })
    expect(accepted).toBe(true)
    expect(current.status).toBe('cancelling')
    expect(cancelErrors[current.jobId]).toBeUndefined()
    expect(cancelling[current.jobId]).toBeUndefined()
  })

  it('refuses another cancellation after acceptance', async () => {
    const current = job()
    const call = vi.fn().mockResolvedValue({ status: 'ok', data: { accepted: true } })
    const options = {
      jobId: current.jobId,
      job: current,
      cancelling: {},
      cancelErrors: {},
      scope: 'local' as const,
      failureLabel: LOCAL_CLONE_COPY.cancelRefused,
      call,
      isCurrent: (candidate: typeof current) => candidate === current,
    }
    expect(await cancelCloneJob(options)).toBe(true)
    expect(await cancelCloneJob(options)).toBe(false)
    expect(call).toHaveBeenCalledOnce()
  })

  it('publishes the local refusal label and clears the busy state', async () => {
    const current = job()
    const cancelling: Record<string, boolean> = {}
    const cancelErrors: Record<string, IpcError> = {}
    const accepted = await cancelCloneJob({
      jobId: current.jobId, job: current, cancelling, cancelErrors, scope: 'local',
      failureLabel: LOCAL_CLONE_COPY.cancelRefused,
      call: vi.fn().mockResolvedValue({ status: 'ok', data: { accepted: false } }),
      isCurrent: candidate => candidate === current,
    })
    expect(accepted).toBe(false)
    expect(cancelErrors[current.jobId]).toEqual({ code: 'ipc', message: LOCAL_CLONE_COPY.cancelRefused })
    expect(useMessagesStore().items.at(-1)?.text).toBe(LOCAL_CLONE_COPY.cancelRefused)
    expect(cancelling[current.jobId]).toBeUndefined()
  })

  it('ignores an accepted response after the tracked job is replaced', async () => {
    const original = job()
    let current = original
    const cancelling: Record<string, boolean> = {}
    const cancelErrors: Record<string, IpcError> = {}
    let resolveCall: (value: { status: 'ok'; data: { accepted: boolean } }) => void = () => {}
    const pending = cancelCloneJob({
      jobId: original.jobId, job: original, cancelling, cancelErrors, scope: 'remote',
      failureLabel: REMOTE_CLONE_COPY.cancelFailed,
      call: () => new Promise(resolve => { resolveCall = resolve }),
      isCurrent: candidate => candidate === current,
    })
    current = { ...job(), status: 'running' }
    resolveCall({ status: 'ok', data: { accepted: true } })
    expect(await pending).toBe(false)
    expect(current.status).toBe('running')
    expect(cancelErrors[original.jobId]).toBeUndefined()
    expect(cancelling[original.jobId]).toBeUndefined()
  })
})
