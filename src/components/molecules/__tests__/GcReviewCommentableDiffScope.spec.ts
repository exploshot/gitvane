import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { defineComponent, h } from 'vue'
import type { PropType } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import GcReviewCommentableDiff from '@/components/organisms/GcReviewCommentableDiff.vue'
import { REVIEW_SCOPED_DIFF_COPY } from '@/constants/reviewDiff'
import type { DiffHunk, DiffLine, ReviewAnchor } from '@/types/generated/bindings'

vi.mock('@/types/generated/bindings', () => ({
  commands: {
    saveReviewDraft: vi.fn(),
    resolveReviewTabRepository: vi.fn(),
    deleteDraftComment: vi.fn(),
    discardReviewDraft: vi.fn(),
    submitReviewDraft: vi.fn(),
    confirmReviewDraftSubmission: vi.fn(),
    reopenUnconfirmedReviewDraft: vi.fn(),
    computeAnchorContextHash: vi.fn(),
  },
}))

const PATH = '.claude/hooks/guard-yt.py'
const OID_LENGTH = 40
const BASE_OID = 'a'.repeat(OID_LENGTH)
const HEAD_OID = 'b'.repeat(OID_LENGTH)
const HASH = 'c'.repeat(OID_LENGTH)

function diffLine(newLineno: number): DiffLine {
  const content = `line ${newLineno}\n`
  return { origin: 'addition', oldLineno: null, newLineno, content, rawContent: [...new TextEncoder().encode(content)] }
}

const OLD_SIDE_LINE_OFFSET = 100
const OLD_SIDE_EXTRA_LINES = 2

function diffHunk(newStart: number, newLines: number): DiffHunk {
  const oldStart = newStart + OLD_SIDE_LINE_OFFSET
  const oldLines = newLines + OLD_SIDE_EXTRA_LINES
  return {
    selection: null,
    header: `@@ -${oldStart},${oldLines} +${newStart},${newLines} @@`,
    oldStart,
    oldLines,
    newStart,
    newLines,
    lines: Array.from({ length: newLines }, (_, offset) => diffLine(newStart + offset)),
  }
}

function anchor(lineStart: number, lineEnd: number, side: ReviewAnchor['side'] = 'new'): ReviewAnchor {
  return {
    filePath: PATH, side, lineStart, lineEnd,
    baseOid: BASE_OID, headOid: HEAD_OID, contextHash: HASH, targetHash: HASH,
  }
}

const FIRST_HUNK = diffHunk(1, 5)
const SECOND_HUNK = diffHunk(20, 4)
const THIRD_HUNK = diffHunk(40, 6)
const FOURTH_HUNK = diffHunk(60, 3)
const FILE_HUNKS: readonly DiffHunk[] = [FIRST_HUNK, SECOND_HUNK, THIRD_HUNK, FOURTH_HUNK]

const COVERING_RANGES: readonly ReviewAnchor[] = [anchor(2, 3), anchor(45, 52)]
const COVERED_HEADERS: readonly string[] = [FIRST_HUNK.header, THIRD_HUNK.header]
const UNCOVERED_HEADERS: readonly string[] = [SECOND_HUNK.header, FOURTH_HUNK.header]
const EVERY_HUNK_RANGES: readonly ReviewAnchor[] = FILE_HUNKS.map(
  (hunk) => anchor(hunk.newStart, hunk.newStart + hunk.newLines - 1),
)

const VirtualDiffStub = defineComponent({
  props: { hunks: { type: Array as PropType<readonly DiffHunk[]>, required: true } },
  setup(props) {
    return () => h('ul', props.hunks.map((hunk) => h('li', { class: 'stub-hunk' }, hunk.header)))
  },
})
const DependencyInsightsStub = defineComponent({
  setup(_, { slots }) {
    return () => h('div', slots.default?.({ decorations: undefined, interact: () => {} }))
  },
})

function mountScoped(changedRanges: readonly ReviewAnchor[], hunks: readonly DiffHunk[] = FILE_HUNKS) {
  return mount(GcReviewCommentableDiff, {
    props: { hunks, changedRanges, path: PATH, contextKey: 'node-1' },
    global: {
      stubs: {
        GcVirtualDiff: VirtualDiffStub,
        GcDependencyDiffInsights: DependencyInsightsStub,
        GcSettingsSegmented: true,
      },
    },
  })
}

