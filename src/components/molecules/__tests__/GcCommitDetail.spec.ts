import { mount, type VueWrapper } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it } from 'vitest'

import GcDiffLine from '@/components/molecules/GcDiffLine.vue'
import GcVirtualDiff from '@/components/organisms/GcVirtualDiff.vue'
import GcCommitDiffPreview from '@/components/organisms/GcCommitDiffPreview.vue'
import GcCommitFileRow from '@/components/molecules/GcCommitFileRow.vue'
import { diffFilePath, fileDiffStats } from '@/composables/useDiffStats'
import { relativeLong } from '@/composables/useRelativeTime'
import { REPOSITORY_COPY } from '@/constants/copy'
import { DIFF_LAYOUT_OPTIONS } from '@/constants/diffLayout'
import { DIFF_COPY } from '@/constants/diff'
import { DIFF_STAT_BAR_TONES } from '@/constants/repositoryView'
import { STATUS_CODE_LETTERS, STATUS_CODE_TONES } from '@/constants/repositoryStatus'
import type { DiffFile } from '@/types/generated/bindings'
import { diffFile, mixedHunk } from './diffFixtures'
import { FIXTURE_NOW_MS } from './repositoryFixtures'

const filePath = diffFilePath(diffFile)
beforeEach(() => setActivePinia(createPinia()))
if (filePath === null) throw new Error('The diff fixture must carry a path')

describe('GcCommitFileRow', () => {
  it('shows the status letter, path and per-file counts, and emits its path', async () => {
    const stats = fileDiffStats(diffFile)
    expect(stats.additions + stats.deletions).toBeGreaterThan(0)
    const wrapper = mount(GcCommitFileRow, { props: { file: diffFile, path: filePath, selected: false } })
    expect(wrapper.attributes('data-selected')).toBe('false')
    expect(wrapper.text()).toContain(STATUS_CODE_LETTERS[diffFile.status])
    expect(wrapper.get(`.${STATUS_CODE_TONES[diffFile.status]}`).text()).toBe(STATUS_CODE_LETTERS[diffFile.status])
    expect(wrapper.get(`[title="${filePath}"]`).attributes('title')).toBe(filePath)
    expect(wrapper.get('[data-file-basename]').text()).toBe(filePath)
    expect(wrapper.get('.sr-only').text()).toBe(filePath)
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

describe('GcCommitDiffPreview', () => {
  it('renders a small diff through the shared unified viewport', () => {
    const wrapper = mount(GcCommitDiffPreview, { props: { file: diffFile, path: filePath } })
    expect(wrapper.get('header').text()).toContain(filePath)
    expect(wrapper.get('header').text()).toContain(DIFF_LAYOUT_OPTIONS[0]!.label)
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
