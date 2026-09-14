import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { effectScope } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { useSavedPrViewPanel } from '@/composables/useSavedPrViewPanel'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import {
  SAVED_PR_VIEW_ACCOUNT_ID,
  customView,
  matchPreview,
  savedPrViewPage,
} from '@/tests/support/savedPrViewFixtures'

const mockCommands = vi.hoisted(() => ({
  listSavedPrViews: vi.fn(),
  upsertSavedPrView: vi.fn(),
  deleteSavedPrView: vi.fn(),
  reorderSavedPrViews: vi.fn(),
  previewSavedPrViewMatches: vi.fn(),
}))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mockCommands) }
})

const OTHER_ACCOUNT_ID = 'account-2'
const scopes: ReturnType<typeof effectScope>[] = []

function resetCommands(): void {
  for (const command of Object.values(mockCommands)) command.mockReset()
  mockCommands.listSavedPrViews.mockResolvedValue({ status: 'ok', data: savedPrViewPage() })
  mockCommands.previewSavedPrViewMatches.mockResolvedValue({ status: 'ok', data: matchPreview() })
}

beforeEach(() => {
  setActivePinia(createPinia())
  resetCommands()
})

afterEach(() => {
  for (const scope of scopes.splice(0)) scope.stop()
})

function setup() {
  const dashboard = usePullRequestDashboardStore()
  const savedViews = useSavedPrViewsStore()
  const scope = effectScope()
  scopes.push(scope)
  scope.run(useSavedPrViewPanel)
  return { dashboard, savedViews }
}

describe('useSavedPrViewPanel account wiring', () => {
  it('makes no saved-view IPC call while the dashboard has no provider account', async () => {
    setup()
    await flushPromises()

    expect(mockCommands.listSavedPrViews).not.toHaveBeenCalled()
  })

  it('sets the saved-views account and loads once the dashboard account id arrives via a cached listing', async () => {
    const { dashboard, savedViews } = setup()
    const expectedViewCount = savedPrViewPage().views.length
    expect(expectedViewCount).toBeGreaterThan(0)

    dashboard.$patch({ accountId: SAVED_PR_VIEW_ACCOUNT_ID })
    await flushPromises()

    expect(savedViews.providerAccountId).toBe(SAVED_PR_VIEW_ACCOUNT_ID)
    expect(savedViews.views).toHaveLength(expectedViewCount)
    expect(mockCommands.listSavedPrViews).toHaveBeenCalledWith(SAVED_PR_VIEW_ACCOUNT_ID)
    expect(mockCommands.listSavedPrViews).toHaveBeenCalledTimes(1)
  })

  it('clears views and selection and reissues a load when the account changes from A to B', async () => {
    const { dashboard, savedViews } = setup()
    dashboard.$patch({ accountId: SAVED_PR_VIEW_ACCOUNT_ID })
    await flushPromises()
    const initialViews = savedViews.views
    expect(initialViews.length).toBeGreaterThan(0)
    savedViews.select(initialViews[0].id)
    expect(savedViews.selectedViewId).toBe(initialViews[0].id)

    const otherPage = savedPrViewPage({
      views: [customView({ id: 'other-1', providerAccountId: OTHER_ACCOUNT_ID })],
      rejected: [],
    })
    mockCommands.listSavedPrViews.mockResolvedValue({ status: 'ok', data: otherPage })
    dashboard.$patch({ accountId: OTHER_ACCOUNT_ID })
    await flushPromises()

    expect(savedViews.providerAccountId).toBe(OTHER_ACCOUNT_ID)
    expect(savedViews.selectedViewId).toBeNull()
    expect(savedViews.views.map(view => view.id)).toEqual(otherPage.views.map(view => view.id))
    expect(mockCommands.listSavedPrViews).toHaveBeenCalledTimes(2)
    expect(mockCommands.listSavedPrViews).toHaveBeenNthCalledWith(2, OTHER_ACCOUNT_ID)
  })

  it('reverts to the no-account state and stops issuing loads when the account becomes unavailable', async () => {
    const { dashboard, savedViews } = setup()
    dashboard.$patch({ accountId: SAVED_PR_VIEW_ACCOUNT_ID })
    await flushPromises()
    expect(savedViews.entries.length).toBeGreaterThan(0)
    mockCommands.listSavedPrViews.mockClear()

    dashboard.$patch({ accountId: null })
    await flushPromises()

    expect(savedViews.providerAccountId).toBeNull()
    expect(savedViews.entries).toHaveLength(0)
    expect(mockCommands.listSavedPrViews).not.toHaveBeenCalled()
  })
})
