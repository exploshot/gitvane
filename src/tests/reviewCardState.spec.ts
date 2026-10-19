import { enableAutoUnmount, shallowMount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcReviewConstellation from '@/components/organisms/GcReviewConstellation.vue'
import { reviewAnalysis } from '@/tests/support/reviewAnalysisFixtures'
import type { ReviewFileDraft } from '@/tests/support/reviewAnalysisFixtures'

const baseOid = '1'.repeat(40)
const headOid = '2'.repeat(40)
const fileIds = ['first', 'second']
const viewportSize = 1000

class ResizeObserverStub {
  constructor(private readonly callback: ResizeObserverCallback) {}
  observe(target: Element): void {
    this.callback([{
      target,
      contentRect: {
        width: viewportSize, height: viewportSize, top: 0, left: 0,
        bottom: viewportSize, right: viewportSize, x: 0, y: 0, toJSON: () => ({}),
      },
    } as ResizeObserverEntry], this as unknown as ResizeObserver)
  }
  unobserve(): void {}
  disconnect(): void {}
}

enableAutoUnmount(afterEach)
beforeEach(() => {
  setActivePinia(createPinia())
  vi.stubGlobal('ResizeObserver', ResizeObserverStub)
})
afterEach(() => vi.unstubAllGlobals())

describe('NGG-939 per-card request state', () => {
  it('keeps failed and loading file previews free of inline states', async () => {
    const analysis = reviewAnalysis({
      scope: {
        providerKind: 'gitHub', providerAccountId: 'account', providerRepositoryId: 'repository',
        pullRequestId: 'pr', baseOid, headOid,
      },
      intent: 'Review', summary: 'Review', confidence: null,
      stacks: [{ id: 'stack', title: 'Stack', explanation: 'Stack', fileIds }],
      files: fileIds.map((id): ReviewFileDraft => ({
        id, path: `${id}.ts`, previousPath: null, reviewPriority: 'primary',
        changeKind: 'runtime', explanation: 'Review', lineCoverage: { kind: 'complete' },
        sectionTree: {
          branches: [],
          sections: [{
            id, title: id, reviewPriority: 'primary', changeKind: 'runtime', explanation: 'Review',
            changedLineRanges: [{
              filePath: `${id}.ts`, side: 'new', lineStart: 1, lineEnd: 1,
              baseOid, headOid, contextHash: 'a'.repeat(64), targetHash: 'b'.repeat(64),
            }],
          }],
        },
      })),
      fileTree: [{ stackId: 'stack', tree: { branches: [] } }],
    })
    const wrapper = shallowMount(GcReviewConstellation, {
      props: {
        analysis, density: '10x',
        fileDiffs: {
          first: { diff: null, loading: false, error: 'First file failed' },
          second: { diff: null, loading: true, error: null },
        },
      },
      global: {
        stubs: {
          GcCanvasHost: false,
          GcReviewCanvasCard: { template: '<article><slot name="expanded" /></article>' },
        },
      },
    })
    await nextTick()
    const controller = wrapper.vm as unknown as { selectNode(node: { kind: 'section'; fileId: string; sectionId: string }): void }
    controller.selectNode({ kind: 'section', fileId: 'first', sectionId: 'first' })
    await nextTick()
    const cards = wrapper.findAll('[data-review-canvas-diff]')
    expect(cards).toHaveLength(2)
    const first = wrapper.get('[data-review-canvas-node="section:first:first"]')
    const second = wrapper.get('[data-review-canvas-node="section:second:second"]')
    expect(first.get('[data-review-canvas-diff]').find('.review-canvas-node-diff-content').exists()).toBe(false)
    expect(first.find('[role="status"]').exists()).toBe(false)
    expect(first.text()).not.toContain('First file failed')
    expect(second.find('[role="alert"]').exists()).toBe(false)
    expect(second.get('[data-review-canvas-diff]').find('.review-canvas-node-diff-content').exists()).toBe(false)
    expect(second.find('.review-canvas-expanded-pending').exists()).toBe(false)
    expect(second.text()).not.toMatch(/Loading/i)
  })
})
