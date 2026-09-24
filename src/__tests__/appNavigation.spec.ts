import { shallowMount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

const commands = vi.hoisted(() => ({
  getAppSettings: vi.fn().mockResolvedValue({ status: 'ok', data: { general: { restoreSessionOnLaunch: false }, appearance: { density: 'comfortable' } } }),
  saveAppSettings: vi.fn().mockResolvedValue({ status: 'ok', data: null }),
  getWorkspaceSession: vi.fn().mockResolvedValue({ status: 'ok', data: null }),
  saveWorkspaceSession: vi.fn().mockResolvedValue({ status: 'ok', data: null }),
  getStoreIdentity: vi.fn().mockResolvedValue({ status: 'error', error: { code: 'store', message: 'unavailable' } }),
  getApplicationIdentity: vi.fn().mockResolvedValue({ status: 'error', error: { code: 'store', message: 'unavailable' } }),
}))
vi.mock('@/types/generated/bindings', () => ({ commands, PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 } }))

import App from '@/App.vue'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'

it('does not hijack a dashboard return when a pending repository load finishes', async () => {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  const shell = useShellStore(pinia)
  repository.$patch({ repoPath: '/repo', loadState: 'loading' })
  shell.activeView = 'repository'
  const wrapper = shallowMount(App, { global: { plugins: [pinia] } })
  shell.activeView = 'home'
  repository.loadState = 'ready'
  await nextTick()
  expect(shell.activeView).toBe('home')
  wrapper.unmount()
})
