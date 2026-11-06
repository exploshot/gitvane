import { readFileSync, readdirSync } from 'node:fs'
import { join, resolve } from 'node:path'

import { DOMWrapper, enableAutoUnmount, flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick, ref } from 'vue'

import GcTopBar from '@/components/organisms/GcTopBar.vue'
import GcWindowControls from '@/components/atoms/GcWindowControls.vue'
import { SHELL_COPY } from '@/constants/copy'
import { TOPBAR_DRAG_REGION_CLASSES } from '@/constants/shell'
import { WINDOW_CHROME_COPY } from '@/constants/windowChrome'
import { CLASS_SEPARATOR, WORKSPACE_TABS_LAYOUT_CLASSES } from '@/constants/workspace'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import { useMessagesStore } from '@/stores/messages'
import { setTestHostPlatform } from '@/tests/support/hostPlatform'
import type { HostPlatform } from '@/types/generated/bindings'

const openRepositoryMock = vi.hoisted(() => vi.fn())
vi.mock('@/stores/openRepository', () => ({
  useOpenRepositoryStore: () => ({ createSession: () => ({
    openRepository: openRepositoryMock, opening: ref(false), openResult: ref('idle'),
  }) }),
}))

const commands = vi.hoisted(() => ({
  registerWindow: vi.fn(), connect: vi.fn(), closeWindow: vi.fn(), listSshConfigHosts: vi.fn(),
  listRemoteDirectory: vi.fn(), prepareRemoteDeploymentConsent: vi.fn(), grantRemoteDeploymentConsent: vi.fn(),
  startRemoteClone: vi.fn(), cancelRemoteClone: vi.fn(), getJobProgress: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands, PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 } }))
const navigationMock = vi.hoisted(() => ({ openPath: vi.fn() }))
vi.mock('@/composables/useRepositoryNavigation', () => ({ useRepositoryNavigation: () => navigationMock }))

const FIRST_REPO = '/Volumes/repos/next-git-gui'
const SECOND_REPO = '/Volumes/repos/agent-queue'

const DRAG_REGION_ATTRIBUTE = 'data-tauri-drag-region'
const DRAG_REGION_SELECTOR = `[${DRAG_REGION_ATTRIBUTE}]`
const BARE_DRAG_REGION = ''
const DEEP_DRAG_REGION = 'deep'
const DRAG_PERMISSION = 'core:window:allow-start-dragging'
const EXPECTED_DRAG_REGIONS = 2
const SPACER_LAYOUT_CLASSES = TOPBAR_DRAG_REGION_CLASSES.split(CLASS_SEPARATOR)
const TABS_LAYOUT_CLASSES = WORKSPACE_TABS_LAYOUT_CLASSES.split(CLASS_SEPARATOR)

const NAVIGATION_HISTORY_SELECTOR = '[data-ui^="navigation-history."]'
const DASHBOARD_SELECTOR = '[data-ui="workspace-tab-dashboard"]'
const TAB_MEMBER_SELECTOR = '[data-ui="workspace-tab-member"]'
const TAB_CLOSE_SELECTOR = '[data-ui="workspace-tab-close"]'
const NEW_TAB_SELECTOR = '[data-ui="workspace-tab-new"]'
const TAB_MENU_SELECTOR = '[data-ui="workspace-tab-menu"] [data-ui="menu-button.trigger"]'
const GLOBAL_SEARCH_SELECTOR = '[data-ui="global-search.trigger"]'
const WINDOW_CONTROL_SELECTOR = '.window-controls button'

