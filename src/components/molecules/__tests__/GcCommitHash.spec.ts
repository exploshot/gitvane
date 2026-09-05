import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'

import GcCommitHash from '@/components/molecules/GcCommitHash.vue'
import { COMMIT_HASH_COPY } from '@/constants/commitHash'
import { childCommit, rootCommit } from './repositoryFixtures'

enableAutoUnmount(afterEach)
afterEach(() => { vi.unstubAllGlobals() })

function mockClipboard(writeText = vi.fn().mockResolvedValue(undefined)) {
  vi.stubGlobal('navigator', { clipboard: { writeText } })
  return writeText
}

describe('GcCommitHash', () => {
  it('navigates with the complete SHA from a keyboard-accessible button', async () => {
    const wrapper = mount(GcCommitHash, { props: { sha: childCommit.sha } })
    const button = wrapper.get('[data-ui="commit-hash.reveal"]')
    expect(button.element.tagName).toBe('BUTTON')
    expect(button.attributes('aria-label')).toContain(childCommit.sha)
    await button.trigger('click')
    expect(wrapper.emitted('navigate')).toEqual([[childCommit.sha]])
  })

  it('copies the full SHA without navigating and confirms completion', async () => {
    const writeText = mockClipboard()
    const wrapper = mount(GcCommitHash, { props: { sha: childCommit.sha } })
    await wrapper.get('[data-ui="commit-hash.copy"]').trigger('click')
    await flushPromises()
    expect(writeText).toHaveBeenCalledOnce()
    expect(writeText).toHaveBeenCalledWith(childCommit.sha)
    expect(wrapper.emitted('navigate')).toBeUndefined()
    expect(wrapper.get('[role="status"]').text()).toBe(COMMIT_HASH_COPY.copied)
  })

  it('reports denied clipboard access and lets the user retry', async () => {
    const writeText = mockClipboard(vi.fn().mockRejectedValueOnce(new Error('denied')).mockResolvedValue(undefined))
    const wrapper = mount(GcCommitHash, { props: { sha: childCommit.sha } })
    await wrapper.get('[data-ui="commit-hash.copy"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[role="status"]').text()).toBe(COMMIT_HASH_COPY.failed)
    await wrapper.get('[data-ui="commit-hash.copy"]').trigger('click')
    await flushPromises()
    expect(writeText).toHaveBeenCalledTimes(2)
    expect(wrapper.get('[role="status"]').text()).toBe(COMMIT_HASH_COPY.copied)
  })

  it('does not attribute a pending copy to a newly selected commit', async () => {
    let complete!: () => void
    const writeText = mockClipboard(vi.fn(() => new Promise<void>(resolve => { complete = resolve })))
    const wrapper = mount(GcCommitHash, { props: { sha: childCommit.sha } })
    await wrapper.get('[data-ui="commit-hash.copy"]').trigger('click')
    await wrapper.setProps({ sha: rootCommit.sha })
    complete()
    await flushPromises()
    expect(writeText).toHaveBeenCalledOnce()
    expect(writeText).toHaveBeenCalledWith(childCommit.sha)
    expect(wrapper.get('[role="status"]').text()).toBe('')
  })
})
