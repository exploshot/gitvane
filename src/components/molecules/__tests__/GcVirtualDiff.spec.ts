import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { h, nextTick } from 'vue'
import { parse as parseCss } from 'postcss'
import { parse as parseSfc } from 'vue/compiler-sfc'

import GcDiffLine from '@/components/molecules/GcDiffLine.vue'
import GcVirtualDiff from '@/components/organisms/GcVirtualDiff.vue'
import { mixedHunk } from '@/components/molecules/__tests__/diffFixtures'
import { dependencyLineKey, dependencySegments, DEPENDENCY_DECORATION_LIMITS, DEPENDENCY_STATUS_COPY } from '@/constants/dependencyInsights'
import type { DecorationSpan, DependencyDecorations } from '@/constants/dependencyInsights'
import type { AdvisoryFreshness } from '@/types/generated/bindings'
import { DIFF_COPY, DIFF_ORIGINS } from '@/constants/diff'
import type { DiffContextGap } from '@/constants/diffContext'
import { DIFF_CONTEXT_COPY, contextControlLabel } from '@/constants/diffContext'
import { DIFF_VIEWPORT, DIFF_VIEWPORT_COPY } from '@/constants/diffViewport'
import { VIEW_STATE_SELECTORS } from '@/constants/worktreeViewPersistence'
import type { DiffHunk, DiffLine, DiffSide } from '@/types/generated/bindings'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { BACKGROUND_TASK_JOB_POLL_MS } from '@/constants/backgroundTasks'
import { TRANSIENT_ERROR_CODE } from '@/utils/transientErrors'
import { commands as ipcCommands } from '@/api/ipcCommands'

enableAutoUnmount(afterEach)
beforeEach(() => setActivePinia(createPinia()))
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals() })

function largeHunk(): DiffHunk {
  return { ...mixedHunk, oldStart: 1, oldLines: 20_000, newStart: 1, newLines: 20_000, lines: Array.from({ length: 20_000 }, (_, index) => ({ ...mixedHunk.lines[0]!, content: `line ${index + 1}\n`, oldLineno: index + 1, newLineno: index + 1 })) }
}

function scrollableHunks(): DiffHunk[] {
  return [10, 100].map(start => ({
    ...mixedHunk,
    header: `@@ -${start},40 +${start},40 @@`,
    oldStart: start,
    newStart: start,
    oldLines: 40,
    newLines: 40,
    lines: Array.from({ length: 40 }, (_, index) => ({
      ...mixedHunk.lines[0]!,
      origin: 'context' as const,
      content: `line ${start + index}\n`,
      oldLineno: start + index,
      newLineno: start + index,
    })),
  }))
}

function withoutVueScope(element: Element): string {
  const clone = element.cloneNode(true) as Element
  for (const node of [clone, ...clone.querySelectorAll('*')]) {
    for (const name of node.getAttributeNames()) {
      if (name.startsWith('data-v-')) node.removeAttribute(name)
    }
  }
  return clone.outerHTML
}

