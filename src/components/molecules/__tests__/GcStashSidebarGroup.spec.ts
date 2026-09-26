import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import { nextTick } from 'vue'

import GcStashSidebarGroup from '@/components/molecules/GcStashSidebarGroup.vue'
import { STASH_COPY } from '@/constants/stash'
import type { StashLoadState } from '@/stores/stash'
import type { StashEntry } from '@/types/generated/bindings'

const NAMESPACE = 'explorer-stashes'
const NOW = 1_700_000_000_000

function stashEntry(overrides: Partial<StashEntry> = {}): StashEntry {
  return { index: 0, message: 'wip: checkpoint', oid: 'a'.repeat(40), parentOid: 'f'.repeat(40), untrackedParentOid: null, branchName: 'main', createdAt: 1_699_999_000, ...overrides }
}

function mountGroup(overrides: Partial<InstanceType<typeof GcStashSidebarGroup>['$props']> = {}) {
  return mount(GcStashSidebarGroup, {
    attachTo: document.body,
    props: {
      stashes: [] as StashEntry[],
      stashState: 'ready' as StashLoadState,
      stashError: null,
      isActionPending: () => false,
      actionError: null,
      isSavePending: false,
      now: NOW,
      ...overrides,
    },
  })
}

function hook(wrapper: ReturnType<typeof mountGroup>, name: string) {
  return wrapper.find(`[data-ui="${NAMESPACE}.${name}"]`)
}

function teleportedNode(name: string): HTMLElement {
  const node = document.querySelector<HTMLElement>(`[data-ui="${NAMESPACE}.${name}"]`)
  if (node === null) throw new Error(`Expected a visible ${name}`)
  return node
}

enableAutoUnmount(afterEach)

