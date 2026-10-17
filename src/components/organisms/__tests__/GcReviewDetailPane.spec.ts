import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcReviewDetailPane from '@/components/organisms/GcReviewDetailPane.vue'
import GcVirtualDiff from '@/components/organisms/GcVirtualDiff.vue'
import GcReviewCommentableDiff from '@/components/organisms/GcReviewCommentableDiff.vue'
import { DIFF_COPY } from '@/constants/diff'
import { REVIEW_DETAIL_PANE_COPY } from '@/constants/reviewDetailPane'
import { REVIEW_RECOVERY_COPY } from '@/constants/reviewAnalysis'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import type { ReviewAnalysisRecovery } from '@/stores/reviewAnalysis'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import { useMessagesStore } from '@/stores/messages'
import { useReviewPaneLayoutStore } from '@/stores/reviewPaneLayout'
import type { DiffFile, ReviewAnchor, ReviewNodeId } from '@/types/generated/bindings'

interface PaneOverrides {
  reviewNodeId: ReviewNodeId | null
  anchor: ReviewAnchor | null
  diff: DiffFile | null
  failed: boolean
  recovery: ReviewAnalysisRecovery | null
  returnFocusTo: HTMLElement | null
  reviewTabId: string | null
  baseOid: string | null
  headOid: string | null
}

function mountPane(overrides: Partial<PaneOverrides> = {}) {
  return mount(GcReviewDetailPane, {
    attachTo: document.body,
    props: {
      diff: 'diff' in overrides ? overrides.diff ?? null : diffFile,
      anchor: overrides.anchor ?? null,
      reviewNodeId: overrides.reviewNodeId ?? null,
      failed: overrides.failed ?? false,
      viewerKey: 'tab-1',
      recovery: overrides.recovery ?? null,
      returnFocusTo: overrides.returnFocusTo ?? null,
      reviewTabId: overrides.reviewTabId ?? null,
      baseOid: overrides.baseOid ?? null,
      headOid: overrides.headOid ?? null,
    },
  })
}

function selectedAnchor(): ReviewAnchor {
  return {
    filePath: 'src/file.ts',
    side: 'new',
    lineStart: 1,
    lineEnd: 1,
    baseOid: 'a'.repeat(40),
    headOid: 'b'.repeat(40),
    contextHash: 'c'.repeat(64),
    targetHash: 'd'.repeat(64),
  }
}

