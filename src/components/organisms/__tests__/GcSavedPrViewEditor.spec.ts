import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcSavedPrViewEditor from '@/components/organisms/GcSavedPrViewEditor.vue'
import {
  SAVED_PR_VIEW_COPY,
  SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS,
  SAVED_PR_VIEW_RAW_QUERY_MAX_CHARS,
} from '@/constants/savedPrViews'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import { useMessagesStore } from '@/stores/messages'
import {
  SAVED_PR_VIEW_ACCOUNT_ID,
  customView,
  matchPreview,
} from '@/tests/support/savedPrViewFixtures'
import type { SavedPrViewEvaluableEntry } from '@/composables/savedPrViewOrder'
import type { PrQuery } from '@/types/generated/bindings'

const mockCommands = vi.hoisted(() => ({ previewSavedPrViewMatches: vi.fn() }))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mockCommands) }
})

enableAutoUnmount(afterEach)

const NAMESPACE = 'editor'

function entryOf(filter: SavedPrViewEvaluableEntry['view']['filter']): SavedPrViewEvaluableEntry {
  const view = customView({ filter })
  return { kind: 'evaluable', id: view.id, name: view.name, sortOrder: view.sortOrder, origin: view.origin, view }
}

function deferred<T>(): { promise: Promise<T>; resolve: (value: T) => void } {
  let resolve!: (value: T) => void
  const promise = new Promise<T>(done => { resolve = done })
  return { promise, resolve }
}

function mountEditor(entry: SavedPrViewEvaluableEntry | null) {
  const pinia = createPinia()
  setActivePinia(pinia)
  const store = useSavedPrViewsStore()
  store.$patch({ providerAccountId: SAVED_PR_VIEW_ACCOUNT_ID })
  const wrapper = mount(GcSavedPrViewEditor, {
    props: { open: true, entry, savedId: null, namespace: NAMESPACE, nextSortOrder: 9, pending: false },
    global: { plugins: [pinia], stubs: { teleport: true } },
    attachTo: document.body,
  })
  return { wrapper, store }
}

beforeEach(() => {
  vi.useFakeTimers()
  mockCommands.previewSavedPrViewMatches.mockReset()
  mockCommands.previewSavedPrViewMatches.mockResolvedValue({ status: 'ok', data: matchPreview({ matched: 7 }) })
})

afterEach(() => {
  vi.useRealTimers()
  document.body.innerHTML = ''
})

