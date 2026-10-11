import { readFileSync, readdirSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it, vi } from 'vitest'
import { PREVIEW_ADAPTER_PROTOCOL_VERSION } from '@/constants/preview'

const bridgeSource = readFileSync(resolve('src-tauri/src/preview_adapter_bridge.js'), 'utf8')
const reactSource = readFileSync(resolve('crates/workspace-runtime/src/preview_react_adapter.js'), 'utf8')
const install = new Function('window', 'config', `${bridgeSource}\n${reactSource}\ninstallPreviewAdapterBridge(window, config);installReactPreviewAdapter(window, config)`)
const FIXTURE_ROOT = resolve('src/components/organisms/__tests__/fixtures/preview')
const VITE_COUNTER = resolve(FIXTURE_ROOT, 'react-vite/src/Counter.jsx')
const NEXT_COUNTER = resolve(FIXTURE_ROOT, 'react-next/src/Counter.jsx')
const MAX_REACT_FIBERS = 10_000
const MAX_REACT_SOURCE_PATHS = 256
const REPEATED_COMMITS = 3

type FiberNode = { tag: number; child: FiberNode | null; sibling: null }

function fiberTree(children: number): { current: FiberNode } {
  let child: FiberNode | null = null
  for (let index = 0; index < children; index++) child = { tag: 7, child, sibling: null }
  return { current: { tag: 7, child, sibling: null } }
}

function fixture(paths: string[], version: string, next = false, bundleType = 1, projectRoot = '.', deferEpoch = false) {
  const listeners = new Map<string, (event: { detail: unknown }) => void>()
  const navigations: string[] = []
  const appended: unknown[] = []
  const page = {
    location: { origin: 'http://127.0.0.1:45678', assign: (url: string) => { navigations.push(url) } },
    document: { querySelector: () => next ? {} : null,
      createElement: () => ({ style: {}, remove: vi.fn() }),
      body: { append: (element: unknown) => { appended.push(element) } } },
    addEventListener: (name: string, listener: (event: { detail: unknown }) => void) => { listeners.set(name, listener) },
  }
  install(page, {
    sessionId: 'session', revision: 'a'.repeat(40), origin: page.location.origin,
    protocolVersion: PREVIEW_ADAPTER_PROTOCOL_VERSION, hostCapabilities: ['sourceMapping', 'focus', 'multipleRoots'],
    epochEvent: 'epoch', ackEvent: 'ack', focusEvent: 'focus', sourcePathsEvent: 'sources',
    sourcePathLimit: MAX_REACT_SOURCE_PATHS, global: 'gitvanePreviewAdapter',
    scheme: 'gitvane-preview-adapter', host: 'message', query: 'payload',
    messageLimit: 8192, pendingLimit: 256, sourcePaths: paths, projectRoot,
  })
  if (!deferEpoch) listeners.get('epoch')?.({ detail: 1 })
  const hook = Reflect.get(page, '__REACT_DEVTOOLS_GLOBAL_HOOK__') as {
    inject: (renderer: unknown) => number
    onCommitFiberRoot: (id: number, root: unknown) => void
  }
  const rendererId = hook.inject({ version, bundleType })
  const messages = () => {
    for (let index = 0; index < navigations.length; index++) listeners.get('ack')?.({ detail: 1 })
    expect(navigations.length).toBeGreaterThan(0)
    return navigations.map(url => JSON.parse(new URL(url).searchParams.get('payload') ?? '') as {
      revision: string; message: { kind: string; value?: { instanceId?: string; source?: { path: string };
        capabilities?: string[]; buildMode?: string } }
    })
  }
  return { hook, rendererId, listeners, messages, appended }
}

function hostFiber(fileName: string, previous?: object) {
  const element = { nodeType: 1, isConnected: true, scrollIntoView: vi.fn(),
    getBoundingClientRect: () => ({ left: 10, top: 20, width: 30, height: 40 }) }
  return { tag: 5, stateNode: element, _debugSource: { fileName, lineNumber: 5, columnNumber: 10 },
    alternate: previous ?? null, sibling: null as object | null, child: null }
}

