import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { PREVIEW_ADAPTER_PROTOCOL_VERSION } from '@/constants/preview'

const source = readFileSync(resolve('crates/workspace-runtime/src/vue_preview_adapter.js'), 'utf8')
const install = new Function('window', 'config', `${source}\ninstallVuePreviewAdapter(window, config)`)
const ORIGIN = 'http://127.0.0.1:45678'
const ADAPTER_INSTANCE_LIMIT = 256

function fixture(sourcePrefix = '', nuxt = false) {
  class Element {
    style = { outline: '' }
    scrollIntoView = vi.fn()
  }
  const sent: unknown[] = []
  const listeners = new Map<string, (event: { detail: unknown }) => void>()
  const page = {
    location: { origin: ORIGIN },
    __NUXT__: nuxt ? {} : undefined,
    __VUE_HMR_RUNTIME__: {},
    Element,
    addEventListener(name: string, listener: (event: { detail: unknown }) => void) { listeners.set(name, listener) },
    setTimeout,
    clearTimeout,
    gitvanePreviewAdapter: { protocolVersion: PREVIEW_ADAPTER_PROTOCOL_VERSION, send(message: unknown) { sent.push(message) } },
  }
  install(page, {
    origin: ORIGIN,
    sourcePrefix,
    revisionFiles: ['src/Card.vue', 'pages/index.vue'].map(path => `${sourcePrefix}${path}`),
  })
  const hook = Reflect.get(page, '__VUE_DEVTOOLS_GLOBAL_HOOK__') as { emit: (event: string, ...args: unknown[]) => void }
  return { page, sent, listeners, hook, Element }
}

function messages(sent: unknown[], kind: string): Array<{ kind: string; value: { instanceId: string; source: { path: string } } }> {
  return sent.filter((message): message is { kind: string; value: { instanceId: string; source: { path: string } } } =>
    typeof message === 'object' && message !== null && Reflect.get(message, 'kind') === kind)
}

afterEach(() => vi.useRealTimers())

