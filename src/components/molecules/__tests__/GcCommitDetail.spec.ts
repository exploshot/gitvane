import { mount, type VueWrapper } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcUserAvatar from '@/components/atoms/GcUserAvatar.vue'
import GcCommitDiffLine from '@/components/molecules/GcCommitDiffLine.vue'
import GcDiffLine from '@/components/molecules/GcDiffLine.vue'
import GcVirtualDiff from '@/components/molecules/GcVirtualDiff.vue'
import GcCommitDiffPreview from '@/components/molecules/GcCommitDiffPreview.vue'
import GcCommitFileRow from '@/components/molecules/GcCommitFileRow.vue'
import GcCommitIdentity from '@/components/molecules/GcCommitIdentity.vue'
import GcCommitStatSummary from '@/components/molecules/GcCommitStatSummary.vue'
import { diffFilePath, diffStatBar, fileDiffStats } from '@/composables/useDiffStats'
import { relativeLong } from '@/composables/useRelativeTime'
import { REPOSITORY_COPY } from '@/constants/copy'
import { DIFF_COPY, DIFF_ORIGINS } from '@/constants/diff'
import { DIFF_STAT_BAR_SEGMENTS, DIFF_STAT_BAR_TONES } from '@/constants/repositoryView'
import { STATUS_CODE_LETTERS, STATUS_CODE_TONES } from '@/constants/repositoryStatus'
import type { DiffFile } from '@/types/generated/bindings'
import { diffFile, mixedHunk } from './diffFixtures'
import { authorSignature, FIXTURE_NOW_MS } from './repositoryFixtures'

const FILE_COUNT = 4
const MIXED_STATS = { additions: 3, deletions: 1 }
const EMPTY_STATS = { additions: 0, deletions: 0 }
const filePath = diffFilePath(diffFile)
if (filePath === null) throw new Error('The diff fixture must carry a path')

describe('GcCommitIdentity', () => {
  it('shows the author, their initials and when the commit landed', () => {
    const wrapper = mount(GcCommitIdentity, { props: { signature: authorSignature, now: FIXTURE_NOW_MS } })
    expect(wrapper.getComponent(GcUserAvatar).props()).toMatchObject({
      initials: 'AL',
      label: authorSignature.name,
      size: 'detail',
    })
    expect(wrapper.text()).toContain(authorSignature.name)
    expect(wrapper.text()).toContain(
      REPOSITORY_COPY.committed(relativeLong(authorSignature.timestamp, FIXTURE_NOW_MS)),
    )
  })

  it('falls back to the email when the signature carries no name', () => {
    const anonymous = { ...authorSignature, name: '   ' }
    const wrapper = mount(GcCommitIdentity, { props: { signature: anonymous, now: FIXTURE_NOW_MS } })
    expect(wrapper.text()).toContain(anonymous.email)
    expect(wrapper.getComponent(GcUserAvatar).props('label')).toBe(anonymous.email)
  })
})

describe('GcCommitStatSummary', () => {
  it('summarises files, additions, deletions and paints the proportional bar', () => {
    const wrapper = mount(GcCommitStatSummary, { props: { fileCount: FILE_COUNT, stats: MIXED_STATS } })
    expect(wrapper.text()).toContain(REPOSITORY_COPY.files(FILE_COUNT))
    expect(wrapper.text()).toContain(REPOSITORY_COPY.additions(MIXED_STATS.additions))
    expect(wrapper.text()).toContain(REPOSITORY_COPY.deletions(MIXED_STATS.deletions))
    const segments = wrapper.findAll('[data-segment-origin]')
    expect(segments.length).toBeGreaterThan(0)
    expect(segments).toHaveLength(DIFF_STAT_BAR_SEGMENTS)
    expect(segments.map((segment) => segment.attributes('data-segment-origin')))
      .toEqual(diffStatBar(MIXED_STATS))
    for (const segment of segments) {
      const origin = segment.attributes('data-segment-origin')
      expect(origin === 'addition' || origin === 'deletion').toBe(true)
      expect(segment.classes()).toContain(DIFF_STAT_BAR_TONES[origin === 'addition' ? 'addition' : 'deletion'])
    }
  })

  it('paints no bar for a commit with no line changes', () => {
    const populated = mount(GcCommitStatSummary, { props: { fileCount: FILE_COUNT, stats: MIXED_STATS } })
    expect(populated.findAll('[data-segment-origin]').length).toBeGreaterThan(0)
    const wrapper = mount(GcCommitStatSummary, { props: { fileCount: 0, stats: EMPTY_STATS } })
    expect(wrapper.findAll('[data-segment-origin]')).toHaveLength(0)
    expect(wrapper.text()).toContain(REPOSITORY_COPY.files(0))
  })
})

