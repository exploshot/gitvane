import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { DOMWrapper, enableAutoUnmount, flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { parse as parseCss } from 'postcss'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import { setTestHostPlatform } from '@/tests/support/hostPlatform'

import GcWorkspaceTabs from '@/components/organisms/GcWorkspaceTabs.vue'
import { REPOSITORY_COPY } from '@/constants/copy'
import { CLOSE_TAB_SHORTCUT, NEW_TAB_SHORTCUT } from '@/constants/keyboardShortcuts'
import { DENSITY_OPTIONS } from '@/constants/settings'
import {
  CLASS_SEPARATOR,
  CLOSED_TAB_COUNT_DELTA,
  NEXT_TAB_OFFSET,
  PREVIOUS_TAB_OFFSET,
  UNAVAILABLE_TAB_DIM_CLASS,
  WORKSPACE_TAB_COPY,
  WORKSPACE_TAB_STRIP_CLASSES,
  WORKSPACE_TAB_SURFACE_CLASSES,
} from '@/constants/workspace'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useMessagesStore } from '@/stores/messages'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import { commands } from '@/types/generated/bindings'
import { REMOTE_STAGING_JOB_FIXTURE } from '@/tests/fixtures/remoteStagingJob'

const FIRST_REPO = '/Volumes/repos/next-git-gui'
const SECOND_REPO = '/Volumes/repos/agent-queue'
const THIRD_REPO = '/Volumes/repos/store'
const OVERFLOW_REPOSITORIES = ['/Volumes/repos/renderer', '/Volumes/repos/providers', '/Volumes/repos/agents']

const PICKED_REPO = '/Volumes/repos/gitvane'
const REMOTE_ENDPOINT = 'remote://16-session_a_1234567-incarnation_12345/grant_12345678901'
const REMOTE_LABEL = 'Worker QA'
const RENAMED_REMOTE_LABEL = 'Worker QA Renamed'

const DECORATIVE_ICONS_PER_MEMBER = 1
const DASHBOARD_MEMBER_COUNT = 1
const NEW_TAB_CONTROL_COUNT = 1
const TAB_SURFACE_CLASS = 'border'
const CURRENT_TAB_SURFACE_CLASSES = WORKSPACE_TAB_SURFACE_CLASSES.current.split(CLASS_SEPARATOR)
const SURFACE_SELECTOR = '[data-ui="workspace-tab"]'
const MEMBER_SELECTOR = '[data-ui="workspace-tab-member"]'
const CLOSE_SELECTOR = '[data-ui="workspace-tab-close"]'
const DASHBOARD_SELECTOR = '[data-ui="workspace-tab-dashboard"]'
const NEW_TAB_SELECTOR = '[data-ui="workspace-tab-new"]'
const TAB_MENU_TRIGGER_SELECTOR = '[data-ui="workspace-tab-menu"] [data-ui="menu-button.trigger"]'
const PICKER_ERROR_SELECTOR = '[data-ui="workspace-tab-error"]'
const ALERT_SELECTOR = '[role="alert"]'
const SINGLE_PICKER_ATTEMPT = 1
const RETRIED_PICKER_ATTEMPTS = 2
const NO_PICKER_ERROR_COUNT = 0
const OPENED_TAB_COUNT_DELTA = 1
const EMPTY_SELECTION = ''
const MARKUP_ERROR_MESSAGE = '<img src=x onerror="alert(1)"> chooser crashed'
const INJECTED_ELEMENT_SELECTOR = 'img'

const TOKENS_PATH = 'src/styles/tokens.css'
const TAILWIND_CONFIG_PATH = 'tailwind.config.ts'
const ROOT_SELECTOR = ':root'
const HEIGHT_CLASS_PREFIX = 'h-gc-'
const WIDTH_CLASS_PREFIX = 'w-gc-'
const MIN_WIDTH_CLASS_PREFIX = 'min-w-gc-'
const GAP_CLASS_PREFIX = 'gap-gc-'
const MINIMUM_HIT_TARGET_PX = 24
const MINIMUM_DASHBOARD_LABEL_WIDTH_PX = 48
const DASHBOARD_BORDER_COUNT = 2
const DASHBOARD_PADDING_SIDE_COUNT = 2
const NAVIGATION_GAP_COUNT = 3
const MIN_OVERFLOW_TAB_COUNT = 6
const VISIBLE_TAB_COUNT = 2
const TOKENS_STYLESHEET = parseCss(readFileSync(resolve(process.cwd(), TOKENS_PATH), 'utf8'))

enableAutoUnmount(afterEach)
beforeEach(() => {
  vi.spyOn(commands, 'listRepositoryGrants').mockResolvedValue({ status: 'ok', data: { grants: [], unreadableCount: 0 } })
})
afterEach(() => {
  vi.restoreAllMocks()
})

function setup() {
  const pinia = createPinia()
  setActivePinia(pinia)
  const shell = useShellStore(pinia)
  const workspace = useWorkspaceStore(pinia)
  workspace.openRepositoryTab(FIRST_REPO)
  workspace.openRepositoryTab(SECOND_REPO)
  workspace.openRepositoryTab(THIRD_REPO)
  const wrapper = mount(GcWorkspaceTabs, { attachTo: document.body, global: { plugins: [pinia] } })
  return { wrapper, pinia, shell, workspace }
}

function mockRepositoryReady(pinia: ReturnType<typeof createPinia>) {
  const repository = useRepositoryStore(pinia)
  return vi.spyOn(repository, 'loadRepository').mockImplementation(async (path, tabId) => {
    const tab = repository.resolveTab(tabId ?? repository.activeTabId)
    if (tab === null) return { status: 'unavailable', error: null }
    tab.state.repoPath = path
    tab.state.loadState = 'ready'
    return { status: 'ready' }
  })
}

