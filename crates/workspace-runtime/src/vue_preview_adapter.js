function installVuePreviewAdapter(window, config) {
  const bridge = window.gitvanePreviewAdapter
  if (!bridge || window.location.origin !== config.origin || typeof config.sourcePrefix !== 'string'
    || !Array.isArray(config.revisionFiles)) return
  const ADAPTER_NAME = 'vue'
  const ADAPTER_VERSION = '1.0'
  const MIN_VUE_MINOR = 4
  const MAX_INSTANCES = 256
  const MAX_HIGHLIGHT_ELEMENTS = 128
  const MAX_PATH_BYTES = 1024
  const HIGHLIGHT_MS = 1600
  const HIGHLIGHT_OUTLINE = '2px solid #5b8def'
  const METADATA_WAIT_MS = 500
  const GUEST_ROOT = '/scratch/'
  const FOCUS_EVENT = 'gitvane-preview-focus'
  const SOURCE_CAPABILITIES = ['sourceMapping', 'focus', 'multipleRoots']
  const revisionFiles = new Set(config.revisionFiles)
  const roots = new Map()
  const unsupportedApps = new Set()
  const overflowedApps = new Set()
  const mounted = new Map()
  const pendingEvents = new Map()
  const listeners = new Map()
  let nextRoot = 0
  let available = false
  let failed = false
  let metadataTimer = null

  const sendHandshake = (supported, hydrated) => {
    available = supported
    bridge.send({ kind: 'handshake', value: {
      protocolVersion: bridge.protocolVersion,
      adapterName: ADAPTER_NAME,
      adapterVersion: ADAPTER_VERSION,
      buildMode: supported ? (hydrated ? 'developmentSsrHydrated' : 'developmentClient') : 'productionNoMetadata',
      capabilities: supported ? SOURCE_CAPABILITIES : [],
    } })
  }

  const validPath = (path) => typeof path === 'string' && path.length > 0 && path.length <= MAX_PATH_BYTES
    && !path.startsWith('/')
    && path.split('/').every((part) => part.length > 0 && part !== '.' && part !== '..' && /^[A-Za-z0-9._-]+$/.test(part))

  const sourcePath = (file) => {
    if (typeof file !== 'string' || !file.endsWith('.vue')) return null
    const absolute = file.startsWith(GUEST_ROOT)
    const relative = absolute ? file.slice(GUEST_ROOT.length) : file
    if (!validPath(relative) || relative.split('/').includes('node_modules')) return null
    const path = `${config.sourcePrefix}${relative}`
    return validPath(path) && revisionFiles.has(path) ? path : null
  }

  const sourceInstance = (instance, rootId) => {
    const path = sourcePath(instance?.type?.__file)
    if (path === null || !Number.isSafeInteger(instance.uid) || instance.uid < 0) return null
    return {
      instanceId: `${rootId}:${instance.uid}`,
      source: { path, line: 1, column: 1, evidence: 'runtimeComponent' },
      rootId,
    }
  }

  const markUnsupported = () => {
    if (!failed && mounted.size === 0) sendHandshake(false, false)
  }

  const appRoot = (app) => {
    if (roots.has(app)) return roots.get(app)
    const rootId = `vue-${++nextRoot}`
    roots.set(app, rootId)
    return rootId
  }

  const startMetadataTimer = () => {
    if (metadataTimer !== null) window.clearTimeout(metadataTimer)
    metadataTimer = window.setTimeout(markUnsupported, METADATA_WAIT_MS)
  }

  const onAppInit = (app, version) => {
    if (unsupportedApps.has(app)) return
    const parts = typeof version === 'string' ? version.split('.').map(Number) : []
    if (parts.length < 2 || parts[0] !== 3 || !Number.isInteger(parts[1])
      || parts[1] < MIN_VUE_MINOR || !window.__VUE_HMR_RUNTIME__) {
      unsupportedApps.add(app)
      overflowedApps.delete(app)
      pendingEvents.delete(app)
      if (metadataTimer !== null) {
        window.clearTimeout(metadataTimer)
        metadataTimer = null
      }
      markUnsupported()
      return
    }
    if (overflowedApps.delete(app)) {
      bridge.send({ kind: 'error' })
      failed = true
      return
    }
    appRoot(app)
    startMetadataTimer()
    for (const [uid, instance] of pendingEvents.get(app) ?? []) onComponent(app, uid, instance)
    pendingEvents.delete(app)
  }

  const onComponent = (app, uid, instance) => {
    if (failed || unsupportedApps.has(app)) return
    if (uid !== instance?.uid) return
    if (sourcePath(instance?.type?.__file) === null) {
      onRemoved(app, uid)
      return
    }
    const rootId = roots.get(app)
    if (rootId === undefined) {
      if (overflowedApps.has(app)) return
      const pending = pendingEvents.get(app) ?? new Map()
      if (!pending.has(uid) && pending.size >= MAX_INSTANCES) {
        overflowedApps.add(app)
        pendingEvents.delete(app)
        return
      }
      pending.set(uid, instance)
      pendingEvents.set(app, pending)
      return
    }
    const record = sourceInstance(instance, rootId)
    if (record === null) return
    if (!available) {
      sendHandshake(true, Boolean(window.__NUXT__))
      mounted.clear()
    }
    if (metadataTimer !== null) {
      window.clearTimeout(metadataTimer)
      metadataTimer = null
    }
    const previous = mounted.get(record.instanceId)
    if (previous === undefined && mounted.size >= MAX_INSTANCES) {
      bridge.send({ kind: 'error' })
      failed = true
      available = false
      mounted.clear()
      return
    }
    mounted.set(record.instanceId, { record, instance, app })
    bridge.send({ kind: previous === undefined ? 'mounted' : 'reused', value: record })
  }

  const onRemoved = (app, uid) => {
    const rootId = roots.get(app)
    if (rootId === undefined) {
      pendingEvents.get(app)?.delete(uid)
      return
    }
    const id = `${rootId}:${uid}`
    if (!mounted.delete(id)) return
    bridge.send({ kind: 'unmounted', value: { instanceId: id } })
  }

  const onAppUnmount = (app) => {
    unsupportedApps.delete(app)
    overflowedApps.delete(app)
    pendingEvents.delete(app)
    const rootId = roots.get(app)
    if (rootId === undefined) return
    for (const [id, entry] of mounted) {
      if (entry.app === app) onRemoved(app, entry.instance.uid)
    }
    roots.delete(app)
  }

  const handlers = {
    'app:init': onAppInit,
    'app:unmount': onAppUnmount,
    'component:added': (app, uid, parentUid, instance) => onComponent(app, uid, instance),
    'component:updated': (app, uid, parentUid, instance) => onComponent(app, uid, instance),
    'component:removed': onRemoved,
  }

  const hook = window.__VUE_DEVTOOLS_GLOBAL_HOOK__
  if (hook && typeof hook.on === 'function') {
    for (const [event, handler] of Object.entries(handlers)) hook.on(event, handler)
    hook.cleanupBuffer = () => false
  } else if (!hook) {
    window.__VUE_DEVTOOLS_GLOBAL_HOOK__ = {
      appRecords: [],
      enabled: true,
      on(event, handler) {
        const existing = listeners.get(event) ?? []
        existing.push(handler)
        listeners.set(event, existing)
      },
      once(event, handler) {
        const wrapped = (...args) => { this.off(event, wrapped); handler(...args) }
        this.on(event, wrapped)
      },
      off(event, handler) {
        listeners.set(event, (listeners.get(event) ?? []).filter((item) => item !== handler))
      },
      emit(event, ...args) {
        for (const handler of listeners.get(event) ?? []) handler(...args)
      },
      cleanupBuffer: () => false,
    }
    for (const [event, handler] of Object.entries(handlers)) window.__VUE_DEVTOOLS_GLOBAL_HOOK__.on(event, handler)
  } else {
    return
  }

  const collectElements = (vnode, elements, seen) => {
    if (!vnode || typeof vnode !== 'object' || seen.has(vnode) || elements.size >= MAX_HIGHLIGHT_ELEMENTS) return
    seen.add(vnode)
    if (vnode.el instanceof window.Element) elements.add(vnode.el)
    if (vnode.component?.subTree) collectElements(vnode.component.subTree, elements, seen)
    if (vnode.ssContent) collectElements(vnode.ssContent, elements, seen)
    if (vnode.ssFallback) collectElements(vnode.ssFallback, elements, seen)
    if (Array.isArray(vnode.children)) {
      for (const child of vnode.children) collectElements(child, elements, seen)
    }
  }

  window.addEventListener(FOCUS_EVENT, (event) => {
    if (window.location.origin !== config.origin || event.detail?.kind !== 'focus') return
    const entry = mounted.get(event.detail.value?.instanceId)
    if (entry === undefined) return
    const elements = new Set()
    collectElements(entry.instance.subTree, elements, new Set())
    const first = elements.values().next().value
    if (first === undefined) return
    first.scrollIntoView({ block: 'nearest', inline: 'nearest' })
    for (const element of elements) {
      const outline = element.style.outline
      element.style.outline = HIGHLIGHT_OUTLINE
      window.setTimeout(() => { if (element.style.outline === HIGHLIGHT_OUTLINE) element.style.outline = outline }, HIGHLIGHT_MS)
    }
  })
  startMetadataTimer()
}