beforeEach(() => {
  setActivePinia(createPinia())
})

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('GcReviewDetailPane', () => {
  it('shows an older-head mark without counting it as current', () => {
    const nodeId: ReviewNodeId = { kind: 'file', fileId: 'file-a' }
    const marks = useReviewMarksStore()
    marks.marks = { current: [], olderHead: [{ headOid: '1'.repeat(40), nodeId, contentAnchor: null }] }
    const wrapper = mountPane({ reviewNodeId: nodeId })
    const button = wrapper.get('[data-review-mark="olderHead"]')
    expect(button.text()).toBe(REVIEW_DETAIL_PANE_COPY.reviewedAtOlderHead)
    expect(marks.status(nodeId)).toBe('olderHead')
    wrapper.unmount()
  })
  it('renders the diff without the bounded clamp', () => {
    const wrapper = mountPane()
    const virtualDiff = wrapper.findComponent(GcVirtualDiff)
    expect(virtualDiff.props('bounded')).toBe(false)
    expect(wrapper.get('.diff-viewport').classes()).not.toContain('bounded')
    wrapper.unmount()
  })

  it('exposes collapse, maximize and close controls with accessible names', () => {
    const wrapper = mountPane()
    expect(wrapper.find(`[aria-label="${REVIEW_DETAIL_PANE_COPY.collapse}"]`).exists()).toBe(true)
    expect(wrapper.find(`[aria-label="${REVIEW_DETAIL_PANE_COPY.maximize}"]`).exists()).toBe(true)
    expect(wrapper.find(`[aria-label="${REVIEW_DETAIL_PANE_COPY.close}"]`).exists()).toBe(true)
    wrapper.unmount()
  })

  it('records a message when pane settings cannot be saved', async () => {
    const persist = vi.spyOn(useReviewPaneLayoutStore(), 'persist')
    vi.stubGlobal('localStorage', {
      getItem: vi.fn(() => null),
      setItem: vi.fn(() => { throw new Error('blocked') }),
    })
    const wrapper = mountPane()

    await wrapper.get(`[aria-label="${REVIEW_DETAIL_PANE_COPY.collapse}"]`).trigger('click')

    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(persist).toHaveBeenCalledOnce()
    const failures = useMessagesStore().items.filter(item => item.text === REVIEW_DETAIL_PANE_COPY.persistenceFailed)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
    wrapper.unmount()
  })

  it('moves focus to the pane header on open and back to the card on close', async () => {
    const trigger = document.createElement('button')
    document.body.appendChild(trigger)
    const wrapper = mountPane({ returnFocusTo: trigger })

    expect(document.activeElement).toBe(wrapper.get('.review-detail-pane-header').element)

    await wrapper.get(`[aria-label="${REVIEW_DETAIL_PANE_COPY.close}"]`).trigger('click')
    expect(wrapper.emitted('close')).toHaveLength(1)
    expect(document.activeElement).toBe(trigger)

    wrapper.unmount()
    trigger.remove()
  })

  it('keeps selected diff progress out of the inline pane', () => {
    const wrapper = mountPane({
      diff: null,
      anchor: selectedAnchor(),
    })
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.findComponent(GcReviewCommentableDiff).exists()).toBe(false)
    expect(wrapper.text()).not.toContain(REVIEW_DETAIL_PANE_COPY.empty)
    wrapper.unmount()
  })

  it('shows only retry controls when a selected diff failed', () => {
    const wrapper = mountPane({
      diff: null,
      failed: true,
      anchor: selectedAnchor(),
    })
    const buttons = wrapper.findAll('.review-detail-pane-body button')
    expect(buttons.map(button => button.text())).toEqual([REVIEW_DETAIL_PANE_COPY.retry])
    expect(wrapper.text()).not.toContain(REVIEW_DETAIL_PANE_COPY.empty)
    expect(wrapper.findComponent(GcReviewCommentableDiff).exists()).toBe(false)
    wrapper.unmount()
  })

  it('offers retry and the sync recovery when the diff failed', async () => {
    const wrapper = mountPane({ failed: true, recovery: 'syncAndRetry' })
    const buttons = wrapper.findAll('.review-detail-pane-error button')
    expect(buttons).toHaveLength(2)
    const recover = buttons.find((button) => button.text() === REVIEW_RECOVERY_COPY.syncAndRetry)
    const retry = buttons.find((button) => button.text() === REVIEW_DETAIL_PANE_COPY.retry)
    expect(recover).toBeDefined()
    expect(retry).toBeDefined()
    await recover?.trigger('click')
    await retry?.trigger('click')
    expect(wrapper.emitted('recover')).toHaveLength(1)
    expect(wrapper.emitted('retry')).toHaveLength(1)
    wrapper.unmount()
  })

  it('withholds the sync recovery when the store offers none', () => {
    const wrapper = mountPane({ failed: true })
    const buttons = wrapper.findAll('.review-detail-pane-error button')
    expect(buttons).toHaveLength(1)
    expect(buttons[0]?.text()).toBe(REVIEW_DETAIL_PANE_COPY.retry)
    wrapper.unmount()
  })

  it('states the empty selection without calling it an error', () => {
    const wrapper = mountPane({ diff: null })
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).toContain(REVIEW_DETAIL_PANE_COPY.empty)
    expect(wrapper.get('[data-ui="empty-state"]').classes()).toContain('gc-empty-state--stage')
    wrapper.unmount()
  })

  it('explains an added file whose context is unavailable without raising an error', () => {
    const added: DiffFile = {
      ...diffFile,
      oldPath: null,
      newPath: 'added.ts',
      status: 'added',
      context: null,
      contextUnavailableReason: 'The file is new in this change.',
    }
    const wrapper = mountPane({ diff: added })
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).toContain(REVIEW_DETAIL_PANE_COPY.added)
    expect(wrapper.text()).not.toContain(REVIEW_DETAIL_PANE_COPY.contextUnavailable('The file is new in this change.'))
    expect(wrapper.findComponent(GcReviewCommentableDiff).exists()).toBe(true)
    wrapper.unmount()
  })

  it('names the rename and the removal for renamed and deleted files', () => {
    const renamed = mountPane({ diff: diffFile })
    expect(renamed.text()).toContain(REVIEW_DETAIL_PANE_COPY.renamed('before.ts', 'after.ts'))
    renamed.unmount()

    const deleted: DiffFile = { ...diffFile, status: 'deleted', newPath: null }
    const wrapper = mountPane({ diff: deleted })
    expect(wrapper.text()).toContain(REVIEW_DETAIL_PANE_COPY.deleted)
    wrapper.unmount()
  })

  it('replaces the diff with a note for a binary file and for a rename without hunks', () => {
    const binary: DiffFile = { ...diffFile, binary: true }
    const binaryPane = mountPane({ diff: binary })
    expect(binaryPane.text()).toContain(DIFF_COPY.binary)
    expect(binaryPane.findComponent(GcReviewCommentableDiff).exists()).toBe(false)
    binaryPane.unmount()

    const renameOnly: DiffFile = { ...diffFile, hunks: [] }
    const renamePane = mountPane({ diff: renameOnly })
    expect(renamePane.text()).toContain(REVIEW_DETAIL_PANE_COPY.renameOnly)
    expect(renamePane.text()).toContain(DIFF_COPY.noHunks)
    expect(renamePane.findComponent(GcReviewCommentableDiff).exists()).toBe(false)
    renamePane.unmount()
  })

  it('passes the commenting context through to the commentable diff', () => {
    const wrapper = mountPane({ reviewTabId: 'tab-1', baseOid: '1'.repeat(40), headOid: '2'.repeat(40) })
    const commentable = wrapper.findComponent(GcReviewCommentableDiff)
    expect(commentable.props('reviewTabId')).toBe('tab-1')
    expect(commentable.props('baseOid')).toBe('1'.repeat(40))
    expect(commentable.props('headOid')).toBe('2'.repeat(40))
    expect(commentable.props('bounded')).toBe(false)
    wrapper.unmount()
  })
})
