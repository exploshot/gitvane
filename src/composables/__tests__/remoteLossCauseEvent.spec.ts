import { describe, expect, it } from 'vitest'

import { isRemoteRepositoryEvent } from '@/composables/remoteRepositoryEvents'
import { REMOTE_LOSS_LIMIT_COPY, REMOTE_LOSS_SIDE_COPY } from '@/constants/remoteConnect'

const SESSION = 'session_a_1234567'
const INCARNATION = 'incarnation_12345'
const ENDPOINT = `remote://${SESSION.length}-${SESSION}-${INCARNATION}/grant_12345678901`
const MINIMUM_SIDES = 4
const MINIMUM_LIMITS = 5

function disconnected(cause: unknown) {
  return {
    schemaVersion: 1, endpoint: ENDPOINT, sessionId: SESSION, incarnation: INCARNATION,
    event: { type: 'disconnected', reason: 'transportLost', cause },
  }
}

function lossCause(overrides: Record<string, unknown> = {}) {
  return { side: 'daemon', limit: null, exitCode: 3, tunnelStderr: null, launcherStderr: { text: 'boom', truncated: false }, ...overrides }
}

describe('disconnected event cause validation', () => {
  it('accepts a null cause and every declared side and limit', () => {
    const sides = Object.keys(REMOTE_LOSS_SIDE_COPY)
    const limits = Object.keys(REMOTE_LOSS_LIMIT_COPY)
    expect(sides.length).toBeGreaterThanOrEqual(MINIMUM_SIDES)
    expect(limits.length).toBeGreaterThanOrEqual(MINIMUM_LIMITS)
    expect(isRemoteRepositoryEvent(disconnected(null))).toBe(true)
    expect(sides.map(side => isRemoteRepositoryEvent(disconnected(lossCause({ side }))))).toEqual(sides.map(() => true))
    expect(limits.map(limit => isRemoteRepositoryEvent(disconnected(lossCause({ limit }))))).toEqual(limits.map(() => true))
  })

  it('rejects a missing cause key and malformed causes', () => {
    const withoutKey = disconnected(null)
    delete (withoutKey.event as Record<string, unknown>).cause
    const malformed = [
      withoutKey,
      disconnected(lossCause({ side: 'kernel' })),
      disconnected(lossCause({ limit: 'bored' })),
      disconnected(lossCause({ exitCode: '3' })),
      disconnected(lossCause({ exitCode: 1.5 })),
      disconnected(lossCause({ tunnelStderr: { text: 1, truncated: false } })),
      disconnected(lossCause({ tunnelStderr: { text: 'x' } })),
      disconnected({ ...lossCause(), extra: true }),
      disconnected('daemon'),
    ]
    expect(malformed.length).toBeGreaterThan(0)
    expect(malformed.map(isRemoteRepositoryEvent)).toEqual(malformed.map(() => false))
  })
})
