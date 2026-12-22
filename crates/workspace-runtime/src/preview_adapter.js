function installPreviewAdapter(config) {
  const channel = window.webkit?.messageHandlers?.[config.channel]
  if (!channel) return
  const post = channel.postMessage.bind(channel)
  const MAX_NODES = 20_000
  const MAX_HIGHLIGHTED = 128
  const SCAN_DELAY_MS = 250
  const SETTLE_MS = 3000
  const HIGHLIGHT_MS = 1500
  const HIGHLIGHT_STYLE = {
    position: 'fixed', pointerEvents: 'none', zIndex: '2147483647', outline: '2px solid #5b8cff',
  }
  const REACT_CONTAINER = '__reactContainer$'
  const PAGE_ROOT = `${location.origin}/`
  const GUEST_ROOT = '/scratch/'
  const SOURCE_ROOTS = [`${PAGE_ROOT}@fs${GUEST_ROOT}`, PAGE_ROOT, GUEST_ROOT]
  const WEBPACK_ROOT = /^webpack-internal:\/\/\/(?:\([^)]*\)\/)?(?:\.\/)?/
  const TOOLING_PATH = /^(?:\/|@vite\/|@id\/|@react-refresh)|:\/\/|(?:^|\/)node_modules\//
  const MODULE_FRAME = /((?:https?|webpack-internal):\/\/.+?):\d+:\d+\)?$/
  const ids = new WeakMap()
  const traces = new WeakMap()
  let nextId = 1
  let paths = null
  let instances = new Map()
  let posted = null
  let timer = null
  let settled = false
  let failed = false

  const projectPath = (raw) => {
    if (typeof raw !== 'string') return null
    const file = raw.replace(WEBPACK_ROOT, '').split(/[?#]/)[0]
    const root = SOURCE_ROOTS.find((prefix) => file.startsWith(prefix)) ?? ''
    const path = file.slice(root.length)
    if (TOOLING_PATH.test(path)) return null
    return root.startsWith(PAGE_ROOT) ? decodeURI(path) : path
  }

  const tracePath = (trace) => {
    if (trace.fileName) return projectPath(trace.fileName)
    for (const frame of String(trace.stack).split('\n')) {
      const path = projectPath(frame.match(MODULE_FRAME)?.[1])
      if (path) return path
    }
    return null
  }

  const react = {
    name: 'react',
    source(fiber) {
      const trace = fiber._debugSource ?? fiber._debugStack
      if (!trace || typeof trace !== 'object') return undefined
      if (!traces.has(trace)) traces.set(trace, tracePath(trace))
      return traces.get(trace)
    },
    children(fiber) {
      const children = []
      for (let child = fiber.child; child; child = child.sibling) children.push(child)
      return children
    },
    element: (fiber) => fiber.stateNode,
    identities: (fiber) => [fiber, fiber.alternate],
  }

  const vue = {
    name: 'vue',
    source: (vnode) => vnode.component?.type?.__file && projectPath(vnode.component.type.__file),
    children: (vnode) => [
      vnode.component?.subTree,
      vnode.suspense?.activeBranch,
      ...(Array.isArray(vnode.children) ? vnode.children : []),
    ].filter((child) => child && typeof child === 'object'),
    element: (vnode) => vnode.el,
    identities: (vnode) => [vnode.component],
  }

  const svelte = {
    name: 'svelte',
    source: (element) => element.__svelte_meta?.loc && projectPath(element.__svelte_meta.loc.file),
    children: (element) => [...(element.shadowRoot?.children ?? []), ...element.children],
    element: (element) => element,
    identities: (element) => [element],
  }

  const findRoots = () => {
    const roots = []
    const nodes = [document]
    let usesSvelte = false
    for (let index = 0; index < nodes.length && index < MAX_NODES; index++) {
      const node = nodes[index]
      const container = node[Object.keys(node).find((key) => key.startsWith(REACT_CONTAINER))]
      if (container) roots.push([react, container.stateNode.current])
      if (node.__vue_app__ && node._vnode) roots.push([vue, node._vnode])
      usesSvelte ||= Boolean(node.__svelte_meta)
      for (const child of svelte.children(node)) nodes.push(child)
    }
    if (usesSvelte) roots.push([svelte, document.documentElement])
    return roots
  }

  const identify = (identities) => {
    const known = identities.filter(Boolean)
    const id = known.map((identity) => ids.get(identity)).find(Boolean) ?? nextId++
    for (const identity of known) ids.set(identity, id)
    return id
  }

  const report = (state, adapter, found) => {
    instances = found
    const message = JSON.stringify({
      state, adapter, instances: [...found].map(([id, { path }]) => ({ id, path })),
    })
    if (message === posted) return
    posted = message
    post(message)
  }

  const scan = () => {
    const found = new Map()
    let adapter = null
    let visited = 0
    for (const [framework, root] of findRoots()) {
      const nodes = [[root, []]]
      while (nodes.length > 0 && visited < MAX_NODES && found.size < config.instanceLimit) {
        visited += 1
        const [node, within] = nodes.pop()
        const path = framework.source(node)
        if (path !== undefined) adapter ??= framework.name
        const outermost = paths.has(path) && !within.includes(path)
        if (outermost) found.set(identify(framework.identities(node)), { framework, node, path })
        const inside = outermost ? [...within, path] : within
        for (const child of framework.children(node).reverse()) nodes.push([child, inside])
      }
    }
    report(adapter ? 'mapped' : settled ? 'unsupported' : 'waiting', adapter, found)
  }

  const attempt = (action) => {
    if (failed || !paths) return
    try {
      action()
    } catch {
      failed = true
      report('failed', null, new Map())
    }
  }

  const schedule = () => {
    timer ??= window.setTimeout(() => {
      timer = null
      attempt(scan)
    }, SCAN_DELAY_MS)
  }

  const elementsOf = ({ framework, node }) => {
    const elements = []
    const nodes = [node]
    for (let visited = 0; nodes.length > 0 && visited < MAX_NODES; visited++) {
      const next = nodes.pop()
      const element = framework.element(next)
      if (element instanceof Element) elements.push(element)
      else nodes.push(...framework.children(next).reverse())
      if (elements.length === MAX_HIGHLIGHTED) break
    }
    return elements
  }

  const highlight = (instance) => {
    const elements = elementsOf(instance)
    if (elements.length === 0) return
    elements[0].scrollIntoView({ block: 'center', inline: 'nearest', behavior: 'instant' })
    const boxes = elements.map((element) => element.getBoundingClientRect())
    const left = Math.min(...boxes.map((box) => box.left))
    const top = Math.min(...boxes.map((box) => box.top))
    const marker = document.createElement('div')
    Object.assign(marker.style, HIGHLIGHT_STYLE, {
      left: `${left}px`,
      top: `${top}px`,
      width: `${Math.max(...boxes.map((box) => box.right)) - left}px`,
      height: `${Math.max(...boxes.map((box) => box.bottom)) - top}px`,
    })
    document.documentElement.append(marker)
    window.setTimeout(() => marker.remove(), HIGHLIGHT_MS)
  }

  const greet = () => {
    failed = false
    posted = null
    report('waiting', null, new Map())
  }

  window.addEventListener(config.filesEvent, (event) => {
    paths = new Set(event.detail)
    posted = null
    attempt(scan)
  })
  window.addEventListener(config.focusEvent, (event) => {
    const instance = instances.get(Number(event.detail))
    if (instance) attempt(() => highlight(instance))
  })
  window.addEventListener('pageshow', (event) => {
    if (event.persisted) greet()
  })
  window.addEventListener('load', () => {
    window.setTimeout(() => {
      settled = true
      schedule()
    }, SETTLE_MS)
  })
  new MutationObserver(schedule).observe(document, { childList: true, subtree: true })
  greet()
}
