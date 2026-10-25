import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'

import { diffFile, mixedHunk } from '@/components/molecules/__tests__/diffFixtures'
import GcDiffLine from '@/components/molecules/GcDiffLine.vue'
import GcVirtualDiff from '@/components/organisms/GcVirtualDiff.vue'
import GcRepositoryDiffPanel from '@/components/organisms/GcRepositoryDiffPanel.vue'
import { DIFF_COPY } from '@/constants/diff'
import { useSettingsStore } from '@/stores/settings'

const { getDiffContext, issueJobSequence } = vi.hoisted(() => ({ getDiffContext: vi.fn(), issueJobSequence: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: { getDiffContext, issueJobSequence } }))
enableAutoUnmount(afterEach)
beforeEach(() => {
  setActivePinia(createPinia())
  getDiffContext.mockReset()
  issueJobSequence.mockReset()
  issueJobSequence.mockResolvedValue({ status: 'ok', data: 1 })
})

const file = { ...diffFile, context: { id: 'a'.repeat(40), target: { kind: 'workdirToIndex' as const }, oldPathBytes: [97], newPathBytes: [97], oldLineCount: 30, newLineCount: 30 } }
const props = { file, path: 'after.ts', repoPath: '/inspected-worktree', comparison: 'Working tree to index', contextKey: 'repo-a', focused: false }

