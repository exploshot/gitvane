import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { nextTick } from 'vue'

import GcRepositorySubmoduleSettings from '@/components/organisms/GcRepositorySubmoduleSettings.vue'
import GcAddSubtreeForm from '@/components/organisms/GcAddSubtreeForm.vue'
import GcSubmoduleInspector from '@/components/organisms/GcSubmoduleInspector.vue'
import { entry, subtreeEntry } from '@/composables/__tests__/submoduleFixtures'
import { SUBMODULE_COPY } from '@/constants/submodules'
import { useMessagesStore } from '@/stores/messages'
import type { SubmoduleEntry, SubmoduleIssue, SubtreeEntry } from '@/types/generated/bindings'
import type { SubmoduleLoadState } from '@/composables/useSubmodules'

const NAMESPACE = 'repo.settings.submodules'

function mountSettings(overrides: Partial<InstanceType<typeof GcRepositorySubmoduleSettings>['$props']> = {}) {
  return mount(GcRepositorySubmoduleSettings, {
    attachTo: document.body,
    props: {
      submodules: [] as SubmoduleEntry[],
      submoduleState: 'ready' as SubmoduleLoadState,
      submoduleError: null,
      submoduleIssues: [] as SubmoduleIssue[],
      submoduleTruncation: null,
      selectedSubmodule: null,
      submoduleEntry: null,
      submoduleInspection: null,
      submoduleInspectState: 'idle' as SubmoduleLoadState,
      submoduleInspectError: null,
      submoduleIssuesFor: () => [] as SubmoduleIssue[],
      submoduleOpenable: false,
      submoduleActionPending: false,
      submoduleActionError: null,
      repoPath: '/repo',
      subtrees: [] as SubtreeEntry[],
      subtreeState: 'ready' as SubmoduleLoadState,
      subtreeError: null,
      isSubtreePullPending: () => false,
      isAddSubtreePending: false,
      ...overrides,
    },
  })
}

function hook(wrapper: ReturnType<typeof mountSettings>, name: string) {
  return wrapper.find(`[data-ui="${NAMESPACE}.${name}"]`)
}

enableAutoUnmount(afterEach)
beforeEach(() => setActivePinia(createPinia()))

