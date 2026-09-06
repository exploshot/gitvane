import { enableAutoUnmount, mount, type VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { nextTick } from 'vue'

import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcCommitDiffPreview from '@/components/molecules/GcCommitDiffPreview.vue'
import GcCommitFileRow from '@/components/molecules/GcCommitFileRow.vue'
import GcCommitIdentity from '@/components/molecules/GcCommitIdentity.vue'
import GcCommitStatSummary from '@/components/molecules/GcCommitStatSummary.vue'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import { childCommit, FIXTURE_NOW_MS, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import GcCommitDetailPanel from '@/components/organisms/GcCommitDetailPanel.vue'
import { totalDiffStats } from '@/composables/useDiffStats'
import { REPOSITORY_COPY } from '@/constants/copy'
import { COMMIT_HASH_COPY } from '@/constants/commitHash'
import { DIFF_COPY } from '@/constants/diff'
import { DETAIL_SHA_LENGTH } from '@/constants/repositoryView'
import type { DiffFile, IpcError } from '@/types/generated/bindings'
import { useRepositoryStore } from '@/stores/repository'

enableAutoUnmount(afterEach)

type FileRowWrapper = VueWrapper<InstanceType<typeof GcCommitFileRow>>

const SECOND_PATH = 'other.ts'
const secondFile: DiffFile = { ...diffFile, oldPath: SECOND_PATH, newPath: SECOND_PATH, status: 'modified' }
const files = [diffFile, secondFile]
const firstPath = diffFile.newPath
if (firstPath === null) throw new Error('The diff fixture must carry a new path')
const diffFailure: IpcError = { code: 'diff', message: 'Diff unavailable' }

beforeEach(() => {
  localStorage.clear()
})

function mountPanel() {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  const wrapper = mount(GcCommitDetailPanel, { props: { now: FIXTURE_NOW_MS }, global: { plugins: [pinia] } })
  return { store, wrapper }
}

describe('GcCommitDetailPanel', () => {
  it('asks for a selection before a commit is chosen', () => {
    const { wrapper } = mountPanel()
    const empty = wrapper.findComponent(GcEmptyState)
    expect(empty.exists()).toBe(true)
    expect(empty.props('line')).toBe(REPOSITORY_COPY.noSelection)
    expect(wrapper.findComponent(GcCommitIdentity).exists()).toBe(false)
  })

  it('shows the subject, author, short commit and parent shas and the body', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ commitGraph: [childCommit, rootCommit], selectedSha: childCommit.sha })
    await nextTick()

    expect(wrapper.text()).toContain(childCommit.summary)
    expect(wrapper.findComponent(GcCommitIdentity).props('signature')).toEqual(childCommit.author)
    expect(wrapper.get('[data-commit-sha]').text()).toBe(childCommit.sha.slice(0, DETAIL_SHA_LENGTH))
    expect(wrapper.get('[data-parent-sha]').text()).toBe(rootCommit.sha.slice(0, DETAIL_SHA_LENGTH))
    expect(wrapper.get('[data-commit-sha]').text()).toHaveLength(DETAIL_SHA_LENGTH)
    expect(wrapper.text()).toContain(childCommit.body)
  })

  it('offers navigation to every merge parent using full SHAs', async () => {
    const { store, wrapper } = mountPanel()
    const parents = [rootCommit.sha, 'c'.repeat(40)]
    store.$patch({ commitGraph: [{ ...childCommit, parents }], selectedSha: childCommit.sha })
    await nextTick()
    const controls = wrapper.findAll('[data-parent-sha] [data-ui="commit-hash.reveal"]')
    expect(controls).toHaveLength(2)
    expect(wrapper.text()).toContain(COMMIT_HASH_COPY.previous)
    expect(wrapper.text()).toContain(COMMIT_HASH_COPY.merged)
    expect(wrapper.text()).toContain(COMMIT_HASH_COPY.mergeExplanation)
    for (const control of controls) await control.trigger('click')
    await wrapper.get('[data-commit-sha] [data-ui="commit-hash.reveal"]').trigger('click')
    expect(wrapper.emitted('navigate')).toEqual([...parents.map(sha => [sha]), [childCommit.sha]])
  })

  it('names a root commit as parentless and explains a missing body', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ commitGraph: [rootCommit], selectedSha: rootCommit.sha })
    await nextTick()

    expect(wrapper.get('[data-parent-sha]').text()).toBe(REPOSITORY_COPY.rootCommit)
    expect(wrapper.get('[data-parent-sha]').find('button').exists()).toBe(false)
    expect(wrapper.text()).toContain(REPOSITORY_COPY.noBody)
  })

  it('shows the diff load state and a typed IPC error instead of stale files', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({
      commitGraph: [childCommit], selectedSha: childCommit.sha,
      commitDiffFiles: files, commitDiffLoadState: 'ready',
    })
    await nextTick()
    expect(wrapper.findAllComponents(GcCommitFileRow).length).toBeGreaterThan(0)

    store.$patch({ commitDiffLoadState: 'loading' })
    await nextTick()
    expect(wrapper.text()).toContain(DIFF_COPY.loading)
    expect(wrapper.findAllComponents(GcCommitFileRow)).toHaveLength(0)

    store.$patch({ commitDiffLoadState: 'error', commitDiffError: diffFailure })
    await nextTick()
    expect(wrapper.text()).toContain(diffFailure.code)
    expect(wrapper.text()).toContain(diffFailure.message)
    expect(wrapper.findAllComponents(GcCommitFileRow)).toHaveLength(0)
  })

  it('summarises the changed files and asks for a file before previewing a diff', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({
      commitGraph: [childCommit], selectedSha: childCommit.sha,
      commitDiffFiles: files, commitDiffLoadState: 'ready',
    })
    await nextTick()

    const summary = wrapper.findComponent(GcCommitStatSummary)
    expect(summary.exists()).toBe(true)
    expect(summary.props('fileCount')).toBe(files.length)
    expect(summary.props('stats')).toEqual(totalDiffStats(files))
    const rows = wrapper.findAllComponents(GcCommitFileRow)
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(files.length)
    expect(rows.map((row: FileRowWrapper) => row.props('path'))).toEqual([firstPath, SECOND_PATH])
    expect(wrapper.findComponent(GcCommitDiffPreview).exists()).toBe(false)
    expect(wrapper.text()).toContain(REPOSITORY_COPY.noFileSelection)
  })

  it('previews the file the reader selects', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({
      commitGraph: [childCommit], selectedSha: childCommit.sha,
      commitDiffFiles: files, commitDiffLoadState: 'ready',
    })
    await nextTick()

    const rows = wrapper.findAllComponents(GcCommitFileRow)
    expect(rows).toHaveLength(files.length)
    await rows[1]!.trigger('click')
    await nextTick()

    expect(store.selectedPath).toBe(SECOND_PATH)
    const preview = wrapper.findComponent(GcCommitDiffPreview)
    expect(preview.exists()).toBe(true)
    expect(preview.props('path')).toBe(SECOND_PATH)
    expect(preview.props('file')).toEqual(secondFile)
    expect(rows[1]!.props('selected')).toBe(true)
    expect(rows[0]!.props('selected')).toBe(false)
  })

  it('reports a commit whose diff carries no files', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({
      commitGraph: [childCommit], selectedSha: childCommit.sha,
      commitDiffFiles: [], commitDiffLoadState: 'ready',
    })
    await nextTick()

    expect(wrapper.text()).toContain(REPOSITORY_COPY.noFiles)
    expect(wrapper.findAllComponents(GcCommitFileRow)).toHaveLength(0)
    expect(wrapper.findComponent(GcCommitStatSummary).exists()).toBe(false)
  })
})
