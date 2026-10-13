import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'

import GcExplorerStashRow from '@/components/molecules/GcExplorerStashRow.vue'
import { relativeShort } from '@/composables/useRelativeTime'
import { STASH_COPY } from '@/constants/stash'
import type { StashEntry } from '@/types/generated/bindings'

const NAMESPACE = 'explorer-stashes.row'
const NOW = 1_700_000_000_000

function stashEntry(overrides: Partial<StashEntry> = {}): StashEntry {
  return { index: 0, message: 'wip: checkpoint', oid: 'a'.repeat(40), parentOid: 'f'.repeat(40), untrackedParentOid: null, branchName: 'main', createdAt: 1_699_999_000, ...overrides }
}

function mountRow(overrides: Partial<InstanceType<typeof GcExplorerStashRow>['$props']> = {}) {
  return mount(GcExplorerStashRow, { props: { entry: stashEntry(), now: NOW, pending: false, confirming: false, ...overrides } })
}

const hook = (name: string): string => `[data-ui="${NAMESPACE}.${name}"]`

enableAutoUnmount(afterEach)

describe('GcExplorerStashRow', () => {
  it('renders one line with the message and its age, and names the branch in the title', () => {
    const entry = stashEntry({ message: 'wip: a', branchName: 'feature/x' })
    const wrapper = mountRow({ entry })
    expect(wrapper.get(hook('message')).text()).toBe('wip: a')
    expect(wrapper.get(hook('detail')).text()).toBe(relativeShort(entry.createdAt!, NOW))
    expect(wrapper.get(hook('select')).attributes('title')).toContain('feature/x')
  })

  it('contains a long multiline stash message within its single-line row', () => {
    const message = 'Automatic stash before checkout with a long description\nand another line of detail'
    const wrapper = mountRow({ entry: stashEntry({ message }) })
    const messageElement = wrapper.get(hook('message')).element
    expect(messageElement.classList).toContain('block')
    expect(messageElement.classList).toContain('truncate')
    expect(messageElement.textContent).toBe(message)
    expect(wrapper.get(hook('select')).attributes('title')).toContain(message)
  })

  it('falls back to explicit copy for a stash without message, branch or timestamp', () => {
    const wrapper = mountRow({ entry: stashEntry({ message: '', branchName: null, createdAt: null }) })
    expect(wrapper.get(hook('message')).text()).toBe(STASH_COPY.noMessage)
    expect(wrapper.get(hook('detail')).text()).toBe(STASH_COPY.noBranch)
  })

  it('emits select, apply, pop and a drop request without dropping', async () => {
    const wrapper = mountRow()
    for (const name of ['select', 'apply', 'pop', 'drop']) await wrapper.get(hook(name)).trigger('click')
    expect(wrapper.emitted('select')).toHaveLength(1)
    expect(wrapper.emitted('apply')).toHaveLength(1)
    expect(wrapper.emitted('pop')).toHaveLength(1)
    expect(wrapper.emitted('requestDrop')).toHaveLength(1)
    expect(wrapper.emitted('confirmDrop')).toBeUndefined()
  })

  it('keeps the row actions out of the pointer path until the row is hovered or focused', () => {
    const wrapper = mountRow()
    const actions = wrapper.get(hook('apply')).element.parentElement
    expect(actions).not.toBeNull()
    expect(actions!.classList).toContain('pointer-events-none')
    expect(actions!.classList).toContain('group-hover:pointer-events-auto')
    expect(actions!.classList).toContain('group-focus-within:pointer-events-auto')
  })

  it('replaces the row with an inline confirmation, never a browser dialog', async () => {
    const wrapper = mountRow({ confirming: true })
    expect(wrapper.find(hook('select')).exists()).toBe(false)
    expect(wrapper.get(hook('drop-confirm')).text()).toContain(STASH_COPY.dropConfirm)
    await wrapper.get(hook('drop-confirm-yes')).trigger('click')
    await wrapper.get(hook('drop-confirm-cancel')).trigger('click')
    expect(wrapper.emitted('confirmDrop')).toHaveLength(1)
    expect(wrapper.emitted('cancelDrop')).toHaveLength(1)
  })

  it('disables every mutation while that stash has one pending', async () => {
    const wrapper = mountRow({ pending: true })
    for (const name of ['apply', 'pop', 'drop']) expect(wrapper.get(hook(name)).attributes('disabled')).toBeDefined()
    await wrapper.setProps({ confirming: true })
    expect(wrapper.get(hook('drop-confirm-yes')).attributes('disabled')).toBeDefined()
  })
})
