import { DOMWrapper, enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import { setTestHostPlatform } from '@/tests/support/hostPlatform'

import { makeBranch, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import GcGlobalSearch from '@/components/organisms/GcGlobalSearch.vue'
import GcRepositoryCommands from '@/components/organisms/GcRepositoryCommands.vue'
import { GLOBAL_SEARCH_COMMANDS, GLOBAL_SEARCH_COPY } from '@/constants/globalSearch'
import { keyboardShortcutChord, OPEN_GLOBAL_SEARCH_SHORTCUT } from '@/constants/keyboardShortcuts'
import { REPOSITORY_COMMAND_COPY } from '@/constants/repositoryCommands'
import { usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import { inboxPage, inboxRow } from '@/tests/support/pullRequestInboxFixtures'
import { useRecentRepositories } from '@/stores/recentRepositories'
import { useRepositoryStore } from '@/stores/repository'
import { useHistoryPurgeStore } from '@/stores/historyPurge'
import { useShellStore } from '@/stores/shell'
import { useSettingsStore } from '@/stores/settings'
import { useStashStore } from '@/stores/stash'
import { useWorkspaceStore } from '@/stores/workspace'
import { registerRepositoryCommandAvailability, registerRepositorySurface, subscribeRepositoryPalette } from '@/composables/repositoryPaletteEvents'

import { mockRepositoryCommandOptions } from '@/tests/support/repositoryCommandOptions'
const commands = vi.hoisted(() => ({
  checkoutBranch: vi.fn(), getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(),
  listRemotes: vi.fn(), fetchRemote: vi.fn(), getRepositoryCommandOptions: vi.fn(), setRepositoryCommandOptions: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands, PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 } }))

const main = { ...makeBranch('main', rootCommit.sha), fullName: 'refs/heads/main', isHead: true }
const topic = makeBranch('topic', 'c'.repeat(40))
const pullRequest = inboxRow(42, { repositoryFullPath: 'acme/topic' }, 'Add search')

enableAutoUnmount(afterEach)
afterEach(() => { document.body.innerHTML = '' })

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  mockRepositoryCommandOptions(commands)
  localStorage.clear()
})

function mountSearch(teleport = true) {
  const wrapper = mount(GcGlobalSearch, { attachTo: document.body, global: { stubs: { teleport } } })
  return wrapper
}

async function open(wrapper: ReturnType<typeof mountSearch>) {
  const instance = wrapper.vm as unknown as { show: () => void }
  instance.show()
  await flushPromises()
  await wrapper.vm.$nextTick()
}

