(() => {
  const minimumCommits = 1_000_000
  const seekBudgetMs = 500
  const indexingTimeoutMs = 300_000
  const appStartupTimeoutMs = 120_000
  const indexPollMs = 250
  const seekFraction = 0.9
  const seekToleranceRows = 100
  const trackLimitPx = 4_000_000
  const visibleRowPadding = 18
  const scrollSelector = '[data-ui="indexed-history-scroll"]'
  const trackSelector = '[data-ui="indexed-history-track"]'
  const indexedRowSelector = '[data-index-row]'
  const hydratedRowSelector = '[data-index-row][data-index-commit-sha]'
  const frame = () => new Promise(requestAnimationFrame)
  const pause = () => new Promise(resolve => setTimeout(resolve, indexPollMs))
  const invoke = window.__TAURI_INTERNALS__?.invoke
  if (typeof invoke !== 'function') throw Error('Tauri IPC is unavailable')
  const results = { userAgent: navigator.userAgent, viewport: [innerWidth, innerHeight], dpr: devicePixelRatio, runs: [] }
  const opening = { kind: 'idle' }

  function viewport() {
    const container = document.querySelector(scrollSelector)
    const track = container?.querySelector(trackSelector)
    return container && track ? { container, track } : null
  }

  async function openControl() {
    const started = performance.now()
    while (performance.now() - started < appStartupTimeoutMs) {
      const selection = document.querySelector('[data-ui="repo-source.open"]')
      if (selection && !selection.disabled) return selection
      await pause()
    }
    throw Error('Repository picker is unavailable')
  }

  async function waitForIndex(path) {
    const started = performance.now()
    while (performance.now() - started < indexingTimeoutMs) {
      if (viewport() !== null) {
        const state = await invoke('get_commit_index_status', { repoPath: path, seedFilter: null, retryFailed: false })
        if (state.isComplete) {
          if (state.indexedCount < minimumCommits || state.totalCount !== state.indexedCount) {
            throw Error(`Expected at least ${minimumCommits} indexed commits; got ${state.indexedCount}`)
          }
          return state.indexedCount
        }
      }
      await pause()
    }
    throw Error('History indexing did not complete before the benchmark timeout')
  }

  window.gitvaneScaleBenchmark = {
    results,
    startOpen(path, profile) {
      if (opening.kind !== 'idle') throw Error('History benchmark already started')
      opening.kind = 'pending'
      this.open(path, profile).then(
        result => Object.assign(opening, result),
        error => Object.assign(opening, { kind: 'failed', error: String(error) }),
      )
      return { kind: opening.kind }
    },
    openStatus() {
      return { ...opening }
    },
    async open(path, profile) {
      if (typeof path !== 'string' || !path || typeof profile !== 'string' || !profile) {
        throw Error('A repository path and build profile are required')
      }
      const selection = await openControl()
      selection.click()
      const count = await waitForIndex(path)
      const mounted = viewport()
      if (mounted === null) throw Error('Indexed history viewport is unavailable')
      const trackHeight = mounted.track.getBoundingClientRect().height
      if (!Number.isFinite(trackHeight) || trackHeight <= 0 || trackHeight > trackLimitPx) throw Error('Bounded indexed history is not mounted')
      const result = { kind: 'open', path, profile, indexedCommits: count, trackHeight }
      results.runs.push(result)
      return result
    },
    async seek(path) {
      if (opening.kind !== 'open' || opening.path !== path) throw Error('The benchmark repository is not the active tab')
      const count = opening.indexedCommits
      const mounted = viewport()
      if (mounted === null || mounted.container.clientHeight <= 0 || !document.hasFocus() || document.visibilityState !== 'visible') {
        throw Error('A visible, focused history viewport is required')
      }
      const { container, track } = mounted
      const initialRow = container.querySelector(indexedRowSelector)
      const rowHeight = initialRow?.getBoundingClientRect().height
      if (typeof rowHeight !== 'number' || !Number.isFinite(rowHeight) || rowHeight <= 0) throw Error('Indexed history row height is unavailable')
      const target = Math.floor(count * seekFraction)
      const scrollTop = Math.max(0, track.getBoundingClientRect().height - container.clientHeight) * seekFraction
      const started = performance.now()
      container.scrollTop = scrollTop
      container.dispatchEvent(new Event('scroll'))
      while (performance.now() - started < seekBudgetMs) {
        await frame()
        if (!document.hasFocus() || document.visibilityState !== 'visible') throw Error('History viewport lost focus or visibility during the seek')
        const rendered = [...container.querySelectorAll(hydratedRowSelector)]
        const reached = rendered.some(row => Math.abs(Number(row.getAttribute('data-index-row')) - target) <= seekToleranceRows)
        if (!reached) continue
        const milliseconds = performance.now() - started
        if (milliseconds >= seekBudgetMs) break
        const mountedRows = container.querySelectorAll(indexedRowSelector).length
        const maximumMounted = Math.ceil(container.clientHeight / rowHeight) + visibleRowPadding
        if (mountedRows === 0 || mountedRows > maximumMounted) throw Error(`Mounted ${mountedRows} of at most ${maximumMounted} viewport rows`)
        const result = { kind: 'seek', path, indexedCommits: count, target, milliseconds, mounted: mountedRows, maximumMounted, focused: document.hasFocus(), visible: document.visibilityState === 'visible' }
        results.runs.push(result)
        return result
      }
      throw Error(`Deep seek did not render a commit near row ${target} within ${seekBudgetMs}ms`)
    },
  }
  return { ready: true, minimumCommits, seekBudgetMs }
})()
