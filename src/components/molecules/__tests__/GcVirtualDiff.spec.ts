import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { h, nextTick } from 'vue'

import GcDiffLine from '@/components/molecules/GcDiffLine.vue'
import GcVirtualDiff from '@/components/molecules/GcVirtualDiff.vue'
import { mixedHunk } from '@/components/molecules/__tests__/diffFixtures'
import { DIFF_ORIGINS } from '@/constants/diff'
import type { DiffContextGap } from '@/constants/diffContext'
import { DIFF_VIEWPORT, DIFF_VIEWPORT_COPY } from '@/constants/diffViewport'
import type { DiffHunk } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals() })

function largeHunk(): DiffHunk {
  return { ...mixedHunk, lines: Array.from({ length: 20_000 }, (_, index) => ({ ...mixedHunk.lines[0]!, content: `line ${index + 1}\n`, oldLineno: index + 1, newLineno: index + 1 })) }
}

describe('GcVirtualDiff', () => {
  it.each(['unified', 'split'] as const)('selects original changed-line indexes in %s mode without selecting expanded context', async (mode) => {
    const action = vi.fn()
    const gap: DiffContextGap = { id: 0, oldStart: 1, newStart: 1, count: 6, head: [], tail: [mixedHunk.lines[0]!], loading: false, error: null, allowUp: true, allowDown: false }
    const wrapper = mount(GcVirtualDiff, {
      props: { hunks: [mixedHunk], mode, gaps: [gap], selectable: true },
      slots: { actions: (props) => h('button', { onClick: () => action(props.selection), 'data-stage': '' }, 'Stage') },
    })
    const selectors = wrapper.findAll('[data-line-selection]')
    const changed = mixedHunk.lines.filter(line => line.origin !== 'context')
    expect(changed.length).toBeGreaterThan(0)
    expect(selectors).toHaveLength(changed.length)
    await wrapper.get('[data-line-selection="2"]').setValue(true)
    await wrapper.get('[data-stage]').trigger('click')
    expect(action).toHaveBeenLastCalledWith({ id: mixedHunk.selection!.id, lines: { kind: 'lines', lineIndices: [2] } })
    await wrapper.setProps({ mode: mode === 'split' ? 'unified' : 'split' })
    expect((wrapper.get('[data-line-selection="2"]').element as HTMLInputElement).checked).toBe(true)
    await wrapper.setProps({ hunks: [{ ...mixedHunk }] })
    expect((wrapper.get('[data-line-selection="2"]').element as HTMLInputElement).checked).toBe(false)
  })

  it('omits mutation selectors in read-only history and disables them while a mutation is pending', async () => {
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [mixedHunk] } })
    expect(wrapper.findAllComponents(GcDiffLine).length).toBeGreaterThan(0)
    expect(wrapper.find('[data-line-selection]').exists()).toBe(false)
    await wrapper.setProps({ selectable: true, selectionDisabled: true })
    const selectors = wrapper.findAll('[data-line-selection]')
    expect(selectors.length).toBeGreaterThan(0)
    for (const selector of selectors) expect(selector.attributes('disabled')).toBeDefined()
  })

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
      slots: { actions: ({ hunk }: { hunk: DiffHunk }) => h('button', { onClick: () => action(hunk), 'data-stage': '' }, 'Stage hunk') },
    })
    expect(wrapper.findAllComponents(GcDiffLine)).toHaveLength(mixedHunk.lines.length)
    expect(wrapper.find('script').exists()).toBe(false)
    expect(wrapper.text()).toContain('<script>unsafe()</script>')
    await wrapper.get('[data-stage]').trigger('click')
    expect(action).toHaveBeenCalledTimes(1)
    expect(action).toHaveBeenCalledWith(mixedHunk)
  })

  it('uses the same origin palette and exact source text in the two split halves', () => {
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [mixedHunk], mode: 'split' } })
    const cells = wrapper.findAll('[data-split-row] > div[data-origin]')
    expect(cells.length).toBeGreaterThan(0)
    for (const cell of cells) {
      const origin = cell.attributes('data-origin') as keyof typeof DIFF_ORIGINS
      for (const token of DIFF_ORIGINS[origin].classes.split(' ')) expect(cell.classes()).toContain(token)
    }
    const codes = wrapper.findAll('[data-split-row] code').map(code => code.element.textContent)
    for (const line of mixedHunk.lines) expect(codes).toContain(line.content)
    expect(wrapper.get('.diff-content').attributes('style')).not.toContain('min-width')
  })

  it('requests real context above and below while keeping changed lines and original staging selection visible', async () => {
    const action = vi.fn()
    const gap: DiffContextGap = { id: 0, oldStart: 1, newStart: 1, count: 7, head: [], tail: [], loading: false, error: null, allowUp: true, allowDown: true }
    const wrapper = mount(GcVirtualDiff, {
      props: { hunks: [mixedHunk], gaps: [gap] },
      slots: { actions: ({ hunk }: { hunk: DiffHunk }) => h('button', { onClick: () => action(hunk), 'data-stage': '' }, 'Stage hunk') },
    })
    expect(wrapper.findAllComponents(GcDiffLine)).toHaveLength(mixedHunk.lines.length)
    await wrapper.get('[data-context-up]').trigger('click')
    await wrapper.get('[data-context-down]').trigger('click')
    expect(wrapper.emitted('expandContext')).toEqual([[0, 'up'], [0, 'down']])
    expect(wrapper.findAllComponents(GcDiffLine)).toHaveLength(mixedHunk.lines.length)
    await wrapper.get('[data-stage]').trigger('click')
    expect(action).toHaveBeenCalledWith(mixedHunk)
  })

  it('renders fetched context in order and requests removal of only the extra lines', async () => {
    const line = { ...mixedHunk.lines[0]!, oldLineno: 7, newLineno: 7, content: 'actual preceding source\n' }
    const gap: DiffContextGap = { id: 0, oldStart: 1, newStart: 1, count: 6, head: [], tail: [line], loading: false, error: null, allowUp: true, allowDown: false }
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [mixedHunk], gaps: [gap] } })
    expect(wrapper.findAllComponents(GcDiffLine)[0]!.props('line')).toEqual(line)
    await wrapper.get('[data-context-less]').trigger('click')
    expect(wrapper.emitted('lessContext')).toEqual([[0]])
    await wrapper.setProps({ gaps: [{ ...gap, count: 7, tail: [] }] })
    expect(wrapper.findAllComponents(GcDiffLine)).toHaveLength(mixedHunk.lines.length)
    expect(wrapper.text()).toContain('removed')
    expect(wrapper.find('[data-context-less]').exists()).toBe(false)
  })

  it('measures wrapped split pairs and moves the following row below the tallest cell', async () => {
    const observers = installRowObservers()
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [mixedHunk], mode: 'split' } })
    await nextTick()
    const rows = wrapper.findAll('[data-split-row]')
    expect(rows.length).toBeGreaterThan(1)
    const first = rows[0]!.element
    vi.spyOn(first, 'getBoundingClientRect').mockReturnValue({ height: 120 } as DOMRect)
    observers.emit(first)
    await nextTick()
    expect(rows[1]!.attributes('style')).toContain(`top: ${DIFF_VIEWPORT.headerRows * DIFF_VIEWPORT.rowHeight + 120}px`)
    expect(wrapper.get('.diff-content').attributes('style')).toContain(`height: ${(rows.length + DIFF_VIEWPORT.headerRows - 1) * DIFF_VIEWPORT.rowHeight + 120}px`)
    wrapper.unmount()
    expect(observers.instances.length).toBeGreaterThan(0)
    for (const observer of observers.instances) expect(observer.disconnect).toHaveBeenCalled()
  })

  it('anchors a scrolled line when an overscanned line above it grows', async () => {
    const observers = installRowObservers()
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [largeHunk()] } })
    await nextTick()
    const viewport = wrapper.get('.diff-viewport')
    viewport.element.scrollTop = DIFF_VIEWPORT.rowHeight * 100
    await viewport.trigger('scroll')
    const preceding = wrapper.get('[data-row-index="99"]').element
    vi.spyOn(preceding, 'getBoundingClientRect').mockReturnValue({ height: 96 } as DOMRect)
    observers.emit(preceding)
    await nextTick()
    expect(viewport.element.scrollTop).toBe(DIFF_VIEWPORT.rowHeight * 100 + 72)
    expect(wrapper.get('[data-row-index="100"]').attributes('style')).toContain(`top: ${viewport.element.scrollTop}px`)
    expect(wrapper.findAllComponents(GcDiffLine).length).toBeLessThan(100)
  })

  it('pins nothing until the hunk header scrolls above the viewport top, then pins exactly one header', async () => {
    const second: DiffHunk = { ...mixedHunk, header: '@@ -40,3 +40,3 @@', oldStart: 40, newStart: 40 }
    const hunks = [mixedHunk, second]
    expect(hunks.length).toBeGreaterThanOrEqual(DIFF_VIEWPORT.stickyMinimumHunks)
    const wrapper = mount(GcVirtualDiff, { props: { hunks } })
    await nextTick()
    expect(wrapper.find('[data-diff-sticky]').exists()).toBe(false)
    expect(wrapper.findAll('.hunk-header')).toHaveLength(hunks.length)

    const rowsPerHunk = DIFF_VIEWPORT.headerRows + mixedHunk.lines.length
    expect(rowsPerHunk).toBeGreaterThan(DIFF_VIEWPORT.headerRows)
    const viewport = wrapper.get('.diff-viewport')
    viewport.element.scrollTop = DIFF_VIEWPORT.rowHeight * rowsPerHunk + DIFF_VIEWPORT.rowHeight
    await viewport.trigger('scroll')

    const pinned = wrapper.findAll('[data-diff-sticky]')
    expect(pinned).toHaveLength(1)
    expect(pinned[0]!.text()).toBe(second.header)
    expect(pinned[0]!.attributes('style')).toContain(`top: ${viewport.element.scrollTop}px`)
    expect(wrapper.findAll('[data-diff-sticky][data-row-index]')).toHaveLength(0)
  })

  it('never pins inside a viewport holding fewer hunks than the sticky minimum', async () => {
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [largeHunk()] } })
    await nextTick()
    expect(DIFF_VIEWPORT.stickyMinimumHunks).toBeGreaterThan(1)
    expect(wrapper.find('[data-diff-sticky]').exists()).toBe(false)
    const viewport = wrapper.get('.diff-viewport')
    viewport.element.scrollTop = DIFF_VIEWPORT.rowHeight * DIFF_VIEWPORT.overscanRows * 4
    await viewport.trigger('scroll')
    expect(wrapper.find('[data-diff-sticky]').exists()).toBe(false)
  })

  it('offsets the first diff row below the hunk header row so nothing is covered at rest', async () => {
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [mixedHunk] } })
    await nextTick()
    const headerHeight = DIFF_VIEWPORT.headerRows * DIFF_VIEWPORT.rowHeight
    expect(wrapper.get('[data-diff-hunk]').attributes('style')).toContain('top: 0px')
    const firstLineTop = wrapper.get('[data-row-index="1"]').attributes('style')
    expect(firstLineTop).toContain(`top: ${headerHeight}px`)
    expect(headerHeight).toBeGreaterThan(0)
  })

  it.each(['unified', 'split'] as const)('marks the line being commented on in %s mode', async (mode) => {
    const active = mixedHunk.lines.find((line) => line.origin === 'addition')
    if (active === undefined) throw new Error('expected the fixture to contain an added line')
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [mixedHunk], mode, activeLine: active } })
    await nextTick()
    const marked = wrapper.findAll('.active-line')
    expect(marked).toHaveLength(1)
    expect(marked.at(0)?.text()).toContain(active.content.trim())
    await wrapper.setProps({ activeLine: null })
    expect(wrapper.findAll('.active-line')).toHaveLength(0)
  })
})


function installRowObservers() {
  const instances: TestObserver[] = []
  class TestObserver {
    readonly targets = new Set<Element>()
    readonly disconnect = vi.fn(() => this.targets.clear())
    constructor(readonly callback: ResizeObserverCallback) { instances.push(this) }
    observe(target: Element): void { this.targets.add(target) }
    unobserve(target: Element): void { this.targets.delete(target) }
  }
  vi.stubGlobal('ResizeObserver', TestObserver)
  return {
    instances,
    emit(target: Element): void {
      const matching = instances.filter(observer => observer.targets.has(target))
      expect(matching.length).toBeGreaterThan(0)
      for (const observer of matching) observer.callback([{ target } as ResizeObserverEntry], observer as unknown as ResizeObserver)
    },
  }
}
