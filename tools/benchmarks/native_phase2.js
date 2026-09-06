// Load into the native development webview through the authenticated MCP bridge.
// Results measure this build and machine; fixture creation is a separate command.
(async () => {
  const { useRepositoryNavigation } = await import('/src/composables/useRepositoryNavigation.ts')
  const { useRepositoryStore } = await import('/src/stores/repository.ts')
  const navigation = useRepositoryNavigation()
  const repository = useRepositoryStore()
  const frame = () => new Promise(requestAnimationFrame)
  const settle = async () => { await frame(); await frame() }
  const results = { userAgent: navigator.userAgent, viewport: [innerWidth, innerHeight], dpr: devicePixelRatio, runs: [] }
  const percentile = (values, p) => {
    const sorted = [...values].sort((a, b) => a - b)
    return sorted[Math.ceil(sorted.length * p) - 1]
  }
  window.gitvaneBenchmark = {
    results,
    async open(path) {
      const start = performance.now()
      await navigation.openPath(path)
      await settle()
      if (repository.loadState !== 'ready' || !document.querySelector('[data-ui="history-scroll"]')) throw Error('Repository did not render')
      const result = { kind: 'open', path, milliseconds: performance.now() - start, nodes: repository.commitGraph.length }
      results.runs.push(result)
      return result
    },
    async loadAll() {
      const start = performance.now()
      let clicks = 0
      while (clicks < 100) {
        const button = [...document.querySelectorAll('button')].find(element => element.textContent === 'Load more history')
        if (!button) break
        if (button.disabled) throw Error('History already loading')
        button.click()
        clicks++
        await new Promise(resolve => setTimeout(resolve, 20))
        while (button.disabled && button.isConnected) {
          if (performance.now() - start > 45_000) throw Error('History load exceeded measurement timeout')
          await new Promise(resolve => setTimeout(resolve, 20))
        }
        await settle()
        const alerts = [...document.querySelectorAll('[role="alert"]')].map(element => element.textContent)
        if (alerts.length) throw Error(JSON.stringify(alerts))
      }
      const truncated = document.body.textContent.includes('Snapshot limit reached; some history is not included')
      if (!truncated && !document.body.textContent.includes('All commits in this snapshot loaded')) throw Error('Snapshot did not finish')
      const result = { kind: 'loadAll', milliseconds: performance.now() - start, clicks, nodes: repository.commitGraph.length, truncated }
      results.runs.push(result)
      return result
    },
    async scroll(frames = 300, stepPx = null, minimumNodes = 100_000) {
      const container = document.querySelector('[data-ui="history-scroll"]')
      if (!container || repository.commitGraph.length < minimumNodes) throw Error('Required node population is not rendered')
      if (!Number.isInteger(frames) || frames < 2) throw Error('At least two frames required')
      if (stepPx !== null && (!Number.isFinite(stepPx) || stepPx <= 0)) throw Error('Positive scroll step required')
      const focusedAtStart = document.hasFocus()
      const visibleAtStart = document.visibilityState
      let continuouslyFocused = focusedAtStart
      let continuouslyVisible = visibleAtStart === 'visible'
      const intervals = []
      let previous = performance.now()
      for (let index = 0; index < frames; index++) {
        const now = await frame()
        if (index > 0) intervals.push(now - previous)
        previous = now
        continuouslyFocused &&= document.hasFocus()
        continuouslyVisible &&= document.visibilityState === 'visible'
        container.scrollTop = stepPx === null
          ? Math.floor((container.scrollHeight - container.clientHeight) * index / (frames - 1))
          : 1000 + index * stepPx
      }
      await settle()
      const result = { kind: 'scroll', stepPx, focusedAtStart, visibleAtStart, continuouslyFocused, continuouslyVisible, nodes: repository.commitGraph.length, samples: intervals.length,
        p50: percentile(intervals, .50), p95: percentile(intervals, .95), p99: percentile(intervals, .99),
        max: Math.max(...intervals), over16_67ms: intervals.filter(value => value > 16.67).length,
        renderedRows: container.querySelectorAll('[data-ui="history-content"] > button').length }
      results.runs.push(result)
      return result
    },
  }
  return { ready: true, viewport: results.viewport }
})()
