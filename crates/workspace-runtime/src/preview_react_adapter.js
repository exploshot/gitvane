function installReactPreviewAdapter(window, config) {
  if (window.location.origin !== config.origin) return
  const bridge = window[config.global]
  if (!bridge || window.__REACT_DEVTOOLS_GLOBAL_HOOK__) return
  const MAX_FIBERS = 10_000
  const MAX_INSTANCES = 256
  const REACT_MAJOR = /^(18|19)\./
  const SOURCE_FRAME = /(?:\(|\s)(.+):(\d+):(\d+)\)?$/
  const HOST_COMPONENT_TAG = 5
  const ELEMENT_NODE = 1
  const OVERLAY_COLOR = '#5b8cff'
  const OVERLAY_WIDTH = '2px'
  const OVERLAY_ORDER = '2147483647'
  const GUEST_SOURCE_PREFIX = '/scratch/'
  const NEXT_APP_SOURCE_PREFIX = 'webpack-internal:///(app-pages-browser)/./'
  const roots = new Set()
  const renderers = new Map()
  const fiberIds = new WeakMap()
  const rootIds = new WeakMap()
  let nextId = 1
  let nextRootId = 1
  let reported = null
  let mappingAvailable = false
  let failed = false
  let lastRenderer = null
  let active = new Map()
  let overlay = null
  let focusedId = null

  const handshake = (renderer, mapped) => {
    const version = typeof renderer.version === 'string' && /^[0-9A-Za-z._-]{1,64}$/.test(renderer.version)
      ? renderer.version : '0.0'
    const development = renderer.bundleType === 1
    const supported = REACT_MAJOR.test(version) && development
    const mode = development ? (window.__NEXT_DATA__ || window.document.querySelector('script[src^="/_next/"]')
      ? 'developmentSsrHydrated' : 'developmentClient') : 'productionNoMetadata'
    const available = supported && mapped && config.sourcePaths.length > 0
    const state = `${mode}:${available}:${version}`
    if (reported === state) return false
    reported = state
    mappingAvailable = available
    bridge.send({ kind: 'handshake', value: {
      protocolVersion: config.protocolVersion,
      adapterName: 'react',
      adapterVersion: version,
      buildMode: mode,
      capabilities: available ? ['sourceMapping', 'focus', 'multipleRoots'] : [],
    } })
    active = new Map()
    return true
  }

  const sourcePath = (fileName) => {
    if (typeof fileName !== 'string') return null
    const clean = fileName.replaceAll('\\', '/').split('?')[0]
    if (clean.split('/').some(segment => segment === '..' || /%2e|%2f|%5c/i.test(segment))) return null
    const project = config.projectRoot === '.' ? '' : `${config.projectRoot}/`
    const prefixes = [GUEST_SOURCE_PREFIX, `${config.origin}/`, NEXT_APP_SOURCE_PREFIX]
    const relative = prefixes.find(prefix => clean.startsWith(prefix))
    if (!relative) return null
    const source = clean.slice(relative.length)
    const matches = config.sourcePaths.filter(path => {
      if (project && !path.startsWith(project)) return false
      const insideProject = project ? path.slice(project.length) : path
      return source === insideProject
    })
    return matches.length === 1 ? matches[0] : null
  }

  const sourceFor = (fiber) => {
    const source = fiber._debugSource
    if (source && typeof source.fileName === 'string') {
      const path = sourcePath(source.fileName)
      if (path && Number.isSafeInteger(source.lineNumber) && source.lineNumber > 0) {
        return { path, line: source.lineNumber,
          column: Number.isSafeInteger(source.columnNumber) && source.columnNumber > 0 ? source.columnNumber : 1,
          evidence: 'runtimeComponent' }
      }
    }
    const stack = fiber._debugStack?.stack
    if (typeof stack !== 'string') return null
    for (const frame of stack.split('\n')) {
      const match = frame.match(SOURCE_FRAME)
      if (!match) continue
      const path = sourcePath(match[1])
      const line = Number(match[2])
      const column = Number(match[3])
      if (path && Number.isSafeInteger(line) && line > 0 && Number.isSafeInteger(column) && column > 0) {
        return { path, line, column, evidence: 'runtimeComponent' }
      }
    }
    return null
  }

  const instanceId = (fiber) => {
    const previous = fiberIds.get(fiber) || (fiber.alternate && fiberIds.get(fiber.alternate))
    const id = previous || `react:${nextId++}`
    fiberIds.set(fiber, id)
    if (fiber.alternate) fiberIds.set(fiber.alternate, id)
    return id
  }

  const rootId = (root) => {
    let id = rootIds.get(root)
    if (!id) {
      id = `root:${nextRootId++}`
      rootIds.set(root, id)
    }
    return id
  }

  const scan = () => {
    const found = new Map()
    let visited = 0
    for (const root of roots) {
      const queue = [{ fiber: root.current, rootId: rootId(root) }]
      while (queue.length > 0) {
        const entry = queue.pop()
        const fiber = entry.fiber
        if (!fiber) continue
        visited += 1
        if (visited > MAX_FIBERS) throw new Error('react fiber limit')
        if (fiber.sibling) queue.push({ fiber: fiber.sibling, rootId: entry.rootId })
        if (fiber.child) queue.push({ fiber: fiber.child, rootId: entry.rootId })
        if (fiber.tag !== HOST_COMPONENT_TAG || fiber.stateNode?.nodeType !== ELEMENT_NODE) continue
        const source = sourceFor(fiber)
        if (!source) continue
        const id = instanceId(fiber)
        found.set(id, { element: fiber.stateNode,
          wire: { instanceId: id, source, rootId: entry.rootId } })
        if (found.size > MAX_INSTANCES) throw new Error('react instance limit')
      }
    }
    return found
  }

  const synchronize = (renderer) => {
    const next = scan()
    const reset = handshake(renderer, next.size > 0)
    if (mappingAvailable) {
      if (!reset) {
        for (const id of active.keys()) {
          if (!next.has(id)) bridge.send({ kind: 'unmounted', value: { instanceId: id } })
        }
      }
      for (const [id, entry] of next) {
        const previous = active.get(id)
        if (!previous || reset) bridge.send({ kind: 'mounted', value: entry.wire })
        else if (JSON.stringify(previous.wire) !== JSON.stringify(entry.wire)) {
          bridge.send({ kind: 'reused', value: entry.wire })
        }
      }
    }
    active = next
    if (focusedId && !next.has(focusedId)) {
      overlay?.remove()
      overlay = null
      focusedId = null
    }
  }

  const reportError = () => {
    if (failed) return
    failed = true
    bridge.send({ kind: 'error' })
    mappingAvailable = false
    active = new Map()
    overlay?.remove()
    overlay = null
    focusedId = null
  }

  window.addEventListener(config.sourcePathsEvent, (event) => {
    const paths = event.detail
    if (!Array.isArray(paths) || paths.length > config.sourcePathLimit
      || !paths.every(path => typeof path === 'string')) return
    if (paths.length === config.sourcePaths.length
      && paths.every((path, index) => path === config.sourcePaths[index])) return
    bridge.clearPending()
    config.sourcePaths = [...paths]
    reported = null
    if (failed) {
      bridge.send({ kind: 'error' })
    } else if (lastRenderer) {
      try { synchronize(lastRenderer) } catch { reportError() }
    }
  })

  window.addEventListener(config.focusEvent, (event) => {
    const id = event.detail?.value?.instanceId
    const element = active.get(id)?.element
    if (!element?.isConnected) return
    focusedId = id
    element.scrollIntoView({ block: 'center', inline: 'nearest' })
    if (overlay) overlay.remove()
    const rect = element.getBoundingClientRect()
    overlay = window.document.createElement('div')
    Object.assign(overlay.style, {
      position: 'fixed', pointerEvents: 'none', zIndex: OVERLAY_ORDER,
      left: `${rect.left}px`, top: `${rect.top}px`,
      width: `${rect.width}px`, height: `${rect.height}px`,
      outline: `${OVERLAY_WIDTH} solid ${OVERLAY_COLOR}`,
    })
    window.document.body.append(overlay)
  })

  const hook = {
    supportsFiber: true,
    renderers,
    inject(renderer) {
      const id = renderers.size + 1
      renderers.set(id, renderer)
      handshake(renderer, false)
      return id
    },
    onCommitFiberRoot(id, root) {
      const renderer = renderers.get(id)
      if (!renderer || failed) return
      lastRenderer = renderer
      if (root.current?.child) roots.add(root)
      else roots.delete(root)
      try { synchronize(renderer) } catch { reportError() }
    },
    onCommitFiberUnmount() {},
  }
  Object.defineProperty(window, '__REACT_DEVTOOLS_GLOBAL_HOOK__', { value: hook, configurable: false })
}
