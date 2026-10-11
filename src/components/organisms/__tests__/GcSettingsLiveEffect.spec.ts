import { mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { describe, expect, it } from 'vitest'

import GcSettingsLiveEffect from '@/components/organisms/GcSettingsLiveEffect.vue'
import { SETTINGS_ENGINE_COPY } from '@/constants/settings'
import { useRepositoryStore } from '@/stores/repository'
import { useSettingsStore } from '@/stores/settings'
import { useSigningStore } from '@/stores/signing'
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
  it('shows live signing and worktree settings instead of roadmap copy', () => {
    const pinia = createPinia()
    useSigningStore(pinia).value = { global: { format: 'ssh', key: null, commitSign: true, tagSign: false, gpgProgram: null, sshProgram: null }, effective: null }
    useSettingsStore(pinia).settings.worktrees = { defaultParentTemplate: '/trees/{repo}', branchPrefix: 'task/', pruneStaleOnOpen: true }
    const signingSection: SettingsSection = { id: 'signing', label: 'Commit signing', group: 'git', comingSoon: false }
    const worktreeSection: SettingsSection = { id: 'worktrees', label: 'Worktrees', group: 'git', comingSoon: false }
    const signing = mount(GcSettingsLiveEffect, { props: { section: signingSection }, global: { plugins: [pinia] } })
    const worktrees = mount(GcSettingsLiveEffect, { props: { section: worktreeSection }, global: { plugins: [pinia] } })
    expect(signing.text()).toContain('ssh')
    expect(worktrees.text()).toContain('/trees/{repo}')
    expect(worktrees.text()).not.toContain('On the roadmap')
  })

})