describe('GcRepositorySubmoduleSettings', () => {
  it('shows a no-selection placeholder before a submodule is chosen', () => {
    const wrapper = mountSettings()
    expect(hook(wrapper, 'no-selection').text()).toBe(SUBMODULE_COPY.noSelection)
    expect(wrapper.findComponent(GcSubmoduleInspector).exists()).toBe(false)
  })

  it('lists declared submodules and asks the parent to select one', async () => {
    const submodules = [entry({ path: 'vendor/present' }), entry({ path: 'vendor/other', metadata: { kind: 'undeclared' } })]
    const wrapper = mountSettings({ submodules })
    expect(submodules.length).toBeGreaterThan(0)
    const rows = wrapper.findAll(`[data-ui="${NAMESPACE}.submodule"]`)
    expect(rows).toHaveLength(submodules.length)
    await rows[0]!.trigger('click')
    expect(wrapper.emitted('selectSubmodule')).toEqual([['vendor/present']])
  })

  it('mounts the submodule inspector once a submodule is selected', () => {
    const wrapper = mountSettings({ selectedSubmodule: 'vendor/present', submoduleEntry: entry({ path: 'vendor/present' }) })
    expect(wrapper.findComponent(GcSubmoduleInspector).exists()).toBe(true)
    expect(hook(wrapper, 'no-selection').exists()).toBe(false)
  })

  it('forwards the inspector close emit outward', () => {
    const wrapper = mountSettings({ selectedSubmodule: 'vendor/present', submoduleEntry: entry({ path: 'vendor/present' }) })
    wrapper.findComponent(GcSubmoduleInspector).vm.$emit('close')
    expect(wrapper.emitted('closeSubmodule')).toEqual([[]])
  })

  it('lists repository-wide subtrees without an inline add form', () => {
    const subtrees = [subtreeEntry({ prefix: 'vendor/lib' })]
    const wrapper = mountSettings({ subtrees })
    expect(wrapper.find(`[data-ui="${NAMESPACE}.subtrees"]`).text()).toContain('vendor/lib')
    expect(document.querySelector(`[data-ui="${NAMESPACE}.subtrees.add-form"]`)).toBeNull()
  })

  it('opens the add-subtree modal only from its explicit button', async () => {
    const wrapper = mountSettings()
    expect(document.querySelector(`[data-ui="${NAMESPACE}.subtrees.add-form"]`)).toBeNull()
    await wrapper.get(`[data-ui="${NAMESPACE}.subtrees.add"]`).trigger('click')
    await nextTick()
    const form = document.querySelector(`[data-ui="${NAMESPACE}.subtrees.add-form"]`)
    if (form === null) throw new Error('Expected the add-subtree form to open')
    expect(form.getAttribute('data-ui')).toBe(`${NAMESPACE}.subtrees.add-form`)
  })

  it('publishes one message for an invalid add through the mounted settings consumer', async () => {
    const wrapper = mountSettings()
    await wrapper.get(`[data-ui="${NAMESPACE}.subtrees.add"]`).trigger('click')
    const form = document.querySelector<HTMLFormElement>(`[data-ui="${NAMESPACE}.subtrees.add-form"]`)
    if (form === null) throw new Error('Expected the add-subtree form to open')
    form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    await nextTick()
    expect(wrapper.emitted('addSubtree')).toBeUndefined()
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.text).toBe(SUBMODULE_COPY.addSubtreePrefixRequired)
  })

  it('keeps the add-subtree form values open after a failed add', async () => {
    const wrapper = mountSettings()
    await wrapper.get(`[data-ui="${NAMESPACE}.subtrees.add"]`).trigger('click')
    const prefix = document.querySelector<HTMLInputElement>(`[data-ui="${NAMESPACE}.subtrees.add-form.prefix"]`)
    const remote = document.querySelector<HTMLInputElement>(`[data-ui="${NAMESPACE}.subtrees.add-form.remote-url"]`)
    const form = document.querySelector<HTMLFormElement>(`[data-ui="${NAMESPACE}.subtrees.add-form"]`)
    if (prefix === null || remote === null || form === null) throw new Error('Expected the add-subtree form to open')
    prefix.value = 'vendor/library'
    prefix.dispatchEvent(new Event('input'))
    remote.value = 'https://example.com/library.git'
    remote.dispatchEvent(new Event('input'))
    form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    await nextTick()

    expect(wrapper.emitted('addSubtree')).toHaveLength(1)
    expect(wrapper.emitted('addSubtree')).toEqual([['vendor/library', 'https://example.com/library.git', 'HEAD', false]])
    await wrapper.setProps({ isAddSubtreePending: true })
    await wrapper.setProps({ submoduleActionError: { code: 'git', message: 'Add refused' } })
    await wrapper.setProps({ isAddSubtreePending: false })
    await nextTick()

    expect(document.querySelector(`[data-ui="${NAMESPACE}.subtrees.add-form"]`)).not.toBeNull()
    expect(prefix.value).toBe('vendor/library')
    expect(remote.value).toBe('https://example.com/library.git')
  })

  it('closes and resets the add-subtree form after a successful add', async () => {
    const wrapper = mountSettings()
    await wrapper.get(`[data-ui="${NAMESPACE}.subtrees.add"]`).trigger('click')
    expect(document.querySelector(`[data-ui="${NAMESPACE}.subtrees.add-form"]`)).not.toBeNull()
    await wrapper.setProps({ isAddSubtreePending: true })
    await wrapper.setProps({ isAddSubtreePending: false })
    await nextTick()

    expect(document.querySelector(`[data-ui="${NAMESPACE}.subtrees.add-form"]`)).toBeNull()
    await wrapper.get(`[data-ui="${NAMESPACE}.subtrees.add"]`).trigger('click')
    const prefix = document.querySelector<HTMLInputElement>(`[data-ui="${NAMESPACE}.subtrees.add-form.prefix"]`)
    if (prefix === null) throw new Error('Expected the add-subtree form to reopen')
    expect(prefix.value).toBe('')
  })

  it('discards a pending add-subtree form when the repository changes', async () => {
    const wrapper = mountSettings({ repoPath: '/repo-one' })
    await wrapper.get(`[data-ui="${NAMESPACE}.subtrees.add"]`).trigger('click')
    const prefix = document.querySelector<HTMLInputElement>(`[data-ui="${NAMESPACE}.subtrees.add-form.prefix"]`)
    if (prefix === null) throw new Error('Expected the add-subtree form to open')
    const staleForm = wrapper.findComponent(GcAddSubtreeForm)
    prefix.value = 'vendor/old'
    prefix.dispatchEvent(new Event('input'))

    await wrapper.setProps({ repoPath: '/repo-two' })
    expect(document.querySelector(`[data-ui="${NAMESPACE}.subtrees.add-form"]`)).toBeNull()
    staleForm.vm.$emit('submit', 'vendor/old', 'https://example.com/old.git', 'HEAD', false)
    expect(wrapper.emitted('addSubtree')).toBeUndefined()

    await wrapper.get(`[data-ui="${NAMESPACE}.subtrees.add"]`).trigger('click')
    const reopenedPrefix = document.querySelector<HTMLInputElement>(`[data-ui="${NAMESPACE}.subtrees.add-form.prefix"]`)
    if (reopenedPrefix === null) throw new Error('Expected the add-subtree form to reopen')
    expect(reopenedPrefix.value).toBe('')
  })
})
