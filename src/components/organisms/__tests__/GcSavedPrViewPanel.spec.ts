import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcSavedPrViewPanel from '@/components/organisms/GcSavedPrViewPanel.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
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

async function mountPanel(attachTo?: Element) {
  const pinia = createPinia()
  setActivePinia(pinia)
  const wrapper = mount(GcSavedPrViewPanel, { attachTo, props: { accountId: SAVED_PR_VIEW_ACCOUNT_ID }, global: { plugins: [pinia], stubs: { teleport: true } } })
  await flushPromises()
  const store = useSavedPrViewsStore()
  return { wrapper, store }
}

function deferred<T>(): { promise: Promise<T>; resolve: (value: T) => void } {
  let resolve!: (value: T) => void
  const promise = new Promise<T>(done => { resolve = done })
  return { promise, resolve }
}

function focusElement(element: unknown): void {
  if (!(element instanceof HTMLElement)) throw new TypeError('Expected focusable HTML element')
  element.focus()
}

describe('GcSavedPrViewPanel', () => {
  it('aligns PR view labels with compact explorer rows and shows the leading kind icon', async () => {
    const { wrapper, store } = await mountPanel()
    const rows = wrapper.findAll('[data-ui="saved-pr-views.row"]')
    expect(rows).toHaveLength(store.entries.length)
    expect(rows.length).toBeGreaterThan(0)
    expect(rows.map(row => row.attributes('data-kind'))).toContain('evaluable')
    expect(rows.map(row => row.attributes('data-kind'))).toContain('rejected')

    for (const row of rows) {
      const frame = row.get('[data-ui="saved-pr-views.row.frame"]')
      const select = frame.get('[data-ui="saved-pr-views.row.select"]')
      const icon = select.getComponent(GcIcon)
      expect(frame.classes()).toContain('px-gc-4')
      expect(select.classes()).toContain('px-gc-8')
      expect(select.classes()).toContain('gap-gc-6')
      expect(select.element.firstElementChild?.classList).toContain('shrink-0')
      expect(icon.element.parentElement).toBe(select.element.firstElementChild)
      expect(icon.props('size')).toBe('nav')
      expect(icon.props('name')).toBe(row.attributes('data-kind') === 'rejected' ? 'warning' : 'pullRequests')
    }
  })

  it('keeps each PR view in one compact row with overlay actions and an accessible reorder hint', async () => {
    const { wrapper, store } = await mountPanel()
    const rows = wrapper.findAll('[data-ui="saved-pr-views.row"]')
    expect(rows).toHaveLength(store.entries.length)
    expect(rows.length).toBeGreaterThan(0)

    for (const row of rows) {
      const frame = row.get('[data-ui="saved-pr-views.row.frame"]')
      const select = frame.get('[data-ui="saved-pr-views.row.select"]')
      const actions = frame.get('[data-explorer-overlay-actions]')
      expect(frame.classes()).toContain('flex')
      expect(frame.classes()).not.toContain('flex-col')
      expect(select.classes()).toContain('min-h-gc-28')
      expect(select.element.parentElement).toBe(frame.element)
      expect(actions.element.parentElement).toBe(frame.element)
      expect(actions.classes()).toContain('absolute')
      expect(actions.classes()).toContain('group-hover:opacity-100')
      expect(actions.classes()).toContain('group-focus-within:opacity-100')
      for (const direction of ['up', 'down']) {
        const button = actions.get(`[data-ui="saved-pr-views.row.move-${direction}"]`)
        const hintId = button.attributes('aria-describedby')
        expect(hintId).toBeDefined()
        expect(actions.get(`[id="${hintId}"]`).text()).toBe(SAVED_PR_VIEW_COPY.reorderHint)
        expect(button.attributes('title')).toBe(SAVED_PR_VIEW_COPY.reorderHint)
      }
      expect(actions.find('[data-ui="saved-pr-views.row.edit"]').exists()).toBe(true)
      expect(actions.find('[data-ui="saved-pr-views.row.remove"]').exists()).toBe(true)
    }

    const countedRows = rows.filter(row => row.find('[data-ui="saved-pr-views.row.count"]').exists())
    expect(countedRows.length).toBeGreaterThan(0)
    expect(countedRows[0]?.get('[data-ui="saved-pr-views.row.select"] [data-ui="saved-pr-views.row.count"]').element.parentElement?.classList).toContain('shrink-0')
    expect(wrapper.find('[data-ui="saved-pr-views.reorder-hint"]').exists()).toBe(false)
  })

  it('replaces the selected PR view row with its inline removal confirmation', async () => {
    const { wrapper, store } = await mountPanel()
    const rows = wrapper.findAll('[data-ui="saved-pr-views.row"][data-kind="evaluable"]')
    expect(rows).toHaveLength(savedPrViewPage().views.length)
    expect(rows.length).toBeGreaterThan(0)
    const row = rows[0]!
    const select = row.get('[data-ui="saved-pr-views.row.select"]')
    await select.trigger('click')
    expect(store.selectedViewId).toBe(select.attributes('data-saved-pr-view-id'))
    await row.get('[data-ui="saved-pr-views.row.remove"]').trigger('click')

    const frame = row.get('[data-ui="saved-pr-views.row.frame"]')
    expect(frame.classes()).toContain('bg-acbg')
    expect(frame.find('[data-ui="saved-pr-views.row.select"]').exists()).toBe(false)
    expect(frame.find('[data-explorer-overlay-actions]').exists()).toBe(false)
    expect(frame.get('[data-ui="saved-pr-views.row.remove-confirm"]').text()).toBe(SAVED_PR_VIEW_COPY.removeConfirm)
  })

  it('moves focus into removal confirmation and restores it to the row on cancel', async () => {
    const { wrapper, store } = await mountPanel(document.body)
    const rows = wrapper.findAll('[data-ui="saved-pr-views.row"]')
    expect(rows).toHaveLength(store.entries.length)
    expect(rows.length).toBeGreaterThan(0)
    const row = rows[0]!
    const remove = row.get('[data-ui="saved-pr-views.row.remove"]')
    focusElement(remove.element)
    expect(document.activeElement).toBe(remove.element)
    const removeKeydown = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })
    remove.element.dispatchEvent(removeKeydown)
    expect(removeKeydown.defaultPrevented).toBe(false)

    await remove.trigger('click')

    const cancel = row.get('[data-ui="saved-pr-views.row.remove-confirm-cancel"]')
    expect(remove.element.isConnected).toBe(false)
    expect(document.activeElement).toBe(cancel.element)
    const cancelKeydown = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })
    cancel.element.dispatchEvent(cancelKeydown)
    expect(cancelKeydown.defaultPrevented).toBe(false)

    await cancel.trigger('click')

    const restored = row.get('[data-ui="saved-pr-views.row.select"]')
    expect(cancel.element.isConnected).toBe(false)
    expect(document.activeElement).toBe(restored.element)
  })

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
    expect(useMessagesStore().items.filter(item => item.source === SAVED_PR_VIEW_COPY.editTitle
      && item.severity === 'error')).toHaveLength(1)
    expect(useMessagesStore().items.find(item => item.source === SAVED_PR_VIEW_COPY.editTitle
      && item.severity === 'error')?.identity.kind).toBe('saved-pr-view')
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

  it.each([
    ['ArrowUp', -1],
    ['ArrowDown', 1],
  ] as const)('names every owned id when Alt+%s on a focused row reorders a rejected preset', async (key, offset) => {
    const { wrapper, store } = await mountPanel(document.body)
    const owned = [...store.orderedIds]
    expect(owned).toHaveLength(ownedIdCount(savedPrViewPage()))
    expect(owned.length).toBeGreaterThan(2)
    const focused = store.entries[1]!
    expect(focused.kind).toBe('rejected')
    expect(focused.id).toBe(owned[1])
    const row = wrapper.get<HTMLElement>(`[data-ui="saved-pr-views.row.select"][data-saved-pr-view-id="${focused.id}"]`)
    row.element.focus()
    expect(document.activeElement).toBe(row.element)

    const keydown = new KeyboardEvent('keydown', { key, altKey: true, bubbles: true, cancelable: true })
    row.element.dispatchEvent(keydown)
    await flushPromises()

    expect(keydown.defaultPrevented).toBe(true)
    expect(mockCommands.reorderSavedPrViews).toHaveBeenCalledTimes(1)
    const [, sent] = mockCommands.reorderSavedPrViews.mock.calls[0]
    expect(sent).toHaveLength(owned.length)
    expect(new Set(sent)).toEqual(new Set(owned))
    expect(sent).toEqual(idsAfterMove(owned, focused.id, offset))
    expect(document.activeElement).toBe(wrapper.get(`[data-ui="saved-pr-views.row.select"][data-saved-pr-view-id="${focused.id}"]`).element)
  })

  it.each([
    ['up', 'ArrowUp', -1],
    ['down', 'ArrowDown', 1],
  ] as const)('reorders the view owning a focused move-%s button with Alt+Arrow', async (direction, key, offset) => {
    const { wrapper, store } = await mountPanel(document.body)
    const owned = [...store.orderedIds]
    expect(owned).toHaveLength(ownedIdCount(savedPrViewPage()))
    expect(owned.length).toBeGreaterThan(2)
    const movedId = owned[1]!
    const button = wrapper.findAll(`[data-ui="saved-pr-views.row.move-${direction}"]`).at(1)
    expect(button).toBeDefined()
    if (button === undefined) throw new Error('Move button fixture is missing')
    expect(button.attributes('data-saved-pr-view-reorder-id')).toBe(movedId)
    focusElement(button.element)
    expect(document.activeElement).toBe(button.element)
    expect(wrapper.get(`[data-ui="saved-pr-views.row.select"][data-saved-pr-view-id="${movedId}"]`).attributes('tabindex')).toBe('-1')

    const keydown = new KeyboardEvent('keydown', { key, altKey: true, bubbles: true, cancelable: true })
    button.element.dispatchEvent(keydown)
    await flushPromises()

    expect(keydown.defaultPrevented).toBe(true)
    expect(mockCommands.reorderSavedPrViews).toHaveBeenCalledTimes(1)
    const [, sent] = mockCommands.reorderSavedPrViews.mock.calls[0]
    expect(sent).toHaveLength(owned.length)
    expect(sent).toEqual(idsAfterMove(owned, movedId, offset))
    expect(document.activeElement).toBe(wrapper.get(`[data-ui="saved-pr-views.row.select"][data-saved-pr-view-id="${movedId}"]`).element)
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
    const { wrapper, store } = await mountPanel(document.body)
    expect(store.entries.length).toBeGreaterThan(1)
    const rows = wrapper.findAll<HTMLElement>('[data-ui="saved-pr-views.row.select"]')
    rows[0]!.element.focus()
    expect(document.activeElement).toBe(rows[0]!.element)

    const keydown = new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true })
    rows[0]!.element.dispatchEvent(keydown)
    await flushPromises()

    expect(keydown.defaultPrevented).toBe(true)
    expect(rows.at(1)?.attributes('tabindex')).toBe('0')
    expect(rows.at(0)?.attributes('tabindex')).toBe('-1')
    expect(document.activeElement).toBe(rows[1]!.element)
    expect(mockCommands.reorderSavedPrViews).not.toHaveBeenCalled()
  })

  it('moves a focused row with ArrowUp, End, and Home', async () => {
    const { wrapper, store } = await mountPanel(document.body)
    const rows = wrapper.findAll<HTMLElement>('[data-ui="saved-pr-views.row.select"]')
    expect(rows).toHaveLength(store.entries.length)
    expect(rows.length).toBeGreaterThan(2)
    rows[1]!.element.focus()
    expect(document.activeElement).toBe(rows[1]!.element)

    for (const [key, target] of [['ArrowUp', 0], ['End', rows.length - 1], ['Home', 0]] as const) {
      const keydown = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true })
      document.activeElement!.dispatchEvent(keydown)
      await flushPromises()
      expect(keydown.defaultPrevented).toBe(true)
      expect(document.activeElement).toBe(rows[target]!.element)
      expect(rows[target]!.attributes('tabindex')).toBe('0')
    }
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

  it.each([
    ['middle', 'last'],
    ['last', 'middle'],
  ])('moves focus from the removed %s view to %s', async (removedId, nextId) => {
    const views = [
      customView({ id: 'first', sortOrder: 0 }),
      customView({ id: 'middle', sortOrder: 1 }),
      customView({ id: 'last', sortOrder: 2 }),
    ]
    expect(views).toHaveLength(3)
    const remaining = views.filter(view => view.id !== removedId)
    expect(remaining).toHaveLength(2)
    mockCommands.listSavedPrViews
      .mockResolvedValueOnce({ status: 'ok', data: savedPrViewPage({ views, rejected: [] }) })
      .mockResolvedValueOnce({ status: 'ok', data: savedPrViewPage({ views: remaining, rejected: [] }) })
    const { wrapper } = await mountPanel(document.body)
    const row = wrapper.findAll('[data-ui="saved-pr-views.row"]').find(candidate => (
      candidate.find(`[data-saved-pr-view-id="${removedId}"]`).exists()
    ))
    expect(row).toBeDefined()

    await row!.get('[data-ui="saved-pr-views.row.remove"]').trigger('click')
    const confirm = row!.get('[data-ui="saved-pr-views.row.remove-confirm-yes"]')
    focusElement(confirm.element)
    expect(document.activeElement).toBe(confirm.element)
    await confirm.trigger('click')
    await flushPromises()

    const nextRow = wrapper.get(`[data-saved-pr-view-id="${nextId}"]`)
    expect(confirm.element.isConnected).toBe(false)
    expect(wrapper.find(`[data-saved-pr-view-id="${removedId}"]`).exists()).toBe(false)
    expect(document.activeElement).toBe(nextRow.element)
    expect(nextRow.attributes('tabindex')).toBe('0')
  })

  it('restores focus when the removed row disappears before match previews finish', async () => {
    const views = [
      customView({ id: 'first', sortOrder: 0 }),
      customView({ id: 'middle', sortOrder: 1 }),
      customView({ id: 'last', sortOrder: 2 }),
    ]
    expect(views).toHaveLength(3)
    const remaining = views.filter(view => view.id !== 'middle')
    expect(remaining).toHaveLength(2)
    mockCommands.listSavedPrViews
      .mockResolvedValueOnce({ status: 'ok', data: savedPrViewPage({ views, rejected: [] }) })
      .mockResolvedValueOnce({ status: 'ok', data: savedPrViewPage({ views: remaining, rejected: [] }) })
    const { wrapper, store } = await mountPanel(document.body)
    const preview = deferred<{ status: 'ok'; data: ReturnType<typeof matchPreview> }>()
    mockCommands.previewSavedPrViewMatches.mockReturnValueOnce(preview.promise)
    const row = wrapper.findAll('[data-ui="saved-pr-views.row"]').find(candidate => (
      candidate.find('[data-saved-pr-view-id="middle"]').exists()
    ))
    expect(row).toBeDefined()
    await row!.get('[data-ui="saved-pr-views.row.remove"]').trigger('click')
    const confirm = row!.get('[data-ui="saved-pr-views.row.remove-confirm-yes"]')
    focusElement(confirm.element)
    expect(document.activeElement).toBe(confirm.element)
    await confirm.trigger('click')
    await vi.waitFor(() => expect(wrapper.find('[data-saved-pr-view-id="middle"]').exists()).toBe(false))
    await flushPromises()

    expect(store.mutationPending).toBe(true)
    expect(confirm.element.isConnected).toBe(false)
    expect(document.activeElement).toBe(wrapper.get('[data-saved-pr-view-id="last"]').element)

    preview.resolve({ status: 'ok', data: matchPreview() })
    await flushPromises()
    expect(store.mutationPending).toBe(false)
    expect(document.activeElement).toBe(wrapper.get('[data-saved-pr-view-id="last"]').element)
  })

  it('focuses Create when removing the final PR view', async () => {
    const view = customView()
    mockCommands.listSavedPrViews
      .mockResolvedValueOnce({ status: 'ok', data: savedPrViewPage({ views: [view], rejected: [] }) })
      .mockResolvedValueOnce({ status: 'ok', data: savedPrViewPage({ views: [], rejected: [] }) })
    const { wrapper } = await mountPanel(document.body)
    expect(wrapper.findAll('[data-ui="saved-pr-views.row"]')).toHaveLength(1)
    await wrapper.get('[data-ui="saved-pr-views.row.remove"]').trigger('click')
    const confirm = wrapper.get('[data-ui="saved-pr-views.row.remove-confirm-yes"]')
    focusElement(confirm.element)
    await confirm.trigger('click')
    await flushPromises()

    expect(confirm.element.isConnected).toBe(false)
    expect(wrapper.findAll('[data-ui="saved-pr-views.row"]')).toHaveLength(0)
    expect(document.activeElement).toBe(wrapper.get('[data-ui="saved-pr-views.create"]').element)
  })

  it('focuses Create when the final row disappears before preview refresh finishes', async () => {
    const view = customView()
    mockCommands.listSavedPrViews
      .mockResolvedValueOnce({ status: 'ok', data: savedPrViewPage({ views: [view], rejected: [] }) })
      .mockResolvedValueOnce({ status: 'ok', data: savedPrViewPage({ views: [], rejected: [] }) })
    const { wrapper, store } = await mountPanel(document.body)
    const preview = deferred<{ status: 'ok'; data: ReturnType<typeof matchPreview> }>()
    mockCommands.previewSavedPrViewMatches.mockReturnValueOnce(preview.promise)
    vi.spyOn(store, 'refreshMatchCounts').mockImplementationOnce(async () => {
      await store.previewMatches(view.filter)
    })
    await wrapper.get('[data-ui="saved-pr-views.row.remove"]').trigger('click')
    const confirm = wrapper.get('[data-ui="saved-pr-views.row.remove-confirm-yes"]')
    focusElement(confirm.element)
    await confirm.trigger('click')
    await vi.waitFor(() => expect(wrapper.findAll('[data-ui="saved-pr-views.row"]')).toHaveLength(0))
    await flushPromises()

    const create = wrapper.get('[data-ui="saved-pr-views.create"]')
    expect(store.mutationPending).toBe(true)
    expect(mockCommands.previewSavedPrViewMatches).toHaveBeenLastCalledWith(SAVED_PR_VIEW_ACCOUNT_ID, view.filter)
    expect(confirm.element.isConnected).toBe(false)
    expect(create.attributes('disabled')).toBeUndefined()
    expect(create.attributes('aria-disabled')).toBe('true')
    expect(document.activeElement).toBe(create.element)
    await create.trigger('click')
    expect(wrapper.find('[data-ui="saved-pr-views.editor.name"]').exists()).toBe(false)

    preview.resolve({ status: 'ok', data: matchPreview() })
    await flushPromises()
    expect(store.mutationPending).toBe(false)
    expect(document.activeElement).toBe(create.element)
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
