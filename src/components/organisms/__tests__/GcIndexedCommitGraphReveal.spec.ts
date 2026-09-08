import { createPinia } from 'pinia'
import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import GcIndexedCommitGraph from '@/components/organisms/GcIndexedCommitGraph.vue'
import GcCommitGraphList from '@/components/organisms/GcCommitGraphList.vue'
import { childCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { GRAPH_COLUMN_DEFAULTS } from '@/constants/graphWorkspace'
import { INDEX_ROW_HEIGHT, logicalScroll } from '@/composables/useIndexedHistory'
import type { CommitNode } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ getCommitIndexStatus: vi.fn(), getCommitRange: vi.fn(), getCommitPosition: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)
beforeEach(() => { vi.useFakeTimers(); vi.resetAllMocks() })
afterEach(() => vi.useRealTimers())
const TOTAL = 1_000_000
const OLD_POSITION = 500_000
function commitAt(index: number): CommitNode {
  return { ...childCommit, sha: index.toString(16).padStart(40, '0'), parents: [], summary: `Indexed commit ${index}` }
}

it('automatically reveals and hydrates an old branch target through its indexed position', async () => {
  const target = commitAt(OLD_POSITION)
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { snapshot: 'million', indexedCount: TOTAL, totalCount: TOTAL, isComplete: true } })
  commands.getCommitPosition.mockResolvedValue({ status: 'ok', data: OLD_POSITION })
  commands.getCommitRange.mockImplementation(async (_path, snapshot, start, count) => ({ status: 'ok', data: {
    snapshot, start, indexedCount: TOTAL, isComplete: true,
    nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
  } }))
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'tab-one', seedFilter: null,
      commits: Array.from({ length: 5000 }, (_, index) => commitAt(index)),
      refsBySha: new Map(), selectedSha: null, revealTarget: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: {
      GcCommitGraphCanvas: true,
      GcCommitGraphList: true,
      GcCommitGraphRow: { props: ['commit', 'selected'], template: '<div :data-rendered-sha="commit.sha" :data-selected="selected">{{ commit.summary }}</div>' },
    } },
  })
  await vi.advanceTimersByTimeAsync(120)
  expect(wrapper.findComponent(GcCommitGraphList).exists()).toBe(false)
  expect(commands.getCommitPosition).not.toHaveBeenCalled()
  await wrapper.setProps({ selectedSha: target.sha, revealTarget: { kind: 'commit', sha: target.sha } })
  await vi.advanceTimersByTimeAsync(160)
  expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
  expect(commands.getCommitPosition).toHaveBeenCalledWith('/repo', 'million', target.sha)
  expect(wrapper.findComponent(GcCommitGraphList).exists()).toBe(false)
  const scroll = wrapper.get<HTMLElement>('[data-ui="indexed-history-scroll"]').element.scrollTop
  expect(scroll).toBeGreaterThan(0)
  expect(logicalScroll(scroll, TOTAL, 560) / INDEX_ROW_HEIGHT).toBeCloseTo(OLD_POSITION - 1)
  expect(wrapper.get(`[data-rendered-sha="${target.sha}"]`).attributes('data-selected')).toBe('true')
  expect(wrapper.get(`[data-index-row="${OLD_POSITION}"]`).text()).toContain(target.summary)
  const hydrated = wrapper.emitted('hydrate') ?? []
  expect(hydrated.length).toBeGreaterThan(0)
  expect(hydrated.some(([node]) => (node as CommitNode).sha === target.sha)).toBe(true)
  expect(commands.getCommitRange.mock.calls.some(([, , start, count]) => start <= OLD_POSITION && start + count > OLD_POSITION)).toBe(true)
  expect(commands.getCommitRange.mock.calls.every(([, , , count]) => count <= 1024)).toBe(true)
})
