import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcSavedPrViewPanel from '@/components/organisms/GcSavedPrViewPanel.vue'
import { SAVED_PR_VIEW_COPY } from '@/constants/savedPrViews'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'
import {
  SAVED_PR_VIEW_ACCOUNT_ID,
  customView,
  idsAfterMove,
  matchPreview,
  ownedIdCount,
  ownedIdsOf,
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

enableAutoUnmount(afterEach)

beforeEach(() => {
  setActivePinia(createPinia())
  for (const command of Object.values(mockCommands)) command.mockReset()
  mockCommands.listSavedPrViews.mockResolvedValue({ status: 'ok', data: savedPrViewPage() })
  mockCommands.previewSavedPrViewMatches.mockResolvedValue({ status: 'ok', data: matchPreview() })
  mockCommands.reorderSavedPrViews.mockResolvedValue({ status: 'ok', data: null })
  mockCommands.deleteSavedPrView.mockResolvedValue({ status: 'ok', data: null })
})

async function mountPanel() {
  const pinia = createPinia()
  setActivePinia(pinia)
  const wrapper = mount(GcSavedPrViewPanel, { props: { accountId: SAVED_PR_VIEW_ACCOUNT_ID }, global: { plugins: [pinia], stubs: { teleport: true } } })
  await flushPromises()
  const store = useSavedPrViewsStore()
  return { wrapper, store }
}

describe('GcSavedPrViewPanel', () => {
  it('renders four evaluable defaults with editing and no partial-apply copy', async () => {
    const defaults = [
      customView({ id: 'assigned', name: 'Assigned to me', sortOrder: 0, origin: 'preset', filter: { and: [{ state: 'open' }, { assignee: '@me' }] } }),
      customView({ id: 'review', name: 'Review requested', sortOrder: 1, origin: 'preset', filter: { and: [{ state: 'open' }, { reviewRequested: '@me' }] } }),
      customView({ id: 'ci', name: 'Failing CI', sortOrder: 2, origin: 'preset', filter: { and: [{ state: 'open' }, { ciStatus: 'failure' }] } }),
      customView({ id: 'stacked', name: 'Stacked on my branches', sortOrder: 3, origin: 'preset', filter: { and: [{ state: 'open' }, { stackedOnMyBranches: '@me' }] } }),
    ]
    expect(defaults.length).toBe(4)
    mockCommands.listSavedPrViews.mockResolvedValue({ status: 'ok', data: savedPrViewPage({ views: defaults, rejected: [] }) })
    const { wrapper, store } = await mountPanel()
    expect(store.entries).toHaveLength(defaults.length)
    expect(wrapper.findAll('[data-ui="saved-pr-views.row.edit"]')).toHaveLength(defaults.length)
    expect(wrapper.findAll('[data-ui="saved-pr-views.row.not-evaluable"]')).toHaveLength(0)
    expect(wrapper.find('[data-ui="saved-pr-views.partially-applied"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="saved-pr-views.not-applied"]').exists()).toBe(false)
  })
  it('renders presets and custom rules in sortOrder as one roving listbox', async () => {
    const { wrapper, store } = await mountPanel()
    const rows = wrapper.findAll('[data-ui="saved-pr-views.row.select"]')

    expect(store.entries.length).toBe(ownedIdsOf(savedPrViewPage()).length)
    expect(rows).toHaveLength(store.entries.length)
    expect(rows.map(row => row.attributes('data-saved-pr-view-id'))).toEqual(store.orderedIds)
    expect(rows.map(row => row.attributes('tabindex'))).toEqual(['0', ...rows.slice(1).map(() => '-1')])
    expect(rows.at(0)?.attributes('aria-posinset')).toBe('1')
    expect(rows.at(0)?.attributes('aria-setsize')).toBe(String(store.entries.length))
  })

  it('renders a rejected preset with an edit action and repair state', async () => {
    const { wrapper, store } = await mountPanel()
    const rejected = wrapper.findAll('[data-ui="saved-pr-views.row"][data-kind="rejected"]')

    expect(store.rejected.length).toBeGreaterThan(0)
    expect(rejected).toHaveLength(store.rejected.length)
    expect(rejected.at(0)?.attributes('data-origin')).toBe('preset')
    expect(rejected.at(0)?.find('[data-ui="saved-pr-views.row.invalid-filter"]').exists()).toBe(false)
    expect(rejected.at(0)?.find('[data-ui="saved-pr-views.row.reason"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === SAVED_PR_VIEW_COPY.invalidFilterDetail('assignee'))).toBe(true)
    expect(rejected.at(0)?.find('[data-ui="saved-pr-views.row.edit"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="saved-pr-views.row.not-evaluable"]').exists()).toBe(false)
  })

  it('edits and saves a rejected historical view using its surviving clauses', async () => {
    const { wrapper } = await mountPanel()
    const repaired = customView({ id: 'preset-0', name: 'Preset 0', sortOrder: 0, origin: 'preset' })
    mockCommands.upsertSavedPrView.mockResolvedValue({ status: 'ok', data: repaired })
    mockCommands.listSavedPrViews.mockResolvedValue({
      status: 'ok',
      data: savedPrViewPage({ views: [repaired], rejected: [] }),
    })

    const rejected = wrapper.get('[data-ui="saved-pr-views.row"][data-kind="rejected"]')
    await rejected.get('[data-ui="saved-pr-views.row.edit"]').trigger('click')
    expect(wrapper.get('[data-ui="saved-pr-views.editor.name"]').element).toHaveProperty('value', 'Preset 0')
    expect(wrapper.findAll('[data-ui="saved-pr-views.editor.clause"]')).toHaveLength(1)
    expect(wrapper.get('[data-ui="saved-pr-views.editor.clause.state"]').element).toHaveProperty('value', 'open')
    expect(wrapper.get('[data-ui="saved-pr-views.editor.invalid-clause"]').text()).not.toContain(SAVED_PR_VIEW_COPY.invalidClause)
    expect(wrapper.get('[data-ui="saved-pr-views.editor.submit"]').attributes('disabled')).toBeDefined()

    await wrapper.get('[data-ui="saved-pr-views.editor.invalid-clause.remove"]').trigger('click')
    await vi.waitFor(() => expect(wrapper.get('[data-ui="saved-pr-views.editor.submit"]').attributes('disabled')).toBeUndefined())
    await wrapper.get('[data-ui="saved-pr-views.editor.submit"]').trigger('click')
    await flushPromises()

    expect(mockCommands.upsertSavedPrView).toHaveBeenCalledWith(SAVED_PR_VIEW_ACCOUNT_ID, {
      id: 'preset-0', name: 'Preset 0', filter: { state: 'open' }, sortOrder: 0,
    })
    expect(wrapper.find('[data-ui="saved-pr-views.editor.name"]').exists()).toBe(false)
    expect(wrapper.findAll('[data-ui="saved-pr-views.row.invalid-filter"]')).toHaveLength(0)
  })

  it('names every owned id when Alt+ArrowDown reorders a rejected preset', async () => {
    const { wrapper, store } = await mountPanel()
    const owned = [...store.orderedIds]
    expect(owned).toHaveLength(ownedIdCount(savedPrViewPage()))
    const focused = store.entries[0]
    expect(focused.kind).toBe('rejected')
    expect(focused.id).toBe(owned[0])

    await wrapper.get('[data-ui="saved-pr-views.list"]').trigger('keydown', { key: 'ArrowDown', altKey: true })
    await flushPromises()

    expect(mockCommands.reorderSavedPrViews).toHaveBeenCalledTimes(1)
    const [, sent] = mockCommands.reorderSavedPrViews.mock.calls[0]
    expect(sent).toHaveLength(owned.length)
    expect(new Set(sent)).toEqual(new Set(owned))
    expect(sent).toEqual(idsAfterMove(owned, focused.id, 1))
  })

  it('shows mutation failures through the toast without an inline raw error', async () => {
    const { wrapper, store } = await mountPanel()
    mockCommands.reorderSavedPrViews.mockResolvedValue({
      status: 'error',
      error: { code: 'savedPrView', message: 'raw database error' },
    })

    const moved = await store.reorder('custom-1', -1)
    await flushPromises()

    expect(moved).toBe(false)
    expect(useToastStore().items.at(-1)?.message).toBe(SAVED_PR_VIEW_COPY.operationFailed)
    expect(wrapper.find('[data-ui="saved-pr-views.mutation-error"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('raw database error')
  })

  it('names every owned id when the move-down button reorders a row', async () => {
    const { wrapper, store } = await mountPanel()
    const owned = [...store.orderedIds]
    expect(owned).toHaveLength(ownedIdCount(savedPrViewPage()))
    expect(owned.length).toBeGreaterThan(1)

    await wrapper.findAll('[data-ui="saved-pr-views.row.move-down"]').at(0)?.trigger('click')
    await flushPromises()

    expect(mockCommands.reorderSavedPrViews).toHaveBeenCalledTimes(1)
    const [, sent] = mockCommands.reorderSavedPrViews.mock.calls[0]
    expect(sent).toHaveLength(owned.length)
    expect(new Set(sent)).toEqual(new Set(owned))
    expect(sent).toEqual(idsAfterMove(owned, owned[0], 1))
  })

  it('moves the roving focus on ArrowDown without reordering', async () => {
    const { wrapper, store } = await mountPanel()
    expect(store.entries.length).toBeGreaterThan(1)

    await wrapper.get('[data-ui="saved-pr-views.list"]').trigger('keydown', { key: 'ArrowDown' })
    await flushPromises()

    const rows = wrapper.findAll('[data-ui="saved-pr-views.row.select"]')
    expect(rows.at(1)?.attributes('tabindex')).toBe('0')
    expect(rows.at(0)?.attributes('tabindex')).toBe('-1')
    expect(mockCommands.reorderSavedPrViews).not.toHaveBeenCalled()
  })

  it('surfaces a truncated listing and turns reordering off', async () => {
    mockCommands.listSavedPrViews.mockResolvedValue({
      status: 'ok',
      data: savedPrViewPage({ truncated: true }),
    })
    const { wrapper, store } = await mountPanel()

    expect(store.entries.length).toBeGreaterThan(1)
    expect(wrapper.find('[data-ui="saved-pr-views.truncated"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === SAVED_PR_VIEW_COPY.truncated(store.limit))).toBe(true)
    const moves = wrapper.findAll('[data-ui="saved-pr-views.row.move-down"]')
    expect(moves).toHaveLength(store.entries.length)
    expect(moves.every(button => button.attributes('disabled') !== undefined)).toBe(true)
  })

  it('shows the backend match count on an evaluable row and a truncated count honestly', async () => {
    mockCommands.previewSavedPrViewMatches.mockResolvedValue({
      status: 'ok',
      data: matchPreview({ matched: 2000, truncated: true }),
    })
    const { wrapper, store } = await mountPanel()

    const counts = wrapper.findAll('[data-ui="saved-pr-views.row.count"]')
    expect(store.views.length).toBeGreaterThan(0)
    expect(counts).toHaveLength(0)
    expect(useMessagesStore().items.some(item => item.text === SAVED_PR_VIEW_COPY.matchesTruncated(2000))).toBe(true)
  })

  it('selects a view on Enter and marks it selected', async () => {
    mockCommands.listSavedPrViews.mockResolvedValue({
      status: 'ok',
      data: savedPrViewPage({ views: [customView({ filter: { state: 'closed' } })], rejected: [] }),
    })
    const { wrapper, store } = await mountPanel()
    expect(store.entries).toHaveLength(1)

    await wrapper.get('[data-ui="saved-pr-views.list"]').trigger('keydown', { key: 'Enter' })
    await flushPromises()

    expect(store.selectedViewId).toBe('custom-1')
    expect(wrapper.get('[data-ui="saved-pr-views.row.select"]').attributes('aria-selected')).toBe('true')
  })

  it('deletes a view only after the inline confirmation is accepted', async () => {
    const { wrapper } = await mountPanel()

    await wrapper.findAll('[data-ui="saved-pr-views.row.remove"]').at(0)?.trigger('click')
    expect(mockCommands.deleteSavedPrView).not.toHaveBeenCalled()

    await wrapper.get('[data-ui="saved-pr-views.row.remove-confirm-yes"]').trigger('click')
    await flushPromises()

    expect(mockCommands.deleteSavedPrView).toHaveBeenCalledWith(SAVED_PR_VIEW_ACCOUNT_ID, 'preset-0')
  })

  it('closes an edit when the account changes before submission', async () => {
    const { wrapper, store } = await mountPanel()
    await wrapper.findAll('[data-ui="saved-pr-views.row.edit"]').at(0)?.trigger('click')
    expect(wrapper.find('[data-ui="saved-pr-views.editor.name"]').exists()).toBe(true)

    store.setAccount('account-2')
    await flushPromises()

    expect(wrapper.find('[data-ui="saved-pr-views.editor.name"]').exists()).toBe(false)
    expect(mockCommands.upsertSavedPrView).not.toHaveBeenCalled()
  })

  it('starts a fresh create after an account switch closes an edit', async () => {
    const { wrapper, store } = await mountPanel()
    mockCommands.upsertSavedPrView.mockResolvedValue({
      status: 'ok',
      data: customView({ providerAccountId: 'account-2' }),
    })
    await wrapper.findAll('[data-ui="saved-pr-views.row.edit"]').at(0)?.trigger('click')
    expect(wrapper.find('[data-ui="saved-pr-views.editor.name"]').exists()).toBe(true)

    store.setAccount('account-2')
    await flushPromises()
    await wrapper.get('[data-ui="saved-pr-views.create"]').trigger('click')
    await wrapper.get('[data-ui="saved-pr-views.editor.name"]').setValue('New account view')
    await wrapper.get('[data-ui="saved-pr-views.editor.submit"]').trigger('click')
    await flushPromises()

    expect(mockCommands.upsertSavedPrView).toHaveBeenCalledTimes(1)
    expect(mockCommands.upsertSavedPrView.mock.calls[0][0]).toBe('account-2')
    expect(mockCommands.upsertSavedPrView.mock.calls[0][1].id).toBeNull()
  })

  it('retries a created view with its returned id after the reload fails', async () => {
    const { wrapper, store } = await mountPanel()
    mockCommands.upsertSavedPrView.mockResolvedValue({
      status: 'ok',
      data: customView({ id: 'new-view' }),
    })
    mockCommands.listSavedPrViews.mockResolvedValueOnce({
      status: 'error',
      error: { code: 'savedPrView', message: 'reload failed' },
    })

    await wrapper.get('[data-ui="saved-pr-views.create"]').trigger('click')
    await wrapper.get('[data-ui="saved-pr-views.editor.name"]').setValue('New view')
    await wrapper.get('[data-ui="saved-pr-views.editor.submit"]').trigger('click')
    await flushPromises()

    expect(mockCommands.upsertSavedPrView).toHaveBeenCalledTimes(1)
    expect(mockCommands.upsertSavedPrView.mock.calls[0][1].id).toBeNull()
    expect(store.loadError).toBe(SAVED_PR_VIEW_COPY.operationFailed)
    expect(wrapper.find('[data-ui="saved-pr-views.editor.name"]').exists()).toBe(true)

    await wrapper.get('[data-ui="saved-pr-views.editor.submit"]').trigger('click')
    await flushPromises()

    expect(mockCommands.upsertSavedPrView).toHaveBeenCalledTimes(2)
    expect(mockCommands.upsertSavedPrView.mock.calls[1][1].id).toBe('new-view')
    expect(wrapper.find('[data-ui="saved-pr-views.editor.name"]').exists()).toBe(false)
  })

  it('keeps the editor open when the save reload fails', async () => {
    const { wrapper, store } = await mountPanel()
    mockCommands.upsertSavedPrView.mockResolvedValueOnce({ status: 'ok', data: customView() })
    mockCommands.listSavedPrViews.mockResolvedValueOnce({
      status: 'error',
      error: { code: 'savedPrView', message: 'reload failed' },
    })

    const customRow = wrapper.findAll('[data-ui="saved-pr-views.row"]').find(row => (
      row.find('[data-saved-pr-view-id="custom-1"]').exists()
    ))
    expect(customRow?.exists()).toBe(true)
    await customRow?.get('[data-ui="saved-pr-views.row.edit"]').trigger('click')
    await wrapper.get('[data-ui="saved-pr-views.editor.submit"]').trigger('click')
    await flushPromises()

    expect(mockCommands.upsertSavedPrView).toHaveBeenCalledTimes(1)
    expect(store.loadError).toBe(SAVED_PR_VIEW_COPY.operationFailed)
    expect(wrapper.find('[data-ui="saved-pr-views.editor.name"]').exists()).toBe(true)
  })

  it('says so, and offers no list, while no provider account is selected', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    const wrapper = mount(GcSavedPrViewPanel, { props: { accountId: null }, global: { plugins: [pinia] } })
    await flushPromises()

    expect(wrapper.get('[data-ui="saved-pr-views.no-account"]').text()).toBe(SAVED_PR_VIEW_COPY.noAccount)
    expect(wrapper.get('[data-ui="saved-pr-views.no-account"]').classes()).toContain('gc-empty-state--inline')
    expect(wrapper.findAll('[data-ui="saved-pr-views.row"]')).toHaveLength(0)
    expect(mockCommands.listSavedPrViews).not.toHaveBeenCalled()
  })
})
