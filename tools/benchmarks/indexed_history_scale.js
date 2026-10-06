(() => {
  const minimumCommits = 1_000_000
  const seekBudgetMs = 500
  const seekPreparationTimeoutMs = 5_000
  const indexingTimeoutMs = 300_000
  const appStartupTimeoutMs = 120_000
  const indexPollMs = 250
  const seekFraction = 0.9
  const seekStartScrollTop = 0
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

  function targetViewport(path) {
    const mounted = viewport()
    return mounted?.container.getAttribute('data-repo-path') === path ? mounted : null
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

  async function waitForOpen(selection) {
    const started = performance.now()
    await frame()
    while (selection.disabled) {
      if (performance.now() - started >= appStartupTimeoutMs) throw Error('Repository picker did not settle')
      await pause()
    }
    if (selection.getAttribute('data-open-result') !== 'opened') throw Error('Repository Open did not succeed')
  }

  async function waitForIndex(path) {
    const started = performance.now()
    while (performance.now() - started < indexingTimeoutMs) {
      const mounted = targetViewport(path)
      if (mounted !== null) {
        const state = await invoke('get_commit_index_status', { repoPath: path, seedFilter: null, retryFailed: false })
        if (state.isComplete) {
          if (state.indexedCount < minimumCommits || state.totalCount !== state.indexedCount) {
            throw Error(`Expected at least ${minimumCommits} indexed commits; got ${state.indexedCount}`)
          }
          if (mounted.container.getAttribute('data-index-complete') === 'true'
            && Number(mounted.container.getAttribute('data-indexed-count')) === state.indexedCount
            && mounted.container.querySelector(hydratedRowSelector) !== null) return state.indexedCount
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
      await waitForOpen(selection)
      const count = await waitForIndex(path)
      const mounted = targetViewport(path)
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
      const mounted = targetViewport(path)
      if (mounted === null) throw Error('The benchmark repository is not the active tab')
      if (mounted.container.clientHeight <= 0 || !document.hasFocus() || document.visibilityState !== 'visible') {
        throw Error('A visible, focused history viewport is required')
      }
      const { container, track } = mounted
      const initialRow = container.querySelector(indexedRowSelector)
      const rowHeight = initialRow?.getBoundingClientRect().height
      if (typeof rowHeight !== 'number' || !Number.isFinite(rowHeight) || rowHeight <= 0) throw Error('Indexed history row height is unavailable')
      const target = Math.floor(count * seekFraction)
      const scrollTop = Math.max(0, track.getBoundingClientRect().height - container.clientHeight) * seekFraction
      container.scrollTop = seekStartScrollTop
      container.dispatchEvent(new Event('scroll'))
      const preparationStarted = performance.now()
      let startedAway = false
      while (performance.now() - preparationStarted < seekPreparationTimeoutMs) {
        await frame()
        if (targetViewport(path)?.container !== container) throw Error('The benchmark repository is not the active tab')
        const startingRows = [...container.querySelectorAll(hydratedRowSelector)]
        if (container.scrollTop === seekStartScrollTop
          && startingRows.some(row => Number(row.getAttribute('data-index-row')) <= seekToleranceRows)
          && !startingRows.some(row => Math.abs(Number(row.getAttribute('data-index-row')) - target) <= seekToleranceRows)) {
          startedAway = true
          break
        }
      }
      if (!startedAway) throw Error('History viewport did not move away from the seek target')
      const started = performance.now()
      container.scrollTop = scrollTop
      container.dispatchEvent(new Event('scroll'))
      while (performance.now() - started < seekBudgetMs) {
        await frame()
        if (targetViewport(path)?.container !== container) throw Error('The benchmark repository is not the active tab')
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
