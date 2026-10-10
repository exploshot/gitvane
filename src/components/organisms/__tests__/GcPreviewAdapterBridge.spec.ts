import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it, vi } from 'vitest'
import { PREVIEW_ADAPTER_PROTOCOL_VERSION } from '@/constants/preview'

const source = readFileSync(resolve('src-tauri/src/preview_adapter_bridge.js'), 'utf8')
const install = new Function('window', 'config', `${source}\nreturn installPreviewAdapterBridge(window, config)`)
const vueSource = readFileSync(resolve('crates/workspace-runtime/src/vue_preview_adapter.js'), 'utf8')
const installVue = new Function('window', 'config', `${vueSource}\ninstallVuePreviewAdapter(window, config)`)
const BRIDGE_INSTANCE_LIMIT = 256
const BRIDGE_MESSAGE_LIMIT = 8192
const BRIDGE_DOCUMENT_EPOCH = 1
const svelteSource = readFileSync(resolve('crates/agents/src/microvm/preview_svelte_adapter.js'), 'utf8')
const installSvelte = new Function('window', 'document', svelteSource)
const pluginSource = readFileSync(resolve('crates/agents/src/microvm/preview_svelte_plugin.mjs'), 'utf8')
const createSveltePlugin = new Function(
  `${pluginSource.replace('export default function', 'function')}\nreturn gitvaneSveltePreview`,
)() as () => { apply: string; transformIndexHtml: () => { tag: string; attrs: { src: string } }[] }

