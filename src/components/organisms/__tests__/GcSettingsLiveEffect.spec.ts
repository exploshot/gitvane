import { mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { describe, expect, it } from 'vitest'

import GcSettingsLiveEffect from '@/components/organisms/GcSettingsLiveEffect.vue'
import { SETTINGS_ENGINE_COPY } from '@/constants/settings'
import { useRepositoryStore } from '@/stores/repository'
import type { SettingsSection } from '@/constants/settings'

const section: SettingsSection = { id: 'engine', label: 'Engine & remotes', group: 'git', comingSoon: false }

describe('GcSettingsLiveEffect', () => {
  it('hides branch loading and shows unavailable state instead of Detached HEAD', async () => {
    const pinia = createPinia()
    const repository = useRepositoryStore(pinia)
    repository.$patch({ repoPath: '/repo', loadState: 'ready', branchesLoaded: false })
    const wrapper = mount(GcSettingsLiveEffect, { props: { section }, global: { plugins: [pinia] } })
    expect(wrapper.text()).not.toContain(SETTINGS_ENGINE_COPY.branchLoading)
    expect(wrapper.text()).not.toContain(SETTINGS_ENGINE_COPY.detached)
    repository.branchLoadError = { code: 'repository_not_in_session', message: 'Session lost' }
    await wrapper.vm.$nextTick()
    expect(wrapper.text()).not.toContain(SETTINGS_ENGINE_COPY.repositoryUnavailable)
    expect(wrapper.text()).not.toContain(SETTINGS_ENGINE_COPY.detached)
  })
})
