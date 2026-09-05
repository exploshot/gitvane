import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { diffFile, mixedHunk } from '@/components/molecules/__tests__/diffFixtures'
import GcDiffLine from '@/components/molecules/GcDiffLine.vue'
import GcRepositoryDiffPanel from '@/components/organisms/GcRepositoryDiffPanel.vue'

const { getDiffContext } = vi.hoisted(() => ({ getDiffContext: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: { getDiffContext } }))
enableAutoUnmount(afterEach)
beforeEach(() => { getDiffContext.mockReset() })

const file = { ...diffFile, context: { id: 'a'.repeat(40), target: { kind: 'workdirToIndex' as const }, oldPathBytes: [97], newPathBytes: [97], oldLineCount: 30, newLineCount: 30 } }
const props = { file, path: 'after.ts', repoPath: '/inspected-worktree', comparison: 'Working tree to index', contextKey: 'repo-a', focused: false }

describe('repository diff context', () => {
  it('loads preceding source from the inspected worktree and hides only added context on Show less', async () => {
    getDiffContext.mockImplementation(async (_path, request) => ({ status: 'ok', data: Array.from({ length: request.count }, (_, index) => {
      const content = `actual source ${request.oldStart + index}\n`
      return { origin: 'context', oldLineno: request.oldStart + index, newLineno: request.newStart + index, content, rawContent: [...new TextEncoder().encode(content)] }
    }) }))
    const wrapper = mount(GcRepositoryDiffPanel, { props })
    expect(wrapper.findAllComponents(GcDiffLine)).toHaveLength(mixedHunk.lines.length)
    await wrapper.get('[data-context-up]').trigger('click')
    await flushPromises()
    expect(getDiffContext).toHaveBeenCalledWith('/inspected-worktree', { context: file.context, oldStart: 1, newStart: 1, count: 7 })
    expect(wrapper.findAllComponents(GcDiffLine)).toHaveLength(mixedHunk.lines.length + 7)
    expect(wrapper.text()).toContain('actual source 1')
    await wrapper.get('[data-ui="repo.diff.less-context"]').trigger('click')
    expect(wrapper.findAllComponents(GcDiffLine)).toHaveLength(mixedHunk.lines.length)
    expect(wrapper.text()).toContain('removed')
    expect(wrapper.text()).not.toContain('actual source 1')
  })
})