async function settleSvelte(): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, 0))
}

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
      protocolVersion: PREVIEW_ADAPTER_PROTOCOL_VERSION, hostCapabilities: ['sourceMapping'],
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
      protocolVersion: PREVIEW_ADAPTER_PROTOCOL_VERSION, hostCapabilities: ['sourceMapping'],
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

  it('delivers every Vue mount when metadata times out before initialization and the epoch arrives later', () => {
    const listeners = new Map<string, (event: { detail: number }) => void>()
    const navigations: string[] = []
    const metadataTimers: Array<() => void> = []
    const page = {
      location: { origin: 'http://127.0.0.1:45678', assign: (url: string) => { navigations.push(url) } },
      addEventListener: (name: string, listener: (event: { detail: number }) => void) => { listeners.set(name, listener) },
      setTimeout: (callback: () => void) => { metadataTimers.push(callback); return metadataTimers.length },
      clearTimeout: () => { metadataTimers.length = 0 },
      __VUE_HMR_RUNTIME__: {},
    }
    const config = {
      sessionId: 'session', revision: 'revision', origin: page.location.origin,
      protocolVersion: PREVIEW_ADAPTER_PROTOCOL_VERSION, hostCapabilities: ['sourceMapping'],
      epochEvent: 'epoch', ackEvent: 'ack', global: 'gitvanePreviewAdapter',
      scheme: 'gitvane-preview-adapter', host: 'message', query: 'payload',
      messageLimit: BRIDGE_MESSAGE_LIMIT, pendingLimit: BRIDGE_INSTANCE_LIMIT,
      sourcePrefix: '', revisionFiles: ['src/Card.vue'],
    }
    expect(install(page, config)).toBe(true)
    installVue(page, config)
    expect(metadataTimers.length).toBeGreaterThan(0)
    metadataTimers[0]?.()
    const hook = Reflect.get(page, '__VUE_DEVTOOLS_GLOBAL_HOOK__') as { emit: (event: string, ...args: unknown[]) => void }
    const app = {}
    hook.emit('app:init', app, '3.4.0')
    const instances = Array.from({ length: BRIDGE_INSTANCE_LIMIT }, (_, uid) => ({
      uid, type: { __file: '/scratch/src/Card.vue' },
    }))
    for (const instance of instances) hook.emit('component:added', app, instance.uid, undefined, instance)
    expect(navigations).toHaveLength(0)
    listeners.get('epoch')?.({ detail: BRIDGE_DOCUMENT_EPOCH })
    const received: Array<{ kind: string; value?: { instanceId?: string; buildMode?: string } }> = []
    for (let index = 0; index <= instances.length; index++) {
      expect(navigations).toHaveLength(index + 1)
      const payload = JSON.parse(new URL(navigations[index] ?? '').searchParams.get('payload') ?? '')
      received.push(payload.message)
      listeners.get('ack')?.({ detail: BRIDGE_DOCUMENT_EPOCH })
    }
    expect(received.length).toBeGreaterThan(0)
    const handshakes = received.filter(message => message.kind === 'handshake')
    expect(handshakes.length).toBeGreaterThan(0)
    expect(handshakes).toHaveLength(1)
    expect(handshakes[0]?.value?.buildMode).toBe('developmentClient')
    const mounted = received.filter(message => message.kind === 'mounted')
    expect(mounted.length).toBeGreaterThan(0)
    expect(mounted).toHaveLength(instances.length)
    expect(new Set(mounted.map(message => message.value?.instanceId)).size).toBe(instances.length)
    expect(received.some(message => message.kind === 'error')).toBe(false)
    expect(navigations).toHaveLength(instances.length + 1)
  })

  it('keeps 256 Vue mounts and a repeated UID update before the epoch', () => {
    const listeners = new Map<string, (event: { detail: number }) => void>()
    const navigations: string[] = []
    const page = {
      location: { origin: 'http://127.0.0.1:45678', assign: (url: string) => { navigations.push(url) } },
      addEventListener: (name: string, listener: (event: { detail: number }) => void) => { listeners.set(name, listener) },
      setTimeout,
      clearTimeout,
      __VUE_HMR_RUNTIME__: {},
    }
    const config = {
      sessionId: 'session', revision: 'revision', origin: page.location.origin,
      protocolVersion: PREVIEW_ADAPTER_PROTOCOL_VERSION, hostCapabilities: ['sourceMapping'],
      epochEvent: 'epoch', ackEvent: 'ack', global: 'gitvanePreviewAdapter',
      scheme: 'gitvane-preview-adapter', host: 'message', query: 'payload',
      messageLimit: 8192, pendingLimit: BRIDGE_INSTANCE_LIMIT,
      sourcePrefix: '', revisionFiles: ['src/Card.vue', 'pages/index.vue'],
    }
    expect(install(page, config)).toBe(true)
    installVue(page, config)
    const hook = Reflect.get(page, '__VUE_DEVTOOLS_GLOBAL_HOOK__') as { emit: (event: string, ...args: unknown[]) => void }
    const app = {}
    hook.emit('app:init', app, '3.4.0')
    const instances = Array.from({ length: BRIDGE_INSTANCE_LIMIT }, (_, uid) => ({
      uid, type: { __file: '/scratch/src/Card.vue' },
    }))
    expect(instances).toHaveLength(BRIDGE_INSTANCE_LIMIT)
    for (const instance of instances) hook.emit('component:added', app, instance.uid, undefined, instance)
    hook.emit('component:updated', app, 0, undefined, {
      uid: 0, type: { __file: '/scratch/pages/index.vue' },
    })
    hook.emit('component:removed', app, 1)
    hook.emit('component:added', app, 1, undefined, {
      uid: 1, type: { __file: '/scratch/pages/index.vue' },
    })
    expect(navigations).toHaveLength(0)
    listeners.get('epoch')?.({ detail: 1 })
    const received: Array<{ kind: string; value?: { instanceId: string; source: { path: string } } }> = []
    for (let index = 0; index <= BRIDGE_INSTANCE_LIMIT; index++) {
      expect(navigations).toHaveLength(index + 1)
      const payload = JSON.parse(new URL(navigations[index] ?? '').searchParams.get('payload') ?? '')
      received.push(payload.message)
      listeners.get('ack')?.({ detail: 1 })
    }
    const mounted = received.filter(message => message.kind === 'mounted')
    expect(mounted).toHaveLength(BRIDGE_INSTANCE_LIMIT)
    expect(new Set(mounted.map(message => message.value?.instanceId)).size).toBe(BRIDGE_INSTANCE_LIMIT)
    expect(mounted.find(message => message.value?.instanceId === 'vue-1:0')?.value?.source.path).toBe('pages/index.vue')
    expect(mounted.find(message => message.value?.instanceId === 'vue-1:1')?.value?.source.path).toBe('pages/index.vue')
    expect(received.filter(message => message.kind === 'handshake')).toHaveLength(1)
    expect(received.filter(message => message.kind === 'error')).toHaveLength(0)
    expect(navigations).toHaveLength(BRIDGE_INSTANCE_LIMIT + 1)
  })

  it('reuses a delivered instance when its queued unmount is followed by a mount', () => {
    const listeners = new Map<string, (event: { detail: number }) => void>()
    const navigations: string[] = []
    const page = {
      location: { origin: 'http://127.0.0.1:45678', assign: (url: string) => { navigations.push(url) } },
      addEventListener: (name: string, listener: (event: { detail: number }) => void) => { listeners.set(name, listener) },
    }
    install(page, {
      sessionId: 'session', revision: 'revision', origin: page.location.origin,
      protocolVersion: PREVIEW_ADAPTER_PROTOCOL_VERSION, hostCapabilities: ['sourceMapping'],
      epochEvent: 'epoch', ackEvent: 'ack', global: 'gitvanePreviewAdapter',
      scheme: 'gitvane-preview-adapter', host: 'message', query: 'payload',
      messageLimit: 8192, pendingLimit: 1,
    })
    const bridge = Reflect.get(page, 'gitvanePreviewAdapter') as { send: (message: unknown) => void }
    listeners.get('epoch')?.({ detail: 1 })
    bridge.send({ kind: 'handshake', value: { capabilities: ['sourceMapping'] } })
    listeners.get('ack')?.({ detail: 1 })
    bridge.send({ kind: 'mounted', value: { instanceId: 'first', source: { path: 'src/Card.vue' } } })
    listeners.get('ack')?.({ detail: 1 })
    bridge.send({ kind: 'mounted', value: { instanceId: 'second' } })
    bridge.send({ kind: 'unmounted', value: { instanceId: 'first' } })
    bridge.send({ kind: 'mounted', value: { instanceId: 'first', source: { path: 'pages/index.vue' } } })
    listeners.get('ack')?.({ detail: 1 })
    expect(navigations).toHaveLength(4)
    const payload = JSON.parse(new URL(navigations[3] ?? '').searchParams.get('payload') ?? '')
    expect(payload.message).toEqual({
      kind: 'reused', value: { instanceId: 'first', source: { path: 'pages/index.vue' } },
    })
    listeners.get('ack')?.({ detail: 1 })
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
      protocolVersion: PREVIEW_ADAPTER_PROTOCOL_VERSION, hostCapabilities: ['sourceMapping'],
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
      protocolVersion: PREVIEW_ADAPTER_PROTOCOL_VERSION, hostCapabilities: ['sourceMapping'],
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

  it('does not send a queued guest message after its origin changes', () => {
    const listeners = new Map<string, (event: { detail: number }) => void>()
    const navigations: string[] = []
    const page = {
      location: { origin: 'http://127.0.0.1:45678', assign: (url: string) => { navigations.push(url) } },
      addEventListener: (name: string, listener: (event: { detail: number }) => void) => { listeners.set(name, listener) },
    }
    install(page, {
      sessionId: 'session', revision: 'revision', origin: page.location.origin,
      protocolVersion: PREVIEW_ADAPTER_PROTOCOL_VERSION, hostCapabilities: ['sourceMapping'], epochEvent: 'epoch', ackEvent: 'ack',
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
      protocolVersion: PREVIEW_ADAPTER_PROTOCOL_VERSION, hostCapabilities: ['sourceMapping'], epochEvent: 'epoch', ackEvent: 'ack',
      global: 'gitvanePreviewAdapter', scheme: 'gitvane-preview-adapter', host: 'message', query: 'payload',
      messageLimit: 8192, pendingLimit: 256,
    })
    expect(result).toBe(false)
    expect(page.gitvanePreviewAdapter).toBe(original)
  })
})

