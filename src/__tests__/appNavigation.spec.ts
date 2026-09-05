import { shallowMount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { expect, it } from 'vitest'
import { nextTick } from 'vue'

import App from '@/App.vue'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'

it('does not hijack a dashboard return when a pending repository load finishes', async () => {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  const shell = useShellStore(pinia)
  repository.$patch({ repoPath: '/repo', loadState: 'loading' })
  shell.setActiveView('repository')
  const wrapper = shallowMount(App, { global: { plugins: [pinia] } })
  shell.setActiveView('home')
  repository.loadState = 'ready'
  await nextTick()
  expect(shell.activeView).toBe('home')
  wrapper.unmount()
})