describe('GcCommitFileRow', () => {
  it('shows the status letter, path and per-file counts, and emits its path', async () => {
    const stats = fileDiffStats(diffFile)
    expect(stats.additions + stats.deletions).toBeGreaterThan(0)
    const wrapper = mount(GcCommitFileRow, { props: { file: diffFile, path: filePath, selected: false } })
    expect(wrapper.attributes('data-selected')).toBe('false')
    expect(wrapper.text()).toContain(STATUS_CODE_LETTERS[diffFile.status])
    expect(wrapper.get(`.${STATUS_CODE_TONES[diffFile.status]}`).text()).toBe(STATUS_CODE_LETTERS[diffFile.status])
    expect(wrapper.get(`[title="${filePath}"]`).text()).toBe(filePath)
    expect(wrapper.text()).toContain(REPOSITORY_COPY.additions(stats.additions))
    expect(wrapper.text()).toContain(REPOSITORY_COPY.deletions(stats.deletions))

    await wrapper.trigger('click')
    expect(wrapper.emitted('select')).toEqual([[filePath]])
  })

  it('marks the selected file', () => {
    const wrapper = mount(GcCommitFileRow, { props: { file: diffFile, path: filePath, selected: true } })
    expect(wrapper.attributes('data-selected')).toBe('true')
    expect(wrapper.classes()).toContain('bg-acbg')
  })
})

describe('GcCommitDiffLine', () => {
  it('marks each origin in a single gutter and escapes untrusted content', () => {
    expect(mixedHunk.lines.length).toBeGreaterThan(0)
    const wrappers = mixedHunk.lines.map((line) => mount(GcCommitDiffLine, { props: { line } }))
    expect(wrappers.map((wrapper) => [
      wrapper.attributes('data-origin'),
      wrapper.get('[data-origin-marker]').text(),
      wrapper.get('[data-origin-marker]').attributes('aria-label'),
    ])).toEqual(mixedHunk.lines.map((line) => [
      line.origin,
      DIFF_ORIGINS[line.origin].marker.trim(),
      DIFF_COPY.origins[line.origin],
    ]))
    const addition = wrappers.find((wrapper) => wrapper.attributes('data-origin') === 'addition')
    expect(addition).toBeDefined()
    const content = addition!.get('[data-content]')
    expect(content.element.textContent).toBe('<script>unsafe()</script>�\n')
    expect(content.find('script').exists()).toBe(false)
    expect(addition!.classes()).toContain('whitespace-pre')
  })
})

describe('GcCommitDiffPreview', () => {
  it('renders a small diff through the shared unified viewport', () => {
    const wrapper = mount(GcCommitDiffPreview, { props: { file: diffFile, path: filePath } })
    expect(wrapper.get('header').text()).toContain(filePath)
    expect(wrapper.get('header').text()).toContain(REPOSITORY_COPY.unified)
    const lines = wrapper.findAllComponents(GcDiffLine)
    expect(lines.length).toBeGreaterThan(0)
    expect(lines).toHaveLength(mixedHunk.lines.length)
    expect(lines.map((line: VueWrapper<InstanceType<typeof GcDiffLine>>) => line.props('line').origin))
      .toEqual(mixedHunk.lines.map((line) => line.origin))
    expect(wrapper.getComponent(GcVirtualDiff).props('hunks')).toEqual(diffFile.hunks)
  })

  it('explains a binary file instead of rendering lines', () => {
    const binary: DiffFile = { ...diffFile, binary: true }
    const wrapper = mount(GcCommitDiffPreview, { props: { file: binary, path: filePath } })
    expect(wrapper.text()).toContain(DIFF_COPY.binary)
    expect(wrapper.findAllComponents(GcDiffLine)).toHaveLength(0)
  })

  it('explains a file the core returned without hunks', () => {
    const populated = mount(GcCommitDiffPreview, { props: { file: diffFile, path: filePath } })
    expect(populated.findAllComponents(GcDiffLine).length).toBeGreaterThan(0)
    const empty: DiffFile = { ...diffFile, hunks: [] }
    const wrapper = mount(GcCommitDiffPreview, { props: { file: empty, path: filePath } })
    expect(wrapper.text()).toContain(DIFF_COPY.noHunks)
    expect(wrapper.findAllComponents(GcDiffLine)).toHaveLength(0)
  })
})
