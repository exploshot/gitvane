import { describe, expect, it } from 'vitest'

import {
  remoteConnectionBannerVisible, remoteConnectionLabel, remoteConnectionPresentationKey, remoteConnectionTone,
} from '@/composables/remoteConnectionPresentation'
import type { RemoteConnectionHealth } from '@/stores/remoteConnections'

const CONNECTED: RemoteConnectionHealth = { status: 'connected' }
const SYNCING: RemoteConnectionHealth = { status: 'invalidated', kind: 'changed' }
const RESYNC: RemoteConnectionHealth = { status: 'invalidated', kind: 'resyncRequired' }
const DISCONNECTED_REQUESTED: RemoteConnectionHealth = { status: 'disconnected', reason: 'requested' }
const DISCONNECTED_TRANSPORT_LOST: RemoteConnectionHealth = { status: 'disconnected', reason: 'transportLost' }

describe('remoteConnectionPresentationKey', () => {
  it('maps every health value the DTO can carry to one of exactly three presentation keys', () => {
    const fixtures = [CONNECTED, SYNCING, RESYNC, DISCONNECTED_REQUESTED, DISCONNECTED_TRANSPORT_LOST]
    expect(fixtures.length).toBeGreaterThan(0)
    const keys = fixtures.map(remoteConnectionPresentationKey)
    expect(keys).toEqual(['connected', 'syncing', 'syncing', 'disconnected', 'disconnected'])
    expect(new Set(keys).size).toBeLessThanOrEqual(3)
  })

  it('never produces a reconnecting key for either disconnect reason - no such DTO variant exists', () => {
    expect(remoteConnectionPresentationKey(DISCONNECTED_REQUESTED)).not.toBe('reconnecting')
    expect(remoteConnectionPresentationKey(DISCONNECTED_TRANSPORT_LOST)).not.toBe('reconnecting')
  })
})

describe('remoteConnectionTone and remoteConnectionLabel', () => {
  it('gives connected/syncing/disconnected their own tone and label', () => {
    expect(remoteConnectionTone(CONNECTED)).toBe('passed')
    expect(remoteConnectionLabel(CONNECTED)).toBe('Connected')
    expect(remoteConnectionTone(SYNCING)).toBe('running')
    expect(remoteConnectionLabel(SYNCING)).toBe('Syncing')
    expect(remoteConnectionTone(DISCONNECTED_TRANSPORT_LOST)).toBe('failed')
    expect(remoteConnectionLabel(DISCONNECTED_TRANSPORT_LOST)).toBe('Disconnected')
  })
})

describe('remoteConnectionBannerVisible', () => {
  it('is visible only for a terminal disconnected health, for both reasons', () => {
    expect(remoteConnectionBannerVisible(CONNECTED)).toBe(false)
    expect(remoteConnectionBannerVisible(SYNCING)).toBe(false)
    expect(remoteConnectionBannerVisible(DISCONNECTED_REQUESTED)).toBe(true)
    expect(remoteConnectionBannerVisible(DISCONNECTED_TRANSPORT_LOST)).toBe(true)
  })
})
