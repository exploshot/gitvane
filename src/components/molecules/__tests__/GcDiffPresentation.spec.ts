import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'

import GcVirtualDiff from '@/components/organisms/GcVirtualDiff.vue'
import GcDependencySegments from '@/components/atoms/GcDependencySegments.vue'
import { mixedHunk } from '@/components/molecules/__tests__/diffFixtures'
import { dependencyLineKey } from '@/constants/dependencyInsights'
import { DIFF_WRAP_INDENT_MAX_CHARS } from '@/constants/diffPresentation'
import type { DecorationSpan } from '@/constants/dependencyInsights'
import type { DiffLine } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)
beforeEach(() => setActivePinia(createPinia()))

function changedLine(content: string, origin: 'addition' | 'deletion'): DiffLine {
  return { origin, content, rawContent: [...new TextEncoder().encode(content)], oldLineno: origin === 'deletion' ? 1 : null, newLineno: origin === 'addition' ? 1 : null }
}

describe('diff presentation', () => {
  it.each(['unified', 'split'] as const)('preserves exact source text and line selection while emphasizing changes in %s mode', async mode => {
    const lines = [changedLine('const café = "old 🙂";\r\n', 'deletion'), changedLine('const café = "new 🙂";\r\n', 'addition')]
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [{ ...mixedHunk, lines }], filePath: 'example.ts', mode, selectable: true } })
    const contents = wrapper.findAll('code[data-content]')
    expect(contents).toHaveLength(2)
    expect(contents.map(content => content.element.textContent)).toEqual(lines.map(line => line.content))
    expect(wrapper.findAll('[data-word-change]').map(segment => segment.text())).toEqual(['old', 'new'])
    expect(wrapper.findAll('[data-syntax="keyword"]').map(segment => segment.text())).toEqual(['const', 'const'])
    expect(wrapper.findAll('[data-line-selection]')).toHaveLength(2)
    await wrapper.get('[data-line-selection="1"]').setValue(true)
    expect((wrapper.get('[data-line-selection="1"]').element as HTMLInputElement).checked).toBe(true)
  })

  it('renders untrusted source as escaped text instead of HTML', () => {
    const content = 'const html = "<img src=x onerror=alert(1)>";\n'
    const line = changedLine(content, 'addition')
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [{ ...mixedHunk, lines: [line] }], filePath: 'example.ts' } })
    expect(wrapper.get('code[data-content]').element.textContent).toBe(content)
    expect(wrapper.find('[data-syntax="string"]').exists()).toBe(true)
    expect(wrapper.find('img').exists()).toBe(false)
    expect(wrapper.find('script').exists()).toBe(false)
  })

  it('retains exactly one dependency button and its interaction identity when changed text overlaps it', async () => {
    const line = changedLine('const dependency = "removed";\r\n', 'addition')
    const start = line.content.indexOf('removed')
    const decoration: DecorationSpan = {
      span: { byteStart: start, byteEnd: start + 'removed'.length, line: 1, column: start + 1 },
      lineByteStart: 0, version: '1.0.0', content: line.content,
      identity: { ecosystem: 'npm', name: 'removed', aliasOf: null, source: 'registry', manifestPath: 'package.json', workspaceRoot: '' },
      status: 'unknown', freshness: 'absent',
    }
    expect(start).toBeGreaterThan(0)
    const wrapper = mount(GcDependencySegments, { props: { line, language: 'javascript', changed: { start, end: start + 7 }, decorations: new Map([[dependencyLineKey(line), [decoration]]]) } })
    expect(wrapper.element.textContent).toBe(line.content)
    expect(wrapper.findAll('[data-dependency-token]')).toHaveLength(1)
    const token = wrapper.get('[data-dependency-token]')
    expect(token.text()).toBe('removed')
    expect(token.get('[data-word-change="addition"]').text()).toBe('removed')
    await token.trigger('click')
    expect(wrapper.emitted('dependencyInteraction')).toHaveLength(1)
    expect(wrapper.emitted('dependencyInteraction')?.[0]?.[0]).toMatchObject({ decoration, anchor: token.element })
  })

  it('keeps mixed-language files plain while still showing exact changed words', () => {
    const lines = [changedLine('<div class="old">text</div>\n', 'deletion'), changedLine('<div class="new">text</div>\n', 'addition')]
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [{ ...mixedHunk, lines }], filePath: 'Component.vue' } })
    expect(wrapper.findAll('code').map(code => code.element.textContent)).toEqual(lines.map(line => line.content))
    expect(wrapper.findAll('[data-word-change]').map(segment => segment.text())).toEqual(['old', 'new'])
    expect(wrapper.find('[data-syntax]').exists()).toBe(false)
  })

  it('renders an inherited-looking file extension without reading a prototype language', () => {
    const line = changedLine('const value = 42;\n', 'addition')
    const wrapper = mount(GcVirtualDiff, { props: { hunks: [{ ...mixedHunk, lines: [line] }], filePath: 'file.constructor' } })
    expect(wrapper.get('code[data-content]').element.textContent).toBe(line.content)
    expect(wrapper.find('[data-syntax]').exists()).toBe(false)
  })

  it('keeps wrapped continuation text aligned after the gutter and source indent', () => {
    const lines = [changedLine('    const value = fetchLongNameWithSeveralArguments()', 'addition'),
      changedLine(' '.repeat(DIFF_WRAP_INDENT_MAX_CHARS + 8) + 'return value', 'addition')]
    expect(lines.length).toBeGreaterThan(0)
    const wrappers = lines.map(line => mount(GcDependencySegments, { props: { line } }))
    expect(wrappers[0]?.get('code[data-content]').attributes('style')).toContain('--gc-diff-wrap-indent: 4ch')
    expect(wrappers[1]?.get('code[data-content]').attributes('style')).toContain(`--gc-diff-wrap-indent: ${DIFF_WRAP_INDENT_MAX_CHARS}ch`)
    const source = readFileSync(resolve(process.cwd(), 'src/components/atoms/GcDependencySegments.vue'), 'utf8')
    expect(source).toContain('padding-inline-start: var(--gc-diff-wrap-indent)')
    expect(source).toContain('text-indent: calc(var(--gc-diff-wrap-indent) * -1)')
  })
})
