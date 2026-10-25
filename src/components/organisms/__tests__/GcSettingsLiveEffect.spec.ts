import { mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { describe, expect, it } from 'vitest'

import GcSettingsLiveEffect from '@/components/organisms/GcSettingsLiveEffect.vue'
import { SANDBOX_SETTINGS_COPY, SETTINGS_ENGINE_COPY } from '@/constants/settings'
import { useRepositoryStore } from '@/stores/repository'
import { useSettingsStore } from '@/stores/settings'
import { useSigningStore } from '@/stores/signing'
import type { SettingsSection } from '@/constants/settings'

const section: SettingsSection = { id: 'engine', label: 'Engine & remotes', group: 'git' }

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
    const signingSection: SettingsSection = { id: 'signing', label: 'Commit signing', group: 'git' }
    const worktreeSection: SettingsSection = { id: 'worktrees', label: 'Worktrees', group: 'git' }
    const signing = mount(GcSettingsLiveEffect, { props: { section: signingSection }, global: { plugins: [pinia] } })
    const worktrees = mount(GcSettingsLiveEffect, { props: { section: worktreeSection }, global: { plugins: [pinia] } })
    expect(signing.text()).toContain('ssh')
    expect(worktrees.text()).toContain('/trees/{repo}')
    expect(worktrees.text()).not.toContain('On the roadmap')
  })

  it('summarizes agent roles, concurrency and sandbox status from settings and IPC', () => {
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    settings.loaded = true
    settings.settings.agents = { reviewerCli: 'codex', featureCli: 'claudeCode', conflictCli: 'codex', codexModel: null, claudeCodeModel: null, maxConcurrentAgents: 3 }
    settings.agentStatus = { codexInstalled: true, claudeCodeInstalled: true, effectiveBackend: 'osSandbox',
      fallbackReason: 'missingKvm', mcpEndpointEnabled: false, mcpEndpointAddress: null }
    const agents = mount(GcSettingsLiveEffect, { props: { section: { id: 'agents', label: 'Agents & MCP', group: 'orchestration' } }, global: { plugins: [pinia] } })
    const sandbox = mount(GcSettingsLiveEffect, { props: { section: { id: 'sandboxing', label: 'Sandboxing', group: 'orchestration' } }, global: { plugins: [pinia] } })
    expect(agents.text()).toContain('Feature · Claude Code')
    expect(agents.text()).toContain('3')
    expect(sandbox.text()).toContain('OS sandbox')
    expect(sandbox.text()).not.toContain('KVM is unavailable')
    expect(sandbox.get('.bg-passed').text()).toBe(SANDBOX_SETTINGS_COPY.osSandboxFallback)
    expect(sandbox.text()).toContain('Off (OS sandbox)')
    expect(sandbox.text()).toContain('1 GiB')
    expect(sandbox.text()).not.toContain('On the roadmap')
  })

  it('uses a muted pill when isolation is unavailable', () => {
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    settings.agentStatus = { codexInstalled: true, claudeCodeInstalled: true, effectiveBackend: null,
      fallbackReason: 'missingEntitlement', mcpEndpointEnabled: false, mcpEndpointAddress: null }
    const wrapper = mount(GcSettingsLiveEffect, { props: { section: { id: 'sandboxing', label: 'Sandboxing', group: 'orchestration' } }, global: { plugins: [pinia] } })
    expect(wrapper.get('.bg-elev2.text-tx2').text()).toBe('Unavailable')
    expect(wrapper.text()).not.toContain('Virtualization entitlement is unavailable on this host.')
    expect(wrapper.find('.gc-settings-effect-value').exists()).toBe(false)
  })

  it('does not label an unread status as unavailable', () => {
    const pinia = createPinia()
    const wrapper = mount(GcSettingsLiveEffect, { props: { section: { id: 'sandboxing', label: 'Sandboxing', group: 'orchestration' } }, global: { plugins: [pinia] } })
    expect(wrapper.find('.bg-elev2.text-tx2').exists()).toBe(false)
  })

  it('shows MicroVM only when the effective backend is a microVM', async () => {
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    settings.agentStatus = { codexInstalled: true, claudeCodeInstalled: true, effectiveBackend: 'microVm',
      fallbackReason: null, mcpEndpointEnabled: false, mcpEndpointAddress: null }
    const wrapper = mount(GcSettingsLiveEffect, { props: { section: { id: 'sandboxing', label: 'Sandboxing', group: 'orchestration' } }, global: { plugins: [pinia] } })
    expect(wrapper.get('.bg-passed').text()).toBe(SANDBOX_SETTINGS_COPY.microVm)
    settings.agentStatus = { ...settings.agentStatus, effectiveBackend: 'osSandbox' }
    await wrapper.vm.$nextTick()
    expect(wrapper.get('.bg-passed').text()).toBe(SANDBOX_SETTINGS_COPY.osSandbox)
  })

  it('summarizes every persisted performance setting in human units', () => {
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    settings.loaded = true
    settings.settings.performance = { graphPageSize: 5000, graphNodeLimit: 200000,
      refreshIntervalMs: 15000, reconciliationIntervalMs: 60000 }
    const wrapper = mount(GcSettingsLiveEffect, { props: { section: { id: 'performance', label: 'Performance', group: 'system' } }, global: { plugins: [pinia] } })
    expect(wrapper.findAll('dt')).toHaveLength(4)
    expect(wrapper.findAll('dd').map(value => value.text())).toEqual(['5,000', '200,000', '15 s', '60 s'])
  })

})
