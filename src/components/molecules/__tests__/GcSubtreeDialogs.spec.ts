import { DOMWrapper, enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { nextTick } from 'vue'

import GcSubtreeDialogs from '@/components/organisms/GcSubtreeDialogs.vue'
import { subtreeEntry } from '@/composables/__tests__/submoduleFixtures'
import { SUBMODULE_COPY, SUBTREE_DEFAULT_REF } from '@/constants/submodules'
import { useMessagesStore } from '@/stores/messages'
import type { SubtreeEntry } from '@/types/generated/bindings'
import type { SubmoduleLoadState } from '@/composables/useSubmodules'

const NAMESPACE = 'explorer-subtrees'
beforeEach(() => setActivePinia(createPinia()))

function mountGroup(overrides: Partial<InstanceType<typeof GcSubtreeDialogs>['$props']> = {}) {
  return mount(GcSubtreeDialogs, {
    attachTo: document.body,
    props: {
      repoPath: '/repo',
      subtrees: [] as SubtreeEntry[],
      subtreeState: 'ready' as SubmoduleLoadState,
      isPullPending: () => false,
      actionError: null,
      isAddPending: false,
      ...overrides,
    },
  })
}

function teleportedNode(name: string): HTMLElement {
  const node = document.querySelector<HTMLElement>(`[data-ui="${NAMESPACE}.${name}"]`)
  if (node === null) throw new Error(`Expected a visible ${name}`)
  return node
}

enableAutoUnmount(afterEach)

async function requestPull(wrapper: ReturnType<typeof mountGroup>, entry: SubtreeEntry): Promise<void> {
  wrapper.vm.requestPull(entry)
  await nextTick()
}

describe('GcSubtreeDialogs', () => {
  it.each(['loading', 'error'] as const)('closes retained pull options when a refresh is %s', async state => {
    const entry = subtreeEntry()
    const wrapper = mountGroup({ subtrees: [entry] })
    await requestPull(wrapper, entry)
    const staleAction = new DOMWrapper(teleportedNode('pull-form.subtree-pull-action'))
    await wrapper.setProps({ subtreeState: state })
    expect(document.querySelector(`[data-ui="${NAMESPACE}.pull-form.subtree"]`)).toBeNull()
    await staleAction.trigger('click')
    expect(wrapper.emitted('pull')).toBeUndefined()
  })

  it('refuses pull options while the listing is not ready or the prefix is pending', async () => {
    const entry = subtreeEntry({ prefix: 'vendor/lib' })
    const loading = mountGroup({ subtrees: [entry], subtreeState: 'loading' })
    await requestPull(loading, entry)
    expect(document.querySelector(`[data-ui="${NAMESPACE}.pull-form.subtree"]`)).toBeNull()
    loading.unmount()
    const pending = mountGroup({ subtrees: [entry], isPullPending: (prefix: string) => prefix === 'vendor/lib' })
    await requestPull(pending, entry)
    expect(document.querySelector(`[data-ui="${NAMESPACE}.pull-form.subtree"]`)).toBeNull()
  })

  it('opens the add-subtree modal on request', async () => {
    const wrapper = mountGroup()
    wrapper.vm.openAdd()
    await nextTick()
    expect(teleportedNode('add-form').getAttribute('data-ui')).toBe(`${NAMESPACE}.add-form`)
  })

  it('emits add with the form values and closes the modal', async () => {
    const wrapper = mountGroup()
    wrapper.vm.openAdd()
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
    await requestPull(wrapper, subtrees[0]!)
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
    const entry = subtreeEntry()
    const wrapper = mountGroup({ subtrees: [entry] })
    await requestPull(wrapper, entry)
    const dialog = teleportedNode('pull-form.subtree').closest('[role="dialog"]')
    if (dialog === null) throw new Error('Expected the pull dialog')
    await new DOMWrapper(dialog).get('[data-modal-close]').trigger('click')
    expect(wrapper.emitted('pull')).toBeUndefined()
    expect(document.querySelector(`[data-ui="${NAMESPACE}.pull-form.subtree"]`)).toBeNull()
  })

  it('allows entering a missing remote hint before confirming a pull', async () => {
    const entry = subtreeEntry({ prefix: 'vendor/lib', remoteHint: null })
    const wrapper = mountGroup({ subtrees: [entry] })
    await requestPull(wrapper, entry)
    const action = new DOMWrapper(teleportedNode('pull-form.subtree-pull-action'))
    await action.trigger('click')
    expect(wrapper.emitted('pull')).toBeUndefined()
    expect(document.querySelector(`[data-ui="${NAMESPACE}.pull-form.subtree-pull-validation-error"]`)).toBeNull()
    expect(useMessagesStore().items.some(item => item.text === SUBMODULE_COPY.addSubtreeUrlRequired)).toBe(true)
    await new DOMWrapper(teleportedNode('pull-form.subtree-pull-remote')).setValue('https://example.test/lib.git')
    await action.trigger('click')
    expect(wrapper.emitted('pull')).toEqual([['vendor/lib', 'https://example.test/lib.git', SUBTREE_DEFAULT_REF, false]])
  })

  it.each(['repository', 'entry'] as const)('invalidates open options when the %s changes', async change => {
    const original = subtreeEntry({ prefix: 'vendor/lib', remoteHint: 'https://example.test/lib.git' })
    const wrapper = mountGroup({ subtrees: [original] })
    await requestPull(wrapper, original)
    const staleAction = new DOMWrapper(teleportedNode('pull-form.subtree-pull-action'))
    if (change === 'repository') await wrapper.setProps({ repoPath: '/other-repo' })
    else await wrapper.setProps({ subtrees: [{ ...original, lastSyncCommit: 'f'.repeat(40) }] })
    expect(document.querySelector(`[data-ui="${NAMESPACE}.pull-form.subtree"]`)).toBeNull()
    await staleAction.trigger('click')
    expect(wrapper.emitted('pull')).toBeUndefined()
  })
})
