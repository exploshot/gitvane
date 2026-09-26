import { DOMWrapper, enableAutoUnmount, mount } from '@vue/test-utils'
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
      repoPath: '/repo',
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

  it.each(['loading', 'error'] as const)('hides retained subtree actions when a refresh is %s', async state => {
    const wrapper = mountGroup({ subtrees: [subtreeEntry()] })
    await hook(wrapper, 'row.pull').trigger('click')
    const staleAction = new DOMWrapper(teleportedNode('pull-form.subtree-pull-action'))
    await wrapper.setProps({ subtreeState: state, subtreeError: state === 'error' ? { code: 'git', message: 'subtree list failed' } : null })
    expect(hook(wrapper, 'row').exists()).toBe(false)
    expect(document.querySelector(`[data-ui="${NAMESPACE}.pull-form.subtree"]`)).toBeNull()
    await staleAction.trigger('click')
    expect(wrapper.emitted('pull')).toBeUndefined()
    await wrapper.setProps({ subtreeState: 'ready', subtreeError: null })
    expect(hook(wrapper, 'row').exists()).toBe(true)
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

  it('opens pull options without mutating and preserves an explicit release ref and squash choice', async () => {
    const subtrees = [subtreeEntry({ prefix: 'vendor/lib', remoteHint: 'https://example.test/lib.git' })]
    const wrapper = mountGroup({ subtrees })
    await hook(wrapper, 'row.pull').trigger('click')
    expect(wrapper.emitted('pull')).toBeUndefined()
    const remote = new DOMWrapper(teleportedNode('pull-form.subtree-pull-remote'))
    const gitRef = new DOMWrapper(teleportedNode('pull-form.subtree-pull-ref'))
    const squash = new DOMWrapper(teleportedNode('pull-form.subtree-pull-squash'))
    expect((remote.element as HTMLInputElement).value).toBe('https://example.test/lib.git')
    await gitRef.setValue('release/1.x')
    await squash.setValue(true)
    expect(wrapper.emitted('pull')).toBeUndefined()
    await new DOMWrapper(teleportedNode('pull-form.subtree-pull-action')).trigger('click')
    expect(wrapper.emitted('pull')).toEqual([['vendor/lib', 'https://example.test/lib.git', 'release/1.x', true]])
    expect(document.querySelector(`[data-ui="${NAMESPACE}.pull-form.subtree"]`)).toBeNull()
  })

  it('cancels pull options without emitting a mutation', async () => {
    const wrapper = mountGroup({ subtrees: [subtreeEntry()] })
    await hook(wrapper, 'row.pull').trigger('click')
    const dialog = teleportedNode('pull-form.subtree').closest('[role="dialog"]')
    if (dialog === null) throw new Error('Expected the pull dialog')
    await new DOMWrapper(dialog).get('[data-modal-close]').trigger('click')
    expect(wrapper.emitted('pull')).toBeUndefined()
    expect(document.querySelector(`[data-ui="${NAMESPACE}.pull-form.subtree"]`)).toBeNull()
  })

  it('allows entering a missing remote hint before confirming a pull', async () => {
    const wrapper = mountGroup({ subtrees: [subtreeEntry({ prefix: 'vendor/lib', remoteHint: null })] })
    await hook(wrapper, 'row.pull').trigger('click')
    const action = new DOMWrapper(teleportedNode('pull-form.subtree-pull-action'))
    await action.trigger('click')
    expect(wrapper.emitted('pull')).toBeUndefined()
    expect(teleportedNode('pull-form.subtree-pull-validation-error').textContent).toBe(SUBMODULE_COPY.addSubtreeUrlRequired)
    await new DOMWrapper(teleportedNode('pull-form.subtree-pull-remote')).setValue('https://example.test/lib.git')
    await action.trigger('click')
    expect(wrapper.emitted('pull')).toEqual([['vendor/lib', 'https://example.test/lib.git', SUBTREE_DEFAULT_REF, false]])
  })

  it.each(['repository', 'entry'] as const)('invalidates open options when the %s changes', async change => {
    const original = subtreeEntry({ prefix: 'vendor/lib', remoteHint: 'https://example.test/lib.git' })
    const wrapper = mountGroup({ subtrees: [original] })
    await hook(wrapper, 'row.pull').trigger('click')
    const staleAction = new DOMWrapper(teleportedNode('pull-form.subtree-pull-action'))
    if (change === 'repository') await wrapper.setProps({ repoPath: '/other-repo' })
    else await wrapper.setProps({ subtrees: [{ ...original, lastSyncCommit: 'f'.repeat(40) }] })
    expect(document.querySelector(`[data-ui="${NAMESPACE}.pull-form.subtree"]`)).toBeNull()
    await staleAction.trigger('click')
    expect(wrapper.emitted('pull')).toBeUndefined()
  })

  it('disables the pull action while a pull is already pending for that prefix', () => {
    const subtrees = [subtreeEntry({ prefix: 'vendor/lib', remoteHint: 'https://example.test/lib.git' })]
    const wrapper = mountGroup({ subtrees, isPullPending: (prefix: string) => prefix === 'vendor/lib' })
    expect(wrapper.get(`[data-ui="${NAMESPACE}.row.pull"]`).attributes('disabled')).toBeDefined()
  })
})
