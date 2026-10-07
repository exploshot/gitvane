import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it } from 'vitest'
import { nextTick } from 'vue'

import CommitGraphView from '@/components/organisms/GcCommitGraphView.vue'
import { REPOSITORY_COPY } from '@/constants/copy'
import { useRepositoryStore } from '@/stores/repository'
import type { IpcError } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)

const REPOSITORY_ERROR: IpcError = { code: 'repo', message: 'Repository unavailable in DOM test' }

function mountGraphView() {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  const wrapper = mount(CommitGraphView, { global: { plugins: [pinia] } })
  return { store, wrapper }
}

describe('CommitGraphView', () => {
  it('renders idle copy from the initial store state', () => {
    const { store, wrapper } = mountGraphView()

    expect(store.loadState).toBe('idle')
    expect(wrapper.text()).toBe(REPOSITORY_COPY.idle)
  })

  it('does not render an inline repository loading note', async () => {
    const { store, wrapper } = mountGraphView()
    store.$patch({ repoPath: '/repo', loadState: 'loading' })
    await nextTick()
    expect(wrapper.text()).not.toContain(REPOSITORY_COPY.loading)
  })

  it('renders the error heading and typed IPC error from the store', async () => {
    const { store, wrapper } = mountGraphView()
    store.$patch({ repoPath: '/repo', loadState: 'error', error: REPOSITORY_ERROR })
    await nextTick()

    expect(wrapper.get('p.font-medium').text()).toBe(REPOSITORY_COPY.errorHeading)
    expect(wrapper.get('p.font-medium').element.parentElement?.parentElement?.classList.contains('text-red')).toBe(true)
    expect(wrapper.get('p.text-gc-11_5').classes()).toContain('text-red')
    expect(wrapper.get('p.text-gc-11_5').text()).toBe(REPOSITORY_ERROR.message)
    expect(wrapper.get('[data-ui="graph.retry"]').text()).toBe(REPOSITORY_COPY.retry)
  })

  it('renders empty graph copy after an empty repository becomes ready', async () => {
    const { store, wrapper } = mountGraphView()
    store.$patch({ loadState: 'ready', commitGraph: [] })
    await nextTick()

    expect(wrapper.text()).toBe(REPOSITORY_COPY.emptyGraph)
  })
})
