import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it } from 'vitest'
import { nextTick } from 'vue'

import GcVirtualRemoteList from '@/components/molecules/GcVirtualRemoteList.vue'
import { makeBranch } from '@/components/molecules/__tests__/repositoryFixtures'
import { EXPLORER_LIST_OVERSCAN_ROWS } from '@/constants/explorer'

enableAutoUnmount(afterEach)

describe('virtual remote navigation', () => {
  it('omits missing remote details without showing a core placeholder', () => {
    const wrapper = mount(GcVirtualRemoteList, {
      props: { remotes: [{ name: 'origin', url: null, branches: [] }] },
      global: { plugins: [createPinia()] },
    })
    const remote = wrapper.get('[data-ui="explorer-remote-group"]')
    expect(remote.text()).toContain('origin')
    expect(remote.findAll('p')).toHaveLength(1)
    expect(remote.text()).not.toMatch(/core|not available/i)
  })

  it('mounts and focuses the last remote branch and skips headers when crossing groups', async () => {
    const remotes = Array.from({ length: 100 }, (_, index) => ({ name: `remote-${index}`, url: null, branches: [makeBranch(`remote-${index}/main`, String(index), 'remoteBranch')] }))
    const wrapper = mount(GcVirtualRemoteList, { props: { remotes }, attachTo: document.body, global: { plugins: [createPinia()] } })
    await nextTick()
    const list = wrapper.get('[data-ui="explorer-remote-list"]')
    expect(remotes.length).toBeGreaterThan(list.findAll('[data-ui="explorer-ref"]').length)
    await list.trigger('keydown', { key: 'End' })
    await nextTick()
    const last = remotes[remotes.length - 1]!
    expect(document.activeElement?.closest('[data-ref]')?.getAttribute('data-ref')).toBe(last.branches[0]!.fullName)
    expect(list.findAll('[data-virtual-remote-row]').length).toBeLessThanOrEqual(1 + EXPLORER_LIST_OVERSCAN_ROWS * 2)
    await list.trigger('keydown', { key: 'Home' })
    await nextTick()
    expect(document.activeElement?.closest('[data-ref]')?.getAttribute('data-ref')).toBe(remotes[0]!.branches[0]!.fullName)
    document.activeElement?.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }))
    await nextTick()
    await nextTick()
    expect(document.activeElement?.closest('[data-ref]')?.getAttribute('data-ref')).toBe(remotes[1]!.branches[0]!.fullName)
    expect(wrapper.emitted('select')).toBeUndefined()
  })
})
