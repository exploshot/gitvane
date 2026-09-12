import { mount } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'

import GcSubtreeList from '@/components/molecules/GcSubtreeList.vue'
import { SUBMODULE_COPY, SUBTREE_DEFAULT_REF } from '@/constants/submodules'
import { subtreeEntry } from '@/composables/__tests__/submoduleFixtures'

const NAMESPACE = 'repo.subtrees'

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
    expect(wrapper.get(`[data-ui="${NAMESPACE}.subtree-pull-validation-error"]`).text()).toBe(SUBMODULE_COPY.addSubtreeUrlRequired)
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
})
