import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h, nextTick } from 'vue'

import GcRepositorySubmoduleSettings from '@/components/organisms/GcRepositorySubmoduleSettings.vue'
import { isValidSubtreePrefix, useSubmodules, validateAddSubtreeInput } from '@/composables/useSubmodules'
import {
  SUBMODULE_CANCELLATION_REASON,
  SUBMODULE_COPY,
  SUBMODULE_INSPECT_JOB_PREFIX,
  SUBMODULE_LIST_JOB_PREFIX,
  SUBMODULE_ISSUE_LABELS,
  SUBMODULE_REFUSAL_LABELS,
  SUBTREE_ADD_ACTION_KEY,
  SUBTREE_LIST_JOB_PREFIX,
  SUBTREE_PULL_ACTION_KEY_PREFIX,
} from '@/constants/submodules'
import { useRepositoryStore } from '@/stores/repository'
import { useSubmoduleOperationsStore } from '@/stores/submoduleOperations'
import { useMessagesStore } from '@/stores/messages'
import { available, entry, inspection, listing, subtreeEntry, subtreeListing } from '@/composables/__tests__/submoduleFixtures'
import type { IpcError, Result, SubmoduleInspection, SubmoduleListing, SubtreeEntry, SubtreeListing } from '@/types/generated/bindings'

const {
  listSubmodules, inspectSubmodule, cancelJob, listSubtrees, issueJobSequence,
  initSubmodule, syncSubmoduleUrl, updateSubmoduleToRecordedCommit, removeSubmodule,
  addSubtree, pullSubtree,
} = vi.hoisted(() => ({
  listSubmodules: vi.fn(), inspectSubmodule: vi.fn(), cancelJob: vi.fn(), listSubtrees: vi.fn(), issueJobSequence: vi.fn(),
  initSubmodule: vi.fn(), syncSubmoduleUrl: vi.fn(), updateSubmoduleToRecordedCommit: vi.fn(), removeSubmodule: vi.fn(),
  addSubtree: vi.fn(), pullSubtree: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({
  commands: {
    listSubmodules, inspectSubmodule, cancelJob, listSubtrees, issueJobSequence,
    initSubmodule, syncSubmoduleUrl, updateSubmoduleToRecordedCommit, removeSubmodule,
    addSubtree, pullSubtree,
  },
}))
enableAutoUnmount(afterEach)
beforeEach(() => {
  listSubmodules.mockReset()
  inspectSubmodule.mockReset()
  cancelJob.mockReset()
  listSubtrees.mockReset()
  initSubmodule.mockReset()
  syncSubmoduleUrl.mockReset()
  updateSubmoduleToRecordedCommit.mockReset()
  removeSubmodule.mockReset()
  addSubtree.mockReset()
  pullSubtree.mockReset()
  issueJobSequence.mockReset()
  let sequence = 0
  issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++sequence }))
  cancelJob.mockResolvedValue({ status: 'ok', data: { state: 'cancelled' } })
  listSubtrees.mockResolvedValue({ status: 'ok', data: subtreeListing({ entries: [] }) })
})

const REPO = '/repo'
const PATH = 'vendor/child'

function setup() {
  const pinia = createPinia()
  setActivePinia(pinia)
  const store = useRepositoryStore()
  store.$patch({ repoPath: REPO })
  let submodules!: ReturnType<typeof useSubmodules>
  mount(defineComponent({ setup() { submodules = useSubmodules(); return () => null } }), { global: { plugins: [pinia] } })
  return { store, submodules, pinia }
}

function deferred<T>() {
  let resolve!: (result: T) => void
  const promise = new Promise<T>(done => { resolve = done })
  return { resolve, promise }
}

function listingPromise() {
  return deferred<Result<SubmoduleListing, IpcError>>()
}

function inspectionPromise() {
  return deferred<Result<SubmoduleInspection, IpcError>>()
}

function subtreesPromise() {
  return deferred<Result<SubtreeListing, IpcError>>()
}

