import { describe, expect, it } from 'vitest'

import {
  remoteConnectionBannerVisible, remoteConnectionLabel, remoteConnectionPresentationKey, remoteConnectionTone,
} from '@/composables/remoteConnectionPresentation'
import type { RemoteConnectionHealth } from '@/stores/remoteConnections'

const CONNECTED: RemoteConnectionHealth = { status: 'connected' }
const SYNCING: RemoteConnectionHealth = { status: 'invalidated', kind: 'changed' }
const RESYNC: RemoteConnectionHealth = { status: 'invalidated', kind: 'resyncRequired' }
const RECONNECTING: RemoteConnectionHealth = { status: 'reconnecting' }
const DISCONNECTED_REQUESTED: RemoteConnectionHealth = { status: 'disconnected', reason: 'requested', cause: null }
const DISCONNECTED_TRANSPORT_LOST: RemoteConnectionHealth = { status: 'disconnected', reason: 'transportLost', cause: null }

describe('remoteConnectionPresentationKey', () => {
  it('maps every health value the DTO can carry to its presentation key', () => {
    const fixtures = [CONNECTED, SYNCING, RESYNC, RECONNECTING, DISCONNECTED_REQUESTED, DISCONNECTED_TRANSPORT_LOST]
    expect(fixtures.length).toBeGreaterThan(0)
    const keys = fixtures.map(remoteConnectionPresentationKey)
    expect(keys).toEqual(['connected', 'syncing', 'syncing', 'reconnecting', 'disconnected', 'disconnected'])
    expect(new Set(keys)).toEqual(new Set(['connected', 'syncing', 'reconnecting', 'disconnected']))
  })
})

describe('remoteConnectionTone and remoteConnectionLabel', () => {
  it('gives connected/syncing/disconnected their own tone and label', () => {
    expect(remoteConnectionTone(CONNECTED)).toBe('success')
    expect(remoteConnectionLabel(CONNECTED)).toBe('Connected')
    expect(remoteConnectionTone(SYNCING)).toBe('warning')
    expect(remoteConnectionLabel(SYNCING)).toBe('Syncing')
    expect(remoteConnectionTone(RECONNECTING)).toBe('warning')
    expect(remoteConnectionLabel(RECONNECTING)).toBe('Reconnecting')
    expect(remoteConnectionTone(DISCONNECTED_TRANSPORT_LOST)).toBe('danger')
    expect(remoteConnectionLabel(DISCONNECTED_TRANSPORT_LOST)).toBe('Disconnected')
  })
})

describe('remoteConnectionBannerVisible', () => {
  it('is visible during reconnect and after a terminal disconnect', () => {
    expect(remoteConnectionBannerVisible(CONNECTED)).toBe(false)
    expect(remoteConnectionBannerVisible(SYNCING)).toBe(false)
    expect(remoteConnectionBannerVisible(RECONNECTING)).toBe(true)
    expect(remoteConnectionBannerVisible(DISCONNECTED_REQUESTED)).toBe(true)
    expect(remoteConnectionBannerVisible(DISCONNECTED_TRANSPORT_LOST)).toBe(true)
  })
})
