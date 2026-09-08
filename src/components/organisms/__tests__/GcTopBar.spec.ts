import { readFileSync, readdirSync } from 'node:fs'
import { join, resolve } from 'node:path'

import { enableAutoUnmount, mount, type VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it } from 'vitest'

import GcTopBar from '@/components/organisms/GcTopBar.vue'
import { SHELL_COPY } from '@/constants/copy'
import { TOPBAR_DRAG_REGION_CLASSES } from '@/constants/shell'
import { CLASS_SEPARATOR, WORKSPACE_TABS_LAYOUT_CLASSES } from '@/constants/workspace'
import { useWorkspaceStore } from '@/stores/workspace'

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

const NAVIGATION_HISTORY_CONTROLS = 2
const DASHBOARD_CONTROLS = 1
const TOPBAR_ACTION_CONTROLS = 2
const NEW_TAB_CONTROLS = 1
const CONTROLS_PER_TAB = 2
const TOPBAR_ACTION_LABELS = [SHELL_COPY.open, SHELL_COPY.clone]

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

function setup() {
  const pinia = createPinia()
  const workspace = useWorkspaceStore(pinia)
  workspace.openRepositoryTab(FIRST_REPO)
  workspace.openRepositoryTab(SECOND_REPO)
  const wrapper = mount(GcTopBar, { attachTo: document.body, global: { plugins: [pinia] } })
  return { wrapper, workspace }
}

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

function controlPopulation(wrapper: VueWrapper, tabCount: number): number {
  expect(tabCount).toBeGreaterThan(0)
  expect(wrapper.findAll(NAVIGATION_HISTORY_SELECTOR)).toHaveLength(NAVIGATION_HISTORY_CONTROLS)
  expect(wrapper.findAll(DASHBOARD_SELECTOR)).toHaveLength(DASHBOARD_CONTROLS)
  expect(wrapper.findAll(TAB_MEMBER_SELECTOR)).toHaveLength(tabCount)
  expect(wrapper.findAll(TAB_CLOSE_SELECTOR)).toHaveLength(tabCount)
  expect(wrapper.findAll(NEW_TAB_SELECTOR)).toHaveLength(NEW_TAB_CONTROLS)
  const actions = wrapper.findAll('button').filter((control) => TOPBAR_ACTION_LABELS.some((label) => control.text().includes(label)))
  expect(actions).toHaveLength(TOPBAR_ACTION_CONTROLS)
  return NAVIGATION_HISTORY_CONTROLS + DASHBOARD_CONTROLS + TOPBAR_ACTION_CONTROLS + NEW_TAB_CONTROLS + CONTROLS_PER_TAB * tabCount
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

  it('keeps every interactive control out of the drag predicate', () => {
    const { wrapper, workspace } = setup()
    expect(wrapper.element.tagName).toBe('HEADER')
    const controls = wrapper.findAll('button')
    expect(controls).toHaveLength(controlPopulation(wrapper, workspace.tabCount))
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
