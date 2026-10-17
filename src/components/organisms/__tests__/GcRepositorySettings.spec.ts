import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcRepositorySettings from '@/components/organisms/GcRepositorySettings.vue'
import { resetProviderAccountsBootstrap } from '@/composables/useProviderAccountsBootstrap'
import { WORKBENCH_COPY } from '@/constants/repositoryWorkbench'
import { PROVIDER_ACCOUNT_LOAD_TOAST_KEY } from '@/constants/providers'
import { useRepositoryStore } from '@/stores/repository'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import type { ProviderAccountView, RemoteEntry } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  listProviderAccounts: vi.fn(), getRepositorySettings: vi.fn(), setRepositorySettings: vi.fn(),
  setOsSandboxAgentsEnabled: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const REMOTES: RemoteEntry[] = [
  { name: 'origin', sanitizedUrl: 'https://github.com/exploshot/next-git-gui.git' },
  { name: 'gitlab', sanitizedUrl: 'gitlab.com:exploshot/next-git-gui.git' },
]
const GITHUB_ACCOUNT: ProviderAccountView = {
  connectionId: 'github|exploshot', kind: 'gitHub', deployment: 'cloud', accountId: '1',
  login: 'exploshot', apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com',
  serverVersion: null, providerAccountId: 'provider_account:1',
}

function mountSettings() {
  return mount(GcRepositorySettings, {
    props: {
      submodules: [], submoduleState: 'idle', submoduleError: null, submoduleIssues: [],
      submoduleTruncation: null, selectedSubmodule: null, submoduleEntry: null,
      submoduleInspection: null, submoduleInspectState: 'idle', submoduleInspectError: null,
      submoduleIssuesFor: () => [], submoduleOpenable: false, submoduleActionPending: false,
      submoduleActionError: null, subtrees: [], subtreeState: 'idle', subtreeError: null,
      isSubtreePullPending: () => false, isAddSubtreePending: false,
    },
    global: { stubs: { GcIssueTrackerSettings: true } },
  })
}

enableAutoUnmount(afterEach)

beforeEach(() => {
  vi.resetAllMocks()
  resetProviderAccountsBootstrap()
  setActivePinia(createPinia())
  commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [GITHUB_ACCOUNT], unavailable: [] } })
  commands.getRepositorySettings.mockResolvedValue({ status: 'ok', data: { structuralMergeEnabled: true, osSandboxAgentsEnabled: false } })
  commands.setRepositorySettings.mockResolvedValue({ status: 'ok', data: { structuralMergeEnabled: false, osSandboxAgentsEnabled: false } })
  commands.setOsSandboxAgentsEnabled.mockResolvedValue({ status: 'ok', data: { structuralMergeEnabled: true, osSandboxAgentsEnabled: true } })
})