const NAVIGATION_HISTORY_CONTROLS = 2
const DASHBOARD_CONTROLS = 1
// see NGG-244: repo-source.open + the source menu trigger are the only
// always-rendered action controls - the dropdown's own contents (the
// remote-connect trigger, Clone) only mount once the menu is opened.
const TOPBAR_ACTION_CONTROLS = 2
const NEW_TAB_CONTROLS = 1
const TAB_MENU_CONTROLS = 1
const CONTROLS_PER_TAB = 2
const REPO_SOURCE_OPEN_SELECTOR = '[data-ui="repo-source.open"]'
const REPO_SOURCE_MENU_TRIGGER_SELECTOR = '[data-ui="repo-source.group"] [data-ui="menu-button.trigger"]'
const REPO_SOURCE_MENU_PANEL_SELECTOR = '[data-ui="menu-button.panel"]'
const REPO_SOURCE_REMOTE_SELECTOR = '[data-ui="repo-source.remote"]'
const REPO_SOURCE_CLONE_SELECTOR = '[data-ui="repo-source.clone"]'
// see NGG-244: the dialog itself is teleported to document.body by GcModal,
// outside the wrapper's own tree - query the live document, not `wrapper`,
// matching the established convention in GcModal.spec.ts.
const REMOTE_CONNECT_FORM_SELECTOR = '[data-ui="remote-connect.body"]'
const CLONE_MODAL_BODY_SELECTOR = '[data-ui="clone-modal.body"]'

// see NGG-244: the dropdown panel (GcMenuButton.vue) is teleported to
// document.body too, outside the wrapper's own tree - same convention.
function teleported<T extends Element = Element>(selector: string): DOMWrapper<T> {
  return new DOMWrapper<T>(document.querySelector<T>(selector))
}

const ROOT = process.cwd()
const SRC_DIR = resolve(ROOT, 'src')
const SOURCE_EXTENSIONS = ['.vue', '.ts']
const TOPBAR_RELATIVE_PATH = join('components', 'organisms', 'GcTopBar.vue')
const SHELL_RELATIVE_PATH = join('components', 'templates', 'GcAppShell.vue')
const TOPBAR_SPEC_RELATIVE_PATH = join('components', 'organisms', '__tests__', 'GcTopBar.spec.ts')
const CAPABILITY_PATH = 'src-tauri/capabilities/default.json'
const TAURI_CONFIG_PATH = 'src-tauri/tauri.conf.json'
const MAIN_WINDOW_LABEL = 'main'
const OVERLAY_TITLE_BAR_STYLE = 'Overlay'

type CapabilityFile = { permissions: string[] }
type WindowConfig = {
  label: string
  titleBarStyle?: string
  hiddenTitle?: boolean
  decorations?: boolean
  trafficLightPosition?: { x: number; y: number }
}
type TauriConfig = { app: { windows: WindowConfig[] } }

enableAutoUnmount(afterEach)
beforeEach(() => {
  openRepositoryMock.mockReset()
  vi.resetAllMocks()
  navigationMock.openPath.mockResolvedValue(undefined)
  commands.getJobProgress.mockResolvedValue({ status: 'error', error: { code: 'job_not_found', message: 'Job is not registered' } })
  commands.listSshConfigHosts.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, hosts: [] } })
  commands.listRemoteDirectory.mockResolvedValue({ status: 'error', error: { code: 'remote_directory', message: 'not fixtured in this suite' } })
})
afterEach(() => { document.body.innerHTML = '' })

function setup(platform: HostPlatform = 'macos') {
  setTestHostPlatform(platform)
  const pinia = createPinia()
  const workspace = useWorkspaceStore(pinia)
  workspace.openRepositoryTab(FIRST_REPO)
  workspace.openRepositoryTab(SECOND_REPO)
  const wrapper = mount(GcTopBar, { attachTo: document.body, global: { plugins: [pinia] } })
  return { wrapper, workspace }
}

it('publishes one window control failure from the shell store', async () => {
  const { wrapper } = setup()
  const failure = 'Window unavailable'
  const retry = vi.fn().mockResolvedValue(undefined)
  wrapper.getComponent(GcWindowControls).vm.$emit('failure', { operation: 'minimize', message: failure, retry })
  await nextTick()
  const messages = useMessagesStore().items.filter(item => item.text === failure)
  expect(messages).toHaveLength(1)
  expect(messages[0]?.action?.label).toBe(WINDOW_CHROME_COPY.retry)
  await messages[0]?.action?.run()
  expect(retry).toHaveBeenCalledOnce()
})