describe('submodule listing', () => {
  it('publishes one HEAD warning and one subtree scan failure with settings mounted', async () => {
    const { store, submodules, pinia } = setup()
    const operations = useSubmoduleOperationsStore()
    const loadListing = vi.spyOn(operations, 'loadListing')
    const loadSubtrees = vi.spyOn(operations, 'loadSubtrees')
    listSubmodules.mockResolvedValue({ status: 'ok', data: listing({ issues: [{ path: null, reason: 'headUnreadable' }] }) })
    listSubtrees.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'Subtree scan failed' } })
    const wrapper = mount(defineComponent({ setup() { return () => h(GcRepositorySubmoduleSettings, {
      submodules: submodules.entries.value,
      submoduleState: submodules.listState.value,
      submoduleError: submodules.listError.value,
      submoduleIssues: submodules.issues.value,
      submoduleTruncation: submodules.truncation.value,
      selectedSubmodule: submodules.selectedPath.value,
      submoduleEntry: submodules.selectedEntry.value,
      submoduleInspection: submodules.inspection.value,
      submoduleInspectState: submodules.inspectState.value,
      submoduleInspectError: submodules.inspectError.value,
      submoduleIssuesFor: (path: string) => submodules.issuesFor(path),
      submoduleOpenable: submodules.openable.value,
      submoduleActionPending: false,
      submoduleActionError: submodules.actionError.value,
      repoPath: store.repoPath,
      subtrees: submodules.subtrees.value,
      subtreeComplete: submodules.subtreeComplete.value,
      subtreeState: submodules.subtreeState.value,
      subtreeError: submodules.subtreeError.value,
      isSubtreePullPending: (path: string) => submodules.isActionPending(path),
      isAddSubtreePending: false,
      onReloadSubmodules: () => { void submodules.reload() },
    }) } }), { global: { plugins: [pinia] } })
    await submodules.reload()
    await flushPromises()
    expect(wrapper.exists()).toBe(true)
    expect(listSubmodules).toHaveBeenCalledOnce()
    expect(listSubtrees).toHaveBeenCalledOnce()
    expect(loadListing).toHaveBeenCalledOnce()
    expect(loadSubtrees).toHaveBeenCalledOnce()
    const messages = useMessagesStore().items
    const warnings = messages.filter(item => item.text === SUBMODULE_ISSUE_LABELS.headUnreadable)
    const failures = messages.filter(item => item.text === 'Subtree scan failed')
    expect(messages).toHaveLength(2)
    expect(warnings).toHaveLength(1)
    expect(warnings[0]?.count).toBe(1)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
  })

  it('lists the current worktree with a typed job and no mutating call', async () => {
    const { submodules } = setup()
    listSubmodules.mockResolvedValue({ status: 'ok', data: listing({ truncation: 'entryBudgetExhausted', issues: [{ path: null, reason: 'headUnreadable' }] }) })
    await submodules.load()
    expect(listSubmodules).toHaveBeenCalledOnce()
    expect(listSubmodules).toHaveBeenCalledWith(REPO, { queryKey: expect.stringContaining(SUBMODULE_LIST_JOB_PREFIX), sequence: 1 })
    expect(submodules.entries.value).toHaveLength(1)
    expect(submodules.entries.value[0].path).toBe(PATH)
    expect(submodules.truncation.value).toBe('entryBudgetExhausted')
    expect(submodules.issuesFor(null)).toHaveLength(1)
    expect(submodules.listState.value).toBe('ready')
    expect(submodules.listError.value).toBeNull()
    expect(inspectSubmodule).not.toHaveBeenCalled()
  })

  it('cancels a superseded listing job and keeps only the newer result', async () => {
    const { submodules } = setup()
    const pending = listingPromise()
    const replaced = entry({ path: 'vendor/other' })
    listSubmodules.mockReturnValueOnce(pending.promise).mockResolvedValueOnce({ status: 'ok', data: listing({ entries: [replaced] }) })
    const first = submodules.load()
    await flushPromises()
    await submodules.load()
    expect(cancelJob).toHaveBeenCalledWith({ job: { queryKey: expect.stringContaining(SUBMODULE_LIST_JOB_PREFIX), sequence: 1 }, reason: SUBMODULE_CANCELLATION_REASON })
    pending.resolve({ status: 'ok', data: listing() })
    await first
    expect(listSubmodules).toHaveBeenCalledTimes(2)
    expect(submodules.entries.value).toEqual([replaced])
  })

  it('reports a failed cancellation and tracks the still-running listing job', async () => {
    const { submodules } = setup()
    const pending = listingPromise()
    listSubmodules.mockReturnValueOnce(pending.promise).mockResolvedValueOnce({ status: 'ok', data: listing() })
    cancelJob.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'Cancellation was refused' } })
    const first = submodules.load()
    await flushPromises()
    await submodules.load()
    await flushPromises()
    expect(submodules.listState.value).toBe('error')
    expect(submodules.listError.value).toEqual({ code: 'git', message: 'Cancellation was refused' })
    expect(submodules.uncancelledJobs.value).toHaveLength(1)
    expect(submodules.uncancelledJobs.value).toContainEqual({
      queryKey: expect.stringContaining(SUBMODULE_LIST_JOB_PREFIX),
      sequence: 1,
    })
    pending.resolve({ status: 'ok', data: listing() })
    await first
    expect(submodules.uncancelledJobs.value).toHaveLength(0)
  })

  it('keeps the full settings consumer idle after stale cleanup cancellation fails', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: REPO })
    let submodules!: ReturnType<typeof useSubmodules>
    const Consumer = defineComponent({
      setup() {
        submodules = useSubmodules()
        return () => h(GcRepositorySubmoduleSettings, {
          submodules: submodules.entries.value,
          submoduleState: submodules.listState.value,
          submoduleError: submodules.listError.value,
          submoduleIssues: submodules.issues.value,
          submoduleTruncation: submodules.truncation.value,
          selectedSubmodule: submodules.selectedPath.value,
          submoduleEntry: submodules.selectedEntry.value,
          submoduleInspection: submodules.inspection.value,
          submoduleInspectState: submodules.inspectState.value,
          submoduleInspectError: submodules.inspectError.value,
          submoduleIssuesFor: (path: string) => submodules.issuesFor(path),
          submoduleOpenable: submodules.openable.value,
          submoduleActionPending: false,
          submoduleActionError: submodules.actionError.value,
          repoPath: repository.repoPath,
          subtrees: submodules.subtrees.value,
          subtreeComplete: submodules.subtreeComplete.value,
          subtreeState: submodules.subtreeState.value,
          subtreeError: submodules.subtreeError.value,
          isSubtreePullPending: (path: string) => submodules.isActionPending(path),
          isAddSubtreePending: false,
          onReloadSubmodules: () => { void submodules.reload() },
        })
      },
    })
    const wrapper = mount(Consumer, { attachTo: document.body, global: { plugins: [pinia] } })
    const pending = listingPromise()
    listSubmodules.mockReturnValueOnce(pending.promise)
    cancelJob.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'Cleanup cancellation failed' } })
    await wrapper.get('[data-ui="repo.settings.submodules.refresh"]').trigger('click')
    await flushPromises()
    expect(listSubmodules).toHaveBeenCalledOnce()
    repository.$patch({ repoPath: '/other-repo' })
    await flushPromises()
    expect(cancelJob).toHaveBeenCalledOnce()
    expect(submodules.listState.value).toBe('idle')
    expect(submodules.listError.value).toBeNull()
    pending.resolve({ status: 'ok', data: listing() })
    await flushPromises()
    expect(submodules.listState.value).toBe('idle')
  })

  it('reports a failed listing without leaving the pane loading', async () => {
    const { submodules } = setup()
    listSubmodules.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'Repository is unavailable' } })
    await submodules.load()
    expect(submodules.listState.value).toBe('error')
    expect(submodules.listError.value?.message).toBe('Repository is unavailable')
    expect(submodules.entries.value).toEqual([])
  })

  it('preserves the code and message of a rejected listing', async () => {
    const { submodules } = setup()
    const failure = { code: 'git', message: 'Repository is unavailable' }
    listSubmodules.mockRejectedValueOnce(failure)
    await submodules.load()
    expect(submodules.listState.value).toBe('error')
    expect(submodules.listError.value).toEqual(failure)
  })

  it.each([
    ['a duplicate path', listing({ entries: [entry(), entry()] })],
    ['a malformed object id', listing({ entries: [entry({ headPin: { kind: 'pinned', oid: 'not-an-oid' } })] })],
    ['an unknown presence', listing({ entries: [entry({ presence: { kind: 'exploded' } as never })] })],
  ] as const)('rejects a listing carrying %s', async (_case, payload) => {
    const { submodules } = setup()
    listSubmodules.mockResolvedValue({ status: 'ok', data: payload })
    await submodules.load()
    expect(submodules.listState.value).toBe('error')
    expect(submodules.listError.value?.message).toBe(SUBMODULE_COPY.invalid)
    expect(submodules.entries.value).toEqual([])
  })

  it('discards a listing that arrives after the repository reloads', async () => {
    const { store, submodules } = setup()
    const pending = listingPromise()
    listSubmodules.mockReturnValueOnce(pending.promise)
    const load = submodules.load()
    store.loadGeneration += 1
    await nextTick()
    pending.resolve({ status: 'ok', data: listing() })
    await load
    expect(submodules.entries.value).toEqual([])
    expect(submodules.listState.value).toBe('idle')
  })

  it('resets and cancels in flight work when the active tab changes', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    const store = useRepositoryStore()
    store.registerTab('tab-a')
    store.$patch({ repoPath: REPO })
    store.registerTab('tab-b')
    let submodules!: ReturnType<typeof useSubmodules>
    mount(defineComponent({ setup() { submodules = useSubmodules(); return () => null } }), { global: { plugins: [pinia] } })
    listSubmodules.mockResolvedValue({ status: 'ok', data: listing() })
    inspectSubmodule.mockResolvedValue({ status: 'ok', data: inspection() })
    await submodules.load()
    await submodules.select(PATH)
    expect(submodules.entries.value).toHaveLength(1)
    store.activateTab('tab-b')
    expect(submodules.entries.value).toEqual([])
    expect(submodules.selectedPath.value).toBeNull()
    expect(submodules.inspection.value).toBeNull()
    expect(submodules.listState.value).toBe('idle')
    expect(submodules.inspectState.value).toBe('idle')
  })

  it('drops a selection whose entry disappears from a later listing', async () => {
    const { submodules } = setup()
    listSubmodules.mockResolvedValueOnce({ status: 'ok', data: listing() })
    inspectSubmodule.mockResolvedValue({ status: 'ok', data: inspection() })
    await submodules.load()
    await submodules.select(PATH)
    expect(submodules.inspection.value).not.toBeNull()
    listSubmodules.mockResolvedValueOnce({ status: 'ok', data: listing({ entries: [] }) })
    await submodules.load()
    expect(submodules.selectedPath.value).toBeNull()
    expect(submodules.inspection.value).toBeNull()
    expect(submodules.checkout.value).toBeNull()
  })
})

