import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import { nextTick } from 'vue'

import GcSubtreeSidebarGroup from '@/components/molecules/GcSubtreeSidebarGroup.vue'
import { subtreeEntry } from '@/composables/__tests__/submoduleFixtures'
import { SUBMODULE_COPY, SUBTREE_DEFAULT_REF } from '@/constants/submodules'
import type { SubtreeEntry } from '@/types/generated/bindings'
import type { SubmoduleLoadState } from '@/composables/useSubmodules'

const NAMESPACE = 'explorer-subtrees'

function mountGroup(overrides: Partial<InstanceType<typeof GcSubtreeSidebarGroup>['$props']> = {}) {
  return mount(GcSubtreeSidebarGroup, {
    attachTo: document.body,
    props: {
      subtrees: [] as SubtreeEntry[],
      subtreeState: 'ready' as SubmoduleLoadState,
      subtreeError: null,
      isPullPending: () => false,
      actionError: null,
      isAddPending: false,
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

describe('GcSubtreeSidebarGroup', () => {
  it('collapses the list by default while keeping the header action available', () => {
    const wrapper = mountGroup()
    expect(wrapper.get(`[data-ui="${NAMESPACE}.toggle"]`).attributes('aria-expanded')).toBe('false')
    expect(hook(wrapper, 'add').exists()).toBe(true)
  })

  it('shows a single-line empty state with the header action still present', () => {
    const wrapper = mountGroup({ subtrees: [] })
    expect(hook(wrapper, 'empty').text()).toBe(SUBMODULE_COPY.subtreesSidebarEmpty)
    expect(hook(wrapper, 'add').exists()).toBe(true)
  })

  it('opens the add-subtree modal from the header action', async () => {
    const wrapper = mountGroup()
    await hook(wrapper, 'add').trigger('click')
    await nextTick()
    expect(teleportedNode('add-form').getAttribute('data-ui')).toBe(`${NAMESPACE}.add-form`)
  })

  it('emits add with the form values and closes the modal', async () => {
    const wrapper = mountGroup()
    await hook(wrapper, 'add').trigger('click')
    await nextTick()
    const prefix = document.querySelector<HTMLInputElement>(`[data-ui="${NAMESPACE}.add-form.prefix"]`)
    const remoteUrl = document.querySelector<HTMLInputElement>(`[data-ui="${NAMESPACE}.add-form.remote-url"]`)
    const submit = document.querySelector<HTMLElement>(`[data-ui="${NAMESPACE}.add-form.submit"]`)
    if (prefix === null || remoteUrl === null || submit === null) throw new Error('Expected the add-subtree form fields')
    prefix.value = 'vendor/new'
    prefix.dispatchEvent(new Event('input'))
    remoteUrl.value = 'https://example.test/new.git'
    remoteUrl.dispatchEvent(new Event('input'))
    submit.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }))
    await nextTick()
    expect(wrapper.emitted('add')).toEqual([['vendor/new', 'https://example.test/new.git', SUBTREE_DEFAULT_REF, false]])
    expect(document.querySelector(`[data-ui="${NAMESPACE}.add-form"]`)).toBeNull()
  })

  it('emits pull with the validated remote hint, default ref and squash', async () => {
    const subtrees = [subtreeEntry({ prefix: 'vendor/lib', remoteHint: 'https://example.test/lib.git' })]
    const wrapper = mountGroup({ subtrees })
    await wrapper.get(`[data-ui="${NAMESPACE}.row.pull"]`).trigger('click')
    expect(wrapper.emitted('pull')).toEqual([['vendor/lib', 'https://example.test/lib.git', SUBTREE_DEFAULT_REF, false]])
  })

  it('disables the pull action when the remote hint is missing', () => {
    const subtrees = [subtreeEntry({ prefix: 'vendor/lib', remoteHint: null })]
    const wrapper = mountGroup({ subtrees })
    expect(wrapper.get(`[data-ui="${NAMESPACE}.row.pull"]`).attributes('disabled')).toBeDefined()
  })

  it('disables the pull action while a pull is already pending for that prefix', () => {
    const subtrees = [subtreeEntry({ prefix: 'vendor/lib', remoteHint: 'https://example.test/lib.git' })]
    const wrapper = mountGroup({ subtrees, isPullPending: (prefix: string) => prefix === 'vendor/lib' })
    expect(wrapper.get(`[data-ui="${NAMESPACE}.row.pull"]`).attributes('disabled')).toBeDefined()
  })
})