describe('GcStashSidebarGroup', () => {
  it('collapses the list by default while keeping the header action available', () => {
    const wrapper = mountGroup()
    expect(wrapper.get(`[data-ui="${NAMESPACE}.toggle"]`).attributes('aria-expanded')).toBe('false')
    expect(hook(wrapper, 'save').exists()).toBe(true)
  })

  it('shows a single-line empty state with the header action still present', async () => {
    const wrapper = mountGroup({ stashes: [] })
    await wrapper.get(`[data-ui="${NAMESPACE}.toggle"]`).trigger('click')
    expect(hook(wrapper, 'empty').text()).toBe(STASH_COPY.empty)
    expect(hook(wrapper, 'save').exists()).toBe(true)
  })

  it('shows a loading note instead of rows while the listing is in flight', async () => {
    const wrapper = mountGroup({ stashState: 'loading' })
    await wrapper.get(`[data-ui="${NAMESPACE}.toggle"]`).trigger('click')
    expect(wrapper.get(`[data-ui="${NAMESPACE}.list"]`).text()).toContain(STASH_COPY.loading)
    expect(wrapper.findAll(`[data-ui="${NAMESPACE}.row"]`)).toHaveLength(0)
  })

  it('surfaces a load error instead of rows', async () => {
    const wrapper = mountGroup({ stashState: 'error', stashError: { code: 'git', message: 'stash list failed' } })
    await wrapper.get(`[data-ui="${NAMESPACE}.toggle"]`).trigger('click')
    expect(hook(wrapper, 'error').text()).toBe('stash list failed')
  })

  it.each(['loading', 'error'] as const)('hides retained stash actions when a refresh is %s', async state => {
    const wrapper = mountGroup({ stashes: [stashEntry()] })
    await hook(wrapper, 'toggle').trigger('click')
    await hook(wrapper, 'row.drop').trigger('click')
    const staleConfirmation = hook(wrapper, 'row.drop-confirm-yes')
    await wrapper.setProps({ stashState: state, stashError: state === 'error' ? { code: 'git', message: 'stash list failed' } : null })
    expect(hook(wrapper, 'row').exists()).toBe(false)
    expect(hook(wrapper, 'row.apply').exists()).toBe(false)
    expect(hook(wrapper, 'row.drop-confirm').exists()).toBe(false)
    await staleConfirmation.trigger('click')
    expect(wrapper.emitted('drop')).toBeUndefined()
    await wrapper.setProps({ stashState: 'ready', stashError: null })
    expect(hook(wrapper, 'row').exists()).toBe(true)
    expect(hook(wrapper, 'row.drop-confirm').exists()).toBe(false)
  })

  it('renders one row per entry with message, branch and relative time', async () => {
    const entries = [stashEntry({ index: 0, message: 'wip: a', branchName: 'feature/x' }), stashEntry({ index: 1, oid: 'b'.repeat(40), message: '', branchName: null, createdAt: null })]
    const wrapper = mountGroup({ stashes: entries })
    await wrapper.get(`[data-ui="${NAMESPACE}.toggle"]`).trigger('click')
    const rows = wrapper.findAll(`[data-ui="${NAMESPACE}.row"]`)
    expect(rows).toHaveLength(2)
    expect(rows[0]!.get(`[data-ui="${NAMESPACE}.row.message"]`).text()).toBe('wip: a')
    expect(rows[0]!.text()).toContain('feature/x')
    expect(rows[1]!.get(`[data-ui="${NAMESPACE}.row.message"]`).text()).toBe(STASH_COPY.noMessage)
    expect(rows[1]!.text()).toContain(STASH_COPY.noBranch)
  })

  it('opens the save-stash modal from the header action', async () => {
    const wrapper = mountGroup()
    await hook(wrapper, 'save').trigger('click')
    await nextTick()
    expect(teleportedNode('save-form').getAttribute('data-ui')).toBe(`${NAMESPACE}.save-form`)
  })

  it('emits save with the form values and closes the modal', async () => {
    const wrapper = mountGroup()
    await hook(wrapper, 'save').trigger('click')
    await nextTick()
    const message = document.querySelector<HTMLInputElement>(`[data-ui="${NAMESPACE}.save-form.message"]`)
    const includeUntracked = document.querySelector<HTMLInputElement>(`[data-ui="${NAMESPACE}.save-form.include-untracked"]`)
    const submit = document.querySelector<HTMLElement>(`[data-ui="${NAMESPACE}.save-form.submit"]`)
    if (message === null || includeUntracked === null || submit === null) throw new Error('Expected the save-stash form fields')
    message.value = 'checkpoint'
    message.dispatchEvent(new Event('input'))
    includeUntracked.checked = true
    includeUntracked.dispatchEvent(new Event('change'))
    submit.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }))
    await nextTick()
    expect(wrapper.emitted('save')).toEqual([['checkpoint', true]])
    expect(document.querySelector(`[data-ui="${NAMESPACE}.save-form"]`)).toBeNull()
  })

  it('emits select with the stash oid and both parent identities when a row is clicked', async () => {
    const entries = [stashEntry({ oid: 'b'.repeat(40), parentOid: 'c'.repeat(40), untrackedParentOid: 'd'.repeat(40) })]
    const wrapper = mountGroup({ stashes: entries })
    await wrapper.get(`[data-ui="${NAMESPACE}.toggle"]`).trigger('click')
    await wrapper.get(`[data-ui="${NAMESPACE}.row.select"]`).trigger('click')
    expect(wrapper.emitted('select')).toEqual([['b'.repeat(40), 'c'.repeat(40), 'd'.repeat(40)]])
  })

  it('emits apply and pop with the entry index and oid', async () => {
    const entries = [stashEntry({ index: 2, oid: 'c'.repeat(40) })]
    const wrapper = mountGroup({ stashes: entries })
    await wrapper.get(`[data-ui="${NAMESPACE}.toggle"]`).trigger('click')
    await wrapper.get(`[data-ui="${NAMESPACE}.row.apply"]`).trigger('click')
    await wrapper.get(`[data-ui="${NAMESPACE}.row.pop"]`).trigger('click')
    expect(wrapper.emitted('apply')).toEqual([[2, 'c'.repeat(40)]])
    expect(wrapper.emitted('pop')).toEqual([[2, 'c'.repeat(40)]])
  })

  it('requires inline confirmation before emitting drop, never a browser dialog', async () => {
    const entries = [stashEntry({ index: 3, oid: 'd'.repeat(40) })]
    const wrapper = mountGroup({ stashes: entries })
    await wrapper.get(`[data-ui="${NAMESPACE}.toggle"]`).trigger('click')
    expect(wrapper.find(`[data-ui="${NAMESPACE}.row.drop-confirm"]`).exists()).toBe(false)

    await wrapper.get(`[data-ui="${NAMESPACE}.row.drop"]`).trigger('click')
    expect(wrapper.get(`[data-ui="${NAMESPACE}.row.drop-confirm"]`).text()).toContain(STASH_COPY.dropConfirm)
    expect(wrapper.emitted('drop')).toBeUndefined()

    await wrapper.get(`[data-ui="${NAMESPACE}.row.drop-confirm-yes"]`).trigger('click')
    expect(wrapper.emitted('drop')).toEqual([[3, 'd'.repeat(40)]])
    expect(wrapper.find(`[data-ui="${NAMESPACE}.row.drop-confirm"]`).exists()).toBe(false)
  })

  it('confirms only the intended reflog index when two entries share an oid', async () => {
    const oid = 'd'.repeat(40)
    const wrapper = mountGroup({ stashes: [stashEntry({ index: 0, oid }), stashEntry({ index: 1, oid })] })
    await hook(wrapper, 'toggle').trigger('click')
    const rows = wrapper.findAll(`[data-ui="${NAMESPACE}.row"]`)
    expect(rows).toHaveLength(2)
    await rows[1]!.get(`[data-ui="${NAMESPACE}.row.drop"]`).trigger('click')
    expect(rows[0]!.find(`[data-ui="${NAMESPACE}.row.drop-confirm"]`).exists()).toBe(false)
    expect(rows[1]!.find(`[data-ui="${NAMESPACE}.row.drop-confirm"]`).exists()).toBe(true)
    await rows[1]!.get(`[data-ui="${NAMESPACE}.row.drop-confirm-yes"]`).trigger('click')
    expect(wrapper.emitted('drop')).toEqual([[1, oid]])
  })

  it('invalidates drop confirmation when another stash takes the confirmed index', async () => {
    const original = stashEntry()
    const wrapper = mountGroup({ stashes: [original] })
    await hook(wrapper, 'toggle').trigger('click')
    await hook(wrapper, 'row.drop').trigger('click')
    const staleConfirmation = hook(wrapper, 'row.drop-confirm-yes')
    expect(staleConfirmation.exists()).toBe(true)
    await wrapper.setProps({ stashes: [stashEntry({ oid: 'b'.repeat(40) }), { ...original, index: 1 }] })
    expect(wrapper.findAll(`[data-ui="${NAMESPACE}.row"]`)).toHaveLength(2)
    expect(hook(wrapper, 'row.drop-confirm').exists()).toBe(false)
    await staleConfirmation.trigger('click')
    expect(wrapper.emitted('drop')).toBeUndefined()
    const rows = wrapper.findAll(`[data-ui="${NAMESPACE}.row"]`)
    await rows[1]!.get(`[data-ui="${NAMESPACE}.row.drop"]`).trigger('click')
    await rows[1]!.get(`[data-ui="${NAMESPACE}.row.drop-confirm-yes"]`).trigger('click')
    expect(wrapper.emitted('drop')).toEqual([[1, original.oid]])
  })

  it('cancels the drop confirmation without emitting drop', async () => {
    const entries = [stashEntry({ index: 4 })]
    const wrapper = mountGroup({ stashes: entries })
    await wrapper.get(`[data-ui="${NAMESPACE}.toggle"]`).trigger('click')
    await wrapper.get(`[data-ui="${NAMESPACE}.row.drop"]`).trigger('click')
    await wrapper.get(`[data-ui="${NAMESPACE}.row.drop-confirm-cancel"]`).trigger('click')
    expect(wrapper.emitted('drop')).toBeUndefined()
    expect(wrapper.find(`[data-ui="${NAMESPACE}.row.drop-confirm"]`).exists()).toBe(false)
  })

  it('disables apply, pop and drop while that index has a mutation pending', async () => {
    const entries = [stashEntry({ index: 5 })]
    const wrapper = mountGroup({ stashes: entries, isActionPending: (index: number) => index === 5 })
    await wrapper.get(`[data-ui="${NAMESPACE}.toggle"]`).trigger('click')
    expect(wrapper.get(`[data-ui="${NAMESPACE}.row.apply"]`).attributes('disabled')).toBeDefined()
    expect(wrapper.get(`[data-ui="${NAMESPACE}.row.pop"]`).attributes('disabled')).toBeDefined()
    expect(wrapper.get(`[data-ui="${NAMESPACE}.row.drop"]`).attributes('disabled')).toBeDefined()
  })

  it('surfaces a mutation error alongside the rows', async () => {
    const wrapper = mountGroup({ stashes: [stashEntry()], actionError: { code: 'git', message: 'stash apply refused' } })
    await wrapper.get(`[data-ui="${NAMESPACE}.toggle"]`).trigger('click')
    expect(hook(wrapper, 'action-error').text()).toBe('stash apply refused')
  })
})
