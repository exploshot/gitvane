function installSveltePreviewAdapter(window, document) {
  const bridge = window.gitvanePreviewAdapter
  const protocolVersion = 1
  if (!bridge || bridge.protocolVersion !== protocolVersion) return
  const root = '/scratch/'
  const focusEvent = 'gitvane-preview-focus'
  const hydrationRetryMs = 250
  const hydrationRetryCount = 5
  const highlightDurationMs = 1500
  const highlightColor = '#4e9cff'
  const highlightWidthPx = 2
  const highlightZIndex = '2147483647'
  const coordinateOffset = 1
  const nodes = new Map()
  const ids = new WeakMap()
  const observedRoots = new WeakSet()
  let nextId = 0
  let supported = false
  let reportedUnsupported = false
  let scheduled = false
  let highlight = null
  let highlightTimer = null
  let hydrationTimer = null

  const source = (element) => {
    const location = element.__svelte_meta?.loc
    if (!location || typeof location !== 'object') return null
    const svelteFour = Object.hasOwn(location, 'char')
    if (typeof location.file !== 'string'
      || !Number.isSafeInteger(location.line) || location.line < (svelteFour ? 0 : coordinateOffset)
      || !Number.isSafeInteger(location.column) || location.column < 0) return null
    if (svelteFour && (!Number.isSafeInteger(location.char) || location.char < 0)) return null
    const path = location.file.startsWith(root) ? location.file.slice(root.length) : location.file
    if (!path || path.startsWith('/') || path.split('/').some((part) => part === '..' || part === '.')
      || !path.endsWith('.svelte')) return null
    return { path, line: location.line + (svelteFour ? coordinateOffset : 0),
      column: location.column + coordinateOffset, evidence: 'compilerSourceMap' }
  }

  const elements = () => {
    const found = [...document.querySelectorAll('*')]
    for (let index = 0; index < found.length; index++) {
      const shadow = found[index].shadowRoot
      if (shadow) {
        if (!observedRoots.has(shadow)) {
          observer.observe(shadow, { childList: true, subtree: true, attributes: false })
          observedRoots.add(shadow)
        }
        found.push(...shadow.querySelectorAll('*'))
      }
    }
    return found
  }

  const scan = () => {
    scheduled = false
    const current = new Map()
    for (const element of elements()) {
      const location = source(element)
      if (!location) continue
      let id = ids.get(element)
      if (!id) {
        id = `svelte:${++nextId}`
        ids.set(element, id)
      }
      current.set(id, { element, source: location })
    }
    if (!supported && current.size > 0) {
      supported = true
      bridge.send({ kind: 'handshake', value: {
        protocolVersion: bridge.protocolVersion, adapterName: 'svelte', adapterVersion: '1.0',
        buildMode: 'developmentClient', capabilities: ['sourceMapping', 'focus', 'multipleRoots'],
      } })
      nodes.clear()
    } else if (!supported && !reportedUnsupported) {
      reportedUnsupported = true
      bridge.send({ kind: 'handshake', value: {
        protocolVersion: bridge.protocolVersion, adapterName: 'svelte', adapterVersion: '1.0',
        buildMode: 'developmentClient', capabilities: [],
      } })
    }
    if (!supported) return
    for (const [id] of nodes) {
      if (!current.has(id)) bridge.send({ kind: 'unmounted', value: { instanceId: id } })
    }
    for (const [id, entry] of current) {
      const previous = nodes.get(id)
      const instance = { instanceId: id, source: entry.source, rootId: null }
      if (!previous) bridge.send({ kind: 'mounted', value: instance })
      else if (JSON.stringify(previous.source) !== JSON.stringify(entry.source)) {
        bridge.send({ kind: 'reused', value: instance })
      }
    }
    nodes.clear()
    for (const [id, entry] of current) nodes.set(id, entry)
  }

  const schedule = () => {
    if (scheduled) return
    scheduled = true
    window.queueMicrotask(scan)
  }

  window.addEventListener(focusEvent, (event) => {
    if (event.detail?.kind !== 'focus' || typeof event.detail.value?.instanceId !== 'string') return
    const entry = nodes.get(event.detail.value.instanceId)
    if (!entry || !entry.element.isConnected) return
    entry.element.scrollIntoView({ block: 'nearest' })
    if (highlight) highlight.remove()
    if (highlightTimer !== null) window.clearTimeout(highlightTimer)
    const bounds = entry.element.getBoundingClientRect()
    highlight = document.createElement('div')
    Object.assign(highlight.style, {
      position: 'fixed', pointerEvents: 'none', zIndex: highlightZIndex,
      top: `${bounds.top}px`, left: `${bounds.left}px`, width: `${bounds.width}px`,
      height: `${bounds.height}px`, outline: `${highlightWidthPx}px solid ${highlightColor}`,
    })
    document.body.append(highlight)
    highlightTimer = window.setTimeout(() => { highlight?.remove(); highlight = null }, highlightDurationMs)
  })

  const observer = new MutationObserver(schedule)
  observer.observe(document, { childList: true, subtree: true, attributes: false })
  window.addEventListener('pagehide', () => {
    observer.disconnect()
    if (highlightTimer !== null) window.clearTimeout(highlightTimer)
    if (hydrationTimer !== null) window.clearTimeout(hydrationTimer)
    highlight?.remove()
    nodes.clear()
  }, { once: true })
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', schedule, { once: true })
  else schedule()
  const retryHydration = (remaining) => {
    if (remaining === 0 || supported) return
    hydrationTimer = window.setTimeout(() => {
      if (!supported) {
        schedule()
        retryHydration(remaining - 1)
      }
    }, hydrationRetryMs)
  }
  retryHydration(hydrationRetryCount)
}

installSveltePreviewAdapter(window, document)
