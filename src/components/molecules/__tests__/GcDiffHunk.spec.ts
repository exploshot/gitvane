import { mount, type VueWrapper } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import { createPinia } from 'pinia'

import GcDiffFileHeader from '@/components/molecules/GcDiffFileHeader.vue'
import GcDiffHunk from '@/components/molecules/GcDiffHunk.vue'
import GcDiffLine from '@/components/molecules/GcDiffLine.vue'
import { DIFF_COPY } from '@/constants/diff'
import { DIFF_VIEWPORT } from '@/constants/diffViewport'
import { diffFile, mixedHunk } from './diffFixtures'

describe('diff molecules', () => {
  it('preserves old and new numbering across mixed context, deletion and addition lines', () => {
    const wrapper = mount(GcDiffHunk, { props: { hunk: mixedHunk }, global: { plugins: [createPinia()] } })
    const lines = wrapper.findAllComponents(GcDiffLine)
    expect(lines.length).toBeGreaterThan(0)
    expect(lines).toHaveLength(mixedHunk.lines.length)
    expect(lines.map((line: VueWrapper<InstanceType<typeof GcDiffLine>>) => [
      line.attributes('data-origin'), line.get('[data-old-line]').text(),
      line.get('[data-new-line]').text(), line.get('[data-origin-marker]').text(),
    ])).toEqual([
      ['context', '8', '8', ''], ['deletion', '9', '', '−'],
      ['addition', '', '9', '+'], ['context', '10', '10', ''],
    ])
    expect(wrapper.get('h3').text()).toBe(mixedHunk.header)
  })

  it('wraps escaped display content without changing source whitespace', () => {
    const wrapper = mount(GcDiffHunk, { props: { hunk: mixedHunk }, global: { plugins: [createPinia()] } })
    const content = wrapper.get('[data-origin="addition"] [data-content]')
    expect(content.element.textContent).toBe('<script>unsafe()</script>�\n')
    expect(content.find('script').exists()).toBe(false)
    expect(content.classes()).toContain('whitespace-pre-wrap')
    expect(wrapper.get('section').classes()).toContain('overflow-x-auto')
    expect(wrapper.get('section').attributes('tabindex')).toBe('0')
  })

  it('bounds its viewport by default and releases the bound when the caller asks', async () => {
    const wrapper = mount(GcDiffHunk, { props: { hunk: mixedHunk }, global: { plugins: [createPinia()] } })
    expect(wrapper.get('.diff-viewport').classes()).toContain('bounded')
    await wrapper.setProps({ bounded: false })
    expect(wrapper.get('.diff-viewport').classes()).not.toContain('bounded')
  })

  it('renders one header for its single hunk and pins no duplicate over it', async () => {
    const wrapper = mount(GcDiffHunk, { props: { hunk: mixedHunk }, global: { plugins: [createPinia()] } })
    expect(wrapper.findAll('h3')).toHaveLength(1)
    expect(wrapper.find('[data-diff-sticky]').exists()).toBe(false)
    const viewport = wrapper.get('.diff-viewport')
    viewport.element.scrollTop = DIFF_VIEWPORT.rowHeight * mixedHunk.lines.length
    await viewport.trigger('scroll')
    expect(wrapper.findAll('h3')).toHaveLength(1)
    expect(wrapper.find('[data-diff-sticky]').exists()).toBe(false)
  })

  it.each(['renamed', 'copied'] as const)('shows both paths and the %s status', (status) => {
    const wrapper = mount(GcDiffFileHeader, { props: { file: { ...diffFile, status } } })
    expect(wrapper.get(`[aria-label="${DIFF_COPY.oldPath}"]`).text()).toBe(diffFile.oldPath)
    expect(wrapper.get(`[aria-label="${DIFF_COPY.newPath}"]`).text()).toBe(diffFile.newPath)
    expect(wrapper.text()).toContain(DIFF_COPY.statuses[status])
  })
})