describe('GcGlobalSearch', () => {
  it.each([
    ['macos', '⌘'],
    ['linux', 'Ctrl'],
  ] as const)('shows the %s search shortcut on the trigger', (platform, modifier) => {
    setTestHostPlatform(platform)
    const wrapper = mountSearch()
    const shortcut = wrapper.get('[data-ui="global-search.trigger"] kbd').text()
    expect(shortcut).toBe(keyboardShortcutChord(OPEN_GLOBAL_SEARCH_SHORTCUT, platform === 'macos').join(''))
    expect(shortcut).toContain(modifier)
  })

  it('registers every labeled command once', () => {
    const ids = GLOBAL_SEARCH_COMMANDS.map(command => command.id)
    const labels = Object.keys(GLOBAL_SEARCH_COPY.commandActions)
    expect(ids.length).toBeGreaterThan(0)
    expect(labels.length).toBeGreaterThan(0)
    expect(new Set(ids).size).toBe(ids.length)
    expect(ids).toHaveLength(labels.length)
  })

  it('opens the history purge wizard from a matching command search', async () => {
    useRepositoryStore().$patch({ repoPath: '/repo', loadState: 'ready' })
    const wrapper = mountSearch()
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue('>remove from history')
    const results = wrapper.findAll('[data-ui="global-search.result"]')
    expect(results).toHaveLength(1)
    await results[0]!.trigger('click')
    expect(useHistoryPurgeStore().repoPath).toBe('/repo')
  })

  it('keeps entity search separate from registered commands and shows command shortcuts', async () => {
    useRecentRepositories().recordRepository('/settings-repo')
    const wrapper = mountSearch()
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue('settings')
    expect(wrapper.findAll('[data-ui="global-search.result"]')).toHaveLength(1)
    expect(wrapper.text()).not.toContain(GLOBAL_SEARCH_COPY.commandActions.settings)

    await wrapper.get('[data-ui="global-search.input"]').setValue('>')
    const results = wrapper.findAll('[data-ui="global-search.result"]')
    expect(GLOBAL_SEARCH_COMMANDS.length).toBeGreaterThan(0)
    expect(results).toHaveLength(GLOBAL_SEARCH_COMMANDS.length)
    expect(wrapper.findAll('[data-ui="global-search.section"]')).toHaveLength(1)
    expect(wrapper.text()).toContain(GLOBAL_SEARCH_COPY.commandActions.settings)
    expect(wrapper.text()).not.toContain('settings-repo')
    const settings = results.find(result => result.text().includes(GLOBAL_SEARCH_COPY.commandActions.settings))
    expect(settings).toBeDefined()
    expect(settings?.find('kbd').text()).toContain(',')
  })

  it('opens command mode from Cmd+Shift+P and runs navigation on Enter', async () => {
    setTestHostPlatform('macos')
    const wrapper = mountSearch()
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'P', code: 'KeyP', metaKey: true, shiftKey: true }))
    await flushPromises()
    const input = wrapper.get('[data-ui="global-search.input"]')
    expect((input.element as HTMLInputElement).value).toBe('>')
    expect(document.activeElement).toBe(input.element)
    await input.setValue('>go to agents')
    await input.trigger('keydown', { key: 'Enter' })
    expect(useShellStore().activeView).toBe('agents')
    expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(false)
  })

  it('opens command mode on Ctrl+Shift+P outside macOS', async () => {
    setTestHostPlatform('linux')
    const wrapper = mountSearch()
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'P', code: 'KeyP', ctrlKey: true, shiftKey: true }))
    await flushPromises()
    expect((wrapper.get('[data-ui="global-search.input"]').element as HTMLInputElement).value).toBe('>')
  })

  it('opens Settings from command mode without a repository', async () => {
    const wrapper = mountSearch()
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue('>open settings')
    await wrapper.get('[data-ui="global-search.input"]').trigger('keydown', { key: 'Enter' })
    expect(useShellStore().activeView).toBe('settings')
  })

  it('opens the keyboard shortcuts modal from command mode', async () => {
    const wrapper = mountSearch()
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue('>show keyboard shortcuts')
    await wrapper.get('[data-ui="global-search.input"]').trigger('keydown', { key: 'Enter' })
    expect(useShellStore().shortcutsModalOpen).toBe(true)
  })

  it('returns to entity search when Cmd+K is pressed in command mode', async () => {
    setTestHostPlatform('macos')
    const wrapper = mountSearch()
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue('>fetch')
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', metaKey: true }))
    await flushPromises()
    expect((wrapper.get('[data-ui="global-search.input"]').element as HTMLInputElement).value).toBe('')
    expect(wrapper.get('[data-ui="global-search.input"]').attributes('aria-label')).toBe(GLOBAL_SEARCH_COPY.title)
  })

  it('keeps unavailable repository commands visible and inert', async () => {
    const wrapper = mountSearch()
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue('>fetch')
    const result = wrapper.get('[data-ui="global-search.result"]')
    expect(result.attributes('aria-disabled')).toBe('true')
    expect(result.text()).toContain(GLOBAL_SEARCH_COPY.sections.actions)
    await wrapper.get('[data-ui="global-search.input"]').trigger('keydown', { key: 'Enter' })
    await result.trigger('click')
    expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(true)

    useRepositoryStore().$patch({
      repoPath: '/remote', loadState: 'ready', refreshState: 'error',
      refreshError: { code: 'repository_not_in_session', message: 'Session lost' },
    })
    await flushPromises()
    expect(wrapper.get('[data-ui="global-search.result"]').attributes('aria-disabled')).toBe('true')
    expect(await useShellStore().requestRepositoryAction('fetch')).toBe(false)

    useRepositoryStore().$patch({
      refreshState: 'idle', refreshError: null,
      error: { code: 'repository_path_unavailable', message: 'Path missing' },
    })
    await flushPromises()
    expect(wrapper.get('[data-ui="global-search.result"]').attributes('aria-disabled')).toBe('true')
    expect(await useShellStore().requestRepositoryAction('fetch')).toBe(false)
  })

  it('keeps the palette open with an unavailable reason when repository controls never mount', async () => {
    useRepositoryStore().$patch({ repoPath: '/repo', loadState: 'ready' })
    const wrapper = mountSearch()
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue('>fetch')
    expect(wrapper.get('[data-ui="global-search.result"]').attributes('aria-disabled')).toBeUndefined()
    await wrapper.get('[data-ui="global-search.input"]').trigger('keydown', { key: 'Enter' })
    await flushPromises()
    expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(true)
    expect(wrapper.get('[data-ui="global-search.result"]').attributes('aria-disabled')).toBe('true')
    expect(wrapper.get('[data-ui="global-search.result"]').text()).toContain(GLOBAL_SEARCH_COPY.sections.actions)
  })

  it('opens Pull controls with a typed detached-branch state', async () => {
    useRepositoryStore().$patch({ repoPath: '/repo', loadState: 'ready', branchesLoaded: true })
    const shell = useShellStore()
    shell.navigate({ view: 'repository', surface: shell.repositorySurface })
    const stopSurface = registerRepositorySurface(shell, () => true)
    const controls = mount(GcRepositoryCommands, { attachTo: document.body })
    const wrapper = mountSearch()
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue('>pull')
    expect(wrapper.get('[data-ui="global-search.result"]').attributes('aria-disabled')).toBeUndefined()
    expect(controls.get('[data-ui="repo.command.pull"]').attributes('disabled')).toBeUndefined()
    await wrapper.get('[data-ui="global-search.result"]').trigger('click')
    await flushPromises()
    expect(controls.get('.command-panel').text()).toContain(REPOSITORY_COMMAND_COPY.pullDetached)
    expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(false)
    stopSurface()
  })

  it('opens the repository from Home after its path becomes unavailable', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: '/repo', loadState: 'ready' })
    const shell = useShellStore()
    const wrapper = mountSearch()
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue('>go to the repository')

    repository.$patch({
      loadState: 'error', error: { code: 'repository_path_unavailable', message: 'Path missing' },
    })
    await flushPromises()
    expect(shell.activeView).toBe('pullRequests')
    expect(wrapper.get('[data-ui="global-search.result"]').attributes('aria-disabled')).toBeUndefined()

    await wrapper.get('[data-ui="global-search.input"]').trigger('keydown', { key: 'Enter' })
    expect(shell.activeView).toBe('repository')
    expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(false)
  })

  it('opens the repository from Home after its remote session becomes unavailable', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: '/remote', loadState: 'ready' })
    const shell = useShellStore()
    const wrapper = mountSearch()
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue('>go to the repository')

    repository.$patch({
      refreshState: 'error', refreshError: { code: 'repository_not_in_session', message: 'Session lost' },
    })
    await flushPromises()
    expect(shell.activeView).toBe('pullRequests')
    expect(wrapper.get('[data-ui="global-search.result"]').attributes('aria-disabled')).toBeUndefined()

    await wrapper.get('[data-ui="global-search.result"]').trigger('click')
    expect(shell.activeView).toBe('repository')
    expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(false)
  })

  it('routes available repository commands to the current repository and graph for stash', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: '/repo', loadState: 'ready' })
    const shell = useShellStore()
    const stopSurface = registerRepositorySurface(shell, () => true)
    let branchRequests = 0
    let stashRequests = 0
    const stop = subscribeRepositoryPalette((owner, kind) => {
      if (owner !== shell) return
      if (kind === 'branch') branchRequests += 1
      if (kind === 'stash') stashRequests += 1
    })
    const wrapper = mountSearch()
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue('>new branch')
    await wrapper.get('[data-ui="global-search.input"]').trigger('keydown', { key: 'Enter' })
    await flushPromises()
    expect(branchRequests).toBe(1)
    shell.navigate({ view: 'settings', surface: 'pullRequests' })
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue('>stash')
    await wrapper.get('[data-ui="global-search.input"]').trigger('keydown', { key: 'Enter' })
    await flushPromises()
    expect(stashRequests).toBe(1)
    expect(shell.activeView).toBe('repository')
    expect(shell.repositorySurface).toBe('graph')
    stop()
    stopSurface()
  })

  it('disables Stash with a typed reason during a save and never queues it', async () => {
    useRepositoryStore().$patch({ repoPath: '/repo', loadState: 'ready' })
    const stash = useStashStore()
    stash.repoState('/repo').savePending = true
    const shell = useShellStore()
    const stopSurface = registerRepositorySurface(shell, () => true)
    let stashRequests = 0
    const stop = subscribeRepositoryPalette((owner, kind) => { if (owner === shell && kind === 'stash') stashRequests += 1 })
    const wrapper = mountSearch()
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue('>stash')
    const result = wrapper.get('[data-ui="global-search.result"]')
    expect(result.attributes('aria-disabled')).toBe('true')
    expect(result.text()).toContain(GLOBAL_SEARCH_COPY.sections.actions)
    await wrapper.get('[data-ui="global-search.input"]').trigger('keydown', { key: 'Enter' })
    await result.trigger('click')
    expect(stashRequests).toBe(0)
    expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(true)

    stash.repoState('/repo').savePending = false
    await flushPromises()
    expect(wrapper.get('[data-ui="global-search.result"]').attributes('aria-disabled')).toBeUndefined()
    expect(stashRequests).toBe(0)
    await wrapper.get('[data-ui="global-search.result"]').trigger('click')
    await flushPromises()
    expect(stashRequests).toBe(1)
    expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(false)
    stop()
    stopSurface()
  })

  it.each(['fetch', 'pull', 'push'] as const)('routes %s to the existing repository controls', async kind => {
    useRepositoryStore().$patch({ repoPath: '/repo', loadState: 'ready', branches: [main] })
    const shell = useShellStore()
    const stopSurface = registerRepositorySurface(shell, () => true)
    let requests = 0
    const stop = subscribeRepositoryPalette((owner, action) => { if (owner === shell && action === kind) requests += 1 })
    const wrapper = mountSearch()
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue(`>${kind}`)
    await wrapper.get('[data-ui="global-search.input"]').trigger('keydown', { key: 'Enter' })
    await flushPromises()
    expect(requests).toBe(1)
    stop()
    stopSurface()
  })

  it('disables Pull and Push with the busy reason while Fetch is pending and enables them afterwards', async () => {
    const repository = useRepositoryStore()
    repository.$patch({
      repoPath: '/repo', loadState: 'ready', branches: [main],
      status: { head: 'main', headSha: rootCommit.sha, detached: false, entries: [] },
    })
    commands.listRemotes.mockResolvedValue({ status: 'ok', data: [{ name: 'origin', sanitizedUrl: 'https://example.com/repo' }] })
    let finishFetch!: (result: { status: 'error'; error: { code: string; message: string } }) => void
    commands.fetchRemote.mockReturnValue(new Promise<{ status: 'error'; error: { code: string; message: string } }>(resolve => { finishFetch = resolve }))
    const shell = useShellStore()
    shell.navigate({ view: 'repository', surface: shell.repositorySurface })
    const stopSurface = registerRepositorySurface(shell, () => true)
    const controls = mount(GcRepositoryCommands, { attachTo: document.body })
    const wrapper = mountSearch()
    await controls.get('[data-ui="repo.options.fetch"]').trigger('click')
    await flushPromises()
    await controls.get('.command-panel form').trigger('submit')
    await flushPromises()
    expect(commands.fetchRemote).toHaveBeenCalledTimes(1)
    expect(controls.findAll('[data-ui="repo.command.pull"], [data-ui="repo.command.push"]')).toHaveLength(2)

    await open(wrapper)
    for (const kind of ['pull', 'push'] as const) {
      await wrapper.get('[data-ui="global-search.input"]').setValue(`>${kind}`)
      const result = wrapper.get('[data-ui="global-search.result"]')
      expect(result.attributes('aria-disabled')).toBe('true')
      expect(result.text()).toContain(GLOBAL_SEARCH_COPY.sections.actions)
      expect(controls.get(`[data-ui="repo.command.${kind}"]`).attributes('disabled')).toBeDefined()
      await wrapper.get('[data-ui="global-search.input"]').trigger('keydown', { key: 'Enter' })
      await result.trigger('click')
      expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(true)
      const panel = controls.find('.command-panel')
      if (panel.exists()) expect(panel.attributes('aria-label')).toBe(GLOBAL_SEARCH_COPY.commandActions.fetch)
    }

    finishFetch({ status: 'error', error: { code: 'git', message: 'Fetch refused' } })
    await flushPromises()
    for (const kind of ['pull', 'push'] as const) {
      await wrapper.get('[data-ui="global-search.input"]').setValue(`>${kind}`)
      expect(wrapper.get('[data-ui="global-search.result"]').attributes('aria-disabled')).toBeUndefined()
      expect(controls.get(`[data-ui="repo.command.${kind}"]`).attributes('disabled')).toBeUndefined()
    }
    stopSurface()
  })

  it('keeps the palette open with the busy reason when Fetch becomes busy during delivery', async () => {
    useRepositoryStore().$patch({ repoPath: '/repo', loadState: 'ready' })
    const shell = useShellStore()
    const busy = ref(false)
    const stopAvailability = registerRepositoryCommandAvailability(shell, () => busy.value ? 'busy' : null)
    const stopSurface = registerRepositorySurface(shell, () => true)
    let requests = 0
    const stop = subscribeRepositoryPalette((owner, kind) => { if (owner === shell && kind === 'fetch') requests += 1 })
    const wrapper = mountSearch()
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue('>fetch')
    wrapper.get('[data-ui="global-search.input"]').element.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))
    busy.value = true
    await flushPromises()
    expect(requests).toBe(0)
    expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(true)
    expect(wrapper.get('[data-ui="global-search.result"]').attributes('aria-disabled')).toBe('true')
    expect(wrapper.get('[data-ui="global-search.result"]').text()).toContain(GLOBAL_SEARCH_COPY.sections.actions)
    busy.value = false
    await flushPromises()
    expect(wrapper.get('[data-ui="global-search.result"]').attributes('aria-disabled')).toBeUndefined()
    stop()
    stopSurface()
    stopAvailability()
  })

  it('toggles density through settings only after settings load', async () => {
    const settings = useSettingsStore()
    const save = vi.spyOn(settings, 'setDensity').mockResolvedValue(true)
    const wrapper = mountSearch()
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue('>toggle density')
    expect(wrapper.get('[data-ui="global-search.result"]').attributes('aria-disabled')).toBe('true')
    settings.loaded = true
    await flushPromises()
    expect(wrapper.get('[data-ui="global-search.result"]').attributes('aria-disabled')).toBeUndefined()
    await wrapper.get('[data-ui="global-search.input"]').trigger('keydown', { key: 'Enter' })
    expect(save).toHaveBeenCalledWith('spacious')
  })

  it('shows escaped bidi controls in recent repository results and opens the original path', async () => {
    const controls = ['\u061c', '\u200e', '\u200f', '\u202a', '\u202b', '\u202c', '\u202d', '\u202e', '\u2066', '\u2067', '\u2068', '\u2069']
    const path = `/qa/${controls.join('')}evil`
    const escaped = '\\u061C\\u200E\\u200F\\u202A\\u202B\\u202C\\u202D\\u202E\\u2066\\u2067\\u2068\\u2069'
    useRecentRepositories().recordRepository(path)
    const repository = useRepositoryStore()
    const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue({ status: 'ready' })
    const wrapper = mountSearch()
    await open(wrapper)

    const result = wrapper.find('[data-ui="global-search.result"]')
    expect(result.find('.overflow-hidden').text()).toBe(`${escaped}evil`)
    expect(result.find('.truncate').text()).toBe(`/qa/${escaped}evil`)
    for (const control of controls) expect(result.text()).not.toContain(control)

    await result.trigger('click')
    await flushPromises()
    const opened = useWorkspaceStore().repositoryTabFor(path)
    expect(opened).not.toBeNull()
    expect(load).toHaveBeenCalledWith(path, opened?.id)
  })

  it('inherits a responsive class onto its root element instead of dropping it', () => {
    const wrapper = mount(GcGlobalSearch, {
      attrs: { class: 'hidden lg:flex' },
      global: { stubs: { teleport: true } },
    })
    expect(wrapper.classes()).toEqual(expect.arrayContaining(['hidden', 'lg:flex']))
  })

  it('keeps an accessible icon trigger that opens and focuses search when its visible label is hidden', async () => {
    const wrapper = mountSearch()
    const trigger = wrapper.get('[data-ui="global-search.trigger"]')
    expect(trigger.attributes('aria-label')).toBe(GLOBAL_SEARCH_COPY.title)
    expect(trigger.classes()).not.toContain('hidden')
    expect(trigger.get('span').classes()).toContain('hidden')
    await trigger.trigger('click')
    await flushPromises()
    await wrapper.vm.$nextTick()
    expect(document.activeElement).toBe(wrapper.get('[data-ui="global-search.input"]').element)
    await wrapper.get('[data-ui="global-search.body"]').trigger('keydown', { key: 'Escape' })
    expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(false)
  })

  it('opens and focuses the query input on Cmd+K from anywhere', async () => {
    setTestHostPlatform('macos')
    const wrapper = mountSearch()
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', metaKey: true }))
    await flushPromises()
    await wrapper.vm.$nextTick()
    const input = wrapper.get('[data-ui="global-search.input"]').element as HTMLInputElement
    expect(document.activeElement).toBe(input)
  })

  it('opens from an editor when the global search chord is pressed', async () => {
    setTestHostPlatform('macos')
    const wrapper = mountSearch()
    const editor = document.createElement('textarea')
    document.body.append(editor)
    editor.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', metaKey: true, bubbles: true }))
    await flushPromises()
    expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(true)
  })

  it('opens on Ctrl+K via the shared keyboard shortcut registry', async () => {
    setTestHostPlatform('linux')
    const wrapper = mountSearch()
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', ctrlKey: true }))
    await flushPromises()
    await wrapper.vm.$nextTick()
    expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(true)
  })

  it('filters repositories, branches/tags and pull requests by query', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: '/repo', branches: [main, topic] })
    useRecentRepositories().recordRepository('/other-repo', 1)
    usePullRequestInboxStore().pages.authored = inboxPage('authored', [pullRequest])
    const wrapper = mountSearch()
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue('topic')
    const results = wrapper.findAll('[data-ui="global-search.result"]')
    expect(results).toHaveLength(2)
    expect(wrapper.text()).toContain('topic')
    expect(wrapper.text()).not.toContain('other-repo')
    await wrapper.get('[data-ui="global-search.input"]').setValue('search')
    expect(wrapper.findAll('[data-ui="global-search.result"]')).toHaveLength(1)
    expect(wrapper.text()).toContain('#42')
  })

  it('activates a branch row on Enter the same way the sidebar row does', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: '/repo', branches: [main, topic], commitGraph: [], indexedCommits: [] })
    const wrapper = mountSearch()
    await open(wrapper)
    await wrapper.get('[data-ui="global-search.input"]').setValue('topic')
    await wrapper.get('[data-ui="global-search.input"]').trigger('keydown', { key: 'Enter' })
    expect(repository.selectedSha).toBe(topic.targetSha)
    expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(false)
  })

  it('activates the arrowed result on Enter when another result was active first', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: '/repo', branches: [main, topic], commitGraph: [], indexedCommits: [] })
    const wrapper = mountSearch(false)
    await open(wrapper)
    const body = new DOMWrapper(document.body)
    const results = body.findAll('[data-ui="global-search.result"]')
    expect(results).toHaveLength(2)
    expect(results[0]?.attributes('aria-selected')).toBe('true')
    expect(results[1]?.attributes('aria-selected')).toBe('false')

    await body.get('[data-ui="global-search.input"]').trigger('keydown', { key: 'ArrowDown' })
    expect(results[1]?.attributes('aria-selected')).toBe('true')
    await body.get('[data-ui="global-search.input"]').trigger('keydown', { key: 'Enter' })

    expect(repository.selectedSha).toBe(topic.targetSha)
    expect(body.find('[data-ui="global-search.input"]').exists()).toBe(false)
  })

  it('NGG-1660 exposes the combobox and listbox pattern with the active option announced', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: '/repo', branches: [main, topic], commitGraph: [], indexedCommits: [] })
    const wrapper = mountSearch(false)
    await open(wrapper)
    const body = new DOMWrapper(document.body)
    const input = body.get('[data-ui="global-search.input"]')
    const listbox = body.get('[role="listbox"]')
    const options = body.findAll('[role="option"]')
    expect(options.length).toBeGreaterThan(1)
    expect(options).toHaveLength(body.findAll('[data-ui="global-search.result"]').length)
    expect(body.findAll('button[aria-selected]')).toHaveLength(0)
    expect(input.attributes('role')).toBe('combobox')
    expect(input.attributes('aria-expanded')).toBe('true')
    expect(input.attributes('aria-autocomplete')).toBe('list')
    expect(input.attributes('aria-controls')).toBe(listbox.attributes('id'))
    expect(new Set(options.map((option) => option.attributes('id'))).size).toBe(options.length)
    expect(input.attributes('aria-activedescendant')).toBe(options[0]?.attributes('id'))
    await input.trigger('keydown', { key: 'ArrowDown' })
    expect(input.attributes('aria-activedescendant')).toBe(options[1]?.attributes('id'))
    expect(options[1]?.attributes('aria-selected')).toBe('true')
  })

  it('NGG-1660 collapses the combobox when nothing matches', async () => {
    const wrapper = mountSearch()
    await open(wrapper)
    const input = wrapper.get('[data-ui="global-search.input"]')
    expect(input.attributes('aria-expanded')).toBe('false')
    expect(input.attributes('aria-controls')).toBeUndefined()
    expect(input.attributes('aria-activedescendant')).toBeUndefined()
    expect(wrapper.find('[role="listbox"]').exists()).toBe(false)
  })

  it.each(['settings', 'pullRequests', 'review'] as const)(
    'returns to the owning repository history from %s before selecting a ref', async (view) => {
      const workspace = useWorkspaceStore()
      const owner = workspace.openRepositoryTab('/repo')
      const repository = useRepositoryStore()
      repository.$patch({ repoPath: '/repo', loadState: 'ready', branches: [main, topic] })
      workspace.setRepositoryView(owner, {
        surface: 'changes', search: 'old filter', graphReveal: null,
        workingPath: null, workingRowKey: null, diffClosed: true,
        explorerWidth: 200, inspectorWidth: 200, diffHeight: 200,
        explorerQuery: '', graphScrollAnchor: null, diffScrollTop: 0, diffScrollLeft: 0,
        explorerCollapsed: false, inspectorCollapsed: false, focused: true,
      })
      const shell = useShellStore()
      if (view === 'review') {
        workspace.openReviewTab({ connectionId: 'github', remoteId: 'origin', fullPath: 'owner/repo', number: 42 }, 'Review')
        expect(workspace.activeTabId).not.toBe(owner)
      }
      shell.managingWorktrees = true
      shell.navigate({ view, surface: 'conflicts' })
      const wrapper = mountSearch()
      await open(wrapper)
      await wrapper.get('[data-ui="global-search.input"]').setValue('topic')
      expect(wrapper.findAll('[data-ui="global-search.result"]')).toHaveLength(1)
      await wrapper.get('[data-ui="global-search.input"]').trigger('keydown', { key: 'Enter' })
      expect(workspace.activeTabId).toBe(owner)
      expect(repository.activeTabId).toBe(owner)
      expect(shell.activeView).toBe('repository')
      expect(shell.repositorySurface).toBe('graph')
      expect(shell.managingWorktrees).toBe(false)
      expect(workspace.commitRevealRequest).toEqual({
        tabId: owner, repoPath: '/repo', sha: topic.targetSha, loadGeneration: repository.loadGeneration,
      })
      expect(repository.selectedSha).toBe(topic.targetSha)
    },
  )

  it('closes on Escape', async () => {
    const wrapper = mountSearch()
    await open(wrapper)
    expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(true)
    await wrapper.get('[data-ui="global-search.body"]').trigger('keydown', { key: 'Escape' })
    expect(wrapper.find('[data-ui="global-search.input"]').exists()).toBe(false)
  })

  it('shows "No matches" when nothing is loaded', async () => {
    const wrapper = mountSearch()
    await open(wrapper)
    expect(wrapper.get('[data-ui="global-search.empty"]').text()).toBe(GLOBAL_SEARCH_COPY.noMatches)
  })
})