describe('submodule inspection', () => {
  it('publishes one warning for a refusal seen in both listing and inspection', async () => {
    const { submodules, pinia } = setup()
    const refused = entry({ presence: { kind: 'refused', reason: 'gitdirEscapesRepository' } })
    listSubmodules.mockResolvedValue({ status: 'ok', data: listing({ entries: [refused] }) })
    inspectSubmodule.mockResolvedValue({ status: 'ok', data: inspection({ entry: refused,
      checkout: { kind: 'refused', reason: 'gitdirEscapesRepository' } }) })
    await submodules.load()
    expect(submodules.entries.value.length).toBeGreaterThan(0)
    await submodules.select(PATH)
    const warnings = useMessagesStore(pinia).items.filter(item => item.severity === 'warning')
    expect(warnings).toHaveLength(1)
    expect(warnings[0]).toMatchObject({ text: SUBMODULE_REFUSAL_LABELS.gitdirEscapesRepository,
      detail: PATH, count: 1 })
  })

  it('inspects only the selected path and never switches the active repository', async () => {
    const { store, submodules } = setup()
    listSubmodules.mockResolvedValue({ status: 'ok', data: listing() })
    inspectSubmodule.mockResolvedValue({ status: 'ok', data: inspection() })
    await submodules.load()
    await submodules.select(PATH)
    expect(inspectSubmodule).toHaveBeenCalledOnce()
    expect(inspectSubmodule).toHaveBeenCalledWith(REPO, PATH, { queryKey: expect.stringContaining(SUBMODULE_INSPECT_JOB_PREFIX), sequence: 2 })
    expect(store.repoPath).toBe(REPO)
    expect(submodules.selectedEntry.value?.path).toBe(PATH)
    expect(submodules.checkout.value?.workdirPath).toBe('/repo/vendor/child')
    expect(submodules.checkout.value?.matchesHeadPin).toBe(false)
    expect(submodules.openable.value).toBe(true)
    expect(submodules.inspectState.value).toBe('ready')
  })

  it.each([
    ['missing', { kind: 'missing' } as const],
    ['notARepository', { kind: 'notARepository' } as const],
    ['refused', { kind: 'refused', reason: 'gitdirEscapesRepository' } as const],
  ] as const)('offers no open target for a %s checkout', async (_case, checkout) => {
    const { submodules } = setup()
    inspectSubmodule.mockResolvedValue({ status: 'ok', data: inspection({ checkout }) })
    await submodules.select(PATH)
    expect(submodules.inspectState.value).toBe('ready')
    expect(submodules.checkout.value).toBeNull()
    expect(submodules.openable.value).toBe(false)
  })

  it('cancels a superseded inspection and keeps the newest selection', async () => {
    const { submodules } = setup()
    const pending = inspectionPromise()
    const other = entry({ path: 'vendor/other' })
    inspectSubmodule.mockReturnValueOnce(pending.promise).mockResolvedValueOnce({ status: 'ok', data: inspection({ entry: other }) })
    const first = submodules.select(PATH)
    await flushPromises()
    await submodules.select('vendor/other')
    expect(cancelJob).toHaveBeenCalledWith({ job: { queryKey: expect.stringContaining(SUBMODULE_INSPECT_JOB_PREFIX), sequence: 1 }, reason: SUBMODULE_CANCELLATION_REASON })
    pending.resolve({ status: 'ok', data: inspection() })
    await first
    expect(submodules.selectedPath.value).toBe('vendor/other')
    expect(submodules.inspection.value?.entry.path).toBe('vendor/other')
  })

  it('rejects an inspection answering a different path', async () => {
    const { submodules } = setup()
    inspectSubmodule.mockResolvedValue({ status: 'ok', data: inspection({ entry: entry({ path: 'vendor/other' }) }) })
    await submodules.select(PATH)
    expect(submodules.inspectState.value).toBe('error')
    expect(submodules.inspectError.value?.message).toBe(SUBMODULE_COPY.invalid)
    expect(submodules.inspection.value).toBeNull()
  })

  it('rejects an available checkout with an unreadable field', async () => {
    const { submodules } = setup()
    inspectSubmodule.mockResolvedValue({ status: 'ok', data: inspection({ checkout: available({ head: { kind: 'branch', name: 'main', oid: 'short' } }) }) })
    await submodules.select(PATH)
    expect(submodules.inspectState.value).toBe('error')
    expect(submodules.inspectError.value?.message).toBe(SUBMODULE_COPY.invalid)
  })

  it('cancels the inspection job when the pane is closed', async () => {
    const { submodules } = setup()
    const pending = inspectionPromise()
    inspectSubmodule.mockReturnValueOnce(pending.promise)
    const select = submodules.select(PATH)
    await flushPromises()
    submodules.clearInspection()
    expect(cancelJob).toHaveBeenCalledWith({ job: { queryKey: expect.stringContaining(SUBMODULE_INSPECT_JOB_PREFIX), sequence: 1 }, reason: SUBMODULE_CANCELLATION_REASON })
    pending.resolve({ status: 'ok', data: inspection() })
    await select
    expect(submodules.selectedPath.value).toBeNull()
    expect(submodules.inspection.value).toBeNull()
    expect(submodules.inspectState.value).toBe('idle')
  })

  it('surfaces a rejected inspection call as an error the user can retry', async () => {
    const { submodules } = setup()
    inspectSubmodule.mockRejectedValueOnce(new Error('bridge closed'))
    await submodules.select(PATH)
    expect(submodules.inspectState.value).toBe('error')
    expect(submodules.inspectError.value?.message).toBe('bridge closed')
    inspectSubmodule.mockResolvedValueOnce({ status: 'ok', data: inspection() })
    await submodules.select(PATH)
    expect(submodules.inspectState.value).toBe('ready')
    expect(submodules.inspectError.value).toBeNull()
  })

  it('reloads the listing and the open selection together', async () => {
    const { submodules } = setup()
    listSubmodules.mockResolvedValue({ status: 'ok', data: listing() })
    inspectSubmodule.mockResolvedValue({ status: 'ok', data: inspection() })
    await submodules.load()
    await submodules.select(PATH)
    await submodules.reload()
    expect(listSubmodules).toHaveBeenCalledTimes(2)
    expect(inspectSubmodule).toHaveBeenCalledTimes(2)
    expect(submodules.selectedPath.value).toBe(PATH)
    expect(submodules.inspectState.value).toBe('ready')
  })

  it('keeps the selected body readable while a same-scope refresh replaces its pins and dirty state', async () => {
    const { submodules } = setup()
    listSubmodules.mockResolvedValue({ status: 'ok', data: listing() })
    inspectSubmodule.mockResolvedValueOnce({ status: 'ok', data: inspection() })
    await submodules.load()
    await submodules.select(PATH)
    expect(submodules.checkout.value?.matchesHeadPin).toBe(false)
    expect(submodules.checkout.value?.dirty.kind).toBe('clean')
    const pending = inspectionPromise()
    inspectSubmodule.mockReturnValueOnce(pending.promise)
    const refresh = submodules.reload()
    await flushPromises()
    expect(submodules.openable.value).toBe(false)
    expect(submodules.inspectState.value).toBe('loading')
    expect(submodules.selectedPath.value).toBe(PATH)
    expect(submodules.checkout.value?.matchesHeadPin).toBe(false)
    expect(submodules.openable.value).toBe(false)
    const refreshed = available({ matchesHeadPin: true, dirty: { kind: 'dirty', modified: 1, staged: 0, untracked: 2, truncated: false } })
    pending.resolve({ status: 'ok', data: inspection({ checkout: refreshed }) })
    await refresh
    expect(submodules.checkout.value?.matchesHeadPin).toBe(true)
    expect(submodules.checkout.value?.dirty).toEqual({ kind: 'dirty', modified: 1, staged: 0, untracked: 2, truncated: false })
    expect(submodules.openable.value).toBe(true)
  })

  it('lets a newer selection win over a reload that was still listing', async () => {
    const { submodules } = setup()
    const other = entry({ path: 'vendor/other' })
    const both = listing({ entries: [entry(), other] })
    listSubmodules.mockResolvedValueOnce({ status: 'ok', data: both })
    inspectSubmodule.mockResolvedValue({ status: 'ok', data: inspection() })
    await submodules.load()
    inspectSubmodule.mockResolvedValueOnce({ status: 'ok', data: inspection() })
    await submodules.select(PATH)
    const pending = listingPromise()
    listSubmodules.mockReturnValueOnce(pending.promise)
    const stale = submodules.reload()
    inspectSubmodule.mockResolvedValueOnce({ status: 'ok', data: inspection({ entry: other }) })
    await submodules.select('vendor/other')
    pending.resolve({ status: 'ok', data: both })
    await stale
    expect(submodules.entries.value).toHaveLength(2)
    expect(submodules.selectedPath.value).toBe('vendor/other')
    expect(submodules.inspection.value?.entry.path).toBe('vendor/other')
    expect(inspectSubmodule).toHaveBeenCalledTimes(2)
  })

  it('retains the previous body after refresh failure but requires a successful inspection before opening', async () => {
    const { submodules } = setup()
    listSubmodules.mockResolvedValue({ status: 'ok', data: listing() })
    inspectSubmodule.mockResolvedValueOnce({ status: 'ok', data: inspection() })
    await submodules.load()
    await submodules.select(PATH)
    const original = submodules.inspection.value
    inspectSubmodule.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'Child became unavailable' } })
    await submodules.reload()
    expect(submodules.inspection.value).toBe(original)
    expect(submodules.inspectState.value).toBe('error')
    expect(submodules.inspectError.value?.message).toBe('Child became unavailable')
    expect(submodules.openable.value).toBe(false)
    inspectSubmodule.mockResolvedValueOnce({ status: 'ok', data: inspection() })
    await submodules.reload()
    expect(submodules.openable.value).toBe(true)
    expect(submodules.inspectError.value).toBeNull()
  })

  it('abandons a reload whose repository reloaded while the listing was in flight', async () => {
    const { store, submodules } = setup()
    listSubmodules.mockResolvedValueOnce({ status: 'ok', data: listing() })
    inspectSubmodule.mockResolvedValueOnce({ status: 'ok', data: inspection() })
    await submodules.load()
    await submodules.select(PATH)
    const pending = listingPromise()
    listSubmodules.mockReturnValueOnce(pending.promise)
    const stale = submodules.reload()
    store.loadGeneration += 1
    await nextTick()
    pending.resolve({ status: 'ok', data: listing() })
    await stale
    expect(submodules.selectedPath.value).toBeNull()
    expect(submodules.inspection.value).toBeNull()
    expect(submodules.entries.value).toEqual([])
    expect(submodules.listState.value).toBe('idle')
    expect(inspectSubmodule).toHaveBeenCalledTimes(1)
  })
})