function context(shell: ReturnType<typeof useShellStore>, workspace: ReturnType<typeof useWorkspaceStore>) {
  return { view: shell.activeView, activeTabId: workspace.activeTabId, tabIds: workspace.tabs.map((tab) => tab.id) }
}

function members(wrapper: VueWrapper): DOMWrapper<Element>[] {
  return wrapper.findAll('[data-member-id]')
}

function closeButton(wrapper: VueWrapper, tabId: string) {
  return wrapper.get(`[data-tab-id="${tabId}"] [data-ui="workspace-tab-close"]`)
}

function declaration(selector: string, variable: string): string | undefined {
  let value: string | undefined
  TOKENS_STYLESHEET.walkRules((rule) => {
    if (rule.selector !== selector) return
    rule.walkDecls(variable, (item) => { value = item.value })
  })
  return value
}

function tokenPixels(token: string): number {
  const value = declaration(ROOT_SELECTOR, `--gc-size-${token}`)
  if (value === undefined || !/^\d+(?:\.\d+)?px$/.test(value)) throw new Error(`Missing --gc-size-${token} in ${TOKENS_PATH}`)
  return Number.parseFloat(value)
}

function variableSizeToken(variable: string, density: (typeof DENSITY_OPTIONS)[number]['value']): string {
  const base = declaration(ROOT_SELECTOR, variable)
  if (base === undefined) throw new Error(`Missing ${variable} at ${ROOT_SELECTOR} in ${TOKENS_PATH}`)
  const override = density === 'comfortable' ? undefined : declaration(`[data-gc-density='${density}']`, variable)
  const value = override ?? base
  const match = /^var\(--gc-size-([\d_]+)\)$/.exec(value)
  if (match === null || match[1] === undefined) throw new Error(`Missing size token for ${variable} at ${density} in ${TOKENS_PATH}`)
  return match[1]
}

function classToken(classes: string[], prefix: string): string {
  const matches = classes.filter((candidate) => candidate.startsWith(prefix))
  const token = matches[0]
  if (matches.length !== 1 || token === undefined) throw new Error(`Expected exactly one ${prefix}* class in ${classes.join(CLASS_SEPARATOR)}`)
  return token.slice(prefix.length)
}

function hitTargetPixels(control: DOMWrapper<Element>): { width: number; height: number } {
  const classes = control.classes()
  return {
    width: tokenPixels(classToken(classes, WIDTH_CLASS_PREFIX)),
    height: tokenPixels(classToken(classes, HEIGHT_CLASS_PREFIX)),
  }
}

