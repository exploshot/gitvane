import { SHORT_OID_LENGTH } from '@/constants/oid'
import { summaries } from '@/stores/__tests__/lazyDiffFixtures'
import { enableAutoUnmount, flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, nextTick, ref } from 'vue'

import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcContextMenu from '@/components/molecules/GcContextMenu.vue'
import GcCommitDiffPreview from '@/components/organisms/GcCommitDiffPreview.vue'
import GcCommitFileRow from '@/components/molecules/GcCommitFileRow.vue'
import GcCommitIdentity from '@/components/molecules/GcCommitIdentity.vue'
import GcCommitStatSummary from '@/components/molecules/GcCommitStatSummary.vue'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import { childCommit, FIXTURE_NOW_MS, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import GcCommitDetailPanel from '@/components/organisms/GcCommitDetailPanel.vue'
import { fileDiffStats, totalDiffStats } from '@/composables/useDiffStats'
import { REPOSITORY_COPY } from '@/constants/copy'
import { COMMIT_HASH_COPY } from '@/constants/commitHash'
import type { DiffFile, IpcError } from '@/types/generated/bindings'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'

const commands = vi.hoisted(() => ({ getDiffFile: vi.fn(), getDiffFileStats: vi.fn(), openWorkdirFile: vi.fn(), revealWorkdirFile: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

enableAutoUnmount(afterEach)
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals() })

type FileRowWrapper = VueWrapper<InstanceType<typeof GcCommitFileRow>>

const SECOND_PATH = 'other.ts'
const secondFile: DiffFile = { ...diffFile, oldPath: SECOND_PATH, newPath: SECOND_PATH, status: 'modified' }
const files = [diffFile, secondFile]
const firstPath = diffFile.newPath
if (firstPath === null) throw new Error('The diff fixture must carry a new path')
const diffFailure: IpcError = { code: 'diff', message: 'Diff unavailable' }

beforeEach(() => {
  localStorage.clear()
  vi.resetAllMocks()
  commands.getDiffFile.mockImplementation(async (_repo, _target, path) => ({ status: 'ok', data: files.find(file => (file.newPath ?? file.oldPath) === path) }))
  commands.getDiffFileStats.mockImplementation(async (_repo, _target, paths: string[]) => ({ status: 'ok', data: paths.map(path => {
    const file = files.find(file => (file.newPath ?? file.oldPath) === path)!
    return { kind: 'ready', path, ...fileDiffStats(file), binary: file.binary }
  }) }))
})

function mountPanel() {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  const wrapper = mount(GcCommitDetailPanel, { props: { now: FIXTURE_NOW_MS }, global: { plugins: [pinia] } })
  return { store, wrapper, toasts: useToastStore(pinia) }
}

describe('GcCommitDetailPanel', () => {
  it('publishes one workdir open failure while mounted', async () => {
    commands.openWorkdirFile.mockResolvedValue({ status: 'error', error: { code: 'validation', message: 'File unavailable' } })
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: '/repo', commitGraph: [rootCommit], selectedSha: rootCommit.sha,
      commitDiffFileSummaries: summaries([diffFile]), commitDiffFiles: [], commitDiffLoadState: 'ready' })
    await nextTick()

    wrapper.findComponent(GcContextMenu).vm.$emit('select', 'default-program')
    await flushPromises()

    const published = useMessagesStore().items.filter(item => item.text === 'File unavailable')
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  it('does not render scheduler saturation in commit diff errors', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({
      commitGraph: [childCommit], selectedSha: childCommit.sha,
      commitDiffLoadState: 'error',
      commitDiffError: { code: 'scheduler_saturated', message: 'scheduler saturated' },
    })
    await nextTick()
    expect(wrapper.text()).not.toContain('scheduler saturated')
    store.commitDiffFileSummaries = summaries([diffFile])
    await nextTick()
    expect(wrapper.text()).not.toContain('scheduler saturated')
  })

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
    expect(wrapper.get('[data-commit-sha]').text()).toBe(childCommit.sha.slice(0, SHORT_OID_LENGTH))
    expect(wrapper.get('[data-parent-sha]').text()).toBe(rootCommit.sha.slice(0, SHORT_OID_LENGTH))
    expect(wrapper.get('[data-commit-sha]').text()).toHaveLength(SHORT_OID_LENGTH)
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

  it('names a root commit as parentless and explains its comparison without an empty-body placeholder', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ commitGraph: [rootCommit], selectedSha: rootCommit.sha })
    await nextTick()

    expect(wrapper.get('[data-parent-sha]').text()).toBe(REPOSITORY_COPY.rootCommit)
    expect(wrapper.get('[data-parent-sha]').find('button').exists()).toBe(false)
    expect(wrapper.text()).toContain(REPOSITORY_COPY.rootCommitDiff)
    expect(wrapper.text()).not.toContain(REPOSITORY_COPY.noBody)
  })

  it('counts root additions with the empty-tree target and labels the comparison', async () => {
    commands.getDiffFileStats.mockResolvedValue({ status: 'ok', data: [
      { kind: 'ready', path: firstPath, additions: 3, deletions: 0, binary: false },
      { kind: 'ready', path: SECOND_PATH, additions: 0, deletions: 0, binary: true },
    ] })
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: '/repo', commitGraph: [rootCommit], selectedSha: rootCommit.sha,
      commitDiffFileSummaries: summaries(files), commitDiffFiles: [], commitDiffLoadState: 'ready' })
    await nextTick()
    await new Promise(resolve => setTimeout(resolve, 0))
    await flushPromises()
    expect(commands.getDiffFileStats).toHaveBeenCalledTimes(1)
    expect(commands.getDiffFileStats).toHaveBeenCalledWith('/repo',
      { kind: 'emptyTreeToTree', newSha: rootCommit.sha }, [firstPath, SECOND_PATH])
    expect(wrapper.findAllComponents(GcCommitFileRow)).toHaveLength(files.length)
    expect(wrapper.getComponent(GcCommitStatSummary).props('stats')).toEqual({ additions: 3, deletions: 0 })
    expect(wrapper.get('[data-root-commit-comparison]').text()).toBe(REPOSITORY_COPY.rootCommitDiff)
    expect(wrapper.get('[data-parent-sha]').find('button').exists()).toBe(false)
  })

  it('shows the diff load state and a typed IPC error instead of stale files', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({
      commitGraph: [childCommit], selectedSha: childCommit.sha,
      repoPath: '/repo', commitDiffFileSummaries: summaries(files), commitDiffFiles: [], commitDiffLoadState: 'ready',
    })
    await nextTick()
    expect(wrapper.findAllComponents(GcCommitFileRow).length).toBeGreaterThan(0)

    store.$patch({ commitDiffLoadState: 'loading', commitDiffFileSummaries: [] })
    await nextTick()
    expect(wrapper.text()).not.toMatch(/Loading diff/i)
    expect(wrapper.findAllComponents(GcCommitFileRow)).toHaveLength(0)

    store.$patch({ commitDiffLoadState: 'error', commitDiffError: diffFailure })
    await nextTick()
    expect(wrapper.text()).not.toContain(diffFailure.code)
    expect(wrapper.text()).not.toContain(diffFailure.message)
    expect(wrapper.findAllComponents(GcCommitFileRow)).toHaveLength(0)
  })

  it('summarises the changed files and asks for a file before previewing a diff', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({
      commitGraph: [childCommit], selectedSha: childCommit.sha,
      repoPath: '/repo', commitDiffFileSummaries: summaries(files), commitDiffFiles: [], commitDiffLoadState: 'ready',
    })
    await nextTick()

    await new Promise(resolve => setTimeout(resolve, 0))
    await flushPromises()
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

  it('shows unknown counts instead of a false zero total before background statistics complete', async () => {
    let resolve!: (value: unknown) => void
    commands.getDiffFileStats.mockReturnValue(new Promise(done => { resolve = done }))
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: '/repo', commitGraph: [childCommit], selectedSha: childCommit.sha,
      commitDiffFileSummaries: summaries(files), commitDiffLoadState: 'ready' })
    await nextTick()
    await new Promise(done => setTimeout(done, 0))
    expect(commands.getDiffFileStats).toHaveBeenCalledTimes(1)
    expect(wrapper.findAllComponents(GcCommitFileRow)).toHaveLength(files.length)
    expect(wrapper.findComponent(GcCommitStatSummary).exists()).toBe(false)
    expect(wrapper.text()).not.toContain(REPOSITORY_COPY.additions(0))
    resolve({ status: 'ok', data: files.map(file => ({ kind: 'ready', path: file.newPath, ...fileDiffStats(file), binary: file.binary })) })
    await flushPromises()
    expect(wrapper.getComponent(GcCommitStatSummary).props('stats')).toEqual(totalDiffStats(files))
  })

  it('reprioritizes history statistics when its outer inspector scrolls', async () => {
    const visibleFileIndex = 100
    const rowHeight = 20
    const viewportHeight = 80
    const frames: FrameRequestCallback[] = []
    vi.spyOn(globalThis, 'requestAnimationFrame').mockImplementation(callback => { frames.push(callback); return frames.length })
    vi.spyOn(globalThis, 'cancelAnimationFrame').mockImplementation(() => {})
    const pending: (() => void)[] = []
    commands.getDiffFileStats.mockImplementation((_repo, _target, paths: string[]) => {
      const response = { status: 'ok', data: paths.map(path => ({ kind: 'ready', path, additions: 1, deletions: 1, binary: false })) }
      if (pending.length < 2) return new Promise(resolve => { pending.push(() => resolve(response)) })
      return Promise.resolve(response)
    })
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    const entries = Array.from({ length: 128 }, (_, index) => ({ oldPath: null, newPath: `file-${index}.txt`, status: 'added' as const }))
    store.$patch({ repoPath: '/repo', commitGraph: [childCommit], selectedSha: childCommit.sha,
      commitDiffFileSummaries: entries, commitDiffLoadState: 'ready' })
    const wrapper = mount(defineComponent({
      components: { GcCommitDetailPanel },
      setup() { return { container: ref<HTMLElement | null>(null), now: FIXTURE_NOW_MS } },
      template: '<div ref="container" data-inspector-scroll style="height:80px;overflow-y:auto"><GcCommitDetailPanel :now="now" :scroll-container="container" /></div>',
    }), { global: { plugins: [pinia] } })
    await nextTick()
    frames.splice(0).forEach(callback => callback(0))
    await new Promise(resolve => setTimeout(resolve, 0))
    expect(commands.getDiffFileStats).toHaveBeenCalledTimes(2)
    expect(pending).toHaveLength(2)
    const scroll = wrapper.get<HTMLElement>('[data-inspector-scroll]')
    vi.spyOn(scroll.element, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 200, viewportHeight))
    const list = wrapper.get<HTMLElement>('[data-diff-stats-list]')
    vi.spyOn(list.element, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 200, viewportHeight))
    const rows = wrapper.findAll<HTMLElement>('[data-commit-file-path]')
    expect(rows).toHaveLength(entries.length)
    rows.forEach((row, index) => {
      const top = (index - visibleFileIndex) * rowHeight
      vi.spyOn(row.element, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, top, 200, rowHeight))
    })
    await scroll.trigger('scroll')
    expect(frames.length).toBeGreaterThan(0)
    frames.splice(0).forEach(callback => callback(0))
    pending.forEach(resolve => resolve())
    await flushPromises()
    expect(commands.getDiffFileStats.mock.calls.length).toBeGreaterThan(2)
    expect(commands.getDiffFileStats.mock.calls[2]![2][0]).toBe(`file-${visibleFileIndex}.txt`)
  })

  it('previews the file the reader selects', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({
      commitGraph: [childCommit], selectedSha: childCommit.sha,
      repoPath: '/repo', commitDiffFileSummaries: summaries(files), commitDiffFiles: [], commitDiffLoadState: 'ready',
    })
    await nextTick()

    const rows = wrapper.findAllComponents(GcCommitFileRow)
    expect(rows).toHaveLength(files.length)
    await rows[1]!.trigger('click')
    await flushPromises()

    expect(store.selectedPath).toBe(SECOND_PATH)
    const preview = wrapper.findComponent(GcCommitDiffPreview)
    expect(preview.exists()).toBe(true)
    expect(preview.props('path')).toBe(SECOND_PATH)
    expect(preview.props('file')).toEqual(secondFile)
    expect(preview.props('target')).toEqual({ kind: 'treeToTree', oldSha: rootCommit.sha, newSha: childCommit.sha })
    expect(rows[1]!.props('selected')).toBe(true)
    expect(rows[0]!.props('selected')).toBe(false)
  })

  it('shows an error when copying a file path fails', async () => {
    const { store, wrapper, toasts } = mountPanel()
    store.$patch({ commitGraph: [childCommit], selectedSha: childCommit.sha,
      repoPath: '/repo', commitDiffFileSummaries: summaries(files), commitDiffLoadState: 'ready' })
    const writeText = vi.fn().mockRejectedValue(new Error('Clipboard denied'))
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } })
    await nextTick()

    wrapper.findComponent(GcContextMenu).vm.$emit('select', 'copy-path')
    await flushPromises()

    expect(writeText).toHaveBeenCalledWith(firstPath)
    expect(toasts.items.length).toBeGreaterThan(0)
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.kind).toBe('error')
    expect(toasts.items[0]?.message).toBe('Clipboard denied')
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
