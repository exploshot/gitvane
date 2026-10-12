import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { createPinia } from 'pinia'
import { parse as parseCss } from 'postcss'
import { enableAutoUnmount, shallowMount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import { parse as parseSfc } from 'vue/compiler-sfc'

import GcReviewConstellation from '@/components/organisms/GcReviewConstellation.vue'
import { REVIEW_CANVAS_ARIA } from '@/constants/reviewAnalysis'
import { reviewAnalysis } from '@/tests/support/reviewAnalysisFixtures'

const OVERVIEW_ZOOM_OUT_STEPS = 3
const COMPONENT_PATH = 'src/components/organisms/GcReviewConstellation.vue'
const FILE_SELECTOR = '[data-review-canvas-file="file-only"]'
const SECTION_SELECTOR = '[data-review-canvas-node="section:runtime:entry"]'
const ACTIVATION_KEYS = ['Enter', ' '] as const

enableAutoUnmount(afterEach)

function canvas() {
  const analysis = reviewAnalysis({
    scope: { providerKind: 'gitHub', providerAccountId: 'account', providerRepositoryId: 'repository',
      pullRequestId: 'pr', baseOid: '1'.repeat(40), headOid: '2'.repeat(40) },
    intent: 'Review runtime and file', summary: 'Runtime first', confidence: null,
    stacks: [{ id: 'stack', title: 'Stack', explanation: 'Runtime first', fileIds: ['runtime', 'file-only'] }],
    fileTree: [{ stackId: 'stack', tree: { branches: [] } }],
    files: [
      { id: 'runtime', path: 'runtime.ts', previousPath: null, reviewPriority: 'primary', changeKind: 'runtime',
        explanation: 'Runtime', lineCoverage: { kind: 'complete' }, sectionTree: {
          sections: [{ id: 'entry', title: 'Entry section', reviewPriority: 'primary', changeKind: 'runtime',
            explanation: 'Entry', changedLineRanges: [] }], branches: [],
        } },
      { id: 'file-only', path: 'file.ts', previousPath: null, reviewPriority: 'primary', changeKind: 'runtime',
        explanation: 'File only', lineCoverage: { kind: 'complete' }, sectionTree: null },
    ],
  })
  return shallowMount(GcReviewConstellation, {
    props: { analysis, density: '10x' },
    global: { plugins: [createPinia()], stubs: { GcCanvasHost: false, GcCanvasControls: false, GcButton: false } },
  })
}

async function zoomToOverview(wrapper: ReturnType<typeof canvas>) {
  for (let step = 0; step < OVERVIEW_ZOOM_OUT_STEPS; step += 1) {
    await wrapper.get(`[aria-label="${REVIEW_CANVAS_ARIA.zoomOut}"]`).trigger('click')
  }
}

describe('constellation accessibility', () => {
  it('names section and file overview tiles without relying on step numbers', async () => {
    const wrapper = canvas()
    await zoomToOverview(wrapper)
    expect(wrapper.findAll('.review-canvas-tile')).toHaveLength(2)
    const section = wrapper.get(`${SECTION_SELECTOR} .review-canvas-tile`)
    expect(section.get('.review-canvas-tile-name').text()).toBe('runtime.ts')
    expect(section.text()).toContain('Entry section')
    const file = wrapper.get(FILE_SELECTOR)
    expect(file.get('.review-canvas-tile-name').text()).toBe('file.ts')
    expect(file.text()).toContain('file.ts')
  })

  it.each([false, true])('preserves native keyboard activation for file cards with overview=%s', async (overview) => {
    const wrapper = canvas()
    if (overview) await zoomToOverview(wrapper)
    const file = wrapper.get(FILE_SELECTOR)
    expect(file.element).toBeInstanceOf(HTMLButtonElement)
    expect(file.attributes('type')).toBe('button')
    expect((file.element as HTMLButtonElement).tabIndex).toBe(0)
    for (const key of ACTIVATION_KEYS) {
      const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true })
      file.element.dispatchEvent(event)
      expect(event.defaultPrevented).toBe(false)
    }
    await file.trigger('click')
    expect(wrapper.emitted('selectNode')?.at(-1)).toEqual([{ kind: 'file', fileId: 'file-only' }])
  })

  it('does not cancel native Enter activation on section overview tiles', async () => {
    const wrapper = canvas()
    await zoomToOverview(wrapper)
    const tile = wrapper.get(`${SECTION_SELECTOR} .review-canvas-tile`)
    expect(tile.element).toBeInstanceOf(HTMLButtonElement)
    for (const key of ACTIVATION_KEYS) {
      const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true })
      tile.element.dispatchEvent(event)
      expect(event.defaultPrevented).toBe(false)
    }
    await tile.trigger('click')
    expect(wrapper.emitted('selectNode')?.at(-1)).toEqual([{ kind: 'section', fileId: 'runtime', sectionId: 'entry' }])
  })

  it('gives file buttons and overview tiles a visible keyboard focus outline', () => {
    const { descriptor } = parseSfc(readFileSync(resolve(COMPONENT_PATH), 'utf8'))
    expect(descriptor.styles.length).toBeGreaterThan(0)
    const styles = parseCss(descriptor.styles.map(style => style.content).join('\n'))
    for (const selector of ['.review-canvas-tile:focus-visible', '.review-constellation-file:focus-visible']) {
      const outlines: string[] = []
      styles.walkRules(rule => {
        if (rule.selectors.includes(selector)) {
          rule.walkDecls('outline', declaration => { outlines.push(declaration.value) })
        }
      })
      expect(outlines).toEqual(['var(--gc-size-2) solid var(--gc-ac)'])
    }
  })
})
