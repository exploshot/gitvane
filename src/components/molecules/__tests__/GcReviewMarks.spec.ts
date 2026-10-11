import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import GcReviewCanvasCard from '@/components/organisms/GcReviewCanvasCard.vue'
import GcReviewStackRail from '@/components/organisms/GcReviewStackRail.vue'
import GcReviewAnalysisFileTree from '@/components/organisms/GcReviewAnalysisFileTree.vue'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import { reviewAnalysis } from '@/tests/support/reviewAnalysisFixtures'
import type { ReviewAnalysis, ReviewMarkSet, ReviewNodeId, WorkspaceReview } from '@/types/generated/bindings'

const ipc = vi.hoisted(() => ({
  listReviewMarks: vi.fn(),
  setReviewMark: vi.fn(),
  clearReviewMark: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: ipc }))

const BASE = '1'.repeat(40)
const HEAD = '2'.repeat(40)
const OLDER = '3'.repeat(40)
const FILE_ID = 'file-a'
const SECTION_ID = 'section-a'
const PATH = 'src/file-a.ts'
const review: WorkspaceReview = { connectionId: 'connection', remoteId: 'remote', fullPath: 'owner/repo', number: 14 }
const node: ReviewNodeId = { kind: 'section', fileId: FILE_ID, sectionId: SECTION_ID }
const EMPTY: ReviewMarkSet = { current: [], olderHead: [] }
const OLDER_MARKS: ReviewMarkSet = { current: [], olderHead: [{ headOid: OLDER, nodeId: node, contentAnchor: null }] }
const CURRENT_MARKS: ReviewMarkSet = { current: [{ headOid: HEAD, nodeId: node, contentAnchor: 'd'.repeat(64) }], olderHead: [] }
const FIXTURE_NODE_FLOOR = 1

function fixture(): ReviewAnalysis {
  return reviewAnalysis({
    scope: {
      providerKind: 'gitHub', providerAccountId: 'account', providerRepositoryId: 'repository',
      pullRequestId: 'pull', baseOid: BASE, headOid: HEAD,
    },
    intent: 'Review', summary: 'Inspect the file', confidence: null,
    stacks: [{ id: 'stack', title: 'Stack', explanation: 'Review this file', fileIds: [FILE_ID] }],
    files: [{
      id: FILE_ID, path: PATH, previousPath: null, reviewPriority: 'primary',
      changeKind: 'runtime', explanation: 'Changed file', lineCoverage: { kind: 'complete' },
      sectionTree: { sections: [{
        id: SECTION_ID, title: 'Changed section', explanation: 'Review it',
        reviewPriority: 'primary', changeKind: 'runtime', changedLineRanges: [],
      }], branches: [] },
    }],
    fileTree: [{ stackId: 'stack', tree: { branches: [] } }],
  })
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
  ipc.listReviewMarks.mockResolvedValue({ status: 'ok', data: EMPTY })
  ipc.setReviewMark.mockResolvedValue({ status: 'ok', data: CURRENT_MARKS })
  ipc.clearReviewMark.mockResolvedValue({ status: 'ok', data: EMPTY })
})

describe('review marks', () => {
  it('carries unchanged sections, flags changed content, and identifies unseen sections after a head move', async () => {
    const analysis = fixture()
    const section = analysis.files[0]!.sectionTree!.sections[0]!
    const newNode: ReviewNodeId = { kind: 'section', fileId: FILE_ID, sectionId: 'section-new' }
    const previousNode: ReviewNodeId = { kind: 'section', fileId: 'previous-file-position', sectionId: SECTION_ID }
    analysis.files[0]!.sectionTree!.sections.push({ ...section, id: newNode.kind === 'section' ? newNode.sectionId : section.id })
    const marks = useReviewMarksStore()
    ipc.listReviewMarks.mockResolvedValue({ status: 'ok', data: {
      current: [], olderHead: [{ headOid: OLDER, nodeId: previousNode, contentAnchor: section.contentAnchor }],
    } })
    await marks.activate(review, analysis.scope, analysis)
    expect(marks.marks.olderHead.length).toBeGreaterThanOrEqual(FIXTURE_NODE_FLOOR)
    expect(marks.status(node)).toBe('reviewed')
    expect(marks.currentSection(previousNode)).toEqual(node)
    expect(marks.status(newNode)).toBe('new')
    marks.marks.olderHead[0]!.contentAnchor = 'e'.repeat(64)
    expect(marks.status(node)).toBe('changed')
    const card = mount(GcReviewCanvasCard, { props: { fileId: FILE_ID, section, path: PATH } })
    expect(card.get('[data-review-mark]').attributes('data-review-mark')).toBe('changed')
    card.unmount()
  })

  it('toggles a canvas node through typed IPC and updates stack progress', async () => {
    const analysis = fixture()
    expect(analysis.files.length).toBeGreaterThanOrEqual(FIXTURE_NODE_FLOOR)
    const marks = useReviewMarksStore()
    await marks.activate(review, analysis.scope)
    expect(marks.progress(analysis.stacks[0]!, analysis).total).toBeGreaterThanOrEqual(FIXTURE_NODE_FLOOR)
    const rail = mount(GcReviewStackRail, { props: { analysis, selectedStackId: null } })
    const card = mount(GcReviewCanvasCard, { props: { fileId: FILE_ID, section: analysis.files[0]!.sectionTree!.sections[0]!, path: PATH } })
    expect(rail.get('[data-review-progress]').text()).toBe('0 of 1 reviewed')
    await card.get('.review-canvas-reviewed').trigger('click')
    await flushPromises()
    expect(ipc.setReviewMark).toHaveBeenCalledWith({ review, scope: analysis.scope, nodeId: node })
    expect(card.get('[data-review-mark]').attributes('data-review-mark')).toBe('reviewed')
    expect(rail.get('[data-review-progress]').text()).toBe('1 of 1 reviewed')
    await card.get('.review-canvas-reviewed').trigger('click')
    await flushPromises()
    expect(ipc.clearReviewMark).toHaveBeenCalledWith({ review, scope: analysis.scope, nodeId: node })
    expect(rail.get('[data-review-progress]').text()).toBe('0 of 1 reviewed')
  })

  it('shows older head marks separately and lets the file tree mark a file', async () => {
    const analysis = fixture()
    ipc.listReviewMarks.mockResolvedValue({ status: 'ok', data: OLDER_MARKS })
    const marks = useReviewMarksStore()
    await marks.activate(review, analysis.scope)
    expect(marks.progress(analysis.stacks[0]!, analysis).total).toBeGreaterThanOrEqual(FIXTURE_NODE_FLOOR)
    const rail = mount(GcReviewStackRail, { props: { analysis, selectedStackId: null } })
    const card = mount(GcReviewCanvasCard, { props: { fileId: FILE_ID, section: analysis.files[0]!.sectionTree!.sections[0]!, path: PATH } })
    expect(card.get('[data-review-mark]').attributes('data-review-mark')).toBe('olderHead')
    expect(rail.get('[data-review-progress]').text()).toBe('0 of 1 reviewed')
    const tree = mount(GcReviewAnalysisFileTree, { props: { file: analysis.files[0]!, scope: analysis.scope, sections: analysis.files[0]!.sectionTree!.sections } })
    await tree.get('.review-analysis-file-header button[aria-label="Mark reviewed"]').trigger('click')
    await flushPromises()
    expect(ipc.setReviewMark).toHaveBeenCalledWith({ review, scope: analysis.scope, nodeId: { kind: 'file', fileId: FILE_ID } })
  })
})
