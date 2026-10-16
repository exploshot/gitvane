import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { enableAutoUnmount, flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import App from '@/App.vue'
import GcDashboardView from '@/components/views/GcDashboardView.vue'
import GcAgentsView from '@/components/views/GcAgentsView.vue'
import GcRepositoryView from '@/components/views/GcRepositoryView.vue'
import GcPullRequestsView from '@/components/views/GcPullRequestsView.vue'
import GcRailItem from '@/components/molecules/GcRailItem.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcNavigationRail from '@/components/organisms/GcNavigationRail.vue'
import GcStatusBar from '@/components/organisms/GcStatusBar.vue'
import GcTopBar from '@/components/organisms/GcTopBar.vue'
import GcAppShell from '@/components/templates/GcAppShell.vue'
import { SHELL_COPY } from '@/constants/copy'
import { PROVIDER_COPY } from '@/constants/providers'
import { SETTINGS_COPY } from '@/constants/settings'
import {
  MACOS_PLATFORM_TOKENS,
  MIN_HIT_TARGET_CLASSES,
  NAVIGATION_RAIL_BASE_TOP_INSET_CLASS,
  NAVIGATION_RAIL_TOP_INSET_CLASS,
  RAIL_DESTINATIONS,
} from '@/constants/shell'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import { useProvidersStore } from '@/stores/providers'
import { commands } from '@/types/generated/bindings'

const TAURI_PLATFORM_ENV = 'TAURI_ENV_PLATFORM'
const USER_AGENT_DATA_PROPERTY = 'userAgentData'
const KNOWN_PLATFORM_TOKENS = ['darwin', 'macos', 'windows', 'linux', 'android', 'ios']
const NON_MACOS_PLATFORMS = KNOWN_PLATFORM_TOKENS.filter((token) => !MACOS_PLATFORM_TOKENS.includes(token))
const RUNTIME_MACOS_PLATFORM = 'macOS'
const RUNTIME_WINDOWS_PLATFORM = 'Windows'
const TOKENS_PATH = 'src/styles/tokens.css'
const TAURI_CONFIG_PATH = 'src-tauri/tauri.conf.json'
const MAIN_WINDOW_LABEL = 'main'
const TOP_INSET_CLASS_PREFIX = 'pt-gc-'
const RAIL_WIDTH_CLASS_PREFIX = 'w-gc-'
const TRAFFIC_LIGHT_BUTTON_SIZE_PX = 14
const TRAFFIC_LIGHT_BUTTON_PITCH_PX = 20
const TRAFFIC_LIGHT_BUTTON_COUNT = 3
const SHIPPED_RAIL_VIEWS = ['home', 'repository', 'pullRequests', 'agents'] as const

type WindowConfig = { label: string; trafficLightPosition?: { x: number; y: number } }
type TauriConfig = { app: { windows: WindowConfig[] } }

enableAutoUnmount(afterEach)
afterEach(() => {
  vi.restoreAllMocks()
  vi.unstubAllEnvs()
  Reflect.deleteProperty(navigator, USER_AGENT_DATA_PROPERTY)
})

function stubRuntimePlatform(platform: string): void {
  Object.defineProperty(navigator, USER_AGENT_DATA_PROPERTY, { value: { platform }, configurable: true })
}

function readRepositoryFile(path: string): string {
  return readFileSync(resolve(process.cwd(), path), 'utf8')
}

function tokenPixels(token: string): number {
  const match = new RegExp(`--gc-size-${token}:\\s*(\\d+(?:\\.\\d+)?)px`).exec(readRepositoryFile(TOKENS_PATH))
  if (match === null || match[1] === undefined) throw new Error(`Missing --gc-size-${token} in ${TOKENS_PATH}`)
  return Number(match[1])
}

function classToken(classes: string[], prefix: string): string {
  const matches = classes.filter((candidate) => candidate.startsWith(prefix))
  const token = matches[0]
  if (matches.length !== 1 || token === undefined) throw new Error(`Expected exactly one ${prefix}* class in ${classes.join(' ')}`)
  return token.slice(prefix.length)
}

function railClasses(): string[] {
  return mount(GcNavigationRail, { global: { plugins: [createPinia()] } }).get('nav').classes()
}

function railTopInsetClasses(platform: string): string[] {
  vi.stubEnv(TAURI_PLATFORM_ENV, platform)
  return railClasses()
}

function trafficLightPosition(): { x: number; y: number } {
  const config = JSON.parse(readRepositoryFile(TAURI_CONFIG_PATH)) as TauriConfig
  const position = config.app.windows.find(({ label }) => label === MAIN_WINDOW_LABEL)?.trafficLightPosition
  if (position === undefined) throw new Error(`Missing traffic light position in ${TAURI_CONFIG_PATH}`)
  return position
}

describe('GcNavigationRail', () => {
  it('renders configured destinations and marks the active page', async () => {
    const pinia = createPinia()
    const repository = useRepositoryStore(pinia)
    const shell = useShellStore(pinia)
    const wrapper = mount(GcNavigationRail, { global: { plugins: [pinia] } })
    const destinations = wrapper.findAllComponents(GcRailItem)

    expect(destinations.length).toBeGreaterThan(0)
    expect(destinations).toHaveLength(RAIL_DESTINATIONS.length)
    expect(wrapper.findAll('[aria-current="page"]')).toHaveLength(1)
    for (const [index, destination] of destinations.entries()) {
      const view = RAIL_DESTINATIONS[index]!.view
      expect(destination.get('button').element.disabled).toBe(view !== 'home' && view !== 'pullRequests')
      expect(destination.get('button').attributes('aria-label')).toBe(destination.props('label'))
      expect(destination.get('button').text()).toBe(destination.props('label'))
      expect(destination.get('button').attributes('aria-current')).toBe(view === shell.activeView ? 'page' : undefined)
    }

    repository.repoPath = '/repository'
    repository.loadState = 'ready'
    useWorkspaceStore(pinia).openRepositoryTab('/repository')
    await nextTick()
    for (const [index, destination] of destinations.entries()) {
      const view = RAIL_DESTINATIONS[index]!.view
      expect(destination.get('button').element.disabled).toBe(false)
      await destination.get('button').trigger('click')
      expect(destination.get('button').attributes('aria-current')).toBe('page')
      expect(wrapper.findAll('[aria-current="page"]')).toHaveLength(1)
      expect(shell.activeView).toBe(view)
    }
  })

  it('hides unavailable destinations and removes the duplicate rail search', () => {
    const wrapper = mount(GcNavigationRail, { global: { plugins: [createPinia()] } })

    expect(RAIL_DESTINATIONS.map(({ view }) => view)).toEqual(SHIPPED_RAIL_VIEWS)
    expect(wrapper.text()).not.toContain('Coming soon')
    const icons = wrapper.findAllComponents(GcIcon)
    expect(icons.length).toBeGreaterThan(0)
    expect(icons.some(icon => icon.props('name') === 'search')).toBe(false)
  })

  it('shows the connected provider login and opens its accounts settings section', async () => {
    const pinia = createPinia()
    const providers = useProvidersStore(pinia)
    providers.accounts = [{
      connectionId: 'conn-1', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'exploshot',
      apiOrigin: 'https://api.github.com:443', webOrigin: 'https://github.com:443', serverVersion: null,
      providerAccountId: 'provider_account:1',
    }]
    const shell = useShellStore(pinia)
    const wrapper = mount(GcNavigationRail, { global: { plugins: [pinia] } })
    const avatar = wrapper.get('[aria-label="exploshot"][role="img"]')
    const accountMenu = wrapper.get('[data-ui="menu-button.trigger"]')

    expect(avatar.text()).toBe('EX')
    expect(avatar.attributes('aria-label')).toBe('exploshot')
    expect(accountMenu.attributes('aria-label')).toBe(PROVIDER_COPY.accountMenuFor('exploshot'))
    await accountMenu.trigger('click')
    const panel = document.querySelector<HTMLElement>('[data-ui="menu-button.panel"]')
    if (panel === null) throw new Error('account menu panel is not rendered')
    expect(panel.classList.contains('gc-surface--menu')).toBe(true)
    expect(panel.querySelector('[role="presentation"]')?.textContent).toContain('exploshot')
    expect(panel.querySelectorAll('[role="menuitem"]').length).toBeGreaterThan(0)
    expect(document.body.textContent).toContain('exploshot')
    const manage = Array.from(document.body.querySelectorAll('button')).find(button => button.textContent?.includes(PROVIDER_COPY.manageAccounts))
    expect(manage).toBeDefined()
    manage?.click()
    expect(shell.activeView).toBe('settings')
    expect(shell.settingsSection).toBe('accounts')
  })

  it('NGG-1676 gives the feedback and settings buttons a 24 px hit target', () => {
    const wrapper = mount(GcNavigationRail, { global: { plugins: [createPinia()] } })
    const targets = [wrapper.get('[data-ui="feedback.open"]'), wrapper.get(`[aria-label="${SETTINGS_COPY.open}"]`)]
    expect(targets).toHaveLength(2)
    for (const target of targets) expect(target.classes()).toEqual(expect.arrayContaining(MIN_HIT_TARGET_CLASSES.split(' ')))
    expect(MIN_HIT_TARGET_CLASSES).toContain('h-gc-24')
    expect(MIN_HIT_TARGET_CLASSES).toContain('w-gc-24')
  })

  it('labels the empty avatar menu as disconnected', () => {
    const wrapper = mount(GcNavigationRail, { global: { plugins: [createPinia()] } })
    const avatar = wrapper.get(`[aria-label="${PROVIDER_COPY.accountMenu}"][role="img"]`)
    const accountMenu = wrapper.get('[data-ui="menu-button.trigger"]')

    expect(avatar.attributes('aria-label')).toBe(PROVIDER_COPY.accountMenu)
    expect(accountMenu.attributes('aria-label')).toBe(PROVIDER_COPY.accountMenu)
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
    const views = { home: GcDashboardView, repository: GcRepositoryView, pullRequests: GcPullRequestsView, agents: GcAgentsView }
    const header = wrapper.getComponent(GcTopBar).element
    const footer = wrapper.getComponent(GcStatusBar).element
    const rail = wrapper.getComponent(GcNavigationRail).element
    const destinations = wrapper.findAllComponents(GcRailItem)
    expect(destinations).toHaveLength(RAIL_DESTINATIONS.length)
    expect(destinations.length).toBeGreaterThan(0)
    expect(wrapper.findAll('main')).toHaveLength(1)
    expect(wrapper.findAllComponents(GcTopBar)).toHaveLength(1)
    expect(wrapper.findAllComponents(GcStatusBar)).toHaveLength(1)
    for (const [index, destination] of RAIL_DESTINATIONS.entries()) {
      const item: VueWrapper<InstanceType<typeof GcRailItem>> | undefined = destinations[index]
      expect(item).toBeDefined()
      await item!.get('button').trigger('click')
      expect(wrapper.get('main').findComponent(views[destination.view]).exists()).toBe(true)
      expect(wrapper.getComponent(GcNavigationRail).findAll('[aria-current="page"]')).toHaveLength(1)
      expect(wrapper.getComponent(GcTopBar).element).toBe(header)
      expect(wrapper.getComponent(GcStatusBar).element).toBe(footer)
      expect(wrapper.getComponent(GcNavigationRail).element).toBe(rail)
      if (destination.view === 'pullRequests') {
        const pullRequests = wrapper.getComponent(GcPullRequestsView)
        expect(pullRequests.get('h1').text()).toBe(PROVIDER_COPY.title)
        expect(pullRequests.find('.provider-content').exists()).toBe(true)
        expect(wrapper.get('main').classes()).not.toContain('shell-scroll')
      } else {
        expect(wrapper.findAll('[data-ui="workspace.toolbar"]')).toHaveLength(0)
        expect(wrapper.get('main').classes().includes('shell-scroll')).toBe(destination.view === 'agents')
      }
      const inactiveViews = Object.entries(views).filter(([name]) => name !== destination.view)
      expect(inactiveViews.length).toBeGreaterThan(0)
      for (const [, component] of inactiveViews) expect(wrapper.findComponent(component).exists()).toBe(false)
    }
    const home = destinations.find((candidate: VueWrapper<InstanceType<typeof GcRailItem>>) => candidate.props('label') === SHELL_COPY.home)
    expect(home).toBeDefined()
    await home!.get('button').trigger('click')
    expect(wrapper.get('main').findComponent(GcDashboardView).exists()).toBe(true)
    expect(wrapper.get('main').findComponent(GcRepositoryView).exists()).toBe(false)
  })

  it('opens a repository from the top bar and updates the main and status regions', async () => {
    const pinia = createPinia()
    const repository = useRepositoryStore(pinia)
    const openRepository = vi.spyOn(commands, 'openRepository').mockResolvedValue({ status: 'ok', data: { kind: 'local', path: '/selected-repository' } })
    vi.spyOn(commands, 'listRepositoryGrants').mockResolvedValue({ status: 'ok', data: { grants: [], unreadableCount: 0 } })
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async (path: string) => {
      repository.$patch({
        repoPath: path,
        loadState: 'ready',
        status: { head: 'main', headSha: null, detached: false, entries: [] },
      })
      return { status: 'ready' }
    })
    const wrapper = mount(App, {
      global: {
        plugins: [pinia],
        stubs: { GcRebasePanel: true, GcDiffViewer: true, GcRepositoryStatusPanel: true, GcWorktreeManager: true },
      },
    })
    const buttons = wrapper.getComponent(GcTopBar).findAll('button')
    expect(buttons.length).toBeGreaterThan(0)
    const openButton = buttons.find((button) => button.attributes('data-ui') === 'repo-source.open')
    expect(openButton).toBeDefined()
    await openButton!.trigger('click')
    await flushPromises()
    expect(openRepository).toHaveBeenCalledTimes(1)
    const tab = useWorkspaceStore(pinia).repositoryTabFor('/selected-repository')
    expect(tab).not.toBeNull()
    expect(load).toHaveBeenCalledWith('/selected-repository', tab?.id, true)
    expect(wrapper.get('main').findComponent(GcRepositoryView).exists()).toBe(true)
    expect(wrapper.getComponent(GcStatusBar).text()).toContain('main')
    expect(wrapper.getComponent(GcStatusBar).text()).toContain(SHELL_COPY.clean)
    expect(wrapper.getComponent(GcStatusBar).text()).toContain(SHELL_COPY.encoding)
    // see NGG-244: Clone now lives inside GcMenuButton's dropdown panel,
    // teleported to document.body once opened - it is no longer a
    // top-level topbar button findable via GcTopBar's own findAll('button').
    const menuTrigger = wrapper.getComponent(GcTopBar).get('[data-ui="repo-source.group"] [data-ui="menu-button.trigger"]')
    await menuTrigger.trigger('click')
    await nextTick()
    const cloneButton = document.querySelector<HTMLButtonElement>('[data-ui="repo-source.clone"]')
    expect(cloneButton).not.toBeNull()
    expect(cloneButton?.disabled).toBe(false)
    cloneButton?.click()
    await nextTick()
    expect(document.querySelector('[data-ui="clone-modal.body"]')).not.toBeNull()
  })
})

