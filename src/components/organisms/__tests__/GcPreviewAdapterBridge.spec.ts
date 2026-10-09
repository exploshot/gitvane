import { readFileSync } from 'node:fs'
import { describe, expect, it, vi } from 'vitest'

const source = readFileSync(new URL('../../../../src-tauri/src/preview_adapter_bridge.js', import.meta.url), 'utf8')
const install = new Function('window', 'config', `${source}\ninstallPreviewAdapterBridge(window, config)`)
const svelteSource = readFileSync(new URL('../../../../crates/agents/src/microvm/preview_svelte_adapter.js', import.meta.url), 'utf8')
const installSvelte = new Function('window', 'document', svelteSource)
const pluginSource = readFileSync(new URL('../../../../crates/agents/src/microvm/preview_svelte_plugin.mjs', import.meta.url), 'utf8')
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
      value: { protocolVersion: 1, send } })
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
      value: { protocolVersion: 1, send } })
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
      value: { protocolVersion: 1, send } })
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
      value: { protocolVersion: 1, send } })
    document.body.innerHTML = '<button></button>'
    Object.assign(document.querySelector('button'), {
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
      value: { protocolVersion: 1, send } })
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
      value: { protocolVersion: 1, send } })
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