describe('subtree listing', () => {
  it('loads subtrees for the current repository with a typed job', async () => {
    const { submodules } = setup()
    listSubtrees.mockResolvedValue({ status: 'ok', data: subtreeListing({ entries: [subtreeEntry(), subtreeEntry({ prefix: 'vendor/other' })] }) })
    await submodules.reload()
    expect(listSubtrees).toHaveBeenCalledWith(REPO, { queryKey: expect.stringContaining(SUBTREE_LIST_JOB_PREFIX), sequence: expect.any(Number) })
    expect(submodules.subtrees.value).toHaveLength(2)
    expect(submodules.subtreeState.value).toBe('ready')
    expect(submodules.subtreeError.value).toBeNull()
  })

  it('reports an empty subtree listing without an error', async () => {
    const { submodules } = setup()
    listSubtrees.mockResolvedValue({ status: 'ok', data: subtreeListing({ entries: [] }) })
    await submodules.reload()
    expect(submodules.subtrees.value).toEqual([])
    expect(submodules.subtreeState.value).toBe('ready')
  })

  it('preserves incomplete subtree history and rejects a listing without completeness', async () => {
    const { submodules } = setup()
    listSubtrees.mockResolvedValueOnce({ status: 'ok', data: subtreeListing({ entries: [], complete: false }) })
    await submodules.reload()
    expect(submodules.subtreeState.value).toBe('ready')
    expect(submodules.subtreeComplete.value).toBe(false)
    await nextTick()
    expect(useMessagesStore().items.some(item => item.text === SUBMODULE_COPY.subtreesIncomplete)).toBe(false)
    expect(submodules.subtrees.value).toEqual([])

    listSubtrees.mockResolvedValueOnce({ status: 'ok', data: { entries: [] } })
    await submodules.reload()
    expect(submodules.subtreeState.value).toBe('error')
    expect(submodules.subtreeError.value?.message).toBe(SUBMODULE_COPY.invalid)
  })

  it('accepts a malformed subtree count only as an incomplete listing', async () => {
    const { submodules } = setup()
    listSubtrees.mockResolvedValueOnce({ status: 'ok', data: subtreeListing({ entries: [], complete: false, malformedCount: 1 }) })
    await submodules.reload()
    expect(submodules.subtreeState.value).toBe('ready')
    expect(submodules.subtreeComplete.value).toBe(false)

    listSubtrees.mockResolvedValueOnce({ status: 'ok', data: subtreeListing({ entries: [], complete: true, malformedCount: 1 }) })
    await submodules.reload()
    expect(submodules.subtreeState.value).toBe('error')
    expect(submodules.subtreeError.value?.message).toBe(SUBMODULE_COPY.invalid)
  })

  it('surfaces a failed subtree listing without leaving it loading', async () => {
    const { submodules } = setup()
    listSubtrees.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'Subtree scan failed' } })
    await submodules.reload()
    expect(submodules.subtreeState.value).toBe('error')
    expect(submodules.subtreeError.value?.message).toBe('Subtree scan failed')
    await nextTick()
    expect(useMessagesStore().items.some(item => item.text === 'Subtree scan failed')).toBe(true)
    expect(submodules.subtrees.value).toEqual([])
  })

  it('rejects an invalid subtree payload', async () => {
    const { submodules } = setup()
    listSubtrees.mockResolvedValue({ status: 'ok', data: { entries: [{ prefix: 'x', splitCommit: 'short', mainlineCommit: null, remoteHint: null, lastSyncCommit: 'short' }] } })
    await submodules.reload()
    expect(submodules.subtreeState.value).toBe('error')
    expect(submodules.subtreeError.value?.message).toBe(SUBMODULE_COPY.invalid)
    expect(submodules.subtrees.value).toEqual([])
  })

  it('cancels a superseded subtree job and keeps only the newer result', async () => {
    const { submodules } = setup()
    const pending = subtreesPromise()
    listSubtrees.mockReturnValueOnce(pending.promise).mockResolvedValueOnce({ status: 'ok', data: subtreeListing({ entries: [subtreeEntry({ prefix: 'vendor/newer' })] }) })
    const first = submodules.reload()
    await flushPromises()
    const firstJob = listSubtrees.mock.calls[0]?.[1]
    if (firstJob === undefined) throw new Error('First subtree job was not issued')
    await submodules.reload()
    expect(cancelJob).toHaveBeenCalledWith({ job: firstJob, reason: SUBMODULE_CANCELLATION_REASON })
    const secondJob = listSubtrees.mock.calls[1]?.[1]
    if (secondJob === undefined) throw new Error('Second subtree job was not issued')
    expect(secondJob.queryKey).toBe(firstJob.queryKey)
    expect(secondJob.sequence).toBeGreaterThan(firstJob.sequence)
    pending.resolve({ status: 'ok', data: subtreeListing() })
    await first
    expect(submodules.subtrees.value).toHaveLength(1)
    expect(submodules.subtrees.value[0].prefix).toBe('vendor/newer')
  })
})

