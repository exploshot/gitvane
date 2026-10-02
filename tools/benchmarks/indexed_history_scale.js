(async () => {
  const { useRepositoryNavigation } = await import('/src/composables/useRepositoryNavigation.ts')
  const { canonicalRepositoryPath } = await import('/src/composables/useRepositoryPath.ts')
  const { useBackgroundTasksStore } = await import('/src/stores/backgroundTasks.ts')
  const { commands } = await import('/src/types/generated/bindings.ts')
  const { useRepositoryStore } = await import('/src/stores/repository.ts')
  const { INDEX_ROW_HEIGHT, INDEX_TRACK_LIMIT, physicalScroll } = await import('/src/composables/useIndexedHistory.ts')
  const { INDEX_VISIBLE_ROW_PADDING } = await import('/src/constants/indexedHistory.ts')
  const navigation = useRepositoryNavigation()
  const tasks = useBackgroundTasksStore()
  const repository = useRepositoryStore()
  const minimumCommits = 1_000_000
  const seekBudgetMs = 500
  const indexingTimeoutMs = 300_000
  const seekFraction = 0.9
  const seekToleranceRows = 100
  const frame = () => new Promise(requestAnimationFrame)
  const results = { userAgent: navigator.userAgent, viewport: [innerWidth, innerHeight], dpr: devicePixelRatio, runs: [] }
  const opening = { kind: 'idle' }

  async function waitForIndex(path) {
    const started = performance.now()
    while (performance.now() - started < indexingTimeoutMs) {
      const failure = tasks.failures.find(entry => entry.kind === 'indexing' && entry.repoPath === path)
      if (failure) throw Error(`History indexing failed: ${failure.message}`)
      if (!tasks.tasks.some(task => task.kind === 'indexing' && task.repoPath === path)) {
        const status = await commands.getCommitIndexStatus(path, null, false)
        if (status.status === 'error') throw Error(`History index status failed: ${status.error.message}`)
        const state = status.data
        if (state.isComplete) {
          if (state.indexedCount < minimumCommits || state.totalCount !== state.indexedCount) {
            throw Error(`Expected at least ${minimumCommits} indexed commits; got ${state.indexedCount}`)
          }
          return state.indexedCount
        }
      }
      await frame()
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
      const repositoryPath = canonicalRepositoryPath(path)
      await navigation.openPath(repositoryPath)
      const count = await waitForIndex(repositoryPath)
      const container = document.querySelector('[data-ui="indexed-history-scroll"]')
      const track = container?.querySelector('[data-ui="indexed-history-track"]')
      if (!container || !track || track.getBoundingClientRect().height > INDEX_TRACK_LIMIT) {
        throw Error('Bounded indexed history is not mounted')
      }
      const result = { kind: 'open', path: repositoryPath, profile, indexedCommits: count, trackHeight: track.getBoundingClientRect().height }
      results.runs.push(result)
      return result
    },
    async seek(path) {
      const repositoryPath = canonicalRepositoryPath(path)
      const count = await waitForIndex(repositoryPath)
      if (repository.repoPath !== repositoryPath) throw Error('The benchmark repository is not the active tab')
      const container = document.querySelector('[data-ui="indexed-history-scroll"]')
      if (!container || container.clientHeight <= 0 || !document.hasFocus() || document.visibilityState !== 'visible') {
        throw Error('A visible, focused history viewport is required')
      }
      const target = Math.floor(count * seekFraction)
      const scrollTop = physicalScroll(target * INDEX_ROW_HEIGHT, count, container.clientHeight)
      const started = performance.now()
      container.scrollTop = scrollTop
      container.dispatchEvent(new Event('scroll'))
      while (performance.now() - started < seekBudgetMs) {
        await frame()
        if (!document.hasFocus() || document.visibilityState !== 'visible') throw Error('History viewport lost focus or visibility during the seek')
        const rendered = [...container.querySelectorAll('[data-index-row][data-index-commit-sha]')]
        const reached = rendered.some(row => Math.abs(Number(row.getAttribute('data-index-row')) - target) <= seekToleranceRows)
        if (!reached) continue
        const milliseconds = performance.now() - started
        if (milliseconds > seekBudgetMs) break
        const mounted = container.querySelectorAll('[data-index-row]').length
        const maximumMounted = Math.ceil(container.clientHeight / INDEX_ROW_HEIGHT) + INDEX_VISIBLE_ROW_PADDING
        if (mounted === 0 || mounted > maximumMounted) throw Error(`Mounted ${mounted} of at most ${maximumMounted} viewport rows`)
        const result = { kind: 'seek', path: repositoryPath, indexedCommits: count, target, milliseconds, mounted, maximumMounted, focused: document.hasFocus(), visible: document.visibilityState === 'visible' }
        results.runs.push(result)
        return result
      }
      throw Error(`Deep seek did not render a commit near row ${target} within ${seekBudgetMs}ms`)
    },
  }
  return { ready: true, minimumCommits, seekBudgetMs }
})()
