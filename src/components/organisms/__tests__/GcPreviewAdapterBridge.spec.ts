import { readFileSync } from 'node:fs'
import { describe, expect, it, vi } from 'vitest'

const source = readFileSync(new URL('../../../../src-tauri/src/preview_adapter_bridge.js', import.meta.url), 'utf8')
const install = new Function('window', 'config', `${source}\nreturn installPreviewAdapterBridge(window, config)`)
const BRIDGE_INSTANCE_LIMIT = 256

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

  it('delivers the handshake and every valid mount when the epoch arrives after 256 instances', () => {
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
      messageLimit: 8192, pendingLimit: BRIDGE_INSTANCE_LIMIT,
    })
    const bridge = Reflect.get(page, 'gitvanePreviewAdapter') as { send: (message: unknown) => void }
    bridge.send({ kind: 'handshake', value: { capabilities: ['sourceMapping'] } })
    for (let uid = 0; uid < BRIDGE_INSTANCE_LIMIT; uid++) {
      bridge.send({ kind: 'mounted', value: { instanceId: `vue-1:${uid}` } })
    }
    expect(navigations).toHaveLength(0)
    listeners.get('epoch')?.({ detail: 1 })
    const received: Array<{ kind: string; value?: { instanceId: string } }> = []
    for (let index = 0; index <= BRIDGE_INSTANCE_LIMIT; index++) {
      expect(navigations).toHaveLength(index + 1)
      const payload = JSON.parse(new URL(navigations[index] ?? '').searchParams.get('payload') ?? '')
      expect(payload.documentEpoch).toBe(1)
      received.push(payload.message)
      listeners.get('ack')?.({ detail: 1 })
    }
    expect(received).toHaveLength(BRIDGE_INSTANCE_LIMIT + 1)
    expect(received[0]?.kind).toBe('handshake')
    const mounted = received.filter((message) => message.kind === 'mounted')
    expect(mounted).toHaveLength(BRIDGE_INSTANCE_LIMIT)
    expect(new Set(mounted.map((message) => message.value?.instanceId)).size).toBe(BRIDGE_INSTANCE_LIMIT)
    expect(received.some((message) => message.kind === 'error')).toBe(false)
    expect(navigations).toHaveLength(BRIDGE_INSTANCE_LIMIT + 1)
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

  it('does not send a queued guest message after its origin changes', () => {
    const listeners = new Map<string, (event: { detail: number }) => void>()
    const navigations: string[] = []
    const page = {
      location: { origin: 'http://127.0.0.1:45678', assign: (url: string) => { navigations.push(url) } },
      addEventListener: (name: string, listener: (event: { detail: number }) => void) => { listeners.set(name, listener) },
    }
    install(page, {
      sessionId: 'session', revision: 'revision', origin: page.location.origin,
      protocolVersion: 1, hostCapabilities: ['sourceMapping'], epochEvent: 'epoch', ackEvent: 'ack',
      global: 'gitvanePreviewAdapter', scheme: 'gitvane-preview-adapter', host: 'message', query: 'payload',
      messageLimit: 8192, pendingLimit: 256,
    })
    const bridge = Reflect.get(page, 'gitvanePreviewAdapter') as { send: (message: unknown) => void }
    bridge.send({ kind: 'error' })
    page.location.origin = 'http://foreign.invalid'
    listeners.get('epoch')?.({ detail: 1 })
    expect(listeners.size).toBeGreaterThan(0)
    expect(navigations).toHaveLength(0)
  })

  it('leaves a conflicting guest global untouched and keeps the page available', () => {
    const original = { untrusted: true }
    const page = {
      location: { origin: 'http://127.0.0.1:45678' },
      addEventListener: vi.fn(),
      gitvanePreviewAdapter: original,
    }
    const result = install(page, {
      sessionId: 'session', revision: 'revision', origin: page.location.origin,
      protocolVersion: 1, hostCapabilities: ['sourceMapping'], epochEvent: 'epoch', ackEvent: 'ack',
      global: 'gitvanePreviewAdapter', scheme: 'gitvane-preview-adapter', host: 'message', query: 'payload',
      messageLimit: 8192, pendingLimit: 256,
    })
    expect(result).toBe(false)
    expect(page.gitvanePreviewAdapter).toBe(original)
  })
})