describe('GcWorkspaceTabs', () => {
  it('keeps a minimum strip width and scrolls instead of collapsing in a narrow window', () => {
    const { wrapper } = setup()
    const strip = wrapper.get('.workspace-tab-strip')
    const stripClasses = WORKSPACE_TAB_STRIP_CLASSES.split(CLASS_SEPARATOR)
    expect(stripClasses.some((name) => name.startsWith('min-w-gc-'))).toBe(true)
    expect(stripClasses).toContain('overflow-x-auto')
    expect(stripClasses).toContain('scrollbar-hidden')
    expect(stripClasses).not.toContain('min-w-0')
    for (const name of stripClasses) expect(strip.classes()).toContain(name)
    expect(wrapper.classes()).not.toContain('min-w-0')
  })

  it('reserves enough tab navigation width at every density for the dashboard, menu, scroll strip, new tab, and gaps', () => {
    const { wrapper } = setup()
    const dashboard = wrapper.get(DASHBOARD_SELECTOR)
    const menu = wrapper.get(TAB_MENU_TRIGGER_SELECTOR)
    const strip = wrapper.get('.workspace-tab-strip')
    const newTab = wrapper.get(NEW_TAB_SELECTOR)
    expect(wrapper.element.children.length).toBeGreaterThan(0)
    expect(wrapper.element.children).toHaveLength(NAVIGATION_GAP_COUNT + 1)
    expect(dashboard.text()).toBe(WORKSPACE_TAB_COPY.dashboardLabel)
    const navigationWidthToken = classToken(wrapper.classes(), MIN_WIDTH_CLASS_PREFIX)
    const tailwindConfig = readFileSync(resolve(process.cwd(), TAILWIND_CONFIG_PATH), 'utf8')
    expect(tailwindConfig).toContain(`'gc-${navigationWidthToken}': 'var(--gc-size-${navigationWidthToken})'`)
    expect(DENSITY_OPTIONS.length).toBeGreaterThan(0)
    expect(DENSITY_OPTIONS.map((option) => option.value)).toContain('spacious')
    for (const { value: density } of DENSITY_OPTIONS) {
      const dashboardMinimum = MINIMUM_DASHBOARD_LABEL_WIDTH_PX
        + tokenPixels(classToken(dashboard.get('svg').classes(), WIDTH_CLASS_PREFIX))
        + tokenPixels(variableSizeToken('--gc-shell-tab-gap', density))
        + DASHBOARD_PADDING_SIDE_COUNT * tokenPixels(variableSizeToken('--gc-shell-tab-padding-x', density))
        + DASHBOARD_BORDER_COUNT * tokenPixels('1')
      const controlsMinimum = dashboardMinimum
        + tokenPixels(classToken(menu.classes(), WIDTH_CLASS_PREFIX))
        + tokenPixels(classToken(strip.classes(), MIN_WIDTH_CLASS_PREFIX))
        + tokenPixels(classToken(newTab.classes(), WIDTH_CLASS_PREFIX))
        + NAVIGATION_GAP_COUNT * tokenPixels(classToken(wrapper.classes(), GAP_CLASS_PREFIX))
      expect(tokenPixels(navigationWidthToken), density).toBeGreaterThanOrEqual(controlsMinimum)
    }
  })

  it('lists every open tab by full name in a menu and activates a hidden tab', async () => {
    const { wrapper, workspace, shell } = setup()
    for (const repoPath of OVERFLOW_REPOSITORIES) workspace.openRepositoryTab(repoPath)
    await nextTick()
    expect(workspace.tabCount).toBeGreaterThanOrEqual(MIN_OVERFLOW_TAB_COUNT)
    const strip = wrapper.get('.workspace-tab-strip')
    const tabSurfaces = strip.findAll(SURFACE_SELECTOR)
    expect(tabSurfaces.length).toBeGreaterThan(0)
    const firstTab = tabSurfaces[0]
    if (firstTab === undefined) throw new Error('Missing overflow fixture tab')
    const tabWidth = tokenPixels(classToken(firstTab.classes(), MIN_WIDTH_CLASS_PREFIX))
    Object.defineProperty(strip.element, 'clientWidth', { value: tabWidth * VISIBLE_TAB_COUNT })
    Object.defineProperty(strip.element, 'scrollWidth', { value: tabWidth * tabSurfaces.length })
    for (const [index, tab] of tabSurfaces.entries()) {
      Object.defineProperty(tab.element, 'offsetLeft', { value: index * tabWidth })
    }
    expect(strip.element.scrollWidth).toBeGreaterThan(strip.element.clientWidth)
    const hiddenTabs = tabSurfaces.filter((tab) => (tab.element as HTMLElement).offsetLeft >= strip.element.clientWidth)
    expect(hiddenTabs.length).toBeGreaterThan(0)
    expect(hiddenTabs).toHaveLength(workspace.tabCount - VISIBLE_TAB_COUNT)
    expect(strip.classes()).toContain('scrollbar-hidden')
    expect(strip.classes()).toContain('overflow-x-auto')
    for (const tab of hiddenTabs) expect(tab.classes()).toContain('h-full')
    shell.activeView = 'home'
    const trigger = wrapper.get(TAB_MENU_TRIGGER_SELECTOR)
    expect(trigger.attributes('aria-label')).toBe(WORKSPACE_TAB_COPY.tabMenuLabel)
    await trigger.trigger('click')
    await nextTick()
    const panel = document.querySelector(`[role="menu"][aria-label="${WORKSPACE_TAB_COPY.tabMenuLabel}"]`)
    if (panel === null) throw new Error('Missing workspace tab menu')
    const items = Array.from(panel.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'))
    expect(items.length).toBeGreaterThan(0)
    expect(items).toHaveLength(workspace.tabCount)
    expect(items.map((item) => item.textContent?.trim())).toEqual(workspace.tabs.map((tab) => tab.label))
    for (const [index, item] of items.entries()) expect(item.title).toBe(workspace.tabs[index]?.label)
    for (const hiddenTab of hiddenTabs) {
      const hiddenId = hiddenTab.attributes('data-tab-id')
      expect(items.some((item) => item.dataset.tabId === hiddenId)).toBe(true)
    }
    const target = workspace.tabs.at(-1)
    if (target === undefined) throw new Error('Missing fixture tab')
    const menuItem = items.at(-1)
    if (menuItem === undefined) throw new Error('Missing last tab menu item')
    await new DOMWrapper(menuItem).trigger('click')
    expect(workspace.activeTabId).toBe(target.id)
    expect(shell.activeView).toBe('repository')
    expect(document.querySelector(`[role="menu"][aria-label="${WORKSPACE_TAB_COPY.tabMenuLabel}"]`)).toBeNull()
  })

  it('shows the remote connection name in the tab menu and updates it with the visible tab', async () => {
    const { wrapper, pinia, shell, workspace } = setup()
    const connections = useRemoteConnectionsStore(pinia)
    const remoteTabId = workspace.openRepositoryTab(REMOTE_ENDPOINT)
    const remoteTab = workspace.tabFor(remoteTabId)
    if (remoteTab === null) throw new Error('Missing remote tab')
    expect(remoteTab.label).not.toBe(REMOTE_LABEL)
    connections.connections[REMOTE_ENDPOINT] = {
      endpoint: REMOTE_ENDPOINT, host: 'box-96core', user: null, port: 22, path: '/home/ada/project',
      label: REMOTE_LABEL, sessionId: 'session_a_1234567', incarnation: 'incarnation_12345',
      daemonVersion: 'daemon-1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
    }
    const localTab = workspace.tabs[0]
    if (localTab === undefined) throw new Error('Missing local tab fixture')
    workspace.activateTab(localTab.id)
    shell.activeView = 'home'
    await nextTick()
    const member = wrapper.get(`[data-ui="workspace-tab"][data-tab-id="${remoteTabId}"] [data-ui="workspace-tab-member"]`)
    expect(member.text()).toBe(REMOTE_LABEL)
    await wrapper.get(TAB_MENU_TRIGGER_SELECTOR).trigger('click')
    await nextTick()
    const items = Array.from(document.querySelectorAll<HTMLButtonElement>('[role="menuitem"][data-tab-id]'))
    expect(items.length).toBeGreaterThan(0)
    expect(items).toHaveLength(workspace.tabCount)
    const item = items.find((candidate) => candidate.dataset.tabId === remoteTabId)
    if (item === undefined) throw new Error('Missing remote tab menu item')
    expect(item.textContent?.trim()).toBe(REMOTE_LABEL)
    expect(item.title).toBe(REMOTE_LABEL)
    expect(item.textContent).not.toContain(remoteTab.label)

    const connection = connections.recordFor(REMOTE_ENDPOINT)
    if (connection === null) throw new Error('Missing remote connection fixture')
    connection.label = RENAMED_REMOTE_LABEL
    await nextTick()
    expect(member.text()).toBe(RENAMED_REMOTE_LABEL)
    expect(item.textContent?.trim()).toBe(RENAMED_REMOTE_LABEL)
    expect(item.title).toBe(RENAMED_REMOTE_LABEL)

    mockRepositoryReady(pinia)
    await new DOMWrapper(item).trigger('click')
    expect(workspace.activeTabId).toBe(remoteTabId)
    expect(shell.activeView).toBe('repository')
  })

  it('marks an unavailable tab in the menu and leaves it selectable for recovery', async () => {
    const { wrapper, workspace } = setup()
    expect(workspace.tabCount).toBeGreaterThan(0)
    const target = workspace.tabs.at(-1)
    if (target === undefined) throw new Error('Missing fixture tab')
    workspace.setTabAvailability(target.id, false)
    await wrapper.get(TAB_MENU_TRIGGER_SELECTOR).trigger('click')
    await nextTick()
    const item = document.querySelector<HTMLButtonElement>(`[role="menuitem"][data-tab-id="${target.id}"]`)
    if (item === null) throw new Error('Missing unavailable tab menu item')
    expect(item.textContent?.trim()).toBe(target.label)
    expect(item.title).toBe(target.label)
    expect(item.disabled).toBe(false)
    await new DOMWrapper(item).trigger('click')
    expect(workspace.activeTabId).toBe(target.id)
  })

  it('renders one member per open tab plus the Dashboard member, in tabs order', () => {
    const { wrapper, workspace } = setup()
    expect(workspace.tabCount).toBeGreaterThan(1)
    const rows = members(wrapper)
    expect(rows).toHaveLength(workspace.tabCount + DASHBOARD_MEMBER_COUNT)
    expect(rows[0]?.attributes('data-member-id')).toBe('dashboard')
    expect(rows.slice(1).map((row) => row.attributes('data-member-id'))).toEqual(workspace.tabs.map((tab) => tab.id))
  })

  it('marks exactly the active repository tab current when activeView is repository', async () => {
    const { wrapper, shell, workspace } = setup()
    const target = workspace.tabs.at(1)
    if (target === undefined) throw new Error('Missing fixture tab')
    workspace.activateTab(target.id)
    shell.activeView = 'repository'
    await nextTick()
    const current = wrapper.findAll('[aria-current="true"]')
    expect(current).toHaveLength(1)
    expect(current[0]?.attributes('data-member-id')).toBe(target.id)
  })

  it('marks only the Dashboard member current when activeView is home', async () => {
    const { wrapper, shell, workspace } = setup()
    const target = workspace.tabs[0]
    if (target === undefined) throw new Error('Missing fixture tab')
    workspace.activateTab(target.id)
    shell.activeView = 'home'
    await nextTick()
    const current = wrapper.findAll('[aria-current="true"]')
    expect(current).toHaveLength(1)
    expect(current[0]?.attributes('data-member-id')).toBe('dashboard')
  })

  it('marks no member current when activeView is agents, while still rendering every member', async () => {
    const { wrapper, shell, workspace } = setup()
    expect(workspace.tabCount).toBeGreaterThan(1)
    shell.activeView = 'agents'
    await nextTick()
    expect(wrapper.findAll('[aria-current="true"]')).toHaveLength(0)
    expect(members(wrapper)).toHaveLength(workspace.tabCount + DASHBOARD_MEMBER_COUNT)
  })

  it('activates an inactive repository member through the composable on click', async () => {
    const { wrapper, shell, workspace } = setup()
    shell.activeView = 'home'
    const target = workspace.tabs.at(1)
    if (target === undefined) throw new Error('Missing fixture tab')
    expect(workspace.activeTabId).not.toBe(target.id)
    await wrapper.get(`[data-member-id="${target.id}"]`).trigger('click')
    expect(workspace.activeTabId).toBe(target.id)
    expect(shell.activeView).toBe('repository')
  })

  it('selecting the Dashboard member switches to home without disturbing the active tab', async () => {
    const { wrapper, shell, workspace } = setup()
    shell.activeView = 'repository'
    const activeBefore = workspace.activeTabId
    expect(activeBefore).not.toBeNull()
    await wrapper.get('[data-member-id="dashboard"]').trigger('click')
    expect(shell.activeView).toBe('home')
    expect(workspace.activeTabId).toBe(activeBefore)
  })

  it('closing an inactive member drops exactly one member without touching the active tab', async () => {
    const { wrapper, workspace } = setup()
    const activeBefore = workspace.activeTabId
    const inactive = workspace.tabs.find((tab) => tab.id !== activeBefore)
    if (inactive === undefined) throw new Error('Missing fixture tab')
    const countBefore = workspace.tabCount
    const memberCountBefore = members(wrapper).length
    await closeButton(wrapper, inactive.id).trigger('click')
    await flushPromises()
    expect(workspace.activeTabId).toBe(activeBefore)
    expect(workspace.tabCount).toBe(countBefore - CLOSED_TAB_COUNT_DELTA)
    expect(members(wrapper)).toHaveLength(memberCountBefore - CLOSED_TAB_COUNT_DELTA)
  })

  it('closing the active member activates its predicted successor and moves focus there', async () => {
    const { wrapper, workspace } = setup()
    const activeId = workspace.activeTabId
    if (activeId === null) throw new Error('Missing active tab')
    const closedIndex = workspace.tabs.findIndex((tab) => tab.id === activeId)
    const predictedSuccessor = workspace.tabs[closedIndex + NEXT_TAB_OFFSET]
      ?? workspace.tabs[closedIndex - PREVIOUS_TAB_OFFSET]
      ?? null
    if (predictedSuccessor === null) throw new Error('Fixture requires a successor')
    await closeButton(wrapper, activeId).trigger('click')
    await flushPromises()
    expect(workspace.activeTabId).toBe(predictedSuccessor.id)
    expect(wrapper.get(`[data-member-id="${predictedSuccessor.id}"]`).element).toBe(document.activeElement)
  })

  it('closing a middle tab activates the tab after it and moves focus there', async () => {
    const { wrapper, workspace } = setup()
    const middleIndex = Math.trunc(workspace.tabCount / 2)
    expect(middleIndex).toBeGreaterThan(0)
    expect(middleIndex).toBeLessThan(workspace.tabCount - 1)
    const middle = workspace.tabs[middleIndex]
    if (middle === undefined) throw new Error('Missing fixture tab')
    workspace.activateTab(middle.id)
    await nextTick()
    const expectedSuccessor = workspace.tabs[middleIndex + NEXT_TAB_OFFSET]
    if (expectedSuccessor === undefined) throw new Error('Fixture requires a tab after the middle tab')
    await closeButton(wrapper, middle.id).trigger('click')
    await flushPromises()
    expect(workspace.activeTabId).toBe(expectedSuccessor.id)
    expect(wrapper.get(`[data-member-id="${expectedSuccessor.id}"]`).element).toBe(document.activeElement)
  })

  it('closing the last repository member returns the shell to home with zero repository members', async () => {
    const pinia = createPinia()
    const shell = useShellStore(pinia)
    const workspace = useWorkspaceStore(pinia)
    const onlyId = workspace.openRepositoryTab(FIRST_REPO)
    expect(workspace.tabCount).toBe(1)
    shell.activeView = 'repository'
    const wrapper = mount(GcWorkspaceTabs, { attachTo: document.body, global: { plugins: [pinia] } })
    await closeButton(wrapper, onlyId).trigger('click')
    await flushPromises()
    expect(workspace.tabCount).toBe(0)
    expect(wrapper.findAll('[data-ui="workspace-tab-member"]')).toHaveLength(0)
    expect(shell.activeView).toBe('home')
  })

  it('keeps unavailable tabs selectable for recovery and closable', async () => {
    const { wrapper, pinia, shell, workspace } = setup()
    const repository = useRepositoryStore(pinia)
    const activateWorkspace = vi.spyOn(workspace, 'activateTab')
    const activateRepository = vi.spyOn(repository, 'activateTab')
    expect(workspace.tabCount).toBeGreaterThan(1)
    const target = workspace.tabs.at(1)
    if (target === undefined) throw new Error('Missing fixture tab')
    expect(repository.resolveTab(target.id)).not.toBeNull()
    workspace.setTabAvailability(target.id, false)
    await nextTick()
    const member = wrapper.get(`[data-member-id="${target.id}"]`)
    expect(member.attributes('disabled')).toBeUndefined()
    expect(member.classes()).toContain(UNAVAILABLE_TAB_DIM_CLASS)
    const surface = wrapper.get(`[data-tab-id="${target.id}"]`)
    expect(surface.classes()).not.toContain(UNAVAILABLE_TAB_DIM_CLASS)
    const close = closeButton(wrapper, target.id)
    expect(close.classes()).not.toContain(UNAVAILABLE_TAB_DIM_CLASS)
    expect(close.attributes('disabled')).toBeUndefined()
    await member.trigger('click')
    expect(activateWorkspace).toHaveBeenCalledTimes(1)
    expect(activateWorkspace).toHaveBeenCalledWith(target.id)
    expect(activateRepository).toHaveBeenCalledTimes(1)
    expect(activateRepository).toHaveBeenCalledWith(target.id)
    expect(activateRepository).toHaveReturnedWith(true)
    expect(repository.activeTabId).toBe(target.id)
    expect(workspace.activeTabId).toBe(target.id)
    expect(shell.activeView).toBe('repository')
    const countBefore = workspace.tabCount
    await closeButton(wrapper, target.id).trigger('click')
    await flushPromises()
    expect(workspace.tabCount).toBe(countBefore - CLOSED_TAB_COUNT_DELTA)
  })

  it('gives every member a decorative leading icon and shares one tab surface with the close control', async () => {
    const { wrapper, shell, workspace } = setup()
    expect(workspace.tabCount).toBeGreaterThan(1)
    const target = workspace.tabs.at(1)
    if (target === undefined) throw new Error('Missing fixture tab')
    workspace.activateTab(target.id)
    shell.activeView = 'repository'
    await nextTick()

    expect(wrapper.get(DASHBOARD_SELECTOR).findAll('svg')).toHaveLength(DECORATIVE_ICONS_PER_MEMBER)
    expect(CURRENT_TAB_SURFACE_CLASSES.length).toBeGreaterThan(0)
    for (const tab of workspace.tabs) {
      const surface = wrapper.get(`[data-tab-id="${tab.id}"]`)
      const member = surface.get(MEMBER_SELECTOR)
      expect(member.findAll('svg')).toHaveLength(DECORATIVE_ICONS_PER_MEMBER)
      expect(surface.find(CLOSE_SELECTOR).exists()).toBe(true)
      expect(surface.classes()).toContain(TAB_SURFACE_CLASS)
      expect(member.classes()).not.toContain(TAB_SURFACE_CLASS)
      const surfaceClasses = WORKSPACE_TAB_SURFACE_CLASSES[tab.id === target.id ? 'current' : 'inactive'].split(CLASS_SEPARATOR)
      expect(surfaceClasses.length).toBeGreaterThan(0)
      for (const surfaceClass of surfaceClasses) {
        expect(member.classes()).not.toContain(surfaceClass)
        expect(surface.classes()).toContain(surfaceClass)
      }
      expect(member.attributes('aria-current')).toBe(tab.id === target.id ? 'true' : undefined)
      for (const icon of surface.findAll('svg')) expect(icon.attributes('aria-hidden')).toBe('true')
    }
  })

  it('names the tab in its close button accessible name', () => {
    const { wrapper, workspace } = setup()
    expect(workspace.tabCount).toBeGreaterThan(1)
    for (const tab of workspace.tabs) {
      const label = closeButton(wrapper, tab.id).attributes('aria-label')
      expect(label).toBe(WORKSPACE_TAB_COPY.closeTabLabel(tab.label))
      expect(label).toContain(tab.label)
    }
  })

  it('keeps every icon-only control at or above the minimum accessible hit target', () => {
    const { wrapper, workspace } = setup()
    expect(workspace.tabCount).toBeGreaterThan(1)
    const controls = [...wrapper.findAll(CLOSE_SELECTOR), ...wrapper.findAll(NEW_TAB_SELECTOR)]
    expect(controls.length).toBeGreaterThan(workspace.tabCount)
    for (const control of controls) {
      const target = hitTargetPixels(control)
      expect(target.width).toBeGreaterThanOrEqual(MINIMUM_HIT_TARGET_PX)
      expect(target.height).toBeGreaterThanOrEqual(MINIMUM_HIT_TARGET_PX)
    }
  })

  it('renders the new-tab control after the last tab without counting it as a tab', () => {
    const { wrapper, workspace } = setup()
    expect(workspace.tabCount).toBeGreaterThan(1)
    const control = wrapper.get(NEW_TAB_SELECTOR)
    expect(control.attributes('aria-current')).toBeUndefined()
    expect(control.attributes('data-member-id')).toBeUndefined()
    expect(control.attributes('data-tab-id')).toBeUndefined()
    expect(control.attributes('aria-label')).toBe(WORKSPACE_TAB_COPY.newTabLabel)
    expect(control.attributes('title')).toBe(WORKSPACE_TAB_COPY.newTabLabel)
    expect(members(wrapper)).toHaveLength(workspace.tabCount + DASHBOARD_MEMBER_COUNT)
    expect(wrapper.findAll(MEMBER_SELECTOR)).toHaveLength(workspace.tabCount)

    const strip = Array.from(wrapper.element.querySelectorAll(`${SURFACE_SELECTOR}, ${NEW_TAB_SELECTOR}`))
    expect(strip).toHaveLength(workspace.tabCount + NEW_TAB_CONTROL_COUNT)
    expect(strip.at(-1)).toBe(control.element)
  })

  it('disables the new-tab control while a repository picker is already open', async () => {
    const { wrapper, shell } = setup()
    expect(wrapper.get(NEW_TAB_SELECTOR).attributes('disabled')).toBeUndefined()
    shell.repositoryPickerOpen = true
    await nextTick()
    expect(wrapper.get(NEW_TAB_SELECTOR).attributes('disabled')).toBeDefined()
  })

  it('routes the new-tab control through the picker exactly once and opens the selection as a tab', async () => {
    const pinia = createPinia()
    const workspace = useWorkspaceStore(pinia)
    const load = mockRepositoryReady(pinia)
    const openRepository = vi.spyOn(commands, 'openRepository').mockResolvedValue({ status: 'ok', data: { kind: 'local', path: PICKED_REPO } })
    workspace.openRepositoryTab(FIRST_REPO)
    const countBefore = workspace.tabCount
    expect(workspace.repositoryTabFor(PICKED_REPO)).toBeNull()
    const wrapper = mount(GcWorkspaceTabs, { attachTo: document.body, global: { plugins: [pinia] } })

    await wrapper.get(NEW_TAB_SELECTOR).trigger('click')
    await flushPromises()

    expect(openRepository).toHaveBeenCalledTimes(1)
    const opened = workspace.repositoryTabFor(PICKED_REPO)
    expect(opened).not.toBeNull()
    expect(workspace.tabCount).toBeGreaterThan(countBefore)
    expect(load).toHaveBeenCalledWith(PICKED_REPO, opened?.id, true)
  })

  it('surfaces a rejected picker dialog in the tab strip and keeps every open tab and its context', async () => {
    const { wrapper, shell, workspace } = setup()
    shell.activeView = 'repository'
    await nextTick()
    expect(workspace.tabCount).toBeGreaterThan(1)
    expect(wrapper.findAll(PICKER_ERROR_SELECTOR)).toHaveLength(NO_PICKER_ERROR_COUNT)
    const before = context(shell, workspace)
    const failure = new Error('Dialog unavailable')
    const openRepository = vi.spyOn(commands, 'openRepository').mockRejectedValue(failure)
    const callsBefore = openRepository.mock.calls.length

    await wrapper.get(NEW_TAB_SELECTOR).trigger('click')
    await flushPromises()

    expect(openRepository.mock.calls.length - callsBefore).toBe(SINGLE_PICKER_ATTEMPT)
    expect(wrapper.findAll(ALERT_SELECTOR)).toHaveLength(NO_PICKER_ERROR_COUNT)
    expect(useMessagesStore().items.at(-1)?.text).toBe(failure.message)
    expect(context(shell, workspace)).toEqual(before)
    expect(members(wrapper)).toHaveLength(workspace.tabCount + DASHBOARD_MEMBER_COUNT)
    expect(wrapper.get(NEW_TAB_SELECTOR).attributes('disabled')).toBeUndefined()
  })

  it('surfaces an invalid picker selection in the tab strip and keeps every open tab and its context', async () => {
    const { wrapper, shell, workspace } = setup()
    shell.activeView = 'repository'
    await nextTick()
    expect(workspace.tabCount).toBeGreaterThan(1)
    const before = context(shell, workspace)
    const openRepository = vi.spyOn(commands, 'openRepository').mockResolvedValue({ status: 'ok', data: { kind: 'local', path: EMPTY_SELECTION } })
    const callsBefore = openRepository.mock.calls.length

    await wrapper.get(NEW_TAB_SELECTOR).trigger('click')
    await flushPromises()

    expect(openRepository.mock.calls.length - callsBefore).toBe(SINGLE_PICKER_ATTEMPT)
    expect(wrapper.find(PICKER_ERROR_SELECTOR).exists()).toBe(false)
    expect(useMessagesStore().items.at(-1)?.text).toBe(REPOSITORY_COPY.invalidSelection)
    expect(wrapper.findAll(ALERT_SELECTOR)).toHaveLength(NO_PICKER_ERROR_COUNT)
    expect(context(shell, workspace)).toEqual(before)
  })

  it('stays silent when the picker is cancelled', async () => {
    const { wrapper, shell, workspace } = setup()
    shell.activeView = 'repository'
    await nextTick()
    expect(workspace.tabCount).toBeGreaterThan(1)
    const before = context(shell, workspace)
    const openRepository = vi.spyOn(commands, 'openRepository').mockResolvedValue({ status: 'ok', data: null })
    const callsBefore = openRepository.mock.calls.length

    await wrapper.get(NEW_TAB_SELECTOR).trigger('click')
    await flushPromises()

    expect(openRepository.mock.calls.length - callsBefore).toBe(SINGLE_PICKER_ATTEMPT)
    expect(wrapper.findAll(PICKER_ERROR_SELECTOR)).toHaveLength(NO_PICKER_ERROR_COUNT)
    expect(wrapper.findAll(ALERT_SELECTOR)).toHaveLength(NO_PICKER_ERROR_COUNT)
    expect(context(shell, workspace)).toEqual(before)
  })

  it('clears the picker error when a retry succeeds', async () => {
    const { wrapper, pinia, shell, workspace } = setup()
    shell.activeView = 'repository'
    await nextTick()
    expect(workspace.tabCount).toBeGreaterThan(1)
    const countBefore = workspace.tabCount
    const load = mockRepositoryReady(pinia)
    const openRepository = vi.spyOn(commands, 'openRepository').mockRejectedValue(new Error('Dialog unavailable'))
    const callsBefore = openRepository.mock.calls.length

    await wrapper.get(NEW_TAB_SELECTOR).trigger('click')
    await flushPromises()
    expect(wrapper.findAll(PICKER_ERROR_SELECTOR)).toHaveLength(NO_PICKER_ERROR_COUNT)
    expect(useMessagesStore().items.at(-1)?.text).toBe('Dialog unavailable')

    openRepository.mockResolvedValue({ status: 'ok', data: { kind: 'local', path: PICKED_REPO } })
    await wrapper.get(NEW_TAB_SELECTOR).trigger('click')
    await flushPromises()

    expect(openRepository.mock.calls.length - callsBefore).toBe(RETRIED_PICKER_ATTEMPTS)
    expect(wrapper.findAll(PICKER_ERROR_SELECTOR)).toHaveLength(NO_PICKER_ERROR_COUNT)
    const opened = workspace.repositoryTabFor(PICKED_REPO)
    expect(opened).not.toBeNull()
    expect(workspace.tabCount).toBe(countBefore + OPENED_TAB_COUNT_DELTA)
    expect(load).toHaveBeenCalledWith(PICKED_REPO, opened?.id, true)
  })

  it('renders picker failure text as text, never as markup', async () => {
    const { wrapper, workspace } = setup()
    expect(workspace.tabCount).toBeGreaterThan(1)
    vi.spyOn(commands, 'openRepository').mockRejectedValue(new Error(MARKUP_ERROR_MESSAGE))

    await wrapper.get(NEW_TAB_SELECTOR).trigger('click')
    await flushPromises()

    expect(wrapper.find(PICKER_ERROR_SELECTOR).exists()).toBe(false)
    expect(useMessagesStore().items.at(-1)?.text).toBe(MARKUP_ERROR_MESSAGE)
    expect(wrapper.element.querySelectorAll(INJECTED_ELEMENT_SELECTOR)).toHaveLength(NO_PICKER_ERROR_COUNT)
  })
})

describe('GcWorkspaceTabs reorder', () => {
  it('moves the focused tab with Alt+ArrowRight, persists the order and keeps focus on it', async () => {
    const { wrapper, workspace } = setup()
    const [first, second] = workspace.tabs.map((tab) => tab.id)

    await wrapper.get(`[data-member-id="${first}"]`).trigger('keydown', { key: 'ArrowRight', altKey: true })
    await flushPromises()

    expect(workspace.tabs.map((tab) => tab.id).slice(0, 2)).toEqual([second, first])
    expect(wrapper.get(`[data-member-id="${first}"]`).element).toBe(document.activeElement)
  })

  it('ignores Alt+ArrowLeft on the first tab because the target index is unchanged', async () => {
    const { wrapper, workspace } = setup()
    const order = workspace.tabs.map((tab) => tab.id)

    await wrapper.get(`[data-member-id="${order[0]}"]`).trigger('keydown', { key: 'ArrowLeft', altKey: true })
    await flushPromises()

    expect(workspace.tabs.map((tab) => tab.id)).toEqual(order)
  })

  it('reorders tabs via pointer drag and drop, persisting the resulting order', async () => {
    const { wrapper, workspace } = setup()
    const [first, second, third] = workspace.tabs.map((tab) => tab.id)
    const rectsById: Record<string, { left: number; width: number }> = {
      [first]: { left: 0, width: 100 },
      [second]: { left: 100, width: 100 },
      [third]: { left: 200, width: 100 },
    }
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      const rect = rectsById[this.dataset.tabId ?? '']
      return new DOMRect(rect?.left ?? 0, 0, rect?.width ?? 0, 0)
    })

    wrapper.get(`[data-tab-id="${first}"]`).element.dispatchEvent(
      new MouseEvent('pointerdown', { button: 0, clientX: 50, clientY: 0, bubbles: true, cancelable: true }),
    )
    window.dispatchEvent(new MouseEvent('pointermove', { clientX: 310, clientY: 0, bubbles: true }))
    window.dispatchEvent(new MouseEvent('pointerup', { bubbles: true }))
    await flushPromises()

    expect(workspace.tabs.map((tab) => tab.id)).toEqual([second, third, first])
  })

  it('does not reorder when the pointer never crosses the drag threshold', async () => {
    const { wrapper, workspace } = setup()
    const order = workspace.tabs.map((tab) => tab.id)
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 100, 0))

    wrapper.get(`[data-tab-id="${order[0]}"]`).element.dispatchEvent(
      new MouseEvent('pointerdown', { button: 0, clientX: 50, clientY: 0, bubbles: true, cancelable: true }),
    )
    window.dispatchEvent(new MouseEvent('pointermove', { clientX: 51, clientY: 0, bubbles: true }))
    window.dispatchEvent(new MouseEvent('pointerup', { bubbles: true }))
    await flushPromises()

    expect(workspace.tabs.map((tab) => tab.id)).toEqual(order)
  })

  it('ignores a rect for an element carrying a data-tab-id that names no open tab', async () => {
    const { wrapper, workspace } = setup()
    const [first, second, third] = workspace.tabs.map((tab) => tab.id)
    const rectsById: Record<string, { left: number; width: number }> = {
      [first]: { left: 0, width: 100 },
      [second]: { left: 100, width: 100 },
      [third]: { left: 200, width: 100 },
    }
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      const rect = rectsById[this.dataset.tabId ?? '']
      return new DOMRect(rect?.left ?? 0, 0, rect?.width ?? 0, 0)
    })
    const rogue = document.createElement('div')
    rogue.dataset.tabId = 'not-a-real-tab'
    wrapper.get(`[data-tab-id="${first}"]`).element.parentElement?.appendChild(rogue)

    wrapper.get(`[data-tab-id="${first}"]`).element.dispatchEvent(
      new MouseEvent('pointerdown', { button: 0, clientX: 50, clientY: 0, bubbles: true, cancelable: true }),
    )
    window.dispatchEvent(new MouseEvent('pointermove', { clientX: 310, clientY: 0, bubbles: true }))
    window.dispatchEvent(new MouseEvent('pointerup', { bubbles: true }))
    await flushPromises()

    expect(workspace.tabs.map((tab) => tab.id)).toEqual([second, third, first])
  })

  it('detaches window pointer listeners on unmount mid-drag', async () => {
    const { wrapper, workspace } = setup()
    const [first] = workspace.tabs.map((tab) => tab.id)
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 100, 0))
    const removeEventListenerSpy = vi.spyOn(window, 'removeEventListener')

    wrapper.get(`[data-tab-id="${first}"]`).element.dispatchEvent(
      new MouseEvent('pointerdown', { button: 0, clientX: 50, clientY: 0, bubbles: true, cancelable: true }),
    )
    window.dispatchEvent(new MouseEvent('pointermove', { clientX: 310, clientY: 0, bubbles: true }))

    wrapper.unmount()

    expect(removeEventListenerSpy).toHaveBeenCalledWith('pointermove', expect.any(Function))
    expect(removeEventListenerSpy).toHaveBeenCalledWith('pointerup', expect.any(Function))
    expect(removeEventListenerSpy).toHaveBeenCalledWith('pointercancel', expect.any(Function))
  })

  it('close and click still work while the drag affordances are wired up', async () => {
    const { wrapper, workspace } = setup()
    const activeBefore = workspace.activeTabId
    const inactive = workspace.tabs.find((tab) => tab.id !== activeBefore)
    if (inactive === undefined) throw new Error('Missing fixture tab')

    await wrapper.get(`[data-member-id="${inactive.id}"]`).trigger('click')
    expect(workspace.activeTabId).toBe(inactive.id)

    const countBefore = workspace.tabCount
    await closeButton(wrapper, inactive.id).trigger('click')
    await flushPromises()
    expect(workspace.tabCount).toBe(countBefore - CLOSED_TAB_COUNT_DELTA)
  })

  it('closes the active tab with the close-tab shortcut and ignores it on the dashboard', async () => {
    setTestHostPlatform('macos')
    const { workspace, shell } = setup()
    shell.activeView = 'repository'
    const closing = workspace.activeTabId
    const countBefore = workspace.tabCount
    expect(closing).not.toBeNull()
    window.dispatchEvent(new KeyboardEvent('keydown', { key: CLOSE_TAB_SHORTCUT.keys[0], metaKey: true, cancelable: true }))
    await flushPromises()
    expect(workspace.tabCount).toBe(countBefore - CLOSED_TAB_COUNT_DELTA)
    expect(workspace.tabFor(closing!)).toBeNull()
    shell.activeView = 'home'
    window.dispatchEvent(new KeyboardEvent('keydown', { key: CLOSE_TAB_SHORTCUT.keys[0], metaKey: true, cancelable: true }))
    await flushPromises()
    expect(workspace.tabCount).toBe(countBefore - CLOSED_TAB_COUNT_DELTA)
  })

  it('opens the repository picker with the new-tab shortcut', async () => {
    setTestHostPlatform('macos')
    const pinia = createPinia()
    const workspace = useWorkspaceStore(pinia)
    mockRepositoryReady(pinia)
    const openRepository = vi.spyOn(commands, 'openRepository').mockResolvedValue({ status: 'ok', data: { kind: 'local', path: PICKED_REPO } })
    workspace.openRepositoryTab(FIRST_REPO)
    mount(GcWorkspaceTabs, { attachTo: document.body, global: { plugins: [pinia] } })
    window.dispatchEvent(new KeyboardEvent('keydown', { key: NEW_TAB_SHORTCUT.keys[0], metaKey: true, cancelable: true }))
    await flushPromises()
    expect(openRepository).toHaveBeenCalledTimes(1)
    expect(workspace.repositoryTabFor(PICKED_REPO)).not.toBeNull()
  })
})