describe('Svelte preview adapter', () => {
  it('injects the source observer only during Vite development', () => {
    const plugin = createSveltePlugin()
    const tags = plugin.transformIndexHtml()
    expect(tags.length).toBeGreaterThan(0)
    expect(plugin.apply).toBe('serve')
    expect(tags[0]?.attrs.src).toBe('/gitvane-preview-adapter/svelte-adapter.js')
  })

  it('tracks repeated rendered regions and unmounts from compiler metadata', async () => {
    const send = vi.fn()
    Object.defineProperty(window, 'gitvanePreviewAdapter', { configurable: true,
      value: { protocolVersion: PREVIEW_ADAPTER_PROTOCOL_VERSION, send } })
    document.body.innerHTML = '<main><button></button><button></button></main>'
    const buttons = [...document.querySelectorAll('button')]
    expect(buttons.length).toBeGreaterThan(0)
    for (const button of buttons) Object.assign(button, {
      __svelte_meta: { loc: { file: '/scratch/src/Item.svelte', line: 2, column: 4, char: 25 } },
    })
    installSvelte(window, document)
    await settleSvelte()
    const mounts = send.mock.calls.map(([message]) => message).filter((message) => message.kind === 'mounted')
    expect(mounts.length).toBeGreaterThan(0)
    expect(mounts).toHaveLength(2)
    expect(new Set(mounts.map((message) => message.value.instanceId)).size).toBe(2)
    expect(mounts[0].value.source).toEqual({ path: 'src/Item.svelte', line: 3, column: 5, evidence: 'compilerSourceMap' })
    buttons[0]?.remove()
    await settleSvelte()
    const unmounts = send.mock.calls.map(([message]) => message).filter((message) => message.kind === 'unmounted')
    expect(unmounts.length).toBeGreaterThan(0)
    expect(unmounts).toHaveLength(1)
    window.dispatchEvent(new Event('pagehide'))
  })

  it('preserves one-based Svelte 5 metadata lines while converting columns', async () => {
    const send = vi.fn()
    Object.defineProperty(window, 'gitvanePreviewAdapter', { configurable: true,
      value: { protocolVersion: PREVIEW_ADAPTER_PROTOCOL_VERSION, send } })
    document.body.innerHTML = '<main><button></button><button></button><button></button></main>'
    const buttons = [...document.querySelectorAll('button')]
    expect(buttons.length).toBeGreaterThan(2)
    Object.assign(buttons[0], {
      __svelte_meta: { parent: null, loc: { file: '/scratch/src/Item.svelte', line: 3, column: 4 } },
    })
    Object.assign(buttons[1], {
      __svelte_meta: { parent: null, loc: { file: '/scratch/src/Item.svelte', line: 0, column: 4 } },
    })
    Object.assign(buttons[2], {
      __svelte_meta: { loc: { file: '/scratch/src/Item.svelte', line: 3, column: 4, char: -1 } },
    })
    installSvelte(window, document)
    await settleSvelte()
    const mounts = send.mock.calls.map(([message]) => message).filter((message) => message.kind === 'mounted')
    expect(mounts.length).toBeGreaterThan(0)
    expect(mounts).toHaveLength(1)
    expect(mounts[0].value.source).toEqual({ path: 'src/Item.svelte', line: 3, column: 5,
      evidence: 'compilerSourceMap' })
    window.dispatchEvent(new Event('pagehide'))
  })

  it('reports missing metadata as unsupported and recovers after hydration', async () => {
    const send = vi.fn()
    Object.defineProperty(window, 'gitvanePreviewAdapter', { configurable: true,
      value: { protocolVersion: PREVIEW_ADAPTER_PROTOCOL_VERSION, send } })
    document.body.innerHTML = '<main></main>'
    installSvelte(window, document)
    await settleSvelte()
    expect(send).toHaveBeenCalledWith(expect.objectContaining({ kind: 'handshake',
      value: expect.objectContaining({ buildMode: 'developmentClient', capabilities: [] }) }))
    const item = document.createElement('section')
    Object.assign(item, { __svelte_meta: { parent: null, loc: { file: 'src/App.svelte', line: 1, column: 0 } } })
    document.body.append(item)
    await settleSvelte()
    expect(send).toHaveBeenCalledWith(expect.objectContaining({ kind: 'handshake',
      value: expect.objectContaining({ buildMode: 'developmentClient' }) }))
    const mounts = send.mock.calls.map(([message]) => message).filter((message) => message.kind === 'mounted')
    expect(mounts.length).toBeGreaterThan(0)
    expect(mounts[0].value.source.path).toBe('src/App.svelte')
    window.dispatchEvent(new Event('pagehide'))
  })

  it('does not send a source path outside the isolated revision', async () => {
    const send = vi.fn()
    Object.defineProperty(window, 'gitvanePreviewAdapter', { configurable: true,
      value: { protocolVersion: PREVIEW_ADAPTER_PROTOCOL_VERSION, send } })
    document.body.innerHTML = '<button></button>'
    Object.assign(document.querySelector('button')!, {
      __svelte_meta: { parent: null, loc: { file: '/scratch/../active/src/App.svelte', line: 1, column: 0 } },
    })
    installSvelte(window, document)
    await settleSvelte()
    const mounts = send.mock.calls.map(([message]) => message).filter((message) => message.kind === 'mounted')
    expect(send.mock.calls.length).toBeGreaterThan(0)
    expect(mounts).toHaveLength(0)
    window.dispatchEvent(new Event('pagehide'))
  })

  it('highlights the selected mounted region without changing application state', async () => {
    const send = vi.fn()
    Object.defineProperty(window, 'gitvanePreviewAdapter', { configurable: true,
      value: { protocolVersion: PREVIEW_ADAPTER_PROTOCOL_VERSION, send } })
    document.body.innerHTML = '<button>Stateful label</button>'
    const button = document.querySelector('button')
    expect(button).not.toBeNull()
    if (button === null) return
    button.scrollIntoView = vi.fn()
    Object.assign(button, { __svelte_meta: { parent: null, loc: { file: 'src/Item.svelte', line: 1, column: 0 } } })
    installSvelte(window, document)
    await settleSvelte()
    const mounts = send.mock.calls.map(([message]) => message).filter((message) => message.kind === 'mounted')
    expect(mounts.length).toBeGreaterThan(0)
    window.dispatchEvent(new CustomEvent('gitvane-preview-focus', {
      detail: { kind: 'focus', value: { instanceId: mounts[0].value.instanceId } },
    }))
    expect(button.scrollIntoView).toHaveBeenCalledTimes(1)
    expect(document.body.textContent).toContain('Stateful label')
    expect(document.body.querySelector('div[style*="outline"]')).not.toBeNull()
    window.dispatchEvent(new Event('pagehide'))
  })

  it('withdraws a rendered region removed from a shadow root', async () => {
    const send = vi.fn()
    Object.defineProperty(window, 'gitvanePreviewAdapter', { configurable: true,
      value: { protocolVersion: PREVIEW_ADAPTER_PROTOCOL_VERSION, send } })
    document.body.innerHTML = '<div id="portal"></div>'
    const host = document.getElementById('portal')
    expect(host).not.toBeNull()
    if (host === null) return
    const shadow = host.attachShadow({ mode: 'open' })
    const region = document.createElement('p')
    Object.assign(region, { __svelte_meta: { parent: null, loc: { file: 'src/Portal.svelte', line: 1, column: 0 } } })
    shadow.append(region)
    installSvelte(window, document)
    await settleSvelte()
    const mounts = send.mock.calls.map(([message]) => message).filter((message) => message.kind === 'mounted')
    expect(mounts.length).toBeGreaterThan(0)
    region.remove()
    await settleSvelte()
    const unmounts = send.mock.calls.map(([message]) => message).filter((message) => message.kind === 'unmounted')
    expect(unmounts.length).toBeGreaterThan(0)
    expect(unmounts[0].value.instanceId).toBe(mounts[0].value.instanceId)
    window.dispatchEvent(new Event('pagehide'))
  })
})