describe('submodule actions', () => {
  it('initializes a submodule and refreshes the listing on success', async () => {
    const { submodules } = setup()
    initSubmodule.mockResolvedValue({ status: 'ok', data: null })
    listSubmodules.mockResolvedValue({ status: 'ok', data: listing() })
    const pending = submodules.initSubmodule(PATH)
    expect(submodules.isActionPending(PATH)).toBe(true)
    const succeeded = await pending
    expect(succeeded).toBe(true)
    expect(initSubmodule).toHaveBeenCalledWith(REPO, PATH)
    expect(submodules.isActionPending(PATH)).toBe(false)
    expect(listSubmodules).toHaveBeenCalledOnce()
    expect(submodules.actionError.value).toBeNull()
  })

  it('syncs the submodule url with the right args', async () => {
    const { submodules } = setup()
    syncSubmoduleUrl.mockResolvedValue({ status: 'ok', data: null })
    await submodules.syncSubmoduleUrl(PATH)
    expect(syncSubmoduleUrl).toHaveBeenCalledWith(REPO, PATH)
  })

  it('updates the submodule to its recorded commit with the right args', async () => {
    const { submodules } = setup()
    updateSubmoduleToRecordedCommit.mockResolvedValue({ status: 'ok', data: null })
    await submodules.updateSubmoduleToRecordedCommit(PATH)
    expect(updateSubmoduleToRecordedCommit).toHaveBeenCalledWith(REPO, PATH)
  })

  it('removes a submodule with the right args', async () => {
    const { submodules } = setup()
    removeSubmodule.mockResolvedValue({ status: 'ok', data: null })
    await submodules.removeSubmodule(PATH)
    expect(removeSubmodule).toHaveBeenCalledWith(REPO, PATH)
  })

  it('surfaces a typed IpcError from a failed action without refreshing', async () => {
    const { submodules } = setup()
    initSubmodule.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'Init refused' } })
    const succeeded = await submodules.initSubmodule(PATH)
    expect(succeeded).toBe(false)
    expect(submodules.actionError.value?.message).toBe('Init refused')
    expect(submodules.isActionPending(PATH)).toBe(false)
    expect(listSubmodules).not.toHaveBeenCalled()
  })

  it('surfaces a thrown bridge error as a typed IpcError', async () => {
    const { submodules } = setup()
    removeSubmodule.mockRejectedValueOnce(new Error('bridge closed'))
    const succeeded = await submodules.removeSubmodule(PATH)
    expect(succeeded).toBe(false)
    expect(submodules.actionError.value?.message).toBe('bridge closed')
  })

  it('refuses a second concurrent action on the same path', async () => {
    const { submodules } = setup()
    const pending = deferred<Result<null, IpcError>>()
    initSubmodule.mockReturnValueOnce(pending.promise)
    listSubmodules.mockResolvedValue({ status: 'ok', data: listing() })
    const first = submodules.initSubmodule(PATH)
    const second = await submodules.initSubmodule(PATH)
    expect(second).toBe(false)
    expect(initSubmodule).toHaveBeenCalledOnce()
    pending.resolve({ status: 'ok', data: null })
    await first
  })

  it('drops a stale action result after a repository switch', async () => {
    const { store, submodules } = setup()
    const pending = deferred<Result<null, IpcError>>()
    initSubmodule.mockReturnValueOnce(pending.promise)
    const call = submodules.initSubmodule(PATH)
    expect(submodules.isActionPending(PATH)).toBe(true)
    store.$patch({ repoPath: '/other-repo' })
    pending.resolve({ status: 'error', error: { code: 'git', message: 'Init refused' } })
    const succeeded = await call
    expect(succeeded).toBe(false)
    expect(submodules.actionError.value).toBeNull()
    expect(submodules.isActionPending(PATH)).toBe(false)
  })

  it('refuses an action when no repository is open', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    let submodules!: ReturnType<typeof useSubmodules>
    mount(defineComponent({ setup() { submodules = useSubmodules(); return () => null } }), { global: { plugins: [pinia] } })
    const succeeded = await submodules.initSubmodule(PATH)
    expect(succeeded).toBe(false)
    expect(submodules.actionError.value?.message).toBe(SUBMODULE_COPY.actionNoRepository)
    expect(initSubmodule).not.toHaveBeenCalled()
  })
})