it('dismisses only the successful window control failure', async () => {
  const { wrapper } = setup()
  const controls = wrapper.getComponent(GcWindowControls)
  controls.vm.$emit('failure', { operation: 'minimize', message: 'Minimize unavailable', retry: vi.fn() })
  controls.vm.$emit('failure', { operation: 'close', message: 'Close unavailable', retry: vi.fn() })
  await nextTick()
  expect(useMessagesStore().items).toHaveLength(2)
  expect(useMessagesStore().items.every(item => item.action?.label === WINDOW_CHROME_COPY.retry)).toBe(true)

  controls.vm.$emit('success', 'minimize')
  await nextTick()

  expect(useMessagesStore().items.map(item => item.text)).toEqual(['Close unavailable'])
})

function readRepositoryFile(path: string): string {
  return readFileSync(resolve(ROOT, path), 'utf8')
}

function sourceFiles(directory: string): string[] {
  return readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const path = join(directory, entry.name)
    if (entry.isDirectory()) return sourceFiles(path)
    return SOURCE_EXTENSIONS.some((extension) => entry.name.endsWith(extension)) ? [path] : []
  })
}

function dragRegions(wrapper: VueWrapper): Element[] {
  const root: Element = wrapper.element
  const nested = Array.from(root.querySelectorAll(DRAG_REGION_SELECTOR))
  return root.matches(DRAG_REGION_SELECTOR) ? [root, ...nested] : nested
}

function spacerOf(wrapper: VueWrapper): Element {
  const header = wrapper.get('header').element
  const spacers = dragRegions(wrapper).filter((region) => region !== header)
  const spacer = spacers[0]
  if (spacers.length !== 1 || spacer === undefined) throw new Error('Expected exactly one drag region spacer')
  return spacer
}

function controlPopulation(wrapper: VueWrapper, tabCount: number, expectedWindowControls: number): number {
  expect(tabCount).toBeGreaterThan(0)
  const globalSearchControls = wrapper.findAll(GLOBAL_SEARCH_SELECTOR)
  expect(globalSearchControls).toHaveLength(1)
  expect(wrapper.findAll(NAVIGATION_HISTORY_SELECTOR)).toHaveLength(NAVIGATION_HISTORY_CONTROLS)
  expect(wrapper.findAll(DASHBOARD_SELECTOR)).toHaveLength(DASHBOARD_CONTROLS)
  expect(wrapper.findAll(TAB_MEMBER_SELECTOR)).toHaveLength(tabCount)
  expect(wrapper.findAll(TAB_CLOSE_SELECTOR)).toHaveLength(tabCount)
  expect(wrapper.findAll(NEW_TAB_SELECTOR)).toHaveLength(NEW_TAB_CONTROLS)
  expect(wrapper.findAll(TAB_MENU_SELECTOR)).toHaveLength(TAB_MENU_CONTROLS)
  expect(wrapper.findAll(REPO_SOURCE_OPEN_SELECTOR)).toHaveLength(1)
  expect(wrapper.findAll(REPO_SOURCE_MENU_TRIGGER_SELECTOR)).toHaveLength(1)
  const windowControls = wrapper.findAll(WINDOW_CONTROL_SELECTOR)
  expect(windowControls).toHaveLength(expectedWindowControls)
  expect(teleported(REPO_SOURCE_MENU_PANEL_SELECTOR).exists()).toBe(false)
  return NAVIGATION_HISTORY_CONTROLS + DASHBOARD_CONTROLS + TOPBAR_ACTION_CONTROLS + NEW_TAB_CONTROLS + TAB_MENU_CONTROLS + CONTROLS_PER_TAB * tabCount + globalSearchControls.length + expectedWindowControls
}

function mainWindow(): WindowConfig {
  const config = JSON.parse(readRepositoryFile(TAURI_CONFIG_PATH)) as TauriConfig
  const window = config.app.windows.find(({ label }) => label === MAIN_WINDOW_LABEL)
  if (window === undefined) throw new Error(`Missing ${MAIN_WINDOW_LABEL} window in ${TAURI_CONFIG_PATH}`)
  return window
}

