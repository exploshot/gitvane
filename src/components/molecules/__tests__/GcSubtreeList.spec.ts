import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import GcSubtreeList from '@/components/organisms/GcSubtreeList.vue'
import { SUBMODULE_COPY, SUBMODULE_MESSAGE_IDENTITY, SUBTREE_DEFAULT_REF } from '@/constants/submodules'
import { subtreeEntry } from '@/composables/__tests__/submoduleFixtures'
import { useMessagesStore } from '@/stores/messages'

const NAMESPACE = 'repo.subtrees'
beforeEach(() => setActivePinia(createPinia()))

function mountList(overrides: Partial<InstanceType<typeof GcSubtreeList>['$props']> = {}) {
  return mount(GcSubtreeList, {
    props: {
      namespace: NAMESPACE,
      subtrees: [subtreeEntry({ prefix: 'vendor/lib', remoteHint: 'https://example.test/lib.git' })],
      subtreeState: 'ready',
      subtreeError: null,
      isPullPending: () => false,
      actionError: null,
      ...overrides,
    },
  })
}

describe('GcSubtreeList', () => {
  it('shows incomplete history instead of a misleading empty state', () => {
    const wrapper = mountList({ subtrees: [], subtreeComplete: false })
    expect(wrapper.get(`[data-ui="${NAMESPACE}.subtrees-incomplete"]`).attributes('title')).toBe(SUBMODULE_COPY.subtreesIncomplete)
    expect(wrapper.get(`[data-ui="${NAMESPACE}.subtrees-incomplete"]`).text()).toBe(SUBMODULE_COPY.subtreesIncompleteBadge)
    expect(wrapper.find(`[data-ui="${NAMESPACE}.subtrees-empty"]`).exists()).toBe(false)
  })

  it('shows unreadable subtree metadata as incomplete rather than empty', () => {
    const wrapper = mountList({ subtrees: [], subtreeComplete: false })
    expect(wrapper.get(`[data-ui="${NAMESPACE}.subtrees-incomplete"]`).attributes('title')).toBe(SUBMODULE_COPY.subtreesIncomplete)
    expect(wrapper.find(`[data-ui="${NAMESPACE}.subtrees-empty"]`).exists()).toBe(false)
  })

  it('emits pull exactly once with the row prefix, remote hint and default ref/squash', async () => {
    const wrapper = mountList()
    await wrapper.get(`[data-ui="${NAMESPACE}.subtree-pull-action"]`).trigger('click')
    expect(wrapper.emitted('pull')).toHaveLength(1)
    expect(wrapper.emitted('pull')?.[0]).toEqual(['vendor/lib', 'https://example.test/lib.git', SUBTREE_DEFAULT_REF, false])
  })

  it('emits the edited ref and squash values on pull', async () => {
    const wrapper = mountList()
    await wrapper.get(`[data-ui="${NAMESPACE}.subtree-pull-ref"]`).setValue('release/1.0')
    await wrapper.get(`[data-ui="${NAMESPACE}.subtree-pull-squash"]`).setValue(true)
    await wrapper.get(`[data-ui="${NAMESPACE}.subtree-pull-action"]`).trigger('click')
    expect(wrapper.emitted('pull')).toHaveLength(1)
    expect(wrapper.emitted('pull')?.[0]).toEqual(['vendor/lib', 'https://example.test/lib.git', 'release/1.0', true])
  })

  it('renders the Pull controls with an empty remote input when there is no remote hint', () => {
    const wrapper = mountList({ subtrees: [subtreeEntry({ prefix: 'vendor/lib', remoteHint: null })] })
    expect(wrapper.find(`[data-ui="${NAMESPACE}.subtree-pull-action"]`).exists()).toBe(true)
    expect((wrapper.get(`[data-ui="${NAMESPACE}.subtree-pull-remote"]`).element as HTMLInputElement).value).toBe('')
  })

  it('does not emit pull and shows a validation error when the remote input is empty', async () => {
    const wrapper = mountList({ subtrees: [subtreeEntry({ prefix: 'vendor/lib', remoteHint: null })] })
    await wrapper.get(`[data-ui="${NAMESPACE}.subtree-pull-action"]`).trigger('click')
    expect(wrapper.emitted('pull')).toBeUndefined()
    expect(wrapper.find(`[data-ui="${NAMESPACE}.subtree-pull-validation-error"]`).exists()).toBe(false)
    const failures = useMessagesStore().items.filter(item => item.text === SUBMODULE_COPY.addSubtreeUrlRequired)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.key).toBe(SUBMODULE_MESSAGE_IDENTITY.pullValidationKey(undefined, 'vendor/lib'))
    expect(failures[0]?.identity.kind).toBe(SUBMODULE_MESSAGE_IDENTITY.kind)
  })

  it('emits pull with a typed remote URL when the hint is null', async () => {
    const wrapper = mountList({ subtrees: [subtreeEntry({ prefix: 'vendor/lib', remoteHint: null })] })
    await wrapper.get(`[data-ui="${NAMESPACE}.subtree-pull-remote"]`).setValue('https://example.test/typed.git')
    await wrapper.get(`[data-ui="${NAMESPACE}.subtree-pull-action"]`).trigger('click')
    expect(wrapper.emitted('pull')).toHaveLength(1)
    expect(wrapper.emitted('pull')?.[0]).toEqual(['vendor/lib', 'https://example.test/typed.git', SUBTREE_DEFAULT_REF, false])
  })

  it('does not emit pull while a pull is already pending for that prefix', async () => {
    const isPullPending = vi.fn().mockReturnValue(true)
    const wrapper = mountList({ isPullPending })
    const button = wrapper.get(`[data-ui="${NAMESPACE}.subtree-pull-action"]`)
    expect((button.element as HTMLButtonElement).disabled).toBe(true)
    await button.trigger('click')
    expect(wrapper.emitted('pull')).toBeUndefined()
  })

  it('does not prefill from a hint that fails validation and refuses pull until a value is typed', async () => {
    const wrapper = mountList({ subtrees: [subtreeEntry({ prefix: 'vendor/lib', remoteHint: '' })] })
    expect((wrapper.get(`[data-ui="${NAMESPACE}.subtree-pull-remote"]`).element as HTMLInputElement).value).toBe('')
    await wrapper.get(`[data-ui="${NAMESPACE}.subtree-pull-action"]`).trigger('click')
    expect(wrapper.emitted('pull')).toBeUndefined()
    expect(wrapper.find(`[data-ui="${NAMESPACE}.subtree-pull-validation-error"]`).exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === SUBMODULE_COPY.addSubtreeUrlRequired)).toBe(true)
  })

  it('prefills from a hint that passes validation and pull sends the (editable) input value', async () => {
    const wrapper = mountList({ subtrees: [subtreeEntry({ prefix: 'vendor/lib', remoteHint: 'https://example.test/lib.git' })] })
    const input = wrapper.get(`[data-ui="${NAMESPACE}.subtree-pull-remote"]`)
    expect((input.element as HTMLInputElement).value).toBe('https://example.test/lib.git')
    await input.setValue('https://example.test/edited.git')
    await wrapper.get(`[data-ui="${NAMESPACE}.subtree-pull-action"]`).trigger('click')
    expect(wrapper.emitted('pull')?.[0]).toEqual(['vendor/lib', 'https://example.test/edited.git', SUBTREE_DEFAULT_REF, false])
  })

  it('clears the prefill and other per-prefix state when the repository path changes', async () => {
    const wrapper = mountList({
      repoPath: '/repos/a',
      subtrees: [subtreeEntry({ prefix: 'vendor/lib', remoteHint: 'https://example.test/lib.git' })],
    })
    expect((wrapper.get(`[data-ui="${NAMESPACE}.subtree-pull-remote"]`).element as HTMLInputElement).value)
      .toBe('https://example.test/lib.git')
    await wrapper.setProps({ repoPath: '/repos/b' })
    expect((wrapper.get(`[data-ui="${NAMESPACE}.subtree-pull-remote"]`).element as HTMLInputElement).value).toBe('')
    await wrapper.setProps({ subtrees: [subtreeEntry({ prefix: 'vendor/lib', remoteHint: 'https://example.test/new.git' })] })
    expect((wrapper.get(`[data-ui="${NAMESPACE}.subtree-pull-remote"]`).element as HTMLInputElement).value)
      .toBe('https://example.test/new.git')
  })

  it('seeds the new remote hint when repository and subtree list change together', async () => {
    const wrapper = mountList({ repoPath: '/repos/a' })
    await wrapper.setProps({
      repoPath: '/repos/b',
      subtrees: [subtreeEntry({ prefix: 'vendor/other', remoteHint: 'https://example.test/other.git' })],
    })
    expect(wrapper.findAll(`[data-ui="${NAMESPACE}.subtree"]`)).toHaveLength(1)
    expect((wrapper.get(`[data-ui="${NAMESPACE}.subtree-pull-remote"]`).element as HTMLInputElement).value)
      .toBe('https://example.test/other.git')
  })
})