describe('GcVirtualDiff', () => {
  it('lets an external diff pane own vertical scrolling', () => {
    const { descriptor } = parseSfc(readFileSync(resolve('src/components/organisms/GcVirtualDiff.vue'), 'utf8'))
    expect(descriptor.styles.length).toBeGreaterThan(0)
    const styles = parseCss(descriptor.styles.map(style => style.content).join('\n'))
    const declarations: string[] = []
    styles.walkRules('.external', rule => rule.walkDecls('overflow-y', declaration => { declarations.push(declaration.value) }))
    expect(declarations.length).toBeGreaterThan(0)
    expect(declarations).toEqual(['hidden'])
  })
  it('wraps split code within each side while keeping line numbers fixed', () => {
    const { descriptor } = parseSfc(readFileSync(resolve('src/components/organisms/GcVirtualDiff.vue'), 'utf8'))
    expect(descriptor.styles.length).toBeGreaterThan(0)
    const styles = parseCss(descriptor.styles.map(style => style.content).join('\n'))
    const rules = new Map<string, Map<string, string>>()
    styles.walkRules(rule => {
      if (rule.selector !== '.split-row code' && rule.selector !== '.line-number') return
      const declarations = new Map<string, string>()
      rule.walkDecls(declaration => { declarations.set(declaration.prop, declaration.value) })
      rules.set(rule.selector, declarations)
    })
    expect(rules.get('.split-row code')?.get('white-space')).toBe('pre-wrap')
    expect(rules.get('.split-row code')?.get('overflow-wrap')).toBe('anywhere')
    expect(rules.get('.line-number')?.get('flex')).toBe('none')
  })

  it.each(['unified', 'split'] as const)('gives every %s review gutter button a 24 px target', async (mode) => {
    const wrapper = mount(GcVirtualDiff, {
      props: { hunks: [mixedHunk], mode },
      slots: { 'line-affordance': ({ line, side }: { line: DiffLine; side: DiffSide }) => h('button', {
        class: 'line-comment-affordance',
        'data-side': side,
        'aria-label': `Comment on ${side} line ${side === 'old' ? line.oldLineno : line.newLineno}`,
      }) },
    })
    await nextTick()
    const buttons = wrapper.findAll('button.line-comment-affordance')
    const expectedTargets = mixedHunk.lines.length
      + (mode === 'split' ? mixedHunk.lines.filter(line => line.origin === 'context').length : 0)
    expect(expectedTargets).toBeGreaterThan(0)
    expect(buttons).toHaveLength(expectedTargets)
    expect(buttons.map(button => button.attributes('data-side'))).toEqual(mode === 'unified'
      ? ['new', 'old', 'new', 'new']
      : ['old', 'new', 'old', 'new', 'old', 'new'])
    expect(buttons.map(button => button.attributes('aria-label'))).toEqual(mode === 'unified'
      ? ['Comment on new line 8', 'Comment on old line 9', 'Comment on new line 9', 'Comment on new line 10']
      : ['Comment on old line 8', 'Comment on new line 8', 'Comment on old line 9', 'Comment on new line 9', 'Comment on old line 10', 'Comment on new line 10'])

    const { descriptor } = parseSfc(readFileSync(resolve('src/components/organisms/GcVirtualDiff.vue'), 'utf8'))
    expect(descriptor.styles.length).toBeGreaterThan(0)
    const styles = parseCss(descriptor.styles.map(style => style.content).join('\n'))
    const selector = mode === 'unified' ? '.diff-line :deep(.line-comment-affordance)' : '.split-row :deep(.line-comment-affordance)'
    const dimensions = new Map<string, string>()
    styles.walkRules(rule => {
      if (!rule.selectors.includes(selector)) return
      rule.walkDecls(declaration => { dimensions.set(declaration.prop, declaration.value) })
    })
    expect(dimensions.get('width')).toBe('var(--gc-size-24)')
    expect(dimensions.get('height')).toBe('var(--gc-size-24)')
    const tokens = parseCss(readFileSync(resolve('src/styles/tokens.css'), 'utf8'))
    const sizes: string[] = []
    tokens.walkDecls('--gc-size-24', declaration => { sizes.push(declaration.value) })
    expect(sizes).toEqual(['24px'])
  })

  it('waits for the context submission signal before polling an observed gap job', async () => {
    vi.useFakeTimers()
    const job = { queryKey: 'context-gap', sequence: 1 }
    const getJobProgress = vi.spyOn(ipcCommands, 'getJobProgress').mockResolvedValue({ status: 'ok', data: {
      job, phase: { kind: 'running' }, completedUnits: 1, totalUnits: 2,
    } })
    const tasks = useBackgroundTasksStore()
    const submitted = vi.spyOn(tasks, 'submitted')
    const gap: DiffContextGap = { id: 0, oldStart: 1, newStart: 1, count: 7, head: [], tail: [],
      loading: true, job, submitted: false, error: null, allowUp: true, allowDown: false }
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [mixedHunk], contextKey: 'context-submission', gaps: [gap] } })
    expect(tasks.tasks.filter(task => task.subject === DIFF_CONTEXT_COPY.loading)).toHaveLength(1)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(submitted).not.toHaveBeenCalled()
    expect(getJobProgress).not.toHaveBeenCalled()
    await wrapper.setProps({ gaps: [{ ...gap, submitted: true }] })
    expect(submitted).toHaveBeenCalledOnce()
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(getJobProgress).toHaveBeenCalledWith(job)
    await wrapper.setProps({ gaps: [{ ...gap, loading: false, submitted: true }] })
  })

  it('tracks concurrent context gaps separately and fails only the rejected read', async () => {
    const tasks = useBackgroundTasksStore()
    const fail = vi.spyOn(tasks, 'fail')
    const settle = vi.spyOn(tasks, 'settle')
    const gap: DiffContextGap = { id: 0, oldStart: 1, newStart: 1, count: 7, head: [], tail: [],
      loading: true, error: null, allowUp: true, allowDown: false }
    const other: DiffContextGap = { ...gap, id: 1, oldStart: 10, newStart: 10 }
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [mixedHunk], contextKey: 'selected-file', gaps: [gap, other] } })
    const reads = () => tasks.tasks.filter(task => task.subject === DIFF_CONTEXT_COPY.loading)
    expect(reads()).toHaveLength(2)
    const failedId = reads().find(task => task.identityKey === JSON.stringify(['selected-file', gap.id]))?.id
    const completedId = reads().find(task => task.identityKey === JSON.stringify(['selected-file', other.id]))?.id
    expect(failedId).toBeDefined()
    expect(completedId).toBeDefined()
    await wrapper.setProps({ gaps: [{ ...gap, loading: false, error: 'Context unavailable' }, other] })
    expect(fail).toHaveBeenCalledWith(failedId, 'Context unavailable', null, true,
      undefined, false, undefined, false)
    expect(settle).not.toHaveBeenCalledWith(failedId)
    expect(reads().map(task => task.id)).toEqual([completedId])
    await wrapper.setProps({ gaps: [{ ...gap, loading: false, error: 'Context unavailable' }, { ...other, loading: false }] })
    expect(settle).toHaveBeenCalledWith(completedId)
    expect(reads()).toHaveLength(0)
  })

  it('forwards an exhausted context code from the gap to one typed Message', async () => {
    const tasks = useBackgroundTasksStore()
    const gap: DiffContextGap = { id: 0, oldStart: 1, newStart: 1, count: 7, head: [], tail: [],
      loading: true, job: null, submitted: false, error: null, errorCode: null, allowUp: true, allowDown: false }
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [mixedHunk], contextKey: 'busy-context', gaps: [gap] } })
    expect(tasks.tasks.filter(task => task.subject === DIFF_CONTEXT_COPY.loading)).toMatchObject([{ phase: 'queued' }])
    expect(useMessagesStore().items).toHaveLength(0)
    await wrapper.setProps({ gaps: [{ ...gap, loading: false, error: 'queue is full',
      errorCode: TRANSIENT_ERROR_CODE.schedulerSaturated }] })
    expect(tasks.tasks.filter(task => task.subject === DIFF_CONTEXT_COPY.loading)).toHaveLength(0)
    expect(tasks.failures.filter(task => task.subject === DIFF_CONTEXT_COPY.loading)).toHaveLength(1)
    expect(useMessagesStore().items).toMatchObject([{
      failure: { code: TRANSIENT_ERROR_CODE.schedulerSaturated }, count: 1,
    }])
    expect(useMessagesStore().items).toHaveLength(1)
  })

  it('undecorated_line_text_is_identical_to_the_plain_path', async () => {
    const modes: ('unified' | 'split')[] = ['unified', 'split']
    expect(mixedHunk.lines.length).toBeGreaterThan(0)
    for (const mode of modes) {
      const wrapper = mount(GcVirtualDiff, { props: { hunks: [mixedHunk], mode } })
      const original = wrapper.element.outerHTML
      const codes = wrapper.findAll('code')
      expect(codes.length).toBeGreaterThan(0)
      for (const code of codes) {
        expect(code.element.childNodes.length).toBeLessThanOrEqual(1)
        expect(code.element.innerHTML).toBe(code.element.textContent?.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;'))
      }
      await wrapper.setProps({ hunks: [{ ...mixedHunk, lines: [...mixedHunk.lines] }] })
      expect(wrapper.element.outerHTML).toBe(original)
    }
    for (const line of mixedHunk.lines) {
      const wrapper = mount(GcDiffLine, { props: { line } })
      const expected = document.createElement('div')
      expected.setAttribute('data-origin', line.origin)
      expected.className = `${DIFF_ORIGINS[line.origin].classes} diff-line-body flex min-w-0 font-mono text-gc-12 leading-gc-body`
      const fields = [
        { label: DIFF_COPY.oldLine, data: 'data-old-line', classes: 'diff-gutter shrink-0 select-none px-gc-6 text-right text-tx3', text: line.oldLineno },
        { label: DIFF_COPY.newLine, data: 'data-new-line', classes: 'diff-gutter shrink-0 select-none px-gc-6 text-right text-tx3', text: line.newLineno },
        { label: DIFF_COPY.origins[line.origin], data: 'data-origin-marker', classes: 'w-gc-20 shrink-0 select-none whitespace-pre text-center', text: DIFF_ORIGINS[line.origin].marker },
      ]
      for (const field of fields) {
        const span = document.createElement('span')
        span.setAttribute('aria-label', field.label)
        span.setAttribute(field.data, '')
        span.className = field.classes
        span.textContent = field.text === null ? '' : String(field.text)
        expected.append(span)
      }
      const code = document.createElement('code')
      code.setAttribute('data-content', '')
      code.className = 'diff-code min-w-0 flex-1 whitespace-pre-wrap break-words pr-gc-12'
      code.setAttribute('style', '--gc-diff-wrap-indent: 0ch;')
      code.textContent = line.content
      expected.append(code)
      expect(withoutVueScope(wrapper.element)).toBe(expected.outerHTML)
    }
  })

  it('decorated_spans_render_only_when_decorations_are_supplied', async () => {
    const modes: ('unified' | 'split')[] = ['unified', 'split']
    for (const mode of modes) {
      const line = mixedHunk.lines[1]!
      const decoration = dependencyDecoration(line.content)
      const wrapper = mount(GcVirtualDiff, { props: { hunks: [mixedHunk], mode } })
      const original = wrapper.element.outerHTML
      expect(wrapper.findAll('code').length).toBeGreaterThan(0)
      expect(wrapper.find('[data-dependency-token]').exists()).toBe(false)
      const decorations: DependencyDecorations = new Map([[dependencyLineKey(line), [decoration]]])
      await wrapper.setProps({ decorations })
      const token = wrapper.get('[data-dependency-token]')
      expect(token.text()).toBe('removed')
      expect(token.attributes('data-dependency-name')).toBe('removed')
      expect(token.element.parentElement?.textContent).toBe(line.content)
      await token.trigger('mouseenter')
      await token.trigger('focus')
      await token.trigger('keydown', { key: 'ArrowDown' })
      await token.trigger('click')
      const events = wrapper.emitted('dependencyInteraction')
      expect(events?.length).toBe(4)
      expect(events?.[0]?.[0]).toMatchObject({ decoration, anchor: token.element })
      await wrapper.setProps({ decorations: undefined })
      expect(wrapper.element.outerHTML).toBe(original)
      await wrapper.setProps({ decorations: new Map() })
      expect(wrapper.element.outerHTML).toBe(original)
    }
  })

  it('decoration_survives_row_recycling_at_the_same_index', async () => {
    const modes: ('unified' | 'split')[] = ['unified', 'split']
    for (const mode of modes) {
      const line = mixedHunk.lines[1]!
      const original = dependencyDecoration(line.content)
      const wrapper = mount(GcVirtualDiff, { props: { hunks: [mixedHunk], mode, decorations: new Map([[dependencyLineKey(line), [original]]]) } })
      const before = wrapper.get('[data-dependency-token]').element.closest('[data-row-index]')
      const replacement = { ...line, content: 'changed\n' }
      const next = { ...dependencyDecoration(replacement.content), identity: { ...original.identity, name: 'changed' } }
      const hunks = [{ ...mixedHunk, lines: mixedHunk.lines.map(item => item === line ? replacement : item) }]
      await wrapper.setProps({ hunks })
      expect(wrapper.findAll('code').length).toBeGreaterThan(0)
      expect(wrapper.find('[data-dependency-token]').exists()).toBe(false)
      await wrapper.setProps({ decorations: new Map([[dependencyLineKey(replacement), [next]]]) })
      const token = wrapper.get('[data-dependency-token]')
      expect(token.element.closest('[data-row-index]')).toBe(before)
      expect(token.text()).toBe('changed')
      await token.trigger('click')
      expect(wrapper.emitted('dependencyInteraction')?.[0]?.[0]).toMatchObject({ decoration: next, anchor: token.element })
    }
  })

  it('never_uses_green_for_uncertain_decoration_states', async () => {
    const line = mixedHunk.lines[1]!
    const decoration = dependencyDecoration(line.content)
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [mixedHunk] } })
    const statuses: DecorationSpan['status'][] = ['clear', 'vulnerable', 'unknown', 'unsupported', 'stale', 'offline', 'failed', 'loading', undefined]
    const freshnesses: (AdvisoryFreshness | undefined)[] = ['fresh', 'stale', 'absent', 'invalid', undefined]
    let inspected = 0
    for (const status of statuses) {
      for (const freshness of freshnesses) {
        await wrapper.setProps({ decorations: new Map([[dependencyLineKey(line), [{ ...decoration, status, freshness }]]]) })
        const token = wrapper.get('[data-dependency-token]')
        expect(token.classes().includes('text-green')).toBe(status === 'clear' && freshness === 'fresh')
        expect(token.attributes('aria-label')).toContain(decoration.identity.name)
        inspected += 1
      }
    }
    expect(inspected).toBeGreaterThan(Object.keys(DEPENDENCY_STATUS_COPY).length)
  })

  it('validates_utf8_boundaries_overlap_stale_content_and_decoration_budgets', () => {
    const line = { ...mixedHunk.lines[1]!, content: 'é🙂removed\n' }
    const decoration = { ...dependencyDecoration(line.content), span: { byteStart: 106, byteEnd: 113, line: 9, column: 7 } }
    expect(dependencySegments(line, new Map([[dependencyLineKey(line), [decoration]]]))?.map(segment => segment.text)).toEqual(['é🙂', 'removed', '\n'])
    const invalid: DecorationSpan[][] = [
      [{ ...decoration, span: { ...decoration.span, byteStart: 101 } }],
      [{ ...decoration, span: { ...decoration.span, byteEnd: 999 } }],
      [{ ...decoration, content: 'stale' }],
      [{ ...decoration, span: { ...decoration.span, line: 10 } }],
      [decoration, decoration],
      Array.from({ length: DEPENDENCY_DECORATION_LIMITS.spansPerLine + 1 }, () => decoration),
    ]
    let rejected = 0
    for (const spans of invalid) {
      expect(dependencySegments(line, new Map([[dependencyLineKey(line), spans]]))).toBeNull()
      rejected += 1
    }
    expect(rejected).toBeGreaterThan(1)
  })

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

  it('places split line actions beneath their old or new side', () => {
    const wrapper = mount(GcVirtualDiff, {
      props: { hunks: [mixedHunk], mode: 'split' },
      slots: {
        'line-actions': ({ line }) => line === null
          ? undefined
          : h('span', { 'data-action-origin': line.origin }, line.content),
      },
    })

    const deletion = wrapper.get('[data-action-origin="deletion"]')
    const addition = wrapper.get('[data-action-origin="addition"]')
    expect(deletion.element.parentElement?.classList).toContain('split-row-actions--old')
    expect(addition.element.parentElement?.classList).toContain('split-row-actions--new')
    for (const context of wrapper.findAll('[data-action-origin="context"]')) {
      expect(context.element.parentElement?.classList).toContain('split-row-actions--new')
    }
  })

  it('highlights a review anchor without outlining every selected row', () => {
    const wrapper = mount(GcVirtualDiff, {
      props: {
        hunks: [mixedHunk],
        selectedAnchor: {
          filePath: 'after.ts', side: 'new', lineStart: 9, lineEnd: 9,
          baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40),
          contextHash: 'c'.repeat(64), targetHash: 'd'.repeat(64),
        },
      },
    })

    const highlighted = wrapper.get('.review-anchor-line')
    expect(getComputedStyle(highlighted.element).outlineStyle).not.toBe('solid')
  })

  it('reveals an early anchor without reading every source line', async () => {
    const hunk = largeHunk()
    let reads = 0
    const lines = new Proxy(hunk.lines, { get(target, property, receiver) {
      if (typeof property === 'string' && /^\d+$/.test(property)) reads += 1
      return Reflect.get(target, property, receiver)
    } })
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [{ ...hunk, lines }] } })
    reads = 0
    await wrapper.setProps({ selectedAnchor: {
      filePath: 'after.ts', side: 'new', lineStart: 30, lineEnd: 30,
      baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40),
      contextHash: 'c'.repeat(64), targetHash: 'd'.repeat(64),
    } })
    await nextTick()
    expect(wrapper.get('.diff-viewport').element.scrollTop).toBe((30 - 1) * DIFF_VIEWPORT.rowHeight)
    expect(reads).toBeGreaterThan(0)
    expect(reads).toBeLessThan(lines.length / 2)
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
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
    expect(wrapper.findAll('[data-split-row]')).toHaveLength(0)
    expect(wrapper.get('.diff-content').attributes('style')).toBe(extent)
    expect(viewport.element.scrollTop).toBe(DIFF_VIEWPORT.rowHeight * 100)
    await vi.runAllTimersAsync()
    await nextTick()
    expect(viewport.element.scrollTop).toBe(DIFF_VIEWPORT.rowHeight * 100)
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
    expect(wrapper.findAll('[data-split-row]').length).toBeGreaterThan(0)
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
    const tasks = useBackgroundTasksStore()
    const begin = vi.spyOn(tasks, 'begin')
    const settle = vi.spyOn(tasks, 'settle')
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [largeHunk()], mode: 'split' } })
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
    expect(wrapper.get('.diff-viewport').attributes('aria-busy')).toBe('true')
    const restoreSurface = document.createElement('section')
    restoreSurface.setAttribute('data-ui', 'repo.diff')
    restoreSurface.append(wrapper.get('.diff-viewport').element.cloneNode())
    expect(restoreSurface.querySelector(VIEW_STATE_SELECTORS.preparing)).not.toBeNull()
    expect(begin.mock.calls.filter(([start]) => start.subject === DIFF_VIEWPORT_COPY.preparing)).toHaveLength(1)
    const task = tasks.tasks.find(item => item.subject === DIFF_VIEWPORT_COPY.preparing)
    expect(task).toBeDefined()
    expect(wrapper.findAll('[data-split-row]')).toHaveLength(0)
    await wrapper.setProps({ hunks: [mixedHunk], mode: 'unified' })
    await vi.runAllTimersAsync()
    await nextTick()
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
    expect(settle).toHaveBeenCalledWith(task?.id)
    expect(tasks.tasks.some(item => item.id === task?.id)).toBe(false)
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

  it('renders unequal replacement runs on aligned split rows', () => {
    const deletion = mixedHunk.lines.find(line => line.origin === 'deletion')!
    const addition = mixedHunk.lines.find(line => line.origin === 'addition')!
    const hunk = { ...mixedHunk, lines: [deletion, deletion, addition] }
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [hunk], mode: 'split' } })
    const rows = wrapper.findAll('[data-split-row]')
    expect(rows).toHaveLength(2)
    expect(rows.map(row => [...row.element.children].slice(0, 2).map(cell => cell.getAttribute('data-origin')))).toEqual([
      ['deletion', 'addition'],
      ['deletion', null],
    ])
    expect(rows[0]!.text()).toContain(addition.content.trim())
  })

  it('NGG-1675 gives each context control a name unique to its file and hidden range', () => {
    const first: DiffContextGap = { id: 0, oldStart: 1, newStart: 1, count: 7, head: [mixedHunk.lines[0]!], tail: [], loading: false, error: null, allowUp: true, allowDown: true }
    const second: DiffContextGap = { ...first, id: 1, oldStart: 40, newStart: 44, count: 12 }
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [mixedHunk], filePath: 'src/a.ts', gaps: [first, second] } })
    const controls = wrapper.findAll('[data-context-up], [data-context-down], [data-context-less]')
    expect(controls.length).toBeGreaterThan(1)
    expect(controls).toHaveLength(6)
    const names = controls.map(control => control.attributes('aria-label'))
    expect(new Set(names).size).toBe(controls.length)
    for (const name of names) expect(name).toContain('src/a.ts')
    expect(names).toContain(contextControlLabel(DIFF_CONTEXT_COPY.above, 'src/a.ts', second))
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

  it('coalesces viewport and row deliveries before applying their latest measurements', async () => {
    const observers = installRowObservers()
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [mixedHunk], mode: 'split' } })
    await nextTick()
    const rows = wrapper.findAll('[data-split-row]')
    expect(rows.length).toBeGreaterThan(1)
    const viewport = wrapper.get('.diff-viewport').element
    const first = rows[0]!.element
    const previousTop = rows[1]!.attributes('style')
    Object.defineProperty(viewport, 'clientWidth', { configurable: true, value: 900 })
    layoutHeight(first, 96)
    observers.emit(first)
    observers.emit(viewport)
    layoutHeight(first, 120)
    observers.emit(first)
    expect(observers.frames.size).toBe(1)
    expect(rows[1]!.attributes('style')).toBe(previousTop)
    await observers.flush()
    expect(rows[1]!.attributes('style')).toContain(`top: ${DIFF_VIEWPORT.headerRows * DIFF_VIEWPORT.rowHeight + 120}px`)
    layoutHeight(first, 144)
    observers.emit(first)
    expect(observers.frames.size).toBe(1)
    await observers.flush()
    expect(rows[1]!.attributes('style')).toContain(`top: ${DIFF_VIEWPORT.headerRows * DIFF_VIEWPORT.rowHeight + 144}px`)
  })

  it('cancels queued measurements and ignores late observer delivery after unmount', async () => {
    const observers = installRowObservers()
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [mixedHunk] } })
    await nextTick()
    const first = wrapper.get('[data-row-index="1"]').element
    const rowObserver = observers.instances.find(observer => observer.targets.has(first))
    expect(rowObserver).toBeDefined()
    const readHeight = vi.fn(() => 120)
    Object.defineProperty(first, 'offsetHeight', { configurable: true, get: readHeight })
    observers.emit(first)
    expect(observers.frames.size).toBe(1)
    wrapper.unmount()
    expect(observers.frames.size).toBe(0)
    expect(observers.cancelFrame).toHaveBeenCalledTimes(1)
    rowObserver!.callback([{ target: first } as ResizeObserverEntry], rowObserver as unknown as ResizeObserver)
    await observers.flush()
    expect(observers.frames.size).toBe(0)
    expect(readHeight).not.toHaveBeenCalled()
  })

  it('measures wrapped split pairs and moves the following row below the tallest cell', async () => {
    const observers = installRowObservers()
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [mixedHunk], mode: 'split' } })
    await nextTick()
    const rows = wrapper.findAll('[data-split-row]')
    expect(rows.length).toBeGreaterThan(1)
    const first = rows[0]!.element
    layoutHeight(first, 120)
    observers.emit(first)
    await observers.flush()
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
    layoutHeight(preceding, 96)
    observers.emit(preceding)
    await observers.flush()
    expect(viewport.element.scrollTop).toBe(DIFF_VIEWPORT.rowHeight * 100 + 72)
    expect(wrapper.get('[data-row-index="100"]').attributes('style')).toContain(`top: ${viewport.element.scrollTop}px`)
    expect(wrapper.findAllComponents(GcDiffLine).length).toBeLessThan(100)
  })

  it('measures the unzoomed layout height of a row inside a zoomed canvas', async () => {
    const observers = installRowObservers()
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [mixedHunk] } })
    await nextTick()
    const first = wrapper.get('[data-row-index="1"]').element
    vi.spyOn(first, 'getBoundingClientRect').mockReturnValue({ height: 96 } as DOMRect)
    layoutHeight(first, 48)
    observers.emit(first)
    await observers.flush()
    expect(wrapper.get('[data-row-index="2"]').attributes('style')).toContain(`top: ${DIFF_VIEWPORT.headerRows * DIFF_VIEWPORT.rowHeight + 48}px`)
  })

  it('renders the rows under the visible window of an external scroll container', async () => {
    const scroller = externalScroller()
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [largeHunk()], scrollContainer: scroller.container, stickyHeader: scroller.header } })
    await nextTick()
    scroller.follow(wrapper.get('.diff-viewport').element)
    expect(wrapper.get('.diff-viewport').classes()).toContain('external')
    scroller.scrollTo(DIFF_VIEWPORT.rowHeight * 100)
    await nextTick()
    const indices = wrapper.findAll('[data-row-index]').map(row => Number(row.attributes('data-row-index')))
    expect(indices.length).toBeGreaterThan(0)
    expect(Math.min(...indices)).toBeGreaterThan(0)
    expect(indices).toContain(100)
  })

  it('keeps an external scroll container still while the diff sits below its visible top', async () => {
    const scroller = externalScroller()
    const hunk = largeHunk()
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [hunk], contextKey: 'first', scrollContainer: scroller.container, stickyHeader: scroller.header } })
    await nextTick()
    scroller.follow(wrapper.get('.diff-viewport').element)
    scroller.container.scrollTop = 0
    await wrapper.setProps({ hunks: [{ ...hunk, lines: hunk.lines.slice(1) }], contextKey: 'second' })
    await nextTick()
    expect(scroller.container.scrollTop).toBe(0)
  })

  it('scrolls an external container to a first-line anchor while the diff sits below its visible top', async () => {
    const scroller = externalScroller()
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [largeHunk()], scrollContainer: scroller.container, stickyHeader: scroller.header } })
    await nextTick()
    scroller.follow(wrapper.get('.diff-viewport').element)
    scroller.container.scrollTop = 0
    await wrapper.setProps({ selectedAnchor: {
      filePath: 'after.ts', side: 'new', lineStart: 1, lineEnd: 1,
      baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40),
      contextHash: 'c'.repeat(64), targetHash: 'd'.repeat(64),
    } })
    await nextTick()
    await nextTick()
    expect(scroller.container.scrollTop).toBe(scroller.contextHeight - scroller.headerHeight)
  })

  it('anchors an external scroll container when a line above the visible window grows', async () => {
    const observers = installRowObservers()
    const scroller = externalScroller()
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [largeHunk()], scrollContainer: scroller.container, stickyHeader: scroller.header } })
    await nextTick()
    scroller.follow(wrapper.get('.diff-viewport').element)
    scroller.scrollTo(DIFF_VIEWPORT.rowHeight * 100)
    await nextTick()
    const before = scroller.container.scrollTop
    const preceding = wrapper.get('[data-row-index="99"]').element
    layoutHeight(preceding, 96)
    observers.emit(preceding)
    await observers.flush()
    expect(scroller.container.scrollTop).toBe(before + 72)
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

  it.each(['unified', 'split'] as const)('keeps leading expanded context and the first real header unobscured in %s mode', async mode => {
    const hunks = scrollableHunks()
    const gap: DiffContextGap = { id: 0, oldStart: 1, newStart: 1, count: 8, head: [], tail: [mixedHunk.lines[0]!], loading: false, error: null, allowUp: true, allowDown: false }
    const wrapper = mount(GcVirtualDiff, { props: { hunks, mode, gaps: [gap] } })
    await nextTick()
    expect(wrapper.findAll('[data-diff-hunk]')).toHaveLength(1)
    expect(wrapper.find('[data-diff-sticky]').exists()).toBe(false)
    await wrapper.get('[data-context-up]').trigger('click')
    expect(wrapper.emitted('expandContext')).toEqual([[0, 'up']])

    const viewport = wrapper.get('.diff-viewport')
    const header = wrapper.get('[data-diff-hunk]').element as HTMLElement
    const headerTop = Number.parseFloat(header.style.top)
    expect(headerTop).toBeGreaterThan(DIFF_VIEWPORT.rowHeight)
    viewport.element.scrollTop = headerTop + 1
    await viewport.trigger('scroll')
    expect(wrapper.find('[data-diff-sticky]').exists()).toBe(false)

    viewport.element.scrollTop = headerTop + DIFF_VIEWPORT.headerRows * DIFF_VIEWPORT.rowHeight
    await viewport.trigger('scroll')
    expect(wrapper.get('[data-diff-sticky]').text()).toBe(hunks[0]!.header)
    viewport.element.scrollTop = DIFF_VIEWPORT.rowHeight * DIFF_VIEWPORT.overscanRows * 3
    await viewport.trigger('scroll')
    expect(wrapper.find(`[data-diff-hunk][data-row-index="${header.dataset.rowIndex}"]`).exists()).toBe(false)
    expect(wrapper.get('[data-diff-sticky]').text()).toBe(hunks[0]!.header)

    await wrapper.setProps({ mode: mode === 'unified' ? 'split' : 'unified' })
    expect(viewport.element.scrollTop).toBe(0)
    expect(wrapper.find('[data-diff-sticky]').exists()).toBe(false)
  })

  it.each(['unified', 'split'] as const)('uses measured gap and header heights before pinning in %s mode', async mode => {
    const observers = installRowObservers()
    const hunks = scrollableHunks()
    const gap: DiffContextGap = { id: 0, oldStart: 1, newStart: 1, count: 9, head: [], tail: [], loading: false, error: null, allowUp: true, allowDown: false }
    const wrapper = mount(GcVirtualDiff, { props: { hunks, mode, gaps: [gap] } })
    await nextTick()
    const gapElement = wrapper.get('[data-context-gap]').element
    const header = wrapper.get('[data-diff-hunk]').element
    layoutHeight(gapElement, 48)
    layoutHeight(header, 72)
    observers.emit(gapElement)
    observers.emit(header)
    await observers.flush()

    const viewport = wrapper.get('.diff-viewport')
    viewport.element.scrollTop = 119
    await viewport.trigger('scroll')
    expect(wrapper.find('[data-diff-sticky]').exists()).toBe(false)
    viewport.element.scrollTop = 120
    await viewport.trigger('scroll')
    expect(wrapper.get('[data-diff-sticky]').text()).toBe(hunks[0]!.header)
    expect(wrapper.get('[data-diff-sticky]').attributes('style')).toContain('top: 120px')
  })

  it.each(['unified', 'split'] as const)('pushes the previous sticky header away before expanded context and the next hunk in %s mode', async mode => {
    const observers = installRowObservers()
    const hunks = scrollableHunks()
    const gap: DiffContextGap = { id: 1, oldStart: 50, newStart: 50, count: 49, head: [mixedHunk.lines[0]!], tail: [], loading: false, error: null, allowUp: true, allowDown: true }
    const wrapper = mount(GcVirtualDiff, { props: { hunks, mode, gaps: [gap] } })
    await nextTick()
    await observers.flush()
    const viewport = wrapper.get('.diff-viewport')
    const firstEnd = (DIFF_VIEWPORT.headerRows + hunks[0]!.lines.length) * DIFF_VIEWPORT.rowHeight
    viewport.element.scrollTop = firstEnd - DIFF_VIEWPORT.rowHeight / 2
    await viewport.trigger('scroll')
    expect(wrapper.get('[data-diff-sticky]').text()).toBe(hunks[0]!.header)
    expect(wrapper.get('[data-diff-sticky]').attributes('style')).toContain(`top: ${firstEnd - DIFF_VIEWPORT.rowHeight}px`)

    viewport.element.scrollTop = firstEnd
    await viewport.trigger('scroll')
    expect(wrapper.find('[data-diff-sticky]').exists()).toBe(false)
    viewport.element.scrollTop += DIFF_VIEWPORT.rowHeight
    await viewport.trigger('scroll')
    expect(wrapper.find('[data-diff-sticky]').exists()).toBe(false)
    await wrapper.get('[data-context-down]').trigger('click')
    expect(wrapper.emitted('expandContext')).toEqual([[1, 'down']])

    const nextHeader = wrapper.findAll('[data-diff-hunk]').find(row => row.text() === hunks[1]!.header)
    expect(nextHeader).toBeDefined()
    viewport.element.scrollTop = Number.parseFloat((nextHeader!.element as HTMLElement).style.top)
    await viewport.trigger('scroll')
    expect(wrapper.find('[data-diff-sticky]').exists()).toBe(false)
    viewport.element.scrollTop += DIFF_VIEWPORT.headerRows * DIFF_VIEWPORT.rowHeight
    await viewport.trigger('scroll')
    expect(wrapper.get('[data-diff-sticky]').text()).toBe(hunks[1]!.header)
  })

  it('uses the external scroll boundary for the first sticky header', async () => {
    const scroller = externalScroller()
    const hunks = scrollableHunks()
    const gap: DiffContextGap = { id: 0, oldStart: 1, newStart: 1, count: 9, head: [], tail: [], loading: false, error: null, allowUp: true, allowDown: false }
    const wrapper = mount(GcVirtualDiff, { props: { hunks, gaps: [gap], scrollContainer: scroller.container, stickyHeader: scroller.header } })
    await nextTick()
    scroller.follow(wrapper.get('.diff-viewport').element)
    scroller.scrollTo(0)
    await nextTick()
    expect(wrapper.find('[data-diff-sticky]').exists()).toBe(false)
    scroller.scrollTo(DIFF_VIEWPORT.headerRows * DIFF_VIEWPORT.rowHeight)
    await nextTick()
    expect(wrapper.find('[data-diff-sticky]').exists()).toBe(false)
    scroller.scrollTo(DIFF_VIEWPORT.headerRows * DIFF_VIEWPORT.rowHeight * 2)
    await nextTick()
    expect(wrapper.get('[data-diff-sticky]').text()).toBe(hunks[0]!.header)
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
  const frames = new Map<number, FrameRequestCallback>()
  let sequence = 0
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => {
    const id = ++sequence
    frames.set(id, callback)
    return id
  })
  const cancelFrame = vi.fn((id: number) => { frames.delete(id) })
  vi.stubGlobal('cancelAnimationFrame', cancelFrame)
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
    frames,
    cancelFrame,
    async flush(): Promise<void> {
      const pending = [...frames.values()]
      frames.clear()
      for (const callback of pending) callback(performance.now())
      await nextTick()
    },
    emit(target: Element): void {
      const matching = instances.filter(observer => observer.targets.has(target))
      expect(matching.length).toBeGreaterThan(0)
      for (const observer of matching) observer.callback([{ target } as ResizeObserverEntry], observer as unknown as ResizeObserver)
    },
  }
}

