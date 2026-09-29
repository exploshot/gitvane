import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it } from 'vitest'
import { nextTick } from 'vue'

import GcVirtualRemoteList from '@/components/molecules/GcVirtualRemoteList.vue'
import GcVirtualRefList from '@/components/molecules/GcVirtualRefList.vue'
import { makeBranch } from '@/components/molecules/__tests__/repositoryFixtures'
import { EXPLORER_COPY, EXPLORER_LIST_OVERSCAN_ROWS } from '@/constants/explorer'

enableAutoUnmount(afterEach)

describe('virtual remote navigation', () => {
  it('focuses the first branch on ArrowUp from the remote container', async () => {
    const first = makeBranch('origin/main', 'abc', 'remoteBranch')
    const second = makeBranch('upstream/main', 'def', 'remoteBranch')
    const wrapper = mount(GcVirtualRemoteList, {
      props: { remotes: [
        { name: 'empty', url: null, branches: [] },
        { name: 'origin', url: null, branches: [first] },
        { name: 'upstream', url: null, branches: [second] },
      ] },
      attachTo: document.body,
      global: { plugins: [createPinia()] },
    })
    const list = wrapper.get('[data-ui="explorer-remote-list"]')
    ;(list.element as HTMLElement).focus()
    await list.trigger('keydown', { key: 'ArrowUp' })
    await nextTick()
    expect(document.activeElement?.closest('[data-ref]')?.getAttribute('data-ref')).toBe(first.fullName)
    document.activeElement?.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }))
    await nextTick()
    await nextTick()
    expect(document.activeElement?.closest('[data-ref]')?.getAttribute('data-ref')).toBe(second.fullName)
  })

  it('shows the remote metadata failure and offers retry while retaining branch navigation', async () => {
    const branch = makeBranch('origin/main', 'abc', 'remoteBranch')
    const wrapper = mount(GcVirtualRemoteList, {
      props: { remotes: [{ name: 'origin', url: null, branches: [branch] }], error: { code: 'git', message: 'remote config failed' } },
      global: { plugins: [createPinia()] },
    })
    const alert = wrapper.get('[data-ui="explorer-remotes-error"]')
    expect(alert.attributes('role')).toBe('alert')
    expect(alert.text()).toContain('remote config failed')
    expect(wrapper.get('[data-ui="explorer-remote-group"]').text()).toContain(EXPLORER_COPY.providerUnknown)
    expect(wrapper.find('[data-ui="explorer-ref"]').exists()).toBe(true)
    await wrapper.get('[data-ui="explorer-remotes-retry"]').trigger('click')
    expect(wrapper.emitted('retry')).toHaveLength(1)
    await wrapper.setProps({ error: null })
    expect(wrapper.find('[data-ui="explorer-remotes-error"]').exists()).toBe(false)
  })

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

  it('shows the remote host once followed by the repository path', () => {
    const url = 'github.com:exploshot/next-git-gui.git'
    const wrapper = mount(GcVirtualRemoteList, {
      props: { remotes: [{ name: 'origin', url, branches: [] }] },
      global: { plugins: [createPinia()] },
    })
    const lines = wrapper.get('[data-ui="explorer-remote-group"]').findAll('p')
    expect(lines).toHaveLength(2)
    const detail = lines[1]!
    expect(detail.text()).toBe(EXPLORER_COPY.remoteDetails('github.com', 'exploshot/next-git-gui'))
    expect(detail.text().split('github.com')).toHaveLength(2)
    expect(detail.attributes('title')).toBe(url)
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

describe('virtual ref navigation', () => {
  it('focuses the first branch on ArrowUp from the container and moves through refs', async () => {
    const first = makeBranch('main', 'abc', 'localBranch')
    const second = makeBranch('feature', 'def', 'localBranch')
    const wrapper = mount(GcVirtualRefList, {
      props: { branches: [first, second] },
      attachTo: document.body,
      global: { plugins: [createPinia()] },
    })
    const list = wrapper.get('[data-ui="explorer-ref-list"]')
    ;(list.element as HTMLElement).focus()
    await list.trigger('keydown', { key: 'ArrowUp' })
    await nextTick()
    expect(document.activeElement?.closest('[data-ref]')?.getAttribute('data-ref')).toBe(first.fullName)
    document.activeElement?.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }))
    await nextTick()
    await nextTick()
    expect(document.activeElement?.closest('[data-ref]')?.getAttribute('data-ref')).toBe(second.fullName)
  })
})
