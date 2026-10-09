import { readFileSync } from 'node:fs'
import { describe, expect, it, vi } from 'vitest'

const source = readFileSync(new URL('../../../../src-tauri/src/preview_adapter_bridge.js', import.meta.url), 'utf8')
const install = new Function('window', 'config', `${source}\ninstallPreviewAdapterBridge(window, config)`)

describe('preview adapter bridge', () => {
  it('delivers a queued handshake and several mounts after each host acknowledgement', () => {
    const listeners = new Map<string, (event: { detail: number }) => void>()
    const navigations: string[] = []
    const page = {
      location: { origin: 'http://127.0.0.1:45678', assign: vi.fn((url: string) => navigations.push(url)) },
      addEventListener: (name: string, listener: (event: { detail: number }) => void) => { listeners.set(name, listener) },
    }
    install(page, {
      sessionId: 'session', revision: 'revision', origin: page.location.origin,
      protocolVersion: 1, hostCapabilities: ['sourceMapping'],
      epochEvent: 'epoch', ackEvent: 'ack', global: 'gitvanePreviewAdapter',
      scheme: 'gitvane-preview-adapter', host: 'message', query: 'payload',
      messageLimit: 8192, pendingLimit: 256,
    })
    const bridge = Reflect.get(page, 'gitvanePreviewAdapter') as { send: (message: unknown) => void }
    bridge.send({ kind: 'handshake', value: { capabilities: ['sourceMapping'] } })
    for (const instanceId of ['first', 'second', 'third']) bridge.send({ kind: 'mounted', value: { instanceId } })
    expect(navigations).toHaveLength(0)
    listeners.get('epoch')?.({ detail: 1 })
    expect(navigations).toHaveLength(1)
    const mounted = new Set<string>()
    let available = false
    for (let index = 0; index < 4; index++) {
      expect(navigations).toHaveLength(index + 1)
      const payload = JSON.parse(new URL(navigations[index] ?? '').searchParams.get('payload') ?? '')
      expect(payload.documentEpoch).toBe(1)
      if (payload.message.kind === 'handshake') available = payload.message.value.capabilities.includes('sourceMapping')
      if (payload.message.kind === 'mounted' && available) mounted.add(payload.message.value.instanceId)
      listeners.get('ack')?.({ detail: 1 })
    }
    expect(available).toBe(true)
    expect(mounted.size).toBeGreaterThan(0)
    expect([...mounted]).toEqual(['first', 'second', 'third'])
    expect(navigations).toHaveLength(4)
  })

  it('reports queue saturation instead of leaving an incomplete mapping available', () => {
    const listeners = new Map<string, (event: { detail: number }) => void>()
    const navigations: string[] = []
    const page = {
      location: { origin: 'http://127.0.0.1:45678', assign: (url: string) => { navigations.push(url) } },
      addEventListener: (name: string, listener: (event: { detail: number }) => void) => { listeners.set(name, listener) },
    }
    install(page, {
      sessionId: 'session', revision: 'revision', origin: page.location.origin,
      protocolVersion: 1, hostCapabilities: ['sourceMapping'],
      epochEvent: 'epoch', ackEvent: 'ack', global: 'gitvanePreviewAdapter',
      scheme: 'gitvane-preview-adapter', host: 'message', query: 'payload',
      messageLimit: 8192, pendingLimit: 1,
    })
    const bridge = Reflect.get(page, 'gitvanePreviewAdapter') as { send: (message: unknown) => void }
    listeners.get('epoch')?.({ detail: 1 })
    bridge.send({ kind: 'handshake', value: { capabilities: ['sourceMapping'] } })
    bridge.send({ kind: 'mounted', value: { instanceId: 'first' } })
    bridge.send({ kind: 'mounted', value: { instanceId: 'second' } })
    expect(navigations).toHaveLength(1)
    listeners.get('ack')?.({ detail: 1 })
    expect(navigations).toHaveLength(2)
    const message = JSON.parse(new URL(navigations[1] ?? '').searchParams.get('payload') ?? '').message
    expect(message).toEqual({ kind: 'error' })
  })

  it('drains a refreshed handshake after the old in-flight mount is acknowledged', () => {
    const listeners = new Map<string, (event: { detail: number }) => void>()
    const navigations: string[] = []
    const page = {
      location: { origin: 'http://127.0.0.1:45678', assign: (url: string) => { navigations.push(url) } },
      addEventListener: (name: string, listener: (event: { detail: number }) => void) => { listeners.set(name, listener) },
    }
    install(page, {
      sessionId: 'session', revision: 'revision', origin: page.location.origin,
      protocolVersion: 1, hostCapabilities: ['sourceMapping'],
      epochEvent: 'epoch', ackEvent: 'ack', global: 'gitvanePreviewAdapter',
      scheme: 'gitvane-preview-adapter', host: 'message', query: 'payload',
      messageLimit: 8192, pendingLimit: 256,
    })
    const bridge = Reflect.get(page, 'gitvanePreviewAdapter') as {
      send: (message: unknown) => void; clearPending: () => void
    }
    listeners.get('epoch')?.({ detail: 1 })
    bridge.send({ kind: 'handshake', value: { capabilities: ['sourceMapping'] } })
    listeners.get('ack')?.({ detail: 1 })
    bridge.send({ kind: 'mounted', value: { instanceId: 'old' } })
    bridge.clearPending()
    bridge.send({ kind: 'handshake', value: { capabilities: ['sourceMapping'] } })
    bridge.send({ kind: 'mounted', value: { instanceId: 'new' } })
    expect(navigations.length).toBeGreaterThan(0)
    expect(navigations).toHaveLength(2)
    listeners.get('ack')?.({ detail: 1 })
    expect(navigations).toHaveLength(3)
    listeners.get('ack')?.({ detail: 1 })
    expect(navigations).toHaveLength(4)
    const kinds = navigations.map(url => {
      const payload = new URL(url).searchParams.get('payload') ?? ''
      return JSON.parse(payload).message as { kind: string; value: { instanceId?: string } }
    })
    expect(kinds.length).toBeGreaterThan(0)
    expect(kinds.map(message => message.kind)).toEqual(['handshake', 'mounted', 'handshake', 'mounted'])
    expect(kinds[3]?.value.instanceId).toBe('new')
  })
})
