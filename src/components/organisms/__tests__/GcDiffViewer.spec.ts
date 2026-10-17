import { installLazyFileResponses, summaries } from '@/stores/__tests__/lazyDiffFixtures'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcVirtualDiff from '@/components/organisms/GcVirtualDiff.vue'
import GcDiffLine from '@/components/molecules/GcDiffLine.vue'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import GcDiffViewer from '@/components/organisms/GcDiffViewer.vue'
import { useMessagesStore } from '@/stores/messages'
import GcRepositoryView from '@/components/views/GcRepositoryView.vue'
import { DIFF_COPY, DIFF_TARGET_KINDS } from '@/constants/diff'
import { DIFF_VIEWPORT } from '@/constants/diffViewport'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import type { BranchRef } from '@/types/generated/bindings'

const { listDiffFiles, getDiffFile, stageHunk, listBranchIntegrationSessions } = vi.hoisted(() => ({
  listDiffFiles: vi.fn(), getDiffFile: vi.fn(), stageHunk: vi.fn(),
  listBranchIntegrationSessions: vi.fn().mockResolvedValue({ status: 'ok', data: [] }),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: { listDiffFiles, getDiffFile, stageHunk, listBranchIntegrationSessions },
  PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 } }))
enableAutoUnmount(afterEach)

beforeEach(() => { listDiffFiles.mockReset(); getDiffFile.mockReset(); stageHunk.mockReset(); installLazyFileResponses(listDiffFiles, getDiffFile) })

function mountViewer() {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  const wrapper = mount(GcDiffViewer, { global: { plugins: [pinia] } })
  return { store, wrapper }
}