describe('GcSavedPrViewEditor', () => {
  it('shows a failed preview instead of the empty-preview message', async () => {
    mockCommands.previewSavedPrViewMatches.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Preview service rejected the query' } })
    const { wrapper } = mountEditor(null)
    await vi.advanceTimersByTimeAsync(SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS)
    await flushPromises()
    expect(wrapper.find('[data-ui="editor.preview-error"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="editor.preview"]').text()).toBe(SAVED_PR_VIEW_COPY.previewEmpty)
    expect(useMessagesStore().items.filter(item => item.text === SAVED_PR_VIEW_COPY.previewFailed)).toHaveLength(1)
    expect(useMessagesStore().items.find(item => item.text === SAVED_PR_VIEW_COPY.previewFailed)?.identity.kind).toBe('saved-pr-view')
  })

  it('shows the authentication message when the preview session expires', async () => {
    mockCommands.previewSavedPrViewMatches.mockResolvedValue({
      status: 'error', error: { code: 'credential', message: 'credential expired' },
    })
    const { wrapper } = mountEditor(null)
    await vi.advanceTimersByTimeAsync(SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS)
    await flushPromises()

    expect(wrapper.find('[data-ui="editor.preview-error"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="editor.preview"]').text()).toBe(SAVED_PR_VIEW_COPY.previewEmpty)
    expect(useMessagesStore().items.filter(item => item.text === SAVED_PR_VIEW_COPY.authenticationFailed)).toHaveLength(1)
    expect(useMessagesStore().items.find(item => item.text === SAVED_PR_VIEW_COPY.authenticationFailed)?.identity.kind).toBe('saved-pr-view')
  })

  it('previews the match count for the opened draft and again after the draft changes', async () => {
    const { wrapper } = mountEditor(null)

    await vi.advanceTimersByTimeAsync(SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS)
    await flushPromises()

    expect(mockCommands.previewSavedPrViewMatches).toHaveBeenCalledTimes(1)
    expect(mockCommands.previewSavedPrViewMatches.mock.calls[0]).toEqual([
      SAVED_PR_VIEW_ACCOUNT_ID, { state: 'open' },
    ])
    expect(wrapper.get('[data-ui="editor.preview"]').text()).toBe(SAVED_PR_VIEW_COPY.matches(7))

    mockCommands.previewSavedPrViewMatches.mockResolvedValue({
      status: 'ok',
      data: matchPreview({ matched: 1 }),
    })
    await wrapper.get('[data-ui="editor.clause.state"]').setValue('merged')
    await vi.advanceTimersByTimeAsync(SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS)
    await flushPromises()

    expect(mockCommands.previewSavedPrViewMatches).toHaveBeenCalledTimes(2)
    expect(mockCommands.previewSavedPrViewMatches.mock.calls[1]).toEqual([
      SAVED_PR_VIEW_ACCOUNT_ID, { state: 'merged' },
    ])
    expect(wrapper.get('[data-ui="editor.preview"]').text()).toBe(SAVED_PR_VIEW_COPY.matches(1))
  })

  it('ignores an old account preview and counts for the newly selected account', async () => {
    const oldPreview = deferred<unknown>()
    const newPreview = deferred<unknown>()
    mockCommands.previewSavedPrViewMatches.mockReturnValueOnce(oldPreview.promise)
    mockCommands.previewSavedPrViewMatches.mockReturnValueOnce(newPreview.promise)
    const { wrapper, store } = mountEditor(null)

    await vi.advanceTimersByTimeAsync(SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS)
    expect(mockCommands.previewSavedPrViewMatches.mock.calls[0][0]).toBe(SAVED_PR_VIEW_ACCOUNT_ID)

    store.setAccount('account-2')
    await vi.advanceTimersByTimeAsync(SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS)
    expect(mockCommands.previewSavedPrViewMatches.mock.calls[1][0]).toBe('account-2')

    oldPreview.resolve({ status: 'ok', data: matchPreview({ matched: 99 }) })
    await flushPromises()
    expect(wrapper.get('[data-ui="editor.preview"]').text()).toBe(SAVED_PR_VIEW_COPY.previewPending)

    newPreview.resolve({ status: 'ok', data: matchPreview({ matched: 1 }) })
    await flushPromises()
    expect(wrapper.get('[data-ui="editor.preview"]').text()).toBe(SAVED_PR_VIEW_COPY.matches(1))
  })

  it('does not publish an obsolete preview failure after an account change', async () => {
    const oldPreview = deferred<unknown>()
    mockCommands.previewSavedPrViewMatches.mockReturnValueOnce(oldPreview.promise)
    mockCommands.previewSavedPrViewMatches.mockResolvedValueOnce({ status: 'ok', data: matchPreview({ matched: 1 }) })
    const { store } = mountEditor(null)

    await vi.advanceTimersByTimeAsync(SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS)
    store.setAccount('account-2')
    await vi.advanceTimersByTimeAsync(SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS)
    oldPreview.resolve({ status: 'error', error: { code: 'provider', message: 'old preview failed' } })
    await flushPromises()

    expect(useMessagesStore().items.filter(item => item.text === SAVED_PR_VIEW_COPY.previewFailed)).toHaveLength(0)
  })

  it('debounces the preview so one keystroke burst issues a single count', async () => {
    const { wrapper } = mountEditor(null)
    await vi.advanceTimersByTimeAsync(SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS)
    await flushPromises()
    const baseline = mockCommands.previewSavedPrViewMatches.mock.calls.length
    expect(baseline).toBe(1)

    await wrapper.get('[data-ui="editor.clause.field"]').setValue('author')
    await wrapper.get('[data-ui="editor.clause.value"]').setValue('a')
    await wrapper.get('[data-ui="editor.clause.value"]').setValue('ad')
    await wrapper.get('[data-ui="editor.clause.value"]').setValue('ada')
    await vi.advanceTimersByTimeAsync(SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS)
    await flushPromises()

    expect(mockCommands.previewSavedPrViewMatches.mock.calls.length).toBe(baseline + 1)
    expect(mockCommands.previewSavedPrViewMatches.mock.calls[baseline]).toEqual([
      SAVED_PR_VIEW_ACCOUNT_ID, { author: 'ada' },
    ])
  })

  it('reports a truncated preview as a bound, never as an exact count', async () => {
    mockCommands.previewSavedPrViewMatches.mockResolvedValue({
      status: 'ok',
      data: matchPreview({ matched: 2000, truncated: true }),
    })
    const { wrapper } = mountEditor(null)

    await vi.advanceTimersByTimeAsync(SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS)
    await flushPromises()

    expect(wrapper.get('[data-ui="editor.preview"]').text()).toBe(SAVED_PR_VIEW_COPY.matchesTruncated(2000))
  })

  it('emits the built filter and the edited id on submit', async () => {
    const { wrapper } = mountEditor(entryOf({ state: 'open' }))
    await vi.advanceTimersByTimeAsync(SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS)

    await wrapper.get('[data-ui="editor.add-clause"]').trigger('click')
    await wrapper.findAll('[data-ui="editor.clause.field"]').at(1)?.setValue('author')
    await wrapper.get('[data-ui="editor.clause.value"]').setValue('ada')
    await wrapper.get('[data-ui="editor.submit"]').trigger('click')

    const emitted = wrapper.emitted('submit')
    expect(emitted).toHaveLength(1)
    expect(emitted?.[0][0]).toEqual({
      id: 'custom-1',
      name: 'My queue',
      filter: { and: [{ state: 'open' }, { author: 'ada' }] },
      sortOrder: 4,
    })
  })

  it('edits OR, NOT, and repository ID clauses in the structured editor', async () => {
    const filter: PrQuery = { or: [{ not: { repoIdEquals: 'repo-1' } }, { state: 'open' }] }
    const { wrapper } = mountEditor(entryOf(filter))
    await vi.advanceTimersByTimeAsync(SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS)
    await flushPromises()

    expect(wrapper.get('[data-ui="editor.operator"]').element).toHaveProperty('value', 'or')
    expect(wrapper.findAll('[data-ui="editor.clause"]')).toHaveLength(2)
    expect(wrapper.findAll('[data-ui="editor.clause.negated"]').at(0)?.element).toHaveProperty('checked', true)
    await wrapper.get('[data-ui="editor.submit"]').trigger('click')
    expect(wrapper.emitted('submit')?.[0][0]).toMatchObject({ filter })
  })

  it('opens a nested expression in the raw query editor and permits a validated edit', async () => {
    const filter: PrQuery = { not: { and: [{ state: 'open' }, { author: 'ada' }] } }
    const { wrapper } = mountEditor(entryOf(filter))
    await flushPromises()

    expect(wrapper.get('[data-ui="editor.raw-query"]').element).toHaveProperty('value', JSON.stringify(filter, null, 2))
    expect(wrapper.findAll('[data-ui="editor.clause"]')).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS)
    await flushPromises()
    expect(wrapper.get('[data-ui="editor.submit"]').attributes('disabled')).toBeUndefined()
    await wrapper.get('[data-ui="editor.submit"]').trigger('click')
    expect(wrapper.emitted('submit')?.[0][0]).toMatchObject({ filter })
  })

  it('caps raw query input before parsing or previewing it', async () => {
    const filter: PrQuery = { not: { and: [{ state: 'open' }, { author: 'ada' }] } }
    const { wrapper } = mountEditor(entryOf(filter))
    await vi.advanceTimersByTimeAsync(SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS)
    await flushPromises()
    const previewCalls = mockCommands.previewSavedPrViewMatches.mock.calls.length
    const oversizedQuery = `{"state":"open","author":"${'a'.repeat(SAVED_PR_VIEW_RAW_QUERY_MAX_CHARS)}"}`

    await wrapper.get<HTMLTextAreaElement>('[data-ui="editor.raw-query"]').setValue(oversizedQuery)
    expect(wrapper.get<HTMLTextAreaElement>('[data-ui="editor.raw-query"]').element.value.length).toBe(SAVED_PR_VIEW_RAW_QUERY_MAX_CHARS)
    await vi.advanceTimersByTimeAsync(SAVED_PR_VIEW_PREVIEW_DEBOUNCE_MS)
    await flushPromises()

    expect(mockCommands.previewSavedPrViewMatches.mock.calls.length).toBe(previewCalls)
    expect(wrapper.get('[data-ui="editor.submit"]').attributes('disabled')).toBeDefined()
  })
})