describe('React preview adapter', () => {
  it('keeps one project per scenario with React 18 and React 19 manifests', () => {
    const projects = readdirSync(FIXTURE_ROOT, { withFileTypes: true })
      .filter(entry => entry.isDirectory()).map(entry => entry.name).sort()
    expect(projects).toEqual(['react-next', 'react-vite'])
    const versions = [
      { project: 'react-next', manifest: 'package.react18.json', react: '18.3.1', tool: '14.2.33' },
      { project: 'react-next', manifest: 'package.json', react: '19.1.1', tool: '15.5.4' },
      { project: 'react-vite', manifest: 'package.json', react: '18.3.1', tool: '5.4.8' },
      { project: 'react-vite', manifest: 'package.react19.json', react: '19.1.1', tool: '7.1.7' },
    ]
    for (const version of versions) {
      const contents = readFileSync(resolve(FIXTURE_ROOT, version.project, version.manifest), 'utf8')
      const packageManifest = JSON.parse(contents) as {
        dependencies: Record<string, string>; devDependencies?: Record<string, string>
      }
      expect(packageManifest.dependencies.react).toBe(version.react)
      expect(packageManifest.dependencies['react-dom']).toBe(version.react)
      expect(packageManifest.dependencies.next ?? packageManifest.devDependencies?.vite).toBe(version.tool)
    }
  })

  it('replays an unchanged manifest after an unavailable update', () => {
    const paths = ['src/Counter.jsx']
    const app = fixture(paths, '19.1.1')
    app.hook.onCommitFiberRoot(app.rendererId, { current: { child: hostFiber('/scratch/src/Counter.jsx') } })
    const before = app.messages()
    expect(before.length).toBeGreaterThan(0)
    const initialHandshakes = before.filter(item => item.message.kind === 'handshake').length
    const initialMounts = before.filter(item => item.message.kind === 'mounted').length
    expect(initialHandshakes).toBeGreaterThan(0)
    expect(initialMounts).toBeGreaterThan(0)
    app.listeners.get('sources')?.({ detail: paths })
    const after = app.messages()
    expect(after.length).toBeGreaterThan(before.length)
    expect(after.filter(item => item.message.kind === 'handshake')).toHaveLength(initialHandshakes + 1)
    expect(after.filter(item => item.message.kind === 'mounted')).toHaveLength(initialMounts + 1)
    expect(after.filter(item => item.message.kind === 'error')).toHaveLength(0)
  })

  it('maps a newly paginated changed source without remounting the preview', () => {
    const app = fixture(['src/First.jsx'], '19.1.1')
    const later = hostFiber('/scratch/src/Later.jsx')
    const root = { current: { child: later } }
    app.hook.onCommitFiberRoot(app.rendererId, root)
    const initial = app.messages()
    expect(initial.length).toBeGreaterThan(0)
    expect(initial.filter(item => item.message.kind === 'mounted')).toHaveLength(0)
    app.listeners.get('sources')?.({ detail: ['src/First.jsx', 'src/Later.jsx'] })
    const messages = app.messages()
    expect(messages.length).toBeGreaterThan(0)
    const mounted = messages.filter(item => item.message.kind === 'mounted')
    expect(mounted.length).toBeGreaterThan(0)
    expect(mounted[0]?.message.value?.source?.path).toBe('src/Later.jsx')
    expect(messages.filter(item => item.message.kind === 'error')).toHaveLength(0)
  })

  it('drops queued mappings when the manifest changes before bridge activation', () => {
    const app = fixture(['src/First.jsx'], '19.1.1', false, 1, '.', true)
    app.hook.onCommitFiberRoot(app.rendererId, { current: { child: hostFiber('/scratch/src/First.jsx') } })
    app.listeners.get('sources')?.({ detail: ['src/Later.jsx'] })
    app.listeners.get('epoch')?.({ detail: 1 })
    const messages = app.messages()
    expect(messages.length).toBeGreaterThan(0)
    expect(messages.filter(item => item.message.kind === 'mounted')).toHaveLength(0)
    const handshakes = messages.filter(item => item.message.kind === 'handshake')
    expect(handshakes.length).toBeGreaterThan(0)
    expect(handshakes).toHaveLength(1)
    expect(handshakes[0]?.message.value?.capabilities).toEqual([])
  })

  it('stops scanning and reports one error after a tree exceeds the fiber limit', () => {
    const app = fixture(['src/Counter.jsx'], '19.1.1')
    const withinLimit = fiberTree(MAX_REACT_FIBERS - 1)
    app.hook.onCommitFiberRoot(app.rendererId, withinLimit)
    const withinMessages = app.messages()
    expect(withinMessages.length).toBeGreaterThan(0)
    expect(withinMessages.filter(item => item.message.kind === 'error')).toHaveLength(0)
    const oversized = fiberTree(MAX_REACT_FIBERS)
    let visits = 0
    const firstChild = oversized.current.child
    Object.defineProperty(oversized.current, 'child', { get: () => { visits++; return firstChild } })
    app.hook.onCommitFiberRoot(app.rendererId, oversized)
    const firstScanVisits = visits
    expect(firstScanVisits).toBeGreaterThan(0)
    for (let commit = 0; commit < REPEATED_COMMITS; commit++) app.hook.onCommitFiberRoot(app.rendererId, oversized)
    expect(visits).toBe(firstScanVisits)
    const messages = app.messages()
    expect(messages.length).toBeGreaterThan(0)
    expect(messages.filter(item => item.message.kind === 'error')).toHaveLength(1)
    expect(messages.filter(item => item.message.kind === 'mounted')).toHaveLength(0)
  })

  it('maps changed Vite JSX to multiple mounted regions and keeps instance identity on rerender', () => {
    expect(readFileSync(VITE_COUNTER, 'utf8')).toContain('useState')
    const app = fixture(['src/Counter.jsx'], '18.3.1')
    const first = hostFiber('/scratch/src/Counter.jsx')
    const second = hostFiber('/scratch/src/Counter.jsx')
    first.sibling = second
    const root = { current: { child: first } }
    app.hook.onCommitFiberRoot(app.rendererId, root)
    const firstMessages = app.messages()
    const mounted = firstMessages.filter(item => item.message.kind === 'mounted')
    expect(mounted.length).toBeGreaterThan(0)
    expect(mounted).toHaveLength(2)
    expect(new Set(mounted.map(item => item.message.value?.instanceId)).size).toBe(2)
    expect(mounted.map(item => item.message.value?.source?.path)).toEqual(['src/Counter.jsx', 'src/Counter.jsx'])
    expect(firstMessages.every(item => item.revision === 'a'.repeat(40))).toBe(true)
    const rerendered = hostFiber('/scratch/src/Counter.jsx', first)
    root.current.child = rerendered
    app.hook.onCommitFiberRoot(app.rendererId, root)
    const all = app.messages()
    const unmounted = all.filter(item => item.message.kind === 'unmounted')
    expect(unmounted.length).toBeGreaterThan(0)
    expect(unmounted[0]?.message.value?.instanceId).toBe(mounted[1]?.message.value?.instanceId)
    app.listeners.get('focus')?.({ detail: { kind: 'focus', value: { instanceId: mounted[0]?.message.value?.instanceId } } })
    expect(rerendered.stateNode.scrollIntoView).toHaveBeenCalledOnce()
    expect(app.appended.length).toBeGreaterThan(0)
  })

  it('maps React 19 stack metadata through fragments and portals across roots', () => {
    expect(readFileSync(NEXT_COUNTER, 'utf8')).toContain("'use client'")
    const app = fixture(['src/Counter.jsx'], '19.1.1', true)
    const first = hostFiber('/scratch/src/Counter.jsx')
    const second = hostFiber('/scratch/src/Counter.jsx')
    for (const fiber of [first, second]) {
      Reflect.deleteProperty(fiber, '_debugSource')
      Reflect.set(fiber, '_debugStack', { stack: 'Error\n at jsxDEV (react/jsx-dev-runtime.js:1:1)\n at Counter (webpack-internal:///(app-pages-browser)/./src/Counter.jsx:5:10)' })
    }
    const root = { current: { child: { tag: 7, child: first, sibling: null } } }
    const portal = { current: { child: { tag: 4, child: second, sibling: null } } }
    app.hook.onCommitFiberRoot(app.rendererId, root)
    app.hook.onCommitFiberRoot(app.rendererId, portal)
    const messages = app.messages()
    const mounted = messages.filter(item => item.message.kind === 'mounted')
    expect(mounted.length).toBeGreaterThan(0)
    expect(mounted).toHaveLength(2)
    expect(mounted.map(item => item.message.value?.source?.path)).toEqual(['src/Counter.jsx', 'src/Counter.jsx'])
    expect(messages.find(item => item.message.kind === 'handshake')?.message.value?.buildMode).toBe('developmentSsrHydrated')
  })

  it('maps a Vite React 19 development stack to its changed source file', () => {
    expect(readFileSync(VITE_COUNTER, 'utf8')).toContain('useState')
    const app = fixture(['src/Counter.jsx'], '19.1.1')
    const fiber = hostFiber('/scratch/src/Counter.jsx')
    Reflect.deleteProperty(fiber, '_debugSource')
    Reflect.set(fiber, '_debugStack', { stack: 'Error\n at jsxDEV (react/jsx-dev-runtime.js:1:1)\n at Counter (http://127.0.0.1:45678/src/Counter.jsx:5:10)' })
    app.hook.onCommitFiberRoot(app.rendererId, { current: { child: fiber } })
    const messages = app.messages()
    const mounted = messages.filter(item => item.message.kind === 'mounted')
    expect(mounted.length).toBeGreaterThan(0)
    expect(mounted[0]?.message.value?.source?.path).toBe('src/Counter.jsx')
    expect(messages.find(item => item.message.kind === 'handshake')?.message.value?.buildMode).toBe('developmentClient')
  })

  it('maps a Next 14 React 18 client component after hydration', () => {
    expect(readFileSync(NEXT_COUNTER, 'utf8')).toContain("'use client'")
    const app = fixture(['src/Counter.jsx'], '18.3.1', true)
    const fiber = hostFiber('/scratch/src/Counter.jsx')
    app.hook.onCommitFiberRoot(app.rendererId, { current: { child: fiber } })
    const messages = app.messages()
    const mounted = messages.filter(item => item.message.kind === 'mounted')
    expect(mounted.length).toBeGreaterThan(0)
    expect(mounted[0]?.message.value?.source?.path).toBe('src/Counter.jsx')
    expect(messages.find(item => item.message.kind === 'handshake')?.message.value?.buildMode).toBe('developmentSsrHydrated')
  })

  it('reports missing metadata and production builds as unsupported while leaving the app intact', () => {
    const app = fixture(['src/Counter.jsx'], '19.1.1')
    const fiber = hostFiber('/scratch/src/Counter.jsx')
    Reflect.deleteProperty(fiber, '_debugSource')
    app.hook.onCommitFiberRoot(app.rendererId, { current: { child: fiber } })
    const messages = app.messages()
    expect(messages.length).toBeGreaterThan(0)
    expect(messages[0]?.message.kind).toBe('handshake')
    expect(messages[0]?.message.value?.capabilities).toEqual([])
    expect(messages.filter(item => item.message.kind === 'mounted')).toHaveLength(0)
    expect(fiber.stateNode.isConnected).toBe(true)
    const production = fixture(['src/Counter.jsx'], '19.1.1', false, 0)
    production.hook.onCommitFiberRoot(production.rendererId, { current: { child: hostFiber('/scratch/src/Counter.jsx') } })
    const productionMessages = production.messages()
    expect(productionMessages.length).toBeGreaterThan(0)
    expect(productionMessages[0]?.message.value?.buildMode).toBe('productionNoMetadata')
    expect(productionMessages.filter(item => item.message.kind === 'mounted')).toHaveLength(0)
    const older = fixture(['src/Counter.jsx'], '17.0.2')
    older.hook.onCommitFiberRoot(older.rendererId, { current: { child: hostFiber('/scratch/src/Counter.jsx') } })
    const olderMessages = older.messages()
    expect(olderMessages.length).toBeGreaterThan(0)
    expect(olderMessages[0]?.message.value?.buildMode).toBe('developmentClient')
    expect(olderMessages[0]?.message.value?.capabilities).toEqual([])
  })

  it('rejects traversal metadata before a source can be mapped', () => {
    const app = fixture(['src/Counter.jsx'], '18.3.1')
    app.hook.onCommitFiberRoot(app.rendererId, { current: { child: hostFiber('/scratch/../src/Counter.jsx') } })
    const messages = app.messages()
    expect(messages.length).toBeGreaterThan(0)
    expect(messages[0]?.message.value?.capabilities).toEqual([])
    expect(messages.filter(item => item.message.kind === 'mounted')).toHaveLength(0)
  })

  it('rejects matching filenames outside the guest launch source', () => {
    const foreignPaths = [
      '/other-project/src/Counter.jsx',
      '/scratch/other-project/src/Counter.jsx',
      'http://127.0.0.1:45678/other-project/src/Counter.jsx',
      'http://127.0.0.1:45679/src/Counter.jsx',
      'webpack-internal:///(app-pages-browser)/./other-project/src/Counter.jsx',
    ]
    let rejected = 0
    for (const path of foreignPaths) {
      const app = fixture(['src/Counter.jsx'], '18.3.1')
      app.hook.onCommitFiberRoot(app.rendererId, { current: { child: hostFiber(path) } })
      const messages = app.messages()
      if (messages.filter(item => item.message.kind === 'mounted').length === 0) rejected++
      expect(messages.find(item => item.message.kind === 'handshake')?.message.value?.capabilities).toEqual([])
    }
    expect(rejected).toBe(foreignPaths.length)
    expect(rejected).toBeGreaterThan(0)
  })

  it('rejects foreign React stack frames with a matching filename', () => {
    const app = fixture(['src/Counter.jsx'], '19.1.1', true)
    const fiber = hostFiber('/scratch/src/Counter.jsx')
    Reflect.deleteProperty(fiber, '_debugSource')
    Reflect.set(fiber, '_debugStack', { stack: 'Error\n at Counter (webpack-internal:///(app-pages-browser)/./other-project/src/Counter.jsx:5:10)' })
    app.hook.onCommitFiberRoot(app.rendererId, { current: { child: fiber } })
    const messages = app.messages()
    expect(messages.length).toBeGreaterThan(0)
    expect(messages.find(item => item.message.kind === 'handshake')?.message.value?.capabilities).toEqual([])
    expect(messages.filter(item => item.message.kind === 'mounted')).toHaveLength(0)
  })

  it('matches nested project sources relative to the guest launch root', () => {
    const app = fixture(['app/src/Counter.jsx'], '18.3.1', false, 1, 'app')
    app.hook.onCommitFiberRoot(app.rendererId, {
      current: { child: hostFiber('/scratch/src/Counter.jsx') },
    })
    const mounted = app.messages().filter(item => item.message.kind === 'mounted')
    expect(mounted.length).toBeGreaterThan(0)
    expect(mounted[0]?.message.value?.source?.path).toBe('app/src/Counter.jsx')
  })

  it('does not install a React hook in a foreign origin', () => {
    const page = {
      location: { origin: 'http://foreign.test', assign: vi.fn() },
      document: { querySelector: () => null },
      addEventListener: vi.fn(),
    }
    install(page, {
      origin: 'http://127.0.0.1:45678', global: 'gitvanePreviewAdapter',
      sourcePaths: ['src/Counter.jsx'], projectRoot: '.',
    })
    expect(Reflect.has(page, '__REACT_DEVTOOLS_GLOBAL_HOOK__')).toBe(false)
    expect(Reflect.has(page, 'gitvanePreviewAdapter')).toBe(false)
    expect(page.location.assign).not.toHaveBeenCalled()
  })
})
