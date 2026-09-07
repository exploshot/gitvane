import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, nextTick } from 'vue'

import { useSubmodules } from '@/composables/useSubmodules'
import {
  SUBMODULE_CANCELLATION_REASON,
  SUBMODULE_COPY,
  SUBMODULE_INSPECT_JOB_PREFIX,
  SUBMODULE_LIST_JOB_PREFIX,
} from '@/constants/submodules'
import { useRepositoryStore } from '@/stores/repository'
import { available, entry, inspection, listing } from '@/composables/__tests__/submoduleFixtures'
import type { IpcError, Result, SubmoduleInspection, SubmoduleListing } from '@/types/generated/bindings'

const { listSubmodules, inspectSubmodule, cancelJob } = vi.hoisted(() => ({ listSubmodules: vi.fn(), inspectSubmodule: vi.fn(), cancelJob: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: { listSubmodules, inspectSubmodule, cancelJob } }))
enableAutoUnmount(afterEach)
beforeEach(() => {
  listSubmodules.mockReset()
  inspectSubmodule.mockReset()
  cancelJob.mockReset()
  cancelJob.mockResolvedValue({ status: 'ok', data: { state: 'cancelled' } })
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
  return { store, submodules }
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

describe('submodule listing', () => {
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
    await submodules.load()
    expect(cancelJob).toHaveBeenCalledWith({ job: { queryKey: expect.stringContaining(SUBMODULE_LIST_JOB_PREFIX), sequence: 1 }, reason: SUBMODULE_CANCELLATION_REASON })
    pending.resolve({ status: 'ok', data: listing() })
    await first
    expect(listSubmodules).toHaveBeenCalledTimes(2)
    expect(submodules.entries.value).toEqual([replaced])
  })

  it('reports a failed listing without leaving the pane loading', async () => {
    const { submodules } = setup()
    listSubmodules.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'Repository is unavailable' } })
    await submodules.load()
    expect(submodules.listState.value).toBe('error')
    expect(submodules.listError.value?.message).toBe('Repository is unavailable')
    expect(submodules.entries.value).toEqual([])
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
  it('inspects only the selected path and never switches the active repository', async () => {
    const { store, submodules } = setup()
    listSubmodules.mockResolvedValue({ status: 'ok', data: listing() })
    inspectSubmodule.mockResolvedValue({ status: 'ok', data: inspection() })
    await submodules.load()
    await submodules.select(PATH)
    expect(inspectSubmodule).toHaveBeenCalledOnce()
    expect(inspectSubmodule).toHaveBeenCalledWith(REPO, PATH, { queryKey: expect.stringContaining(SUBMODULE_INSPECT_JOB_PREFIX), sequence: 1 })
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
    expect(submodules.openable.value).toBe(false)
    await flushPromises()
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
