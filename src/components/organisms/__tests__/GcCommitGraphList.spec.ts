import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import CommitGraphList from '@/components/organisms/GcCommitGraphList.vue'
import CommitGraphRow from '@/components/molecules/GcCommitGraphRow.vue'
import { COMMIT_GRAPH_OVERSCAN_ROWS, COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
import type { CommitNode } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)

const VIEWPORT_ROW_COUNT = 10
const FIXTURE_VIEWPORT_COUNT = 100
const SCROLL_VIEWPORT_COUNT = 3
const VIEWPORT_HEIGHT_PX = VIEWPORT_ROW_COUNT * COMMIT_ROW_HEIGHT_PX

beforeEach(() => {
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(VIEWPORT_HEIGHT_PX)
  vi.stubGlobal('ResizeObserver', class {
    observe = vi.fn()
    unobserve = vi.fn()
    disconnect = vi.fn()
  })
})

afterEach(() => {
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

function makeCommit(index: number): CommitNode {
  const sha = index.toString(16).padStart(40, '0')
  return {
    sha,
    parents: [],
    author: { name: 'DOM Test Author', email: 'dom@example.com', timestamp: 0, offsetMinutes: 0 },
    committer: { name: 'DOM Test Author', email: 'dom@example.com', timestamp: 0, offsetMinutes: 0 },
    summary: `Commit ${index}`,
    body: null,
  }
}

describe('CommitGraphList', () => {
  it('bounds rendered rows by the viewport and advances the first row on scroll', async () => {
    const commits = Array.from({ length: VIEWPORT_ROW_COUNT * FIXTURE_VIEWPORT_COUNT }, (_, index) => makeCommit(index))
    const wrapper = mount(CommitGraphList, {
      props: { commits, refNamesBySha: new Map<string, string[]>() },
      global: { stubs: { GcCommitGraphCanvas: true } },
    })
    await nextTick()

    const viewport = wrapper.get('div').element
    const visibleCount = Math.ceil(viewport.clientHeight / COMMIT_ROW_HEIGHT_PX)
    const windowBound = visibleCount + COMMIT_GRAPH_OVERSCAN_ROWS * 2
    expect(viewport.clientHeight).toBeGreaterThan(0)
    expect(commits.length).toBeGreaterThan(windowBound * SCROLL_VIEWPORT_COUNT)

    const initialRows = wrapper.findAllComponents(CommitGraphRow)
    expect(initialRows.length).toBeGreaterThan(0)
    expect(initialRows).toHaveLength(windowBound)
    expect(initialRows.length).toBeLessThan(commits.length)
    const initialCommit = wrapper.getComponent(CommitGraphRow).props('commit')
    const initialIndex = commits.findIndex((commit) => commit.sha === initialCommit.sha)
    expect(initialIndex).toBe(0)

    viewport.scrollTop = viewport.clientHeight * SCROLL_VIEWPORT_COUNT
    await wrapper.trigger('scroll')

    const expectedFirstIndex = Math.max(0, Math.floor(viewport.scrollTop / COMMIT_ROW_HEIGHT_PX) - COMMIT_GRAPH_OVERSCAN_ROWS)
    const scrolledRows = wrapper.findAllComponents(CommitGraphRow)
    expect(scrolledRows.length).toBeGreaterThan(0)
    expect(scrolledRows).toHaveLength(Math.min(windowBound, commits.length - expectedFirstIndex))
    expect(scrolledRows.length).toBeLessThan(commits.length)
    const firstRow = wrapper.getComponent(CommitGraphRow)
    const scrolledIndex = commits.findIndex((commit) => commit.sha === firstRow.props('commit').sha)
    expect(scrolledIndex).toBeGreaterThan(initialIndex)
    expect(scrolledIndex).toBe(expectedFirstIndex)
    expect(firstRow.attributes('style')).toContain(`top: ${expectedFirstIndex * COMMIT_ROW_HEIGHT_PX}px`)
  })
})
