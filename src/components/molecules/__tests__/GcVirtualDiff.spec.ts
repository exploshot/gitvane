import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { h, nextTick } from 'vue'

import GcDiffLine from '@/components/molecules/GcDiffLine.vue'
import GcVirtualDiff from '@/components/molecules/GcVirtualDiff.vue'
import { mixedHunk } from '@/components/molecules/__tests__/diffFixtures'
import { DIFF_VIEWPORT, DIFF_VIEWPORT_COPY } from '@/constants/diffViewport'
import type { DiffHunk } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)
afterEach(() => vi.useRealTimers())

function largeHunk(): DiffHunk {
  return { ...mixedHunk, lines: Array.from({ length: 20_000 }, (_, index) => ({ ...mixedHunk.lines[0]!, content: `line ${index + 1}\n`, oldLineno: index + 1, newLineno: index + 1 })) }
}

describe('GcVirtualDiff', () => {
  it('keeps vertical and horizontal position when the same file and comparison refresh', async () => {
    const hunk = largeHunk()
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [hunk], contextKey: 'repo/file/workdir' } })
    const viewport = wrapper.get('.diff-viewport')
    viewport.element.scrollTop = DIFF_VIEWPORT.rowHeight * 100
    viewport.element.scrollLeft = 120
    await viewport.trigger('scroll')
    const previousLines = wrapper.findAllComponents(GcDiffLine)
    expect(previousLines.length).toBeGreaterThan(0)
    await wrapper.setProps({ hunks: [{ ...hunk, lines: hunk.lines.slice() }] })
    expect(viewport.element.scrollTop).toBe(DIFF_VIEWPORT.rowHeight * 100)
    expect(viewport.element.scrollLeft).toBe(120)
    expect(wrapper.findAllComponents(GcDiffLine).map(line => line.props('line').newLineno))
      .toEqual(previousLines.map(line => line.props('line').newLineno))
  })

  it('clamps preserved position to the end when the refreshed file becomes shorter', async () => {
    const hunk = largeHunk()
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [hunk], contextKey: 'same-file' } })
    const viewport = wrapper.get('.diff-viewport')
    viewport.element.scrollTop = DIFF_VIEWPORT.rowHeight * 100
    await viewport.trigger('scroll')
    const lines = hunk.lines.slice(0, 30)
    await wrapper.setProps({ hunks: [{ ...hunk, lines }] })
    expect(lines.length).toBeGreaterThan(0)
    expect(viewport.element.scrollTop).toBe((lines.length + DIFF_VIEWPORT.headerRows) * DIFF_VIEWPORT.rowHeight - DIFF_VIEWPORT.initialHeight)
    expect(wrapper.text()).toContain(lines.at(-1)!.content.trim())
  })

  it.each(['context', 'mode'] as const)('resets both scroll axes on an explicit %s change', async (change) => {
    vi.useFakeTimers()
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [largeHunk()], contextKey: 'first-file' } })
    const viewport = wrapper.get('.diff-viewport')
    viewport.element.scrollTop = DIFF_VIEWPORT.rowHeight * 100
    viewport.element.scrollLeft = 120
    await viewport.trigger('scroll')
    await wrapper.setProps(change === 'context' ? { contextKey: 'second-file' } : { mode: 'split' })
    await vi.runAllTimersAsync()
    await nextTick()
    expect(viewport.element.scrollTop).toBe(0)
    expect(viewport.element.scrollLeft).toBe(0)
  })

  it('retains the indexed scroll extent while a same-context split refresh prepares', async () => {
    vi.useFakeTimers()
    const hunk = largeHunk()
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [hunk], mode: 'split', contextKey: 'same-file' } })
    await vi.runAllTimersAsync()
    await nextTick()
    const viewport = wrapper.get('.diff-viewport')
    viewport.element.scrollTop = DIFF_VIEWPORT.rowHeight * 100
    await viewport.trigger('scroll')
    const extent = wrapper.get('.diff-content').attributes('style')
    await wrapper.setProps({ hunks: [{ ...hunk, lines: hunk.lines.slice() }] })
    expect(wrapper.find('[role="status"]').exists()).toBe(true)
    expect(wrapper.findAll('[data-split-row]').length).toBeGreaterThan(0)
    expect(wrapper.get('.diff-content').attributes('style')).toBe(extent)
    expect(viewport.element.scrollTop).toBe(DIFF_VIEWPORT.rowHeight * 100)
    await vi.runAllTimersAsync()
    await nextTick()
    expect(viewport.element.scrollTop).toBe(DIFF_VIEWPORT.rowHeight * 100)
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
  })

  it('bounds mounted lines while allowing scrolling through the final source line', async () => {
    const hunk = largeHunk()
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [hunk] } })
    const lines = wrapper.findAllComponents(GcDiffLine)
    expect(lines.length).toBeGreaterThan(0)
    expect(lines.length).toBeLessThan(DIFF_VIEWPORT.initialHeight / DIFF_VIEWPORT.rowHeight + DIFF_VIEWPORT.overscanRows)
    const totalHeight = (hunk.lines.length + DIFF_VIEWPORT.headerRows) * DIFF_VIEWPORT.rowHeight
    expect(wrapper.get('.diff-content').attributes('style')).toContain(`height: ${totalHeight}px`)
    const viewport = wrapper.get('.diff-viewport')
    viewport.element.scrollTop = totalHeight - DIFF_VIEWPORT.initialHeight
    await viewport.trigger('scroll')
    expect(wrapper.findAllComponents(GcDiffLine).length).toBeGreaterThan(0)
    expect(wrapper.text()).toContain(hunk.lines.at(-1)!.content.trim())
    expect(wrapper.findAllComponents(GcDiffLine).length).toBeLessThan(hunk.lines.length)
  })

  it('yields during large split indexing and discards an older file after selection changes', async () => {
    vi.useFakeTimers()
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [largeHunk()], mode: 'split' } })
    expect(wrapper.get('[role="status"]').text()).toBe(DIFF_VIEWPORT_COPY.preparing)
    expect(wrapper.findAll('[data-split-row]')).toHaveLength(0)
    await wrapper.setProps({ hunks: [mixedHunk], mode: 'unified' })
    await vi.runAllTimersAsync()
    await nextTick()
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
    expect(wrapper.findAllComponents(GcDiffLine)).toHaveLength(mixedHunk.lines.length)
    expect(wrapper.text()).toContain('removed')
    expect(wrapper.text()).not.toContain('line 20000')
  })

  it('finishes split indexing and exposes the last paired line', async () => {
    vi.useFakeTimers()
    const hunk = largeHunk()
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [hunk], mode: 'split' } })
    await vi.runAllTimersAsync()
    await nextTick()
    const viewport = wrapper.get('.diff-viewport')
    viewport.element.scrollTop = (hunk.lines.length + DIFF_VIEWPORT.headerRows) * DIFF_VIEWPORT.rowHeight - DIFF_VIEWPORT.initialHeight
    await viewport.trigger('scroll')
    const rows = wrapper.findAll('[data-split-row]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows.length).toBeLessThan(hunk.lines.length)
    expect(rows.at(-1)!.text()).toContain(hunk.lines.at(-1)!.content.trim())
  })

  it('keeps escaped content and passes the original hunk to staging controls', async () => {
    const action = vi.fn()
    const wrapper = mount(GcVirtualDiff, {
      props: { hunks: [mixedHunk] },
      slots: { actions: ({ hunk }: { hunk: DiffHunk }) => h('button', { onClick: () => action(hunk) }, 'Stage hunk') },
    })
    expect(wrapper.findAllComponents(GcDiffLine)).toHaveLength(mixedHunk.lines.length)
    expect(wrapper.find('script').exists()).toBe(false)
    expect(wrapper.text()).toContain('<script>unsafe()</script>')
    await wrapper.get('button').trigger('click')
    expect(action).toHaveBeenCalledTimes(1)
    expect(action).toHaveBeenCalledWith(mixedHunk)
  })
})