describe('GcDiffViewer', () => {
  it('keeps transient diff failures retryable and publishes them to the message centre', async () => {
    const { store, wrapper } = mountViewer()
    store.repoPath = '/repo'
    store.diffLoadState = 'error'
    store.diffError = { code: 'scheduler_saturated', message: 'scheduler saturated' }
    await nextTick()
    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('Path unavailable')
    expect(store.diffLoadState).toBe('error')
    expect(wrapper.findAll('button').some(button => button.text() === DIFF_COPY.load)).toBe(true)
    listDiffFiles.mockResolvedValueOnce({ status: 'ok', data: [diffFile] })
    await wrapper.findAll('button').find(button => button.text() === DIFF_COPY.load)?.trigger('click')
    await flushPromises()
    expect(store.diffLoadState).toBe('ready')
    await nextTick()
    expect(wrapper.text()).not.toContain('scheduler saturated')
  })

  it.each(['repository_not_found', 'repository_path_unavailable'] as const)(
    'renders the unavailable state for %s diff failures', async code => {
      const { store, wrapper } = mountViewer()
      store.repoPath = '/repo'
      store.diffLoadState = 'error'
      store.diffError = { code, message: 'repository path unavailable' }
      await nextTick()

      expect(wrapper.get('[data-repository-unavailable]').text()).toContain('Path unavailable')
    },
  )

  it('hides a preserved diff when the worktree disappears', async () => {
    const { store, wrapper } = mountViewer()
    store.repoPath = '/repo'
    store.diffFiles = [diffFile]
    store.diffFileSummaries = summaries([diffFile])
    store.diffLoadState = 'error'
    store.diffError = { code: 'worktree_not_a_working_tree', message: 'worktree is gone' }
    await nextTick()

    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(true)
    expect(wrapper.find('[data-diff-empty]').exists()).toBe(false)
    expect(wrapper.find('.diff-viewport').exists()).toBe(false)
  })

  it('keeps the selected viewport mounted and scrolled throughout a background comparison refresh', async () => {
    const source = diffFile.hunks[0]!
    const file = { ...diffFile, hunks: [{ ...source, lines: Array.from({ length: 2_000 }, (_, index) => ({ ...source.lines[0]!, oldLineno: index + 1, newLineno: index + 1 })) }] }
    const { store, wrapper } = mountViewer()
    store.repoPath = '/repo'
    store.diffFiles = [file]
    store.diffFileSummaries = summaries([file])
    store.workingDiffPath = file.newPath
    store.diffLoadState = 'ready'
    await nextTick()
    const viewport = wrapper.get('.diff-viewport')
    const owner = wrapper.get<HTMLElement>('[data-diff-scroll]')
    expect(wrapper.getComponent(GcVirtualDiff).props('scrollContainer')).toBe(owner.element)
    expect(wrapper.getComponent(GcVirtualDiff).props('bounded')).toBe(false)
    owner.element.scrollTop = DIFF_VIEWPORT.rowHeight * 100
    await owner.trigger('scroll')
    let resolve!: (result: unknown) => void
    listDiffFiles.mockReturnValue(new Promise(done => { resolve = done }))
    const refresh = store.loadDiff(true)
    await nextTick()
    expect(wrapper.get('.diff-viewport').element).toBe(viewport.element)
    expect(owner.element.scrollTop).toBe(DIFF_VIEWPORT.rowHeight * 100)
    resolve({ status: 'ok', data: [{ ...file, hunks: [{ ...source, lines: file.hunks[0]!.lines.slice() }] }] })
    await refresh
    await nextTick()
    expect(wrapper.get('.diff-viewport').element).toBe(viewport.element)
    expect(owner.element.scrollTop).toBe(DIFF_VIEWPORT.rowHeight * 100)
  })

  it('mounts only the chosen file and retains its selection across diff refreshes', async () => {
    const second = { ...diffFile, oldPath: 'second.ts', newPath: 'second.ts', hunks: diffFile.hunks.map(hunk => ({ ...hunk, selection: { id: 'second-selection', lines: { kind: 'wholeHunk' as const } } })) }
    const { store, wrapper } = mountViewer()
    store.repoPath = '/repo'
    store.diffLoadState = 'ready'
    store.diffFiles = [diffFile]
    store.diffFileSummaries = summaries([diffFile, second])
    store.workingDiffPath = diffFile.newPath
    getDiffFile.mockImplementation(async (_repo, _target, path) => ({ status: 'ok', data: path === 'second.ts' ? second : diffFile }))
    await nextTick()
    const options = wrapper.findAll('[data-diff-file-select] option')
    expect(options.length).toBeGreaterThan(0)
    expect(options).toHaveLength(store.diffFileSummaries.length)
    expect(wrapper.findAllComponents(GcVirtualDiff)).toHaveLength(1)
    expect(wrapper.findAll('article')).toHaveLength(1)
    await wrapper.get('[data-diff-file-select]').setValue('second.ts')
    await flushPromises()
    expect(wrapper.getComponent(GcVirtualDiff).props('hunks')).toEqual(second.hunks)
    expect(wrapper.get('article').text()).toContain('second.ts')
    store.diffFiles = []
    store.diffLoadState = 'loading'
    await nextTick()
    expect(wrapper.findAllComponents(GcVirtualDiff)).toHaveLength(0)
    store.diffFiles = [second]
    store.diffLoadState = 'ready'
    await nextTick()
    expect(wrapper.getComponent(GcVirtualDiff).props('hunks')).toEqual(second.hunks)
  })

  it('bounds rows for a large selected file while leaving other files unrendered', async () => {
    const firstHunk = diffFile.hunks[0]!
    const big = { ...diffFile, hunks: [{ ...firstHunk, lines: Array.from({ length: 20_000 }, () => firstHunk.lines[0]!) }] }
    const files = Array.from({ length: 50 }, (_, index) => ({ ...big, oldPath: `file-${index}.ts`, newPath: `file-${index}.ts` }))
    const { store, wrapper } = mountViewer()
    store.repoPath = '/repo'
    store.diffFiles = [files[0]!]
    store.diffFileSummaries = summaries(files)
    store.workingDiffPath = files[0]!.newPath
    store.diffLoadState = 'ready'
    await nextTick()
    const lines = wrapper.findAllComponents(GcDiffLine)
    expect(lines.length).toBeGreaterThan(0)
    expect(lines.length).toBeLessThan(firstHunk.lines.length * files.length)
    expect(wrapper.findAllComponents(GcVirtualDiff)).toHaveLength(1)
    expect(wrapper.findAll('[data-diff-file-select] option')).toHaveLength(files.length)
  })

  it.each(DIFF_TARGET_KINDS)('selects and renders %s through listDiffFiles', async (kind) => {
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile] })
    const { store, wrapper } = mountViewer()
    store.repoPath = '/repo'
    const options = wrapper.findAll('option')
    expect(options.length).toBeGreaterThan(0)
    expect(options.map((option) => option.attributes('value'))).toEqual(DIFF_TARGET_KINDS)
    await wrapper.get('select').setValue(kind)
    if (kind === 'treeToTree') {
      const inputs = wrapper.findAll('input')
      expect(inputs).toHaveLength(2)
      await inputs[0].setValue('old-sha')
      await inputs[1].setValue('new-sha')
    }
    await wrapper.get('button').trigger('click')
    await flushPromises()
    expect(listDiffFiles).toHaveBeenCalledTimes(1)
    expect(listDiffFiles).toHaveBeenCalledWith('/repo', kind === 'treeToTree'
      ? { kind, oldSha: 'old-sha', newSha: 'new-sha' } : { kind },
    expect.objectContaining({ queryKey: expect.stringContaining('repository-diff:'), sequence: 1 }))
    const hunks = wrapper.findAllComponents(GcVirtualDiff)
    expect(hunks.length).toBeGreaterThan(0)
    expect(hunks).toHaveLength(1)
    expect(hunks[0]!.props('hunks')).toEqual(diffFile.hunks)
    expect(wrapper.text()).toContain(diffFile.newPath)
    expect(wrapper.text()).toContain('removed')
  })

  it('renders a typed IPC failure distinctly from an empty diff', async () => {
    const error = { code: 'diff', message: 'Cannot resolve revision' }
    listDiffFiles.mockResolvedValue({ status: 'error', error })
    const { store, wrapper } = mountViewer()
    store.repoPath = '/repo'
    await store.loadDiff()
    expect(listDiffFiles).toHaveBeenCalledTimes(1)
    const published = useMessagesStore().items.filter(item => item.text === error.message)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(wrapper.text()).not.toContain(error.message)
    expect(wrapper.find('[data-diff-empty]').exists()).toBe(false)
  })

  it('publishes one hunk staging failure with the diff consumer mounted', async () => {
    const error = { code: 'git' as const, message: 'Hunk staging refused' }
    stageHunk.mockResolvedValueOnce({ status: 'error', error })
    const { store, wrapper } = mountViewer()
    store.repoPath = '/repo'
    store.diffTarget = { kind: 'workdirToIndex' }
    store.diffFiles = [diffFile]
    store.diffFileSummaries = summaries([diffFile])
    store.workingDiffPath = diffFile.newPath
    store.diffLoadState = 'ready'
    await nextTick()
    await wrapper.get('[data-staging-verb="stage"]').trigger('click')
    await flushPromises()
    const published = useMessagesStore().items.filter(item => item.text === error.message)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  it('renders an empty successful comparison distinctly from an error', async () => {
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [] })
    const { store, wrapper } = mountViewer()
    store.repoPath = '/repo'
    await store.loadDiff()
    expect(listDiffFiles).toHaveBeenCalledTimes(1)
    expect(wrapper.get('[data-diff-empty]').text()).toBe(DIFF_COPY.empty)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  })

  it('shows a shared binary notice distinct from the empty comparison', async () => {
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [{ ...diffFile, binary: true, hunks: [] }] })
    const { store, wrapper } = mountViewer()
    store.repoPath = '/repo'
    await store.loadDiff()
    expect(listDiffFiles).toHaveBeenCalledTimes(1)
    expect(wrapper.find('article').exists()).toBe(true)
    expect(wrapper.get('[data-diff-binary]').text()).toBe(DIFF_COPY.binary)
    expect(wrapper.get('[data-diff-binary]').classes()).toContain('gc-empty-state--inline')
    expect(wrapper.findComponent(GcVirtualDiff).exists()).toBe(false)
    expect(wrapper.find('[data-diff-empty]').exists()).toBe(false)
  })

  it('picks named repository refs for both sides and retains manual SHA entry', async () => {
    const { store, wrapper } = mountViewer()
    const refs: BranchRef[] = [
      { name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null, targetSha: 'a'.repeat(40), isHead: true, upstream: null, ahead: 0, behind: 0 },
      { name: 'v1', fullName: 'refs/tags/v1', kind: 'tag', remoteName: null, targetSha: 'b'.repeat(40), isHead: false, upstream: null, ahead: 0, behind: 0 },
    ]
    store.repoPath = '/repo'
    store.branches = refs
    store.setDiffTarget({ kind: 'treeToTree', oldSha: '', newSha: '' })
    await nextTick()
    expect(store.branches.length).toBeGreaterThan(0)
    const pickers = wrapper.findAll('[data-diff-ref-picker]')
    expect(pickers.length).toBeGreaterThan(0)
    expect(pickers).toHaveLength(2)
    for (const picker of pickers) {
      const options = picker.findAll('option')
      expect(options.length).toBeGreaterThan(0)
      expect(options[0]!.text()).toBe(DIFF_COPY.chooseRef)
      expect(options.slice(1).map(option => option.attributes('value'))).toEqual(refs.map(ref => ref.fullName))
      expect(options.slice(1).map(option => option.text())).toEqual(refs.map(ref => ref.fullName))
    }
    await wrapper.get('[data-diff-ref-picker="oldSha"]').setValue(refs[0]!.fullName)
    await wrapper.get('[data-diff-ref-picker="newSha"]').setValue(refs[1]!.fullName)
    expect(store.diffTarget).toEqual({ kind: 'treeToTree', oldSha: refs[0]!.targetSha, newSha: refs[1]!.targetSha })
    const inputs = wrapper.findAll('input[required]')
    expect(inputs.length).toBeGreaterThan(0)
    expect(inputs.map(input => (input.element as HTMLInputElement).value)).toEqual(refs.map(ref => ref.targetSha))
    const manualSha = 'c'.repeat(40)
    await inputs[0]!.setValue(manualSha)
    expect(store.diffTarget).toEqual({ kind: 'treeToTree', oldSha: manualSha, newSha: refs[1]!.targetSha })
    expect((wrapper.get('[data-diff-ref-picker="oldSha"]').element as HTMLSelectElement).value).toBe('')
    expect(wrapper.get('label span').text()).toBe(DIFF_COPY.target)
    expect(wrapper.get('label').text().startsWith(`${DIFF_COPY.target} `)).toBe(false)
  })

  it('retains each chosen ref name when two refs point to the same commit', async () => {
    const { store, wrapper } = mountViewer()
    const sharedSha = 'a'.repeat(40)
    const refs: BranchRef[] = [
      { name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null, targetSha: sharedSha, isHead: true, upstream: null, ahead: 0, behind: 0 },
      { name: 'v1', fullName: 'refs/tags/v1', kind: 'tag', remoteName: null, targetSha: sharedSha, isHead: false, upstream: null, ahead: 0, behind: 0 },
    ]
    store.repoPath = '/repo'
    store.branches = refs
    store.setDiffTarget({ kind: 'treeToTree', oldSha: '', newSha: '' })
    await nextTick()
    const oldPicker = wrapper.get('[data-diff-ref-picker="oldSha"]')
    const newPicker = wrapper.get('[data-diff-ref-picker="newSha"]')
    const options = oldPicker.findAll('option')
    expect(options.length).toBeGreaterThan(0)
    expect(options.slice(1).map(option => option.attributes('value'))).toEqual(refs.map(ref => ref.fullName))
    await oldPicker.setValue(refs[1]!.fullName)
    await newPicker.setValue(refs[0]!.fullName)
    expect(store.diffTarget).toEqual({ kind: 'treeToTree', oldSha: sharedSha, newSha: sharedSha })
    expect((oldPicker.element as HTMLSelectElement).value).toBe(refs[1]!.fullName)
    expect((newPicker.element as HTMLSelectElement).value).toBe(refs[0]!.fullName)

    await wrapper.get('input[required]').setValue(sharedSha)
    expect((oldPicker.element as HTMLSelectElement).value).toBe('')
    expect((newPicker.element as HTMLSelectElement).value).toBe(refs[0]!.fullName)

    store.repoPath = '/other-repo'
    store.branches = refs
    await nextTick()
    expect(store.branches.length).toBeGreaterThan(0)
    expect((newPicker.element as HTMLSelectElement).value).toBe('')
  })

  it('shows an unavailable state and no stale refs until a repository is open', async () => {
    const { store, wrapper } = mountViewer()
    store.branches = [{ name: 'stale', fullName: 'refs/heads/stale', kind: 'localBranch', remoteName: null, targetSha: 'd'.repeat(40), isHead: false, upstream: null, ahead: 0, behind: 0 }]
    store.setDiffTarget({ kind: 'treeToTree', oldSha: '', newSha: '' })
    await nextTick()
    expect(wrapper.get('[data-ui="diff.unavailable"]').text()).toBe(DIFF_COPY.noRepository)
    expect(wrapper.find('[data-diff-ref-picker]').exists()).toBe(false)
    expect(wrapper.find('input[required]').exists()).toBe(false)
    expect(wrapper.get('button').attributes('disabled')).toBeDefined()
  })

  it('clears rendered files while a refreshed diff is loading', async () => {
    let resolve!: (value: unknown) => void
    listDiffFiles.mockResolvedValueOnce({ status: 'ok', data: [diffFile] })
      .mockReturnValueOnce(new Promise((done) => { resolve = done }))
    const { store, wrapper } = mountViewer()
    store.repoPath = '/repo'
    await store.loadDiff()
    expect(wrapper.findAll('article').length).toBeGreaterThan(0)
    const request = store.loadDiff()
    await nextTick()
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
    expect(wrapper.find('[data-diff-empty]').exists()).toBe(false)
    expect(wrapper.findAll('article')).toHaveLength(0)
    resolve({ status: 'ok', data: [] })
    await request
  })

  it('renders metadata-only files without labelling the comparison empty', async () => {
    listDiffFiles.mockResolvedValue({ status: 'ok', data: [{ ...diffFile, hunks: [] }] })
    const { store, wrapper } = mountViewer()
    store.repoPath = '/repo'
    await store.loadDiff()
    expect(listDiffFiles).toHaveBeenCalledTimes(1)
    expect(wrapper.get('article').text()).toContain(DIFF_COPY.noHunks)
    expect(wrapper.find('[data-diff-empty]').exists()).toBe(false)
  })

  it('opens the explicit comparison tool and restores repository status on return', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    useRepositoryStore(pinia).$patch({ repoPath: '/repo', loadState: 'ready' })
    const wrapper = mount(GcRepositoryView, {
      global: { plugins: [pinia], stubs: { GcCommitGraphList: true, GcRepositoryStatusPanel: true } },
    })
    expect(wrapper.findComponent(GcDiffViewer).exists()).toBe(false)
    await wrapper.get('[data-ui="repo.changes"]').trigger('click')
    expect(wrapper.find('gc-repository-status-panel-stub').exists()).toBe(true)
    expect(wrapper.find('[data-repository-surface="compare"]').exists()).toBe(false)
    useShellStore().navigate({ view: 'repository', surface: 'compare' })
    await nextTick()
    expect(wrapper.findComponent(GcDiffViewer).exists()).toBe(true)
    expect(wrapper.get('[data-repository-surface="compare"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.find('gc-repository-status-panel-stub').exists()).toBe(false)
    await wrapper.get('[data-repository-surface="graph"]').trigger('click')
    expect(wrapper.findComponent(GcDiffViewer).exists()).toBe(false)
    await wrapper.get('[data-ui="repo.changes"]').trigger('click')
    expect(wrapper.find('gc-repository-status-panel-stub').exists()).toBe(true)
  })
})
