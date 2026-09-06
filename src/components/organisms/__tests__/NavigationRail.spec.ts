import { enableAutoUnmount, flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import { open } from '@tauri-apps/plugin-dialog'

import App from '@/App.vue'
import DashboardView from '@/components/views/DashboardView.vue'
import RepositoryView from '@/components/views/RepositoryView.vue'
import PullRequestsView from '@/components/views/PullRequestsView.vue'
import AgentsView from '@/components/views/AgentsView.vue'
import RailItem from '@/components/molecules/RailItem.vue'
import NavigationRail from '@/components/organisms/NavigationRail.vue'
import StatusBar from '@/components/organisms/StatusBar.vue'
import TopBar from '@/components/organisms/TopBar.vue'
import { SHELL_COPY } from '@/constants/copy'
import { RAIL_DESTINATIONS } from '@/constants/shell'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'

vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn() }))

enableAutoUnmount(afterEach)
afterEach(() => { vi.restoreAllMocks() })

describe('NavigationRail', () => {
  it('renders configured destinations and marks the active page', async () => {
    const pinia = createPinia()
    const repository = useRepositoryStore(pinia)
    const shell = useShellStore(pinia)
    const wrapper = mount(NavigationRail, { global: { plugins: [pinia] } })
    const destinations = wrapper.findAllComponents(RailItem)

    expect(destinations.length).toBeGreaterThan(0)
    expect(destinations).toHaveLength(RAIL_DESTINATIONS.length)
    expect(wrapper.findAll('[aria-current="page"]')).toHaveLength(1)
    for (const destination of destinations) {
      expect(destination.get('button').element.disabled).toBe(destination.props('label') !== SHELL_COPY.home)
      expect(destination.attributes('aria-current')).toBe(
        destination.props('label') === SHELL_COPY[shell.activeView] ? 'page' : undefined,
      )
    }

    repository.repoPath = '/repository'
    await nextTick()
    for (const destination of destinations) {
      expect(destination.get('button').element.disabled).toBe(false)
      await destination.get('button').trigger('click')
      expect(destination.attributes('aria-current')).toBe('page')
      expect(wrapper.findAll('[aria-current="page"]')).toHaveLength(1)
      expect(SHELL_COPY[shell.activeView]).toBe(destination.props('label'))
    }
  })

  it('navigates the mounted shell regions and returns to the Dashboard', async () => {
    const pinia = createPinia()
    const repository = useRepositoryStore(pinia)
    repository.repoPath = '/repository'
    const wrapper = mount(App, {
      global: {
        plugins: [pinia],
        stubs: { GcRebasePanel: true, GcDiffViewer: true, GcRepositoryStatusPanel: true, GcWorktreeManager: true },
      },
    })
    const views = { home: DashboardView, repository: RepositoryView, pullRequests: PullRequestsView, agents: AgentsView }
    const header = wrapper.getComponent(TopBar).element
    const footer = wrapper.getComponent(StatusBar).element
    const destinations = wrapper.findAllComponents(RailItem)
    expect(destinations).toHaveLength(RAIL_DESTINATIONS.length)
    expect(destinations.length).toBeGreaterThan(0)
    expect(wrapper.findAll('main')).toHaveLength(1)
    expect(wrapper.findAllComponents(TopBar)).toHaveLength(1)
    expect(wrapper.findAllComponents(StatusBar)).toHaveLength(1)
    for (const destination of RAIL_DESTINATIONS) {
      const item = destinations.find((candidate: VueWrapper<InstanceType<typeof RailItem>>) => candidate.props('label') === SHELL_COPY[destination.view])
      expect(item).toBeDefined()
      await item!.get('button').trigger('click')
      expect(wrapper.get('main').findComponent(views[destination.view]).exists()).toBe(true)
      expect(wrapper.findAll('[aria-current="page"]')).toHaveLength(1)
      expect(wrapper.getComponent(TopBar).element).toBe(header)
      expect(wrapper.getComponent(StatusBar).element).toBe(footer)
    }
    const home = destinations.find((candidate: VueWrapper<InstanceType<typeof RailItem>>) => candidate.props('label') === SHELL_COPY.home)
    expect(home).toBeDefined()
    await home!.get('button').trigger('click')
    expect(wrapper.get('main').findComponent(DashboardView).exists()).toBe(true)
    expect(wrapper.get('main').findComponent(RepositoryView).exists()).toBe(false)
  })

  it('opens a repository from the top bar and updates the main and status regions', async () => {
    const pinia = createPinia()
    const repository = useRepositoryStore(pinia)
    vi.mocked(open).mockResolvedValue('/selected-repository')
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async (path: string) => {
      repository.$patch({
        repoPath: path,
        loadState: 'ready',
        status: { head: 'main', headSha: null, detached: false, entries: [] },
      })
    })
    const wrapper = mount(App, {
      global: {
        plugins: [pinia],
        stubs: { GcRebasePanel: true, GcDiffViewer: true, GcRepositoryStatusPanel: true, GcWorktreeManager: true },
      },
    })
    const buttons = wrapper.getComponent(TopBar).findAll('button')
    expect(buttons.length).toBeGreaterThan(0)
    const openButton = buttons.find((button) => button.text().includes(SHELL_COPY.open))
    expect(openButton).toBeDefined()
    await openButton!.trigger('click')
    await flushPromises()
    expect(open).toHaveBeenCalledWith({ directory: true, multiple: false })
    const tab = useWorkspaceStore(pinia).repositoryTabFor('/selected-repository')
    expect(tab).not.toBeNull()
    expect(load).toHaveBeenCalledWith('/selected-repository', tab?.id)
    expect(wrapper.get('main').findComponent(RepositoryView).exists()).toBe(true)
    expect(wrapper.getComponent(StatusBar).text()).toContain('main')
    expect(wrapper.getComponent(StatusBar).text()).toContain(SHELL_COPY.clean)
    expect(wrapper.getComponent(StatusBar).text()).toContain(SHELL_COPY.encoding)
    const cloneButton = buttons.find((button) => button.text().includes(SHELL_COPY.clone))
    expect(cloneButton).toBeDefined()
    expect(cloneButton!.element.disabled).toBe(true)
  })
})
