import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcCommitHash from '@/components/molecules/GcCommitHash.vue'
import { COMMIT_HASH_COPY } from '@/constants/commitHash'
import { useMessagesStore } from '@/stores/messages'
import { childCommit, rootCommit } from './repositoryFixtures'

enableAutoUnmount(afterEach)
beforeEach(() => { setActivePinia(createPinia()) })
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

  it('explains the commit relationship and full hash on focus', async () => {
    const wrapper = mount(GcCommitHash, { props: { sha: childCommit.sha, explanation: COMMIT_HASH_COPY.previousHint } })
    const button = wrapper.get('[data-ui="commit-hash.reveal"]')
    await button.trigger('focusin')
    await flushPromises()
    const id = button.attributes('aria-describedby')
    expect(id).toBeTruthy()
    const tooltip = document.getElementById(id!)
    expect(tooltip?.getAttribute('role')).toBe('tooltip')
    expect(tooltip?.textContent).toContain(COMMIT_HASH_COPY.previousHint)
    expect(tooltip?.textContent).toContain(childCommit.sha)
    expect(wrapper.emitted('navigate')).toBeUndefined()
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
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
    expect(useMessagesStore().items.at(-1)?.text).toBe(COMMIT_HASH_COPY.failed)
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
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
  })
})