describe('subtree actions', () => {
  const PREFIX = 'vendor/lib'
  const REMOTE_URL = 'https://example.test/lib.git'
  const GIT_REF = 'main'

  it('adds a subtree and refreshes the listing on success', async () => {
    const { submodules } = setup()
    addSubtree.mockResolvedValue({ status: 'ok', data: subtreeEntry({ prefix: PREFIX }) })
    listSubtrees.mockResolvedValue({ status: 'ok', data: subtreeListing({ entries: [subtreeEntry({ prefix: PREFIX })] }) })
    const pending = submodules.addSubtree(PREFIX, REMOTE_URL, GIT_REF, false)
    expect(submodules.isActionPending(SUBTREE_ADD_ACTION_KEY)).toBe(true)
    const succeeded = await pending
    expect(succeeded).toBe(true)
    expect(addSubtree).toHaveBeenCalledWith(REPO, { prefix: PREFIX, remoteUrl: REMOTE_URL, gitRef: GIT_REF, squash: false })
    expect(submodules.isActionPending(SUBTREE_ADD_ACTION_KEY)).toBe(false)
    expect(listSubtrees).toHaveBeenCalledOnce()
    expect(submodules.actionError.value).toBeNull()
  })

  it('merges the returned entry into the listing before the reload fetch resolves', async () => {
    const { submodules } = setup()
    const addedEntry = subtreeEntry({ prefix: PREFIX, remoteHint: REMOTE_URL })
    addSubtree.mockResolvedValue({ status: 'ok', data: addedEntry })
    const pendingList = subtreesPromise()
    listSubtrees.mockReturnValueOnce(pendingList.promise)
    const call = submodules.addSubtree(PREFIX, REMOTE_URL, GIT_REF, false)
    await flushPromises()
    expect(submodules.subtrees.value).toContainEqual(addedEntry)
    pendingList.resolve({ status: 'ok', data: subtreeListing({ entries: [addedEntry] }) })
    expect(await call).toBe(true)
  })

  it('pulls a subtree with the right args and refreshes the listing on success', async () => {
    const { submodules } = setup()
    pullSubtree.mockResolvedValue({ status: 'ok', data: subtreeEntry({ prefix: PREFIX }) })
    listSubtrees.mockResolvedValue({ status: 'ok', data: subtreeListing({ entries: [subtreeEntry({ prefix: PREFIX })] }) })
    const pending = submodules.pullSubtree(PREFIX, REMOTE_URL, GIT_REF, true)
    expect(submodules.isActionPending(`${SUBTREE_PULL_ACTION_KEY_PREFIX}${PREFIX}`)).toBe(true)
    const succeeded = await pending
    expect(succeeded).toBe(true)
    expect(pullSubtree).toHaveBeenCalledWith(REPO, { prefix: PREFIX, remoteUrl: REMOTE_URL, gitRef: GIT_REF, squash: true })
    expect(submodules.isActionPending(`${SUBTREE_PULL_ACTION_KEY_PREFIX}${PREFIX}`)).toBe(false)
    expect(listSubtrees).toHaveBeenCalledOnce()
    expect(submodules.actionError.value).toBeNull()
  })

  it('surfaces a typed IpcError from a failed add without refreshing', async () => {
    const { submodules } = setup()
    addSubtree.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'Add refused' } })
    const succeeded = await submodules.addSubtree(PREFIX, REMOTE_URL, GIT_REF, false)
    expect(succeeded).toBe(false)
    expect(submodules.actionError.value?.message).toBe('Add refused')
    expect(submodules.isActionPending(SUBTREE_ADD_ACTION_KEY)).toBe(false)
    expect(listSubtrees).not.toHaveBeenCalled()
  })

  it('surfaces a typed IpcError from a failed pull without refreshing', async () => {
    const { submodules } = setup()
    pullSubtree.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'Pull refused' } })
    const succeeded = await submodules.pullSubtree(PREFIX, REMOTE_URL, GIT_REF, false)
    expect(succeeded).toBe(false)
    expect(submodules.actionError.value?.message).toBe('Pull refused')
    expect(submodules.isActionPending(`${SUBTREE_PULL_ACTION_KEY_PREFIX}${PREFIX}`)).toBe(false)
    expect(listSubtrees).not.toHaveBeenCalled()
  })

  it('drops a stale addSubtree result after a repository switch', async () => {
    const { store, submodules } = setup()
    const pending = deferred<Result<SubtreeEntry, IpcError>>()
    addSubtree.mockReturnValueOnce(pending.promise)
    const call = submodules.addSubtree(PREFIX, REMOTE_URL, GIT_REF, false)
    expect(submodules.isActionPending(SUBTREE_ADD_ACTION_KEY)).toBe(true)
    store.$patch({ repoPath: '/other-repo' })
    pending.resolve({ status: 'error', error: { code: 'git', message: 'Add refused' } })
    const succeeded = await call
    expect(succeeded).toBe(false)
    expect(submodules.actionError.value).toBeNull()
    expect(submodules.isActionPending(SUBTREE_ADD_ACTION_KEY)).toBe(false)
  })

  it('drops a stale pullSubtree result after a repository switch', async () => {
    const { store, submodules } = setup()
    const pending = deferred<Result<SubtreeEntry, IpcError>>()
    pullSubtree.mockReturnValueOnce(pending.promise)
    const call = submodules.pullSubtree(PREFIX, REMOTE_URL, GIT_REF, false)
    expect(submodules.isActionPending(`${SUBTREE_PULL_ACTION_KEY_PREFIX}${PREFIX}`)).toBe(true)
    store.$patch({ repoPath: '/other-repo' })
    pending.resolve({ status: 'error', error: { code: 'git', message: 'Pull refused' } })
    const succeeded = await call
    expect(succeeded).toBe(false)
    expect(submodules.actionError.value).toBeNull()
    expect(submodules.isActionPending(`${SUBTREE_PULL_ACTION_KEY_PREFIX}${PREFIX}`)).toBe(false)
  })

  it('refuses a second concurrent pull on the same prefix', async () => {
    const { submodules } = setup()
    const pending = deferred<Result<SubtreeEntry, IpcError>>()
    pullSubtree.mockReturnValueOnce(pending.promise)
    listSubtrees.mockResolvedValue({ status: 'ok', data: subtreeListing({ entries: [] }) })
    const first = submodules.pullSubtree(PREFIX, REMOTE_URL, GIT_REF, false)
    const second = await submodules.pullSubtree(PREFIX, REMOTE_URL, GIT_REF, false)
    expect(second).toBe(false)
    expect(pullSubtree).toHaveBeenCalledOnce()
    pending.resolve({ status: 'ok', data: subtreeEntry({ prefix: PREFIX }) })
    await first
  })
})