describe('repository diff context', () => {
  it.each(['notes.png', 'notes.svg'])('keeps text hunks visible for %s', async path => {
    const namedImage = { ...file, oldPath: path, newPath: path }
    expect(namedImage.hunks.length).toBeGreaterThan(0)
    const wrapper = mount(GcRepositoryDiffPanel, { props: { ...props, file: namedImage, path } })
    await flushPromises()
    expect(wrapper.findAllComponents(GcVirtualDiff)).toHaveLength(1)
    expect(wrapper.findAll('[data-diff-binary]')).toHaveLength(0)
  })
  it('reads the shared split layout', () => {
    expect(file.hunks.length).toBeGreaterThan(0)
    useSettingsStore().settings.diffLayout = 'split'
    const wrapper = mount(GcRepositoryDiffPanel, { props })
    expect(wrapper.getComponent(GcVirtualDiff).props('mode')).toBe('split')
    expect(wrapper.get('[aria-selected="true"]').text()).toBe('Split')
  })
  it('marks staging ready only after the selected diff is hydrated and mutation is idle', async () => {
    expect(file.hunks.length).toBeGreaterThan(0)
    const wrapper = mount(GcRepositoryDiffPanel, {
      props: { ...props, target: { kind: 'workdirToIndex' as const }, selectable: true, loading: true, selectionDisabled: true },
    })
    const readiness = () => wrapper.get('[data-ui="repo.diff"]').attributes('data-staging-ready')
    expect(readiness()).toBeUndefined()
    await wrapper.setProps({ loading: false })
    expect(readiness()).toBeUndefined()
    await wrapper.setProps({ selectionDisabled: false })
    expect(readiness()).toBe('workdirToIndex')
    await wrapper.setProps({ file: undefined, path: 'next.ts', loading: true })
    expect(readiness()).toBeUndefined()
    await wrapper.setProps({ file, loading: false })
    expect(readiness()).toBe('workdirToIndex')
    await wrapper.setProps({ target: { kind: 'indexToHead' as const } })
    expect(readiness()).toBe('indexToHead')
    await wrapper.setProps({ error: { code: 'diff', message: 'Comparison unavailable' } })
    expect(readiness()).toBeUndefined()
  })

  it('keeps the current viewport and text visible while refresh disables selection and editing', async () => {
    const wrapper = mount(GcRepositoryDiffPanel, {
      props: { ...props, selectable: true, editable: true, save: vi.fn() },
      slots: { actions: '<button data-mutation-action>Stage hunk</button>' },
    })
    const viewport = wrapper.get('.diff-viewport').element
    viewport.scrollTop = 96
    expect(wrapper.findAllComponents(GcDiffLine)).toHaveLength(mixedHunk.lines.length)
    expect(mixedHunk.lines.length).toBeGreaterThan(0)
    expect(wrapper.getComponent(GcVirtualDiff).props('selectionDisabled')).toBe(false)
    expect(wrapper.findAll('[data-mutation-action]').length).toBeGreaterThan(0)
    await wrapper.setProps({ loading: true })
    expect(wrapper.get('.diff-viewport').element).toBe(viewport)
    expect(viewport.scrollTop).toBe(96)
    expect(wrapper.text()).toContain('removed')
    expect(wrapper.find('[data-ui="repo.diff.refreshing"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="repo.diff.loading"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="repo.diff"]').attributes('aria-busy')).toBe('true')
    expect(wrapper.getComponent(GcVirtualDiff).props('selectionDisabled')).toBe(true)
    expect(wrapper.get('[data-ui="repo.diff.edit"]').attributes('disabled')).toBeDefined()
    expect(wrapper.find('[data-mutation-action]').exists()).toBe(false)
    await wrapper.setProps({ loading: false })
    expect(wrapper.get('.diff-viewport').element).toBe(viewport)
    expect(wrapper.getComponent(GcVirtualDiff).props('selectionDisabled')).toBe(false)
    expect(wrapper.get('[data-ui="repo.diff.edit"]').attributes('disabled')).toBeUndefined()
    expect(wrapper.findAll('[data-mutation-action]').length).toBeGreaterThan(0)
    expect(wrapper.find('[data-ui="repo.diff.refreshing"]').exists()).toBe(false)
  })

  it('omits inline loading when a new file selection has no retained body', async () => {
    const wrapper = mount(GcRepositoryDiffPanel, { props })
    await wrapper.setProps({ loading: true, file: undefined, path: 'another.ts' })
    expect(wrapper.findComponent(GcVirtualDiff).exists()).toBe(false)
    expect(wrapper.find('[data-ui="repo.diff.loading"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="repo.diff.refreshing"]').exists()).toBe(false)
    await wrapper.setProps({ loading: false, error: { code: 'diff', message: 'Comparison unavailable' } })
    expect(wrapper.text()).not.toContain('Comparison unavailable')
    expect(wrapper.text()).not.toContain(DIFF_COPY.empty)
    expect(wrapper.findComponent(GcVirtualDiff).exists()).toBe(false)
  })

  it('loads preceding source from the inspected worktree and hides only added context on Show less', async () => {
    getDiffContext.mockImplementation(async (_path, request) => ({ status: 'ok', data: Array.from({ length: request.count }, (_, index) => {
      const content = `actual source ${request.oldStart + index}\n`
      return { origin: 'context', oldLineno: request.oldStart + index, newLineno: request.newStart + index, content, rawContent: [...new TextEncoder().encode(content)] }
    }) }))
    const wrapper = mount(GcRepositoryDiffPanel, { props })
    expect(wrapper.findAllComponents(GcDiffLine)).toHaveLength(mixedHunk.lines.length)
    await wrapper.get('[data-context-up]').trigger('click')
    await flushPromises()
    expect(getDiffContext).toHaveBeenCalledWith('/inspected-worktree', { context: file.context, oldStart: 1, newStart: 1, count: 7 },
      expect.objectContaining({ queryKey: expect.stringContaining('diff-context:'), sequence: 1 }))
    expect(wrapper.findAllComponents(GcDiffLine)).toHaveLength(mixedHunk.lines.length + 7)
    expect(wrapper.text()).toContain('actual source 1')
    await wrapper.get('[data-ui="repo.diff.less-context"]').trigger('click')
    expect(wrapper.findAllComponents(GcDiffLine)).toHaveLength(mixedHunk.lines.length)
    expect(wrapper.text()).toContain('removed')
    expect(wrapper.text()).not.toContain('actual source 1')
  })
})
