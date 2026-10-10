function installPreviewAdapterBridge(window, config) {
  if (window.location.origin !== config.origin || Object.hasOwn(window, config.global)) return false
  const HANDSHAKE_SLOT = 1
  let epoch = null
  let inFlight = false
  let failed = false
  const pending = []
  const drain = () => {
    if (epoch === null || inFlight || pending.length === 0) return
    if (window.location.origin !== config.origin) return
    const message = pending.shift()
    const payload = JSON.stringify({
      sessionId: config.sessionId,
      revision: config.revision,
      documentEpoch: epoch,
      message,
    })
    if (payload.length > config.messageLimit) {
      fail()
      return
    }
    inFlight = true
    window.location.assign(`${config.scheme}://${config.host}/?${config.query}=${encodeURIComponent(payload)}`)
  }
  const fail = () => {
    if (failed) return
    failed = true
    pending.length = 0
    pending.push({ kind: 'error' })
    drain()
  }
  const send = (message) => {
    if (failed || window.location.origin !== config.origin) return
    if (message.kind === 'handshake') pending.length = 0
    const instanceId = message?.value?.instanceId
    if (typeof instanceId === 'string'
      && (message.kind === 'mounted' || message.kind === 'reused' || message.kind === 'unmounted')) {
      for (let index = pending.length - 1; index >= 0; index--) {
        const queued = pending[index]
        if (queued.value?.instanceId !== instanceId
          || (queued.kind !== 'mounted' && queued.kind !== 'reused' && queued.kind !== 'unmounted')) continue
        if (message.kind === 'unmounted') {
          if (queued.kind === 'mounted') pending.splice(index, 1)
          else pending[index] = message
          return
        }
        if (message.kind === 'reused' && (queued.kind === 'mounted' || queued.kind === 'reused')) {
          pending[index] = { kind: queued.kind, value: message.value }
          return
        }
        if (message.kind === 'mounted' && queued.kind === 'unmounted') {
          pending[index] = { kind: 'reused', value: message.value }
          return
        }
        break
      }
    }
    const limit = config.pendingLimit + (pending.some((queued) => queued.kind === 'handshake') ? HANDSHAKE_SLOT : 0)
    if (pending.length >= limit) {
      fail()
      return
    }
    pending.push(message)
    drain()
  }
  window.addEventListener(config.epochEvent, (event) => {
    if (epoch !== null || !Number.isSafeInteger(event.detail)) return
    epoch = event.detail
    drain()
  }, { once: true })
  window.addEventListener(config.ackEvent, (event) => {
    if (event.detail !== epoch || !inFlight) return
    inFlight = false
    drain()
  })
  try {
    Object.defineProperty(window, config.global, {
      value: Object.freeze({
        sessionId: config.sessionId,
        revision: config.revision,
        protocolVersion: config.protocolVersion,
        hostCapabilities: config.hostCapabilities,
        send,
        clearPending: () => { pending.length = 0 },
      }),
      configurable: false,
    })
    return true
  } catch {
    return false
  }
}