describe('navigation rail top inset', () => {
  it('reserves the traffic light inset on macOS hosts and drops it everywhere else', () => {
    expect(MACOS_PLATFORM_TOKENS.length).toBeGreaterThan(0)
    expect(NON_MACOS_PLATFORMS.length).toBeGreaterThan(0)
    for (const platform of MACOS_PLATFORM_TOKENS) {
      const classes = railTopInsetClasses(platform)
      expect(classes).toContain(NAVIGATION_RAIL_TOP_INSET_CLASS)
      expect(classes).not.toContain(NAVIGATION_RAIL_BASE_TOP_INSET_CLASS)
    }
    for (const platform of NON_MACOS_PLATFORMS) {
      const classes = railTopInsetClasses(platform)
      expect(classes).toContain(NAVIGATION_RAIL_BASE_TOP_INSET_CLASS)
      expect(classes).not.toContain(NAVIGATION_RAIL_TOP_INSET_CLASS)
    }
  })

  it('reserves the inset when neither the runtime nor the build names a platform', () => {
    expect(import.meta.env.TAURI_ENV_PLATFORM).toBeUndefined()
    expect(navigator.userAgentData).toBeUndefined()
    const classes = railClasses()
    expect(classes).toContain(NAVIGATION_RAIL_TOP_INSET_CLASS)
    expect(classes).not.toContain(NAVIGATION_RAIL_BASE_TOP_INSET_CLASS)
  })

  it('lets the runtime platform outrank a build-time platform in both directions', () => {
    const buildMacOs = MACOS_PLATFORM_TOKENS[0]
    const buildOther = NON_MACOS_PLATFORMS[0]
    if (buildMacOs === undefined || buildOther === undefined) throw new Error('Missing platform fixture')

    stubRuntimePlatform(RUNTIME_WINDOWS_PLATFORM)
    const overriddenMacOs = railTopInsetClasses(buildMacOs)
    expect(overriddenMacOs).toContain(NAVIGATION_RAIL_BASE_TOP_INSET_CLASS)
    expect(overriddenMacOs).not.toContain(NAVIGATION_RAIL_TOP_INSET_CLASS)

    stubRuntimePlatform(RUNTIME_MACOS_PLATFORM)
    const overriddenOther = railTopInsetClasses(buildOther)
    expect(overriddenOther).toContain(NAVIGATION_RAIL_TOP_INSET_CLASS)
    expect(overriddenOther).not.toContain(NAVIGATION_RAIL_BASE_TOP_INSET_CLASS)
  })

  it('keeps the traffic lights in the titlebar above the rail content', () => {
    const macos = MACOS_PLATFORM_TOKENS[0]
    if (macos === undefined) throw new Error('Missing macOS platform token')
    const topInsetPx = tokenPixels(classToken(railTopInsetClasses(macos), TOP_INSET_CLASS_PREFIX))
    const railColumn = mount(GcAppShell).get('.shell-rail').element
    if (railColumn === null) throw new Error('Missing rail column in GcAppShell')
    const railWidthPx = tokenPixels(classToken(Array.from(railColumn.classList), RAIL_WIDTH_CLASS_PREFIX))
    const position = trafficLightPosition()
    const groupWidthPx = (TRAFFIC_LIGHT_BUTTON_COUNT - 1) * TRAFFIC_LIGHT_BUTTON_PITCH_PX + TRAFFIC_LIGHT_BUTTON_SIZE_PX

    expect(topInsetPx).toBeGreaterThan(0)
    expect(railWidthPx).toBeGreaterThan(0)
    expect(position.x + groupWidthPx).toBeLessThanOrEqual(railWidthPx)
    const titlebarToken = /--gc-shell-topbar-height:\s*var\(--gc-size-(\d+)\)/.exec(readRepositoryFile(TOKENS_PATH))?.[1]
    if (titlebarToken === undefined) throw new Error('Missing titlebar height token')
    expect(position.y + TRAFFIC_LIGHT_BUTTON_SIZE_PX).toBeLessThanOrEqual(tokenPixels(titlebarToken))
    expect(position.y + TRAFFIC_LIGHT_BUTTON_SIZE_PX).toBeLessThan(tokenPixels(titlebarToken) + topInsetPx)
  })
})
