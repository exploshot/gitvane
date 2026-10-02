import { describe, expect, it } from 'vitest'

import { applyCloneUpdate, buildCloneRequest, TERMINAL_STATUSES } from '@/stores/cloneShared'
import type { CloneProgressJob } from '@/stores/remoteClone'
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
})