describe('Vue preview adapter', () => {
  it('maps two mounted SFC instances from the Vite guest revision and focuses fragment and teleport elements', () => {
    vi.useFakeTimers()
    const { sent, listeners, hook, Element } = fixture('apps/site/')
    const app = {}
    const first = new Element()
    const portal = new Element()
    hook.emit('component:added', app, 1, undefined, {
      uid: 1, type: { __file: '/scratch/src/Card.vue' },
      subTree: { children: [{ el: first }, { children: [{ el: portal }] }] },
    })
    hook.emit('app:init', app, '3.4.0')
    hook.emit('component:added', app, 2, undefined, {
      uid: 2, type: { __file: '/scratch/src/Card.vue' }, subTree: { el: new Element() },
    })
    expect(sent.length).toBeGreaterThan(0)
    const mounted = messages(sent, 'mounted')
    expect(mounted.length).toBeGreaterThan(0)
    expect(mounted.map(message => message.value.source.path)).toEqual(['apps/site/src/Card.vue', 'apps/site/src/Card.vue'])
    expect(new Set(mounted.map(message => message.value.instanceId)).size).toBe(2)
    listeners.get('gitvane-preview-focus')?.({ detail: { kind: 'focus', value: { instanceId: 'vue-1:1' } } })
    expect(first.scrollIntoView).toHaveBeenCalledOnce()
    expect(first.style.outline).not.toBe('')
    expect(portal.style.outline).not.toBe('')
    vi.runAllTimers()
    expect(first.style.outline).toBe('')
  })

  it('ignores a node_modules component mounted before a revision component', () => {
    vi.useFakeTimers()
    const { sent, hook, Element } = fixture()
    const app = {}
    let dependencies = 0
    for (let uid = 1; uid <= ADAPTER_INSTANCE_LIMIT + 1; uid++) {
      hook.emit('component:added', app, uid, undefined, {
        uid, type: { __file: '/scratch/node_modules/pkg/Card.vue' }, subTree: { el: new Element() },
      })
      dependencies++
    }
    expect(dependencies).toBeGreaterThan(ADAPTER_INSTANCE_LIMIT)
    hook.emit('app:init', app, '3.4.0')
    hook.emit('component:added', app, ADAPTER_INSTANCE_LIMIT + 2, undefined, {
      uid: ADAPTER_INSTANCE_LIMIT + 2, type: { __file: '/scratch/src/Card.vue' }, subTree: { el: new Element() },
    })
    const mounted = messages(sent, 'mounted')
    expect(mounted).toHaveLength(1)
    expect(mounted[0]?.value.source.path).toBe('src/Card.vue')
    expect(messages(sent, 'handshake')).toHaveLength(1)
  })

  it('ignores more than the mount limit of off revision SFCs before and after app initialization', () => {
    vi.useFakeTimers()
    const { sent, hook, Element } = fixture()
    const app = {}
    let generated = 0
    for (let uid = 1; uid <= ADAPTER_INSTANCE_LIMIT + 1; uid++) {
      hook.emit('component:added', app, uid, undefined, {
        uid, type: { __file: `/scratch/src/Generated-${uid}.vue` }, subTree: { el: new Element() },
      })
      generated++
    }
    hook.emit('app:init', app, '3.4.0')
    for (let uid = ADAPTER_INSTANCE_LIMIT + 2; uid <= ADAPTER_INSTANCE_LIMIT * 2 + 2; uid++) {
      hook.emit('component:added', app, uid, undefined, {
        uid, type: { __file: `/scratch/src/Generated-${uid}.vue` }, subTree: { el: new Element() },
      })
      generated++
    }
    expect(generated).toBeGreaterThan(ADAPTER_INSTANCE_LIMIT)
    hook.emit('component:added', app, generated + 1, undefined, {
      uid: generated + 1, type: { __file: '/scratch/src/Card.vue' }, subTree: { el: new Element() },
    })
    expect(sent.length).toBeGreaterThan(0)
    expect(messages(sent, 'error')).toHaveLength(0)
    const mounted = messages(sent, 'mounted')
    expect(mounted).toHaveLength(1)
    expect(mounted[0]?.value.source.path).toBe('src/Card.vue')
  })

  it('updates an already buffered UID at capacity before app initialization', () => {
    vi.useFakeTimers()
    const { sent, hook, Element } = fixture()
    const app = {}
    const instances = Array.from({ length: ADAPTER_INSTANCE_LIMIT }, (_, index) => ({
      uid: index,
      type: { __file: '/scratch/src/Card.vue' },
      subTree: { el: new Element() },
    }))
    expect(instances).toHaveLength(ADAPTER_INSTANCE_LIMIT)
    for (const instance of instances) hook.emit('component:added', app, instance.uid, undefined, instance)
    hook.emit('component:updated', app, 0, undefined, {
      uid: 0, type: { __file: '/scratch/pages/index.vue' }, subTree: { el: new Element() },
    })
    hook.emit('app:init', app, '3.4.0')
    const mounted = messages(sent, 'mounted')
    expect(mounted).toHaveLength(ADAPTER_INSTANCE_LIMIT)
    expect(mounted[0]?.value.source.path).toBe('pages/index.vue')
    expect(messages(sent, 'error')).toHaveLength(0)
  })

  it('updates and unmounts tracked instances without changing the application context', () => {
    vi.useFakeTimers()
    const { sent, hook, Element } = fixture()
    const app = { store: { count: 7 } }
    const instance = { uid: 3, type: { __file: '/scratch/src/Card.vue' }, subTree: { el: new Element() } }
    hook.emit('app:init', app, '3.5.0')
    hook.emit('component:added', app, 3, undefined, instance)
    hook.emit('component:updated', app, 3, undefined, instance)
    hook.emit('component:removed', app, 3, undefined, instance)
    expect(sent.length).toBeGreaterThan(0)
    expect(messages(sent, 'mounted')).toHaveLength(1)
    expect(messages(sent, 'reused')).toHaveLength(1)
    expect(messages(sent, 'unmounted')).toHaveLength(1)
    expect(app.store.count).toBe(7)
  })

  it('unmounts a tracked instance when its update moves outside the revision', () => {
    vi.useFakeTimers()
    const { sent, hook, Element } = fixture()
    const app = {}
    hook.emit('app:init', app, '3.4.0')
    hook.emit('component:added', app, 3, undefined, {
      uid: 3, type: { __file: '/scratch/src/Card.vue' }, subTree: { el: new Element() },
    })
    hook.emit('component:updated', app, 3, undefined, {
      uid: 3, type: { __file: '/scratch/src/Generated.vue' }, subTree: { el: new Element() },
    })
    expect(sent.length).toBeGreaterThan(0)
    expect(messages(sent, 'mounted')).toHaveLength(1)
    expect(messages(sent, 'unmounted')).toHaveLength(1)
    expect(messages(sent, 'reused')).toHaveLength(0)
  })

  it('keeps identical component ids separate across application roots', () => {
    vi.useFakeTimers()
    const { sent, hook, Element } = fixture()
    const apps = [{}, {}]
    for (const app of apps) {
      hook.emit('app:init', app, '3.4.0')
      hook.emit('component:added', app, 1, undefined, {
        uid: 1, type: { __file: '/scratch/src/Card.vue' }, subTree: { el: new Element() },
      })
    }
    expect(apps.length).toBeGreaterThan(0)
    const mounted = messages(sent, 'mounted')
    expect(mounted.length).toBeGreaterThan(0)
    expect(new Set(mounted.map(message => message.value.instanceId)).size).toBe(2)
    hook.emit('app:unmount', apps[0])
    expect(messages(sent, 'unmounted')).toHaveLength(1)
  })

  it('keeps supported root mappings when another Vue app is unsupported', () => {
    vi.useFakeTimers()
    const { sent, hook, Element } = fixture()
    const firstApp = {}
    const unsupportedApp = {}
    const secondApp = {}
    const instance = (uid: number) => ({
      uid, type: { __file: '/scratch/src/Card.vue' }, subTree: { el: new Element() },
    })

    hook.emit('app:init', firstApp, '3.4.0')
    hook.emit('component:added', firstApp, 1, undefined, instance(1))
    const unsupportedInstances = Array.from({ length: ADAPTER_INSTANCE_LIMIT + 1 }, (_, uid) => instance(uid + 2))
    expect(unsupportedInstances.length).toBeGreaterThan(ADAPTER_INSTANCE_LIMIT)
    for (const entry of unsupportedInstances) {
      hook.emit('component:added', unsupportedApp, entry.uid, undefined, entry)
    }
    hook.emit('app:init', unsupportedApp, '3.3.0')
    hook.emit('app:init', secondApp, '3.4.0')
    hook.emit('component:added', secondApp, 1, undefined, instance(1))
    hook.emit('component:updated', firstApp, 1, undefined, instance(1))

    expect(sent.length).toBeGreaterThan(0)
    const handshakes = messages(sent, 'handshake')
    const mounts = messages(sent, 'mounted')
    const reused = messages(sent, 'reused')
    expect(handshakes.length).toBeGreaterThan(0)
    expect(mounts.length).toBeGreaterThan(0)
    expect(reused.length).toBeGreaterThan(0)
    expect(handshakes).toHaveLength(1)
    expect(handshakes[0]).toMatchObject({ value: { buildMode: 'developmentClient' } })
    expect(mounts.map(message => message.value.instanceId)).toEqual(['vue-1:1', 'vue-2:1'])
    expect(reused.map(message => message.value.instanceId)).toEqual(['vue-1:1'])
    expect(messages(sent, 'error')).toHaveLength(0)
  })

  it('reports unsupported when a client app has no SFC source metadata', () => {
    vi.useFakeTimers()
    const { sent, hook, Element } = fixture()
    const app = {}
    hook.emit('app:init', app, '3.4.0')
    hook.emit('component:added', app, 4, undefined, { uid: 4, type: {}, subTree: { el: new Element() } })
    vi.advanceTimersByTime(500)
    expect(sent.length).toBeGreaterThan(0)
    const handshakes = messages(sent, 'handshake')
    expect(handshakes.length).toBeGreaterThan(0)
    expect(handshakes.at(-1)).toMatchObject({ value: { buildMode: 'productionNoMetadata', capabilities: [] } })
    expect(messages(sent, 'mounted')).toHaveLength(0)
  })

  it('keeps a production Vue build unsupported even when it exposes a filename', () => {
    vi.useFakeTimers()
    const { page, sent, hook, Element } = fixture()
    Reflect.deleteProperty(page, '__VUE_HMR_RUNTIME__')
    const app = {}
    hook.emit('app:init', app, '3.4.0')
    hook.emit('component:added', app, 4, undefined, {
      uid: 4, type: { __file: '/scratch/src/Card.vue' }, subTree: { el: new Element() },
    })
    expect(sent.length).toBeGreaterThan(0)
    const handshakes = messages(sent, 'handshake')
    expect(handshakes.length).toBeGreaterThan(0)
    expect(handshakes.at(-1)).toMatchObject({ value: { buildMode: 'productionNoMetadata' } })
    expect(messages(sent, 'mounted')).toHaveLength(0)
  })

  it.each([
    { build: 'production', version: '3.4.0', hmr: false },
    { build: 'old Vue', version: '3.3.0', hmr: true },
    { build: 'missing version', version: null, hmr: true },
  ])('ignores source events from an unsupported $build app beyond the instance limit', ({ version, hmr }) => {
    vi.useFakeTimers()
    const { page, sent, hook, Element } = fixture()
    if (!hmr) Reflect.deleteProperty(page, '__VUE_HMR_RUNTIME__')
    const unsupportedApp = {}
    hook.emit('component:added', unsupportedApp, 0, undefined, {
      uid: 0, type: { __file: '/scratch/src/Card.vue' }, subTree: { el: new Element() },
    })
    hook.emit('app:init', unsupportedApp, version)
    const instances = Array.from({ length: ADAPTER_INSTANCE_LIMIT + 1 }, (_, index) => ({
      uid: index + 1, type: { __file: '/scratch/src/Card.vue' }, subTree: { el: new Element() },
    }))
    expect(instances.length).toBeGreaterThan(ADAPTER_INSTANCE_LIMIT)
    for (const instance of instances) hook.emit('component:added', unsupportedApp, instance.uid, undefined, instance)
    vi.advanceTimersByTime(500)
    expect(messages(sent, 'handshake').length).toBeGreaterThan(0)
    expect(messages(sent, 'handshake').at(-1)).toMatchObject({ value: { buildMode: 'productionNoMetadata' } })
    expect(messages(sent, 'mounted')).toHaveLength(0)
    expect(messages(sent, 'error')).toHaveLength(0)
    page.__VUE_HMR_RUNTIME__ = {}
    const supportedApp = {}
    hook.emit('app:init', supportedApp, '3.4.0')
    hook.emit('component:added', supportedApp, 1, undefined, {
      uid: 1, type: { __file: '/scratch/src/Card.vue' }, subTree: { el: new Element() },
    })
    expect(messages(sent, 'mounted')).toHaveLength(1)
    expect(messages(sent, 'error')).toHaveLength(0)
  })

  it.each([
    { build: 'production', version: '3.4.0', hmr: false },
    { build: 'old Vue', version: '3.3.0', hmr: true },
    { build: 'missing version', version: null, hmr: true },
  ])('reports unsupported when $build app overflows before initialization', ({ version, hmr }) => {
    vi.useFakeTimers()
    const { page, sent, hook, Element } = fixture()
    if (!hmr) Reflect.deleteProperty(page, '__VUE_HMR_RUNTIME__')
    const unsupportedApp = {}
    const instances = Array.from({ length: ADAPTER_INSTANCE_LIMIT + 1 }, (_, uid) => ({
      uid, type: { __file: '/scratch/src/Card.vue' }, subTree: { el: new Element() },
    }))
    expect(instances.length).toBeGreaterThan(ADAPTER_INSTANCE_LIMIT)
    for (const instance of instances) hook.emit('component:added', unsupportedApp, instance.uid, undefined, instance)
    hook.emit('app:init', unsupportedApp, version)

    expect(sent.length).toBeGreaterThan(0)
    expect(messages(sent, 'handshake')).toHaveLength(1)
    expect(messages(sent, 'handshake')[0]).toMatchObject({ value: { buildMode: 'productionNoMetadata', capabilities: [] } })
    expect(messages(sent, 'error')).toHaveLength(0)
    expect(messages(sent, 'mounted')).toHaveLength(0)

    page.__VUE_HMR_RUNTIME__ = {}
    const supportedApp = {}
    hook.emit('app:init', supportedApp, '3.4.0')
    hook.emit('component:added', supportedApp, 1, undefined, {
      uid: 1, type: { __file: '/scratch/src/Card.vue' }, subTree: { el: new Element() },
    })
    expect(messages(sent, 'handshake')).toHaveLength(2)
    expect(messages(sent, 'handshake')[1]).toMatchObject({ value: { buildMode: 'developmentClient' } })
    expect(messages(sent, 'mounted')).toHaveLength(1)
    expect(messages(sent, 'error')).toHaveLength(0)
  })

  it('reports a buffered capacity error only after a supported app initializes', () => {
    vi.useFakeTimers()
    const { sent, hook, Element } = fixture()
    const app = {}
    const instances = Array.from({ length: ADAPTER_INSTANCE_LIMIT + 1 }, (_, uid) => ({
      uid, type: { __file: '/scratch/src/Card.vue' }, subTree: { el: new Element() },
    }))
    expect(instances.length).toBeGreaterThan(ADAPTER_INSTANCE_LIMIT)
    for (const instance of instances) hook.emit('component:added', app, instance.uid, undefined, instance)
    expect(sent).toHaveLength(0)
    hook.emit('app:init', app, '3.4.0')
    expect(sent.length).toBeGreaterThan(0)
    expect(messages(sent, 'error')).toHaveLength(1)
    expect(messages(sent, 'mounted')).toHaveLength(0)
  })

  it('scopes Nuxt hydration mapping to client instances and recovers when metadata arrives later', () => {
    vi.useFakeTimers()
    const { sent, hook, Element } = fixture('', true)
    const app = {}
    hook.emit('app:init', app, '3.4.0')
    vi.advanceTimersByTime(500)
    expect(sent.length).toBeGreaterThan(0)
    const unsupported = messages(sent, 'handshake')
    expect(unsupported.length).toBeGreaterThan(0)
    expect(unsupported.at(-1)).toMatchObject({ value: { buildMode: 'productionNoMetadata' } })
    hook.emit('component:added', app, 8, undefined, {
      uid: 8, type: { __file: '/scratch/pages/index.vue' }, subTree: { el: new Element() },
    })
    const handshakes = messages(sent, 'handshake')
    expect(handshakes.length).toBeGreaterThan(0)
    expect(handshakes.at(-1)).toMatchObject({ value: { buildMode: 'developmentSsrHydrated' } })
    const mounted = messages(sent, 'mounted')
    expect(mounted.length).toBeGreaterThan(0)
    expect(mounted[0]?.value.source.path).toBe('pages/index.vue')
  })

  it('rejects traversing and foreign absolute source metadata', () => {
    vi.useFakeTimers()
    const { sent, hook, Element } = fixture()
    const app = {}
    hook.emit('app:init', app, '3.4.0')
    for (const file of ['/scratch/../etc/passwd.vue', '/outside/src/Card.vue', 'src/../../secret.vue']) {
      hook.emit('component:added', app, 5, undefined, { uid: 5, type: { __file: file }, subTree: { el: new Element() } })
    }
    vi.advanceTimersByTime(500)
    expect(sent.length).toBeGreaterThan(0)
    expect(messages(sent, 'handshake').at(-1)).toMatchObject({ value: { buildMode: 'productionNoMetadata', capabilities: [] } })
    expect(messages(sent, 'mounted')).toHaveLength(0)
  })

  it('does not install on a foreign origin', () => {
    const sent: unknown[] = []
    const page = { location: { origin: 'http://foreign.invalid' }, gitvanePreviewAdapter: { send: (message: unknown) => sent.push(message) } }
    install(page, { origin: ORIGIN, sourcePrefix: '' })
    expect(Object.keys(page).length).toBeGreaterThan(0)
    expect(Reflect.has(page, '__VUE_DEVTOOLS_GLOBAL_HOOK__')).toBe(false)
    expect(sent).toHaveLength(0)
  })

  it('does not map sources when the guest project root is unavailable', () => {
    const sent: unknown[] = []
    const page = { location: { origin: ORIGIN }, gitvanePreviewAdapter: { send: (message: unknown) => sent.push(message) } }
    install(page, { origin: ORIGIN, sourcePrefix: null })
    expect(Object.keys(page).length).toBeGreaterThan(0)
    expect(sent).toHaveLength(0)
    expect(Reflect.has(page, '__VUE_DEVTOOLS_GLOBAL_HOOK__')).toBe(false)
  })
})