describe('subtree input validation', () => {
  it('accepts a well-formed prefix', () => {
    expect(isValidSubtreePrefix('vendor/lib')).toBe(true)
  })

  it('rejects an empty prefix', () => {
    expect(isValidSubtreePrefix('')).toBe(false)
  })

  it('rejects a leading-slash prefix', () => {
    expect(isValidSubtreePrefix('/vendor/lib')).toBe(false)
  })

  it('rejects a prefix with a .. component', () => {
    expect(isValidSubtreePrefix('vendor/../lib')).toBe(false)
  })

  it('requires a non-empty prefix before dispatch', () => {
    expect(validateAddSubtreeInput('', 'https://example.test/lib.git')).toBe(SUBMODULE_COPY.addSubtreePrefixRequired)
  })

  it('rejects an invalid prefix before dispatch', () => {
    expect(validateAddSubtreeInput('/vendor/lib', 'https://example.test/lib.git')).toBe(SUBMODULE_COPY.addSubtreePrefixInvalid)
    expect(validateAddSubtreeInput('vendor/../lib', 'https://example.test/lib.git')).toBe(SUBMODULE_COPY.addSubtreePrefixInvalid)
  })

  it('requires a non-empty remote url before dispatch', () => {
    expect(validateAddSubtreeInput('vendor/lib', '')).toBe(SUBMODULE_COPY.addSubtreeUrlRequired)
  })

  it('accepts valid add-subtree input', () => {
    expect(validateAddSubtreeInput('vendor/lib', 'https://example.test/lib.git')).toBeNull()
  })

  it('never dispatches addSubtree when validation fails', () => {
    const validation = validateAddSubtreeInput('', 'https://example.test/lib.git')
    expect(validation).not.toBeNull()
    expect(addSubtree).not.toHaveBeenCalled()
  })
})