describe('GcTopBar drag region', () => {
  it('marks the header and the flexible spacer as bare drag regions and nothing else', () => {
    const { wrapper } = setup()
    const regions = dragRegions(wrapper)
    expect(regions).toHaveLength(EXPECTED_DRAG_REGIONS)
    const header = wrapper.get('header').element
    expect(regions).toContain(header)
    expect(header.getAttribute(DRAG_REGION_ATTRIBUTE)).toBe(BARE_DRAG_REGION)
    const spacer = spacerOf(wrapper)
    expect(spacer.tagName).toBe('DIV')
    expect(spacer.children).toHaveLength(0)
    expect(spacer.getAttribute(DRAG_REGION_ATTRIBUTE)).toBe(BARE_DRAG_REGION)
  })

  it('floors the spacer width and lets the workspace tabs absorb the shrinking instead', () => {
    const { wrapper } = setup()
    const spacer = spacerOf(wrapper)
    expect(SPACER_LAYOUT_CLASSES.length).toBeGreaterThan(0)
    for (const layoutClass of SPACER_LAYOUT_CLASSES) expect(spacer.classList.contains(layoutClass)).toBe(true)
    const tabs = wrapper.get(DASHBOARD_SELECTOR).element.parentElement
    if (tabs === null) throw new Error('Missing workspace tabs container')
    expect(TABS_LAYOUT_CLASSES.length).toBeGreaterThan(0)
    for (const layoutClass of TABS_LAYOUT_CLASSES) expect(tabs.classList.contains(layoutClass)).toBe(true)
  })

  it('keeps search discoverable in the toolbar at narrow widths', () => {
    const { wrapper } = setup()
    const search = wrapper.get('[data-ui="global-search"]')
    expect(search.classes()).not.toContain('hidden')
    expect(search.get(GLOBAL_SEARCH_SELECTOR).attributes('aria-label')).toBeTruthy()
  })

  it.each([
    { platform: 'macos', expectedWindowControls: 0 },
    { platform: 'linux', expectedWindowControls: 3 },
  ] as const)('keeps every $platform interactive control out of the drag predicate', ({ platform, expectedWindowControls }) => {
    const { wrapper, workspace } = setup(platform)
    expect(wrapper.element.tagName).toBe('HEADER')
    const controls = wrapper.findAll('button')
    expect(controls).toHaveLength(controlPopulation(wrapper, workspace.tabCount, expectedWindowControls))
    const carrying = controls.filter((control) => control.attributes(DRAG_REGION_ATTRIBUTE) !== undefined)
    expect(carrying.map((control) => control.attributes('data-ui') ?? control.text())).toEqual([])
    const deep = dragRegions(wrapper).filter((region) => region.getAttribute(DRAG_REGION_ATTRIBUTE) === DEEP_DRAG_REGION)
    expect(deep).toEqual([])
  })
})

describe('window drag capability', () => {
  it('grants the start-dragging permission for exactly the files that declare a drag region', () => {
    const files = sourceFiles(SRC_DIR)
    const relative = files.map((file) => file.slice(SRC_DIR.length + 1))
    expect(relative).toContain(TOPBAR_RELATIVE_PATH)
    expect(relative).toContain(TOPBAR_SPEC_RELATIVE_PATH)

    const dragRegionFiles = files
      .filter((file) => !file.includes('__tests__') && readFileSync(file, 'utf8').includes(DRAG_REGION_ATTRIBUTE))
      .map((file) => file.slice(SRC_DIR.length + 1))
    expect(relative.length).toBeGreaterThan(dragRegionFiles.length)
    expect([...dragRegionFiles].sort()).toEqual([TOPBAR_RELATIVE_PATH, SHELL_RELATIVE_PATH].sort())

    const capability = JSON.parse(readRepositoryFile(CAPABILITY_PATH)) as CapabilityFile
    expect(capability.permissions).toContain(DRAG_PERMISSION)
  })
})

describe('macOS overlay title bar', () => {
  it('keeps decorations enabled with an overlay title bar so the traffic light position is honoured', () => {
    const window = mainWindow()
    expect(window.titleBarStyle).toBe(OVERLAY_TITLE_BAR_STYLE)
    expect(window.hiddenTitle).toBe(true)
    expect(window.decorations).toBeUndefined()
    expect(window.trafficLightPosition).toBeDefined()
  })
})