describe('GcRepositorySettings integrations', () => {
  it('tracks a settings read in Background jobs without inline progress', async () => {
    let resolveSettings!: (value: { status: 'ok'; data: {
      structuralMergeEnabled: boolean; osSandboxAgentsEnabled: boolean } }) => void
    commands.getRepositorySettings.mockReturnValueOnce(new Promise(resolve => { resolveSettings = resolve }))
    useRepositoryStore().repoPath = '/repo/main'
    const wrapper = mountSettings()
    const tasks = useBackgroundTasksStore()

    expect(tasks.tasks.filter(task => task.identityKey === 'repository-settings-read')).toHaveLength(1)
    expect(wrapper.find('[data-ui="repo.settings.structural-merge"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('Loading structural merge setting')
    const agentsTab = wrapper.findAll('nav button').find(button => button.text() === WORKBENCH_COPY.agents)
    if (agentsTab === undefined) throw new Error('Expected Agents tab')
    await agentsTab.trigger('click')
    expect(wrapper.find('[data-ui="repo.settings.os-sandbox-agents"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('Loading OS sandbox setting')

    resolveSettings({ status: 'ok', data: { structuralMergeEnabled: true, osSandboxAgentsEnabled: false } })
    await flushPromises()
    expect(tasks.tasks.filter(task => task.identityKey === 'repository-settings-read')).toHaveLength(0)
    expect(wrapper.get('[data-ui="repo.settings.os-sandbox-agents"]').text()).toBe(WORKBENCH_COPY.osSandboxAgentsDisabled)
  })

  it('publishes one account load failure from the provider store with settings mounted', async () => {
    commands.listProviderAccounts.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Accounts unavailable' } })
    useRepositoryStore().repoPath = '/repo/main'
    const wrapper = mountSettings()
    const integrations = wrapper.findAll('nav button').find(button => button.text() === WORKBENCH_COPY.integrations)
    expect(integrations).toBeDefined()
    await integrations!.trigger('click')
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.key === PROVIDER_ACCOUNT_LOAD_TOAST_KEY)).toHaveLength(1)
  })
  it('explains when repository rules, skills, and MCP settings are unavailable', async () => {
    const repository = useRepositoryStore()
    repository.repoPath = '/repo/main'
    const wrapper = mountSettings()
    const rulesTab = wrapper.findAll('nav button').find(button => button.text() === WORKBENCH_COPY.rules)
    if (rulesTab === undefined) throw new Error('Expected Rules, skills & MCP tab')

    await rulesTab.trigger('click')

    const unavailable = wrapper.get('[data-ui="repo.settings.rules.unavailable"]')
    expect(unavailable.attributes('role')).toBe('status')
    expect(unavailable.text()).toBe('This view does not yet provide controls to display or edit repository rules, skills and MCP configuration.')
    expect(wrapper.get('.settings-content h2').text()).toBe(WORKBENCH_COPY.rules)
  })

  it('requires an explicit repository opt-in for weaker OS sandbox isolation', async () => {
    const repository = useRepositoryStore()
    repository.repoPath = '/repo/main'
    const wrapper = mountSettings()
    await flushPromises()
    const agentsTab = wrapper.findAll('nav button').find(button => button.text() === WORKBENCH_COPY.agents)
    expect(agentsTab).toBeDefined()
    await agentsTab?.trigger('click')
    const toggle = wrapper.get('[data-ui="repo.settings.os-sandbox-agents"]')
    expect(toggle.attributes('aria-pressed')).toBe('false')
    expect(wrapper.text()).toContain('weaker isolation')
    await toggle.trigger('click')
    await flushPromises()
    expect(commands.setOsSandboxAgentsEnabled).toHaveBeenCalledWith('/repo/main', true)
    expect(toggle.attributes('aria-pressed')).toBe('true')
  })

  it('reads and toggles structural merge resolution', async () => {
    const repository = useRepositoryStore()
    repository.repoPath = '/repo/main'
    const wrapper = mountSettings()
    await flushPromises()
    const toggle = wrapper.find('[data-ui="repo.settings.structural-merge"]')

    expect(commands.getRepositorySettings).toHaveBeenCalledWith('/repo/main')
    expect(toggle.text()).toBe(WORKBENCH_COPY.structuralMergeEnabled)
    await toggle.trigger('click')
    await flushPromises()

    expect(commands.setRepositorySettings).toHaveBeenCalledWith('/repo/main', false)
    expect(toggle.text()).toBe(WORKBENCH_COPY.structuralMergeDisabled)
  })

  it('retries a failed structural merge settings read', async () => {
    commands.getRepositorySettings.mockRejectedValueOnce(new Error('unavailable'))
    const repository = useRepositoryStore()
    repository.repoPath = '/repo/main'
    const wrapper = mountSettings()
    await flushPromises()
    expect(wrapper.find('[data-ui="repo.settings.structural-merge"]').exists()).toBe(false)
    const failure = useMessagesStore().items.find(item => item.text === WORKBENCH_COPY.structuralMergeFailed)
    expect(failure?.action).toBeDefined()
    expect(useBackgroundTasksStore().failures.filter(task => task.identityKey === 'repository-settings-read')).toHaveLength(1)
    await failure?.action?.run()
    await flushPromises()

    expect(commands.getRepositorySettings).toHaveBeenCalledTimes(2)
    expect(wrapper.get('[data-ui="repo.settings.structural-merge"]').text()).toBe(WORKBENCH_COPY.structuralMergeEnabled)
    expect(useBackgroundTasksStore().failures.filter(task => task.identityKey === 'repository-settings-read')).toHaveLength(0)
  })

  it('reloads the saved value after a failed structural merge settings write', async () => {
    commands.setRepositorySettings.mockRejectedValueOnce(new Error('unavailable'))
    const repository = useRepositoryStore()
    repository.repoPath = '/repo/main'
    const wrapper = mountSettings()
    await flushPromises()
    const toggle = wrapper.find('[data-ui="repo.settings.structural-merge"]')

    await toggle.trigger('click')
    await flushPromises()
    expect(toggle.text()).not.toBe(WORKBENCH_COPY.retry)
    const failure = useMessagesStore().items.find(item => item.text === WORKBENCH_COPY.structuralMergeFailed)
    expect(failure?.action).toBeDefined()
    expect(toggle.attributes('disabled')).toBeDefined()
    await failure?.action?.run()
    await flushPromises()

    expect(commands.setRepositorySettings).toHaveBeenCalledTimes(2)
    expect(commands.getRepositorySettings).toHaveBeenCalledTimes(1)
    expect(toggle.text()).toBe(WORKBENCH_COPY.structuralMergeDisabled)
  })

  it('keeps unloaded repository metadata out of the detached and no-remotes states', async () => {
    const repository = useRepositoryStore()
    repository.repoPath = '/repo/main'
    repository.loadState = 'loading'
    const wrapper = mountSettings()
    expect(wrapper.text()).not.toMatch(/Loading repository/i)
    expect(wrapper.text()).not.toContain(WORKBENCH_COPY.detached)
    expect(wrapper.text()).not.toContain(WORKBENCH_COPY.noRemotes)

    repository.loadState = 'error'
    repository.branchLoadError = { code: 'repository_not_in_session', message: 'Session lost' }
    repository.remoteEntriesError = { code: 'repository_not_in_session', message: 'Session lost' }
    await flushPromises()
    expect(wrapper.text()).not.toContain(WORKBENCH_COPY.repositoryUnavailable)
    expect(wrapper.text()).not.toContain(WORKBENCH_COPY.detached)
    expect(wrapper.text()).not.toContain(WORKBENCH_COPY.noRemotes)
  })

  it('does not report no configured remotes in Integrations after a lost session', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: '/repo/main', loadState: 'ready', remoteEntries: [], remoteEntriesLoaded: true,
      branchLoadError: { code: 'repository_not_in_session', message: 'Session lost' } })
    const wrapper = mountSettings()
    const integrations = wrapper.findAll('nav button').find(button => button.text() === WORKBENCH_COPY.integrations)
    if (integrations === undefined) throw new Error('Expected Integrations tab')
    await integrations.trigger('click')
    expect(wrapper.text()).not.toContain(WORKBENCH_COPY.repositoryUnavailable)
    expect(wrapper.text()).not.toContain(WORKBENCH_COPY.noRemotes)
  })

  it.each(['/repo/main', '/repo/linked'])('shows the connected GitHub account and unconnected GitLab from %s', async path => {
    const repository = useRepositoryStore()
    repository.repoPath = path
    repository.remoteEntries = REMOTES
    repository.remoteEntriesLoaded = true
    const wrapper = mountSettings()
    const integrations = wrapper.findAll('nav button').find(button => button.text() === WORKBENCH_COPY.integrations)
    expect(integrations).toBeDefined()
    await integrations!.trigger('click')
    await flushPromises()

    expect(commands.listProviderAccounts).toHaveBeenCalledOnce()
    const names = wrapper.findAll('[data-ui="repo.settings.integration.name"]').map(row => row.text())
    const statuses = wrapper.findAll('[data-ui="repo.settings.integration.status"]').map(row => row.text())
    expect(names.length).toBeGreaterThan(0)
    expect(names).toEqual(REMOTES.map(remote => remote.name))
    expect(statuses.length).toBe(names.length)
    expect(statuses).toEqual([
      `${WORKBENCH_COPY.providerGitHub} · ${WORKBENCH_COPY.providerConnected(GITHUB_ACCOUNT.login)}`,
      `${WORKBENCH_COPY.providerGitLab} · ${WORKBENCH_COPY.providerNotConnected}`,
    ])
    expect(wrapper.text()).not.toContain(WORKBENCH_COPY.providerUnknown)
  })

  it('lists configured remotes even without remote-tracking branches', () => {
    const repository = useRepositoryStore()
    repository.repoPath = '/repo/main'
    repository.branches = []
    repository.remoteEntries = REMOTES
    repository.remoteEntriesLoaded = true
    const wrapper = mountSettings()
    expect(repository.remoteEntries.length).toBeGreaterThan(0)
    expect(repository.remoteNames).toEqual([])
    expect(wrapper.text()).toContain(REMOTES.map(remote => remote.name).join(', '))
  })
})