function layoutHeight(element: Element, height: number): void {
  Object.defineProperty(element, 'offsetHeight', { configurable: true, value: height })
}

function externalScroller() {
  const contextHeight = 200
  const headerHeight = 48
  const container = document.createElement('div')
  const header = document.createElement('div')
  Object.defineProperty(container, 'clientHeight', { configurable: true, value: 480 })
  layoutHeight(header, headerHeight)
  return {
    container,
    header,
    contextHeight,
    headerHeight,
    follow(viewport: Element): void {
      vi.spyOn(container, 'getBoundingClientRect').mockReturnValue({ top: 0 } as DOMRect)
      vi.spyOn(viewport, 'getBoundingClientRect').mockImplementation(() => ({ top: contextHeight - container.scrollTop }) as DOMRect)
    },
    scrollTo(local: number): void {
      container.scrollTop = local + contextHeight - headerHeight
      container.dispatchEvent(new Event('scroll'))
    },
  }
}

function dependencyDecoration(content: string): DecorationSpan {
  return {
    span: { byteStart: 100, byteEnd: 107, line: 9, column: 1 },
    lineByteStart: 100,
    version: '1.0.0',
    content,
    identity: { ecosystem: 'npm', name: 'removed', aliasOf: null, source: 'registry', manifestPath: 'package.json', workspaceRoot: '' },
    status: 'unknown',
    freshness: 'absent',
  }
}