function renderedHeaders(wrapper: ReturnType<typeof mountScoped>): string[] {
  return wrapper.findAll('.stub-hunk').map((node) => node.text())
}

function revealControl(wrapper: ReturnType<typeof mountScoped>) {
  return wrapper.findAll('button').find((button) => button.text() === REVIEW_SCOPED_DIFF_COPY.reveal)
}

describe('GcReviewCommentableDiff changed-range scoping', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  it('renders only the hunks overlapping the node changed ranges', () => {
    expect(COVERED_HEADERS.length).toBeGreaterThan(0)
    expect(FILE_HUNKS.length).toBeGreaterThan(COVERED_HEADERS.length)
    expect(UNCOVERED_HEADERS.length).toBe(FILE_HUNKS.length - COVERED_HEADERS.length)

    const wrapper = mountScoped(COVERING_RANGES)

    expect(renderedHeaders(wrapper)).toEqual([...COVERED_HEADERS])
    for (const header of UNCOVERED_HEADERS) expect(wrapper.text()).not.toContain(header)
    expect(wrapper.text()).toContain(REVIEW_SCOPED_DIFF_COPY.hiddenHunks(UNCOVERED_HEADERS.length))
  })

  it('reveals the previously hidden hunks when the whole file is shown', async () => {
    expect(UNCOVERED_HEADERS.length).toBeGreaterThan(0)
    const wrapper = mountScoped(COVERING_RANGES)
    const reveal = revealControl(wrapper)
    expect(reveal).toBeDefined()

    await reveal!.trigger('click')

    expect(renderedHeaders(wrapper)).toEqual(FILE_HUNKS.map((hunk) => hunk.header))
    expect(wrapper.findAll('button').some((button) => button.text() === REVIEW_SCOPED_DIFF_COPY.restrict)).toBe(true)
  })

  it('omits the hidden-hunk affordance when the node covers every hunk', () => {
    expect(EVERY_HUNK_RANGES.length).toBe(FILE_HUNKS.length)
    const wrapper = mountScoped(EVERY_HUNK_RANGES)

    expect(renderedHeaders(wrapper)).toEqual(FILE_HUNKS.map((hunk) => hunk.header))
    expect(wrapper.find('[data-review-scoped-diff-notice]').exists()).toBe(false)
  })

  it('keeps a hunk that overlaps a changed range by a single line', () => {
    const lastLineOfThird = THIRD_HUNK.newStart + THIRD_HUNK.newLines - 1
    const firstLineOfFourth = FOURTH_HUNK.newStart
    expect(lastLineOfThird).toBeLessThan(firstLineOfFourth)

    const trailingEdge = mountScoped([anchor(lastLineOfThird, lastLineOfThird)])
    expect(renderedHeaders(trailingEdge)).toEqual([THIRD_HUNK.header])

    const leadingEdge = mountScoped([anchor(firstLineOfFourth, firstLineOfFourth)])
    expect(renderedHeaders(leadingEdge)).toEqual([FOURTH_HUNK.header])
  })

  it('scopes an old-side range against the old line numbering', () => {
    const everyHeader = renderedHeaders(mountScoped([]))
    expect(everyHeader.length).toBeGreaterThan(1)
    expect(everyHeader).toContain(SECOND_HUNK.header)

    const oldSide = renderedHeaders(mountScoped([anchor(SECOND_HUNK.oldStart, SECOND_HUNK.oldStart, 'old')]))
    const newSide = renderedHeaders(mountScoped([anchor(SECOND_HUNK.oldStart, SECOND_HUNK.oldStart)]))

    expect(oldSide).toEqual([SECOND_HUNK.header])
    expect(newSide).toEqual([])
  })

  it('renders every hunk when no changed range is supplied', () => {
    expect(FILE_HUNKS.length).toBeGreaterThan(1)
    const wrapper = mountScoped([])

    expect(renderedHeaders(wrapper)).toEqual(FILE_HUNKS.map((hunk) => hunk.header))
    expect(wrapper.find('[data-review-scoped-diff-notice]').exists()).toBe(false)
  })
})