describe('background reload', () => {
  it('shows the loading state only for the first listing', async () => {
    const { submodules } = setup()
    const first = listingPromise()
    const firstSubtrees = subtreesPromise()
    listSubmodules.mockReturnValueOnce(first.promise)
    listSubtrees.mockReturnValueOnce(firstSubtrees.promise)
    const loading = submodules.reload()
    await flushPromises()
    expect(submodules.listState.value).toBe('loading')
    expect(submodules.subtreeState.value).toBe('loading')
    first.resolve({ status: 'ok', data: listing() })
    firstSubtrees.resolve({ status: 'ok', data: subtreeListing({ entries: [subtreeEntry()] }) })
    await loading
    expect(submodules.listState.value).toBe('ready')
    expect(submodules.subtreeState.value).toBe('ready')
  })

  it('keeps the loaded listing and subtrees ready while a same-scope reload is in flight', async () => {
    const { submodules } = setup()
    listSubmodules.mockResolvedValueOnce({ status: 'ok', data: listing() })
    listSubtrees.mockResolvedValueOnce({ status: 'ok', data: subtreeListing({ entries: [subtreeEntry()] }) })
    await submodules.reload()
    expect(submodules.entries.value).toHaveLength(1)
    expect(submodules.subtrees.value).toHaveLength(1)
    const list = listingPromise()
    const trees = subtreesPromise()
    listSubmodules.mockReturnValueOnce(list.promise)
    listSubtrees.mockReturnValueOnce(trees.promise)
    const reload = submodules.reload()
    await flushPromises()
    expect(submodules.listState.value).toBe('ready')
    expect(submodules.subtreeState.value).toBe('ready')
    expect(submodules.entries.value).toHaveLength(1)
    expect(submodules.subtrees.value).toHaveLength(1)
    const added = entry({ path: 'vendor/added' })
    list.resolve({ status: 'ok', data: listing({ entries: [entry(), added] }) })
    trees.resolve({ status: 'ok', data: subtreeListing({ entries: [subtreeEntry()] }) })
    await reload
    expect(submodules.listState.value).toBe('ready')
    expect(submodules.entries.value.map(item => item.path)).toEqual([PATH, added.path])
  })
})