// see NGG-244: Open/Remote/Clone unified into one split control - a
// primary Open button plus a dropdown for the alternatives.
describe('repository source control', () => {
  it('keeps one publication when the repository opener reports a failure', async () => {
    openRepositoryMock.mockImplementation(() => {
      useMessagesStore().add({ key: 'repository-open:picker', severity: 'error',
        source: SHELL_COPY.repository, text: SHELL_COPY.ipcFailed })
    })
    const { wrapper } = setup()
    await wrapper.get(REPO_SOURCE_OPEN_SELECTOR).trigger('click')
    await nextTick()
    const published = useMessagesStore().items.filter(item => item.text === SHELL_COPY.ipcFailed)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  it('keeps the default click on the primary button wired to openRepository, without opening the dropdown', async () => {
    const { wrapper } = setup()
    await wrapper.get(REPO_SOURCE_OPEN_SELECTOR).trigger('click')
    expect(openRepositoryMock).toHaveBeenCalledTimes(1)
    expect(teleported(REPO_SOURCE_MENU_PANEL_SELECTOR).exists()).toBe(false)
  })

  it('reveals the remote entry and an enabled Clone entry from the dropdown', async () => {
    const { wrapper } = setup()
    expect(teleported(REPO_SOURCE_MENU_PANEL_SELECTOR).exists()).toBe(false)
    await wrapper.get(REPO_SOURCE_MENU_TRIGGER_SELECTOR).trigger('click')
    await nextTick()
    const panel = teleported(REPO_SOURCE_MENU_PANEL_SELECTOR)
    expect(panel.attributes('role')).toBe('menu')
    expect(panel.classes()).toContain('gc-surface--menu')
    const items = panel.findAll('[role="menuitem"]')
    expect(items.length).toBeGreaterThan(0)
    expect(items.map(item => item.attributes('data-ui'))).toEqual(['repo-source.remote', 'repo-source.clone'])
    const remote = teleported(REPO_SOURCE_REMOTE_SELECTOR)
    expect(remote.attributes('role')).toBe('menuitem')
    const clone = teleported(REPO_SOURCE_CLONE_SELECTOR)
    expect(clone.attributes('role')).toBe('menuitem')
    expect(clone.attributes('disabled')).toBeUndefined()
    expect(clone.text()).toContain(SHELL_COPY.clone)
    expect(openRepositoryMock).not.toHaveBeenCalled()
  })

  it('opens on ArrowDown from the trigger, focuses the first entry, and closes on Escape returning focus', async () => {
    const { wrapper } = setup()
    const trigger = wrapper.get(REPO_SOURCE_MENU_TRIGGER_SELECTOR)
    if (!(trigger.element instanceof HTMLElement)) throw new Error('Expected the trigger to be an HTMLElement')
    trigger.element.focus()
    await trigger.trigger('keydown', { key: 'ArrowDown' })
    await nextTick()
    expect(teleported(REPO_SOURCE_MENU_PANEL_SELECTOR).exists()).toBe(true)
    expect(document.activeElement).toBe(teleported(REPO_SOURCE_REMOTE_SELECTOR).element)
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await nextTick()
    expect(teleported(REPO_SOURCE_MENU_PANEL_SELECTOR).exists()).toBe(false)
    expect(document.activeElement).toBe(trigger.element)
  })

  it('closes the dropdown on an outside click', async () => {
    const { wrapper } = setup()
    await wrapper.get(REPO_SOURCE_MENU_TRIGGER_SELECTOR).trigger('click')
    await nextTick()
    expect(teleported(REPO_SOURCE_MENU_PANEL_SELECTOR).exists()).toBe(true)
    document.body.dispatchEvent(new Event('pointerdown', { bubbles: true }))
    await nextTick()
    expect(teleported(REPO_SOURCE_MENU_PANEL_SELECTOR).exists()).toBe(false)
  })

  // see NGG-244: regression coverage for the bug marc hit live - the dialog
  // used to be mounted INSIDE the menu panel, so the same click that
  // activated it also tore it down via the panel's own auto-close-on-click.
  it('activating the remote entry opens the remote-connect dialog, which stays mounted after the menu closes', async () => {
    const { wrapper } = setup()
    expect(document.querySelector(REMOTE_CONNECT_FORM_SELECTOR)).toBeNull()
    await wrapper.get(REPO_SOURCE_MENU_TRIGGER_SELECTOR).trigger('click')
    await nextTick()
    await teleported(REPO_SOURCE_REMOTE_SELECTOR).trigger('click')
    await nextTick()
    expect(teleported(REPO_SOURCE_MENU_PANEL_SELECTOR).exists()).toBe(false)
    expect(document.querySelector(REMOTE_CONNECT_FORM_SELECTOR)).not.toBeNull()
  })

  // see NGG-285: same regression shape as the remote-connect dialog above -
  // the clone modal must survive the dropdown panel's own auto-close.
  it('activating the clone entry opens the clone modal, which stays mounted after the menu closes', async () => {
    const { wrapper } = setup()
    expect(document.querySelector(CLONE_MODAL_BODY_SELECTOR)).toBeNull()
    await wrapper.get(REPO_SOURCE_MENU_TRIGGER_SELECTOR).trigger('click')
    await nextTick()
    await teleported(REPO_SOURCE_CLONE_SELECTOR).trigger('click')
    await nextTick()
    expect(teleported(REPO_SOURCE_MENU_PANEL_SELECTOR).exists()).toBe(false)
    expect(document.querySelector(CLONE_MODAL_BODY_SELECTOR)).not.toBeNull()
  })

  it('opens the clone modal when a clone is requested through the shell store', async () => {
    setup()
    expect(document.querySelector(CLONE_MODAL_BODY_SELECTOR)).toBeNull()
    useShellStore().requestClone()
    await nextTick()
    expect(document.querySelector(CLONE_MODAL_BODY_SELECTOR)).not.toBeNull()
  })

  // see NGG-244: repo-source.group (GcTopBar.vue:35) carries overflow-hidden
  // deliberately, to clip the split control's rounded corners - that same
  // overflow-hidden used to clip the dropdown panel itself, painting it
  // inside the 36px button bar. The group must keep clipping its own
  // corners while the panel, walked from the live DOM, is not its descendant.
  it('keeps repo-source.group clipping its own corners while the dropdown panel renders outside it', async () => {
    const { wrapper } = setup()
    await wrapper.get(REPO_SOURCE_MENU_TRIGGER_SELECTOR).trigger('click')
    await nextTick()
    const panel = document.querySelector<HTMLElement>(REPO_SOURCE_MENU_PANEL_SELECTOR)
    if (panel === null) throw new Error('panel is not rendered')
    const group = wrapper.get('[data-ui="repo-source.group"]').element
    expect(group.classList.contains('gc-surface')).toBe(true)
    expect(group.classList.contains('overflow-hidden')).toBe(true)
    expect(group.contains(panel)).toBe(false)
    expect(panel.parentElement).toBe(document.body)
  })

  it('closes the dropdown menu when the remote entry is activated', async () => {
    const { wrapper } = setup()
    await wrapper.get(REPO_SOURCE_MENU_TRIGGER_SELECTOR).trigger('click')
    await nextTick()
    expect(teleported(REPO_SOURCE_MENU_PANEL_SELECTOR).exists()).toBe(true)
    await teleported(REPO_SOURCE_REMOTE_SELECTOR).trigger('click')
    await nextTick()
    expect(teleported(REPO_SOURCE_MENU_PANEL_SELECTOR).exists()).toBe(false)
  })
})

// see NGG-297: the connect dialog used to render underneath the still-open
// clone modal - both teleported to document.body, same convention as the
// dropdown-panel regressions above.
describe('clone modal remote connect handoff', () => {
  const CLONE_TAB_REMOTE_SELECTOR = '[data-ui="clone-modal.tab-remote"]'
  const CLONE_REMOTE_NO_SESSION_SELECTOR = '[data-ui="clone-modal.remote-no-session"]'
  const CLONE_REMOTE_CONNECT_SELECTOR = '[data-ui="clone-modal.remote-connect"]'
  const CONNECT_MANUAL_ENTRY_SELECTOR = '[data-ui="remote-connect.manual-entry"]'
  const CONNECT_HOST_SELECTOR = '[data-ui="remote-connect.host"]'
  const CONNECT_PORT_SELECTOR = '[data-ui="remote-connect.port"]'
  const CONNECT_PATH_SELECTOR = '[data-ui="remote-connect.path"]'
  const CONNECT_LABEL_SELECTOR = '[data-ui="remote-connect.label"]'
  const CONNECT_FORM_SELECTOR = '[data-ui="remote-connect.form"]'
  const CONNECT_MODAL_CLOSE_SELECTOR = '[data-modal-close]'
  const CLONE_REMOTE_URL_SELECTOR = '[data-ui="clone-modal.remote-url"]'
  const CONNECT_ENDPOINT = 'remote://16-session_a_1234567-incarnation_12345/grant_12345678901'

  async function openCloneOnRemoteTabThenConnect(wrapper: VueWrapper): Promise<void> {
    await wrapper.get(REPO_SOURCE_MENU_TRIGGER_SELECTOR).trigger('click')
    await nextTick()
    await teleported(REPO_SOURCE_CLONE_SELECTOR).trigger('click')
    await nextTick()
    await teleported(CLONE_TAB_REMOTE_SELECTOR).trigger('click')
    expect(teleported(CLONE_REMOTE_NO_SESSION_SELECTOR).exists()).toBe(true)
    await teleported(CLONE_REMOTE_CONNECT_SELECTOR).trigger('click')
    await flushPromises()
  }

  it('closes the clone modal and opens the connect dialog alone', async () => {
    const { wrapper } = setup()
    await openCloneOnRemoteTabThenConnect(wrapper)
    expect(document.querySelector(CLONE_MODAL_BODY_SELECTOR)).toBeNull()
    expect(document.querySelector(REMOTE_CONNECT_FORM_SELECTOR)).not.toBeNull()
  })

  it('reopens the clone modal on the Remote tab with the just-connected host preselected on success', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({
      status: 'ok',
      data: {
        schemaVersion: 1, sessionId: 'session_a_1234567', incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
        repositories: [{ endpoint: CONNECT_ENDPOINT, grantId: 'grant_12345678901', label: 'gitvane' }],
      },
    })
    const { wrapper } = setup()
    await openCloneOnRemoteTabThenConnect(wrapper)
    await teleported(CONNECT_MANUAL_ENTRY_SELECTOR).trigger('click')
    await teleported<HTMLInputElement>(CONNECT_HOST_SELECTOR).setValue('box-96core')
    await teleported<HTMLInputElement>(CONNECT_PORT_SELECTOR).setValue(22)
    await teleported<HTMLInputElement>(CONNECT_PATH_SELECTOR).setValue('/home/ada/project')
    await teleported<HTMLInputElement>(CONNECT_LABEL_SELECTOR).setValue('gitvane')
    await teleported(CONNECT_FORM_SELECTOR).trigger('submit')
    await flushPromises()
    expect(navigationMock.openPath).not.toHaveBeenCalled()
    expect(document.querySelector(REMOTE_CONNECT_FORM_SELECTOR)).toBeNull()
    const reopened = teleported(CLONE_MODAL_BODY_SELECTOR)
    expect(reopened.exists()).toBe(true)
    expect(teleported(CLONE_TAB_REMOTE_SELECTOR).attributes('aria-selected')).toBe('true')
    expect(document.querySelector(CLONE_REMOTE_NO_SESSION_SELECTOR)).toBeNull()
    expect(document.querySelector(CLONE_REMOTE_URL_SELECTOR)).not.toBeNull()
  })

  it('reopens the clone modal on the Remote tab as it was when the connect dialog is cancelled', async () => {
    const { wrapper } = setup()
    await openCloneOnRemoteTabThenConnect(wrapper)
    await teleported(CONNECT_MODAL_CLOSE_SELECTOR).trigger('click')
    await nextTick()
    expect(document.querySelector(REMOTE_CONNECT_FORM_SELECTOR)).toBeNull()
    expect(teleported(CLONE_MODAL_BODY_SELECTOR).exists()).toBe(true)
    expect(teleported(CLONE_TAB_REMOTE_SELECTOR).attributes('aria-selected')).toBe('true')
    expect(teleported(CLONE_REMOTE_NO_SESSION_SELECTOR).exists()).toBe(true)
  })
})
