import { defineComponent, h, nextTick } from 'vue'
import { mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { describe, expect, it, vi } from 'vitest'

import { commands } from '@/api/ipcCommands'
import { COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
import { VIEW_STATE_COPY, VIEW_STATE_RENDER_TIMEOUT_MS } from '@/constants/worktreeViewPersistence'
import { useRepositoryViewBase } from '@/composables/useRepositoryViewBase'
import { useRepositoryViewState } from '@/composables/useRepositoryViewState'
import { registerHistoryScrollSurface } from '@/composables/historyScrollAnchor'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { GRAPH_WORKSPACE_COPY } from '@/constants/graphWorkspace'
import GcCommitGraphList from '@/components/organisms/GcCommitGraphList.vue'
import { graphData } from '@/tests/support/graphData'
import type { CommitNode } from '@/types/generated/bindings'

const OFFSET_PX = 11
const VISIBLE_HEIGHT_PX = 280
const RELOAD_CYCLES = 3
const REVEAL_REPOSITORY_KEY = '/reveal-repo'

function commit(index: number): CommitNode {
  return {
    sha: index.toString(16).padStart(40, '0'), parents: [],
    author: { name: 'Author', email: 'author@example.com', timestamp: 0, offsetMinutes: 0 },
    committer: { name: 'Author', email: 'author@example.com', timestamp: 0, offsetMinutes: 0 },
    summary: `Commit ${index}`, body: null,
  }
}

function mountState() {
  const pinia = createPinia()
  let state!: {
    base: ReturnType<typeof useRepositoryViewBase>
    persistence: ReturnType<typeof useRepositoryViewState>
  }
  const wrapper = mount(defineComponent({
    setup() {
      let controls!: Parameters<typeof useRepositoryViewBase>[0]
      const base = useRepositoryViewBase({
        clearNotice: () => controls.clearNotice(),
        interact: event => controls.interact(event),
        restoreScroll: (snapshot, current) => controls.restoreScroll(snapshot, current),
      })
      const persistence = useRepositoryViewState(base, value => { controls = value })
      state = { base, persistence }
      return () => h('div')
    },
  }), { global: { plugins: [pinia] } })
  const graph = document.createElement('div')
  graph.dataset.ui = 'history-scroll'
  Object.defineProperty(graph, 'clientHeight', { value: VISIBLE_HEIGHT_PX })
  const workspace = document.createElement('div')
  workspace.append(graph)
  state.base.workspaceElement.value = workspace
  return { ...state, wrapper, graph, pinia }
}

class InertResizeObserver {
  observe(): void {}
  unobserve(): void {}
  disconnect(): void {}
}

function mountRevealedList() {
  vi.stubGlobal('ResizeObserver', InertResizeObserver)
  const pinia = createPinia()
  let base!: ReturnType<typeof useRepositoryViewBase>
  const wrapper = mount(defineComponent({
    setup() {
      let controls!: Parameters<typeof useRepositoryViewBase>[0]
      base = useRepositoryViewBase({
        clearNotice: () => controls.clearNotice(),
        interact: event => controls.interact(event),
        restoreScroll: (snapshot, current) => controls.restoreScroll(snapshot, current),
      })
      useRepositoryViewState(base, value => { controls = value })
      return () => h(GcCommitGraphList, {
        commits: base.repository.commitGraph, layout: graphData([...base.repository.commitGraph]).layout,
        refsBySha: new Map(), selectedSha: base.selectedSha.value, now: 0,
        repositoryKey: REVEAL_REPOSITORY_KEY, revealTarget: base.graphReveal.value,
      })
    },
  }), { global: { plugins: [pinia], stubs: { GcCommitGraphCanvas: true } } })
  const messages = useMessagesStore(pinia)
  return { base, wrapper, add: vi.spyOn(messages, 'add') }
}

describe('useRepositoryViewState', () => {
  it('dismisses a saved-view notice after switching tabs or repository surfaces', async () => {
    const state = mountState()
    const notice = VIEW_STATE_COPY.commitNotLoaded(commit(2).sha)
    const toasts = useToastStore(state.pinia)
    state.persistence.viewPersistence.notice.value = notice
    await nextTick()
    const notices = () => toasts.items.filter(item => item.key.startsWith('workspace-view:') && item.key.endsWith(':notice'))
    expect(notices()).toHaveLength(1)
    expect(notices()[0]?.message).toBe(notice)

    state.base.tab.value = 'changes'
    await nextTick()
    expect(state.persistence.viewPersistence.notice.value).toBeNull()
    expect(notices()).toHaveLength(0)

    state.persistence.viewPersistence.notice.value = notice
    await nextTick()
    expect(notices()).toHaveLength(1)
    state.base.surface.value = 'stacks'
    await nextTick()
    expect(state.persistence.viewPersistence.notice.value).toBeNull()
    expect(notices()).toHaveLength(0)
    state.wrapper.unmount()
  })

  it('pins a saved position within the first row to the top', async () => {
    const state = mountState()
    state.base.repository.commitGraph = [commit(1), commit(2)]
    state.graph.scrollTop = OFFSET_PX
    state.persistence.captureScroll({ target: state.graph } as unknown as Event)
    expect(state.base.graphScrollAnchor.value).toBeNull()
    state.base.repository.commitGraph = [commit(0), ...state.base.repository.commitGraph]
    state.graph.scrollTop = COMMIT_ROW_HEIGHT_PX
    await state.persistence.restoreScroll({ graphScrollAnchor: null, diffScrollTop: 0, diffScrollLeft: 0 }, () => true)
    expect(state.graph.scrollTop).toBe(0)
    state.wrapper.unmount()
  })

  it('restores the same commit and intra-row offset after a prepend without loading history', async () => {
    const state = mountState()
    const load = vi.spyOn(commands, 'getWorktreeViewState')
    const before = load.mock.calls.length
    state.base.repository.commitGraph = [commit(1), commit(2), commit(3)]
    state.graph.scrollTop = COMMIT_ROW_HEIGHT_PX + OFFSET_PX
    state.persistence.captureScroll({ target: state.graph } as unknown as Event)
    const anchor = state.base.graphScrollAnchor.value
    expect(anchor).toEqual({ sha: commit(2).sha, offset: OFFSET_PX })
    state.base.repository.commitGraph = [commit(0), ...state.base.repository.commitGraph]
    await state.persistence.restoreScroll({ graphScrollAnchor: anchor, diffScrollTop: 0, diffScrollLeft: 0 }, () => true)
    expect(state.graph.scrollTop).toBe(2 * COMMIT_ROW_HEIGHT_PX + OFFSET_PX)
    expect(load.mock.calls.length).toBe(before)
    load.mockRestore()
    state.wrapper.unmount()
  })

  it('returns to the top when the saved commit is missing', async () => {
    const state = mountState()
    state.base.repository.commitGraph = [commit(1)]
    state.graph.scrollTop = COMMIT_ROW_HEIGHT_PX
    await state.persistence.restoreScroll({ graphScrollAnchor: { sha: commit(2).sha, offset: OFFSET_PX }, diffScrollTop: 0, diffScrollLeft: 0 }, () => true)
    expect(state.graph.scrollTop).toBe(0)
    state.wrapper.unmount()
  })

  it('preserves a pending indexed anchor and the current scroll position', async () => {
    const state = mountState()
    const anchor = { sha: commit(40).sha, offset: OFFSET_PX }
    state.graph.dataset.ui = 'indexed-history-scroll'
    state.graph.scrollTop = 8 * COMMIT_ROW_HEIGHT_PX
    const release = registerHistoryScrollSurface(state.graph, {
      capture: () => null,
      restore: () => null,
    })
    await state.persistence.restoreScroll({ graphScrollAnchor: anchor, diffScrollTop: 0, diffScrollLeft: 0 }, () => true)
    expect(state.graph.scrollTop).toBe(8 * COMMIT_ROW_HEIGHT_PX)
    expect(state.base.graphScrollAnchor.value).toEqual(anchor)
    release()
    state.wrapper.unmount()
  })

  it('ends an indexed history scroll wait when animation frames pause', async () => {
    const state = mountState()
    const anchor = { sha: commit(40).sha, offset: OFFSET_PX }
    state.graph.dataset.ui = 'indexed-history-scroll'
    state.graph.scrollTop = 8 * COMMIT_ROW_HEIGHT_PX
    vi.useFakeTimers()
    const animation = vi.spyOn(window, 'requestAnimationFrame').mockImplementation(() => 1)
    const cancel = vi.spyOn(window, 'cancelAnimationFrame').mockImplementation(() => {})
    try {
      let completed = false
      const restore = state.persistence.restoreScroll({ graphScrollAnchor: anchor, diffScrollTop: 0, diffScrollLeft: 0 }, () => true)
        .then(() => { completed = true })
      await nextTick()
      expect(completed).toBe(false)
      await vi.advanceTimersByTimeAsync(VIEW_STATE_RENDER_TIMEOUT_MS)
      await restore
      expect(completed).toBe(true)
      expect(state.graph.scrollTop).toBe(8 * COMMIT_ROW_HEIGHT_PX)
      expect(state.base.graphScrollAnchor.value).toEqual(anchor)
    } finally {
      animation.mockRestore()
      cancel.mockRestore()
      vi.useRealTimers()
      state.wrapper.unmount()
    }
  })

  it('publishes no reveal for a reload that retains the selection and one for a settled loss (NGG-2065)', async () => {
    const { base, wrapper, add } = mountRevealedList()
    const repository = base.repository
    const selected = commit(2)
    repository.loadState = 'ready'
    repository.commitGraph = [commit(1), selected]
    repository.selectedSha = selected.sha
    await nextTick()
    const baseline = add.mock.calls.length
    let history = [...repository.commitGraph]
    const retained: boolean[] = []
    for (let cycle = 0; cycle < RELOAD_CYCLES; cycle += 1) {
      repository.loadState = 'loading'
      repository.commitGraph = []
      await nextTick()
      history = [commit(history.length + 1), ...history]
      repository.commitGraph = history
      repository.loadState = 'ready'
      await nextTick()
      retained.push(repository.commitGraph.some(node => node.sha === selected.sha))
    }
    expect(retained).toHaveLength(RELOAD_CYCLES)
    expect(retained.every(Boolean)).toBe(true)
    expect(base.graphReveal.value).toBeNull()
    expect(add.mock.calls.slice(baseline)).toHaveLength(0)

    repository.loadState = 'loading'
    repository.commitGraph = []
    repository.commitGraph = history.filter(node => node.sha !== selected.sha)
    repository.loadState = 'ready'
    await nextTick()
    expect(base.graphReveal.value).toEqual({ kind: 'commit', sha: selected.sha })
    expect(add.mock.calls.slice(baseline).map(([item]) => item.text)).toEqual([GRAPH_WORKSPACE_COPY.revealUnavailable])
    wrapper.unmount()
    vi.unstubAllGlobals()
  })
})
