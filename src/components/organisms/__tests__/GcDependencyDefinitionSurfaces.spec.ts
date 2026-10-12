import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import * as api from '@/api/dependencyInsights'
import { dependencyInsight, dependencySelection } from '@/api/__tests__/dependencyInsightsFixtures'
import GcDependencyPopover from '@/components/molecules/GcDependencyPopover.vue'
import GcDependencyDetailPane from '@/components/organisms/GcDependencyDetailPane.vue'
import {
  ADVISORY_CONFIGURATION_COPY, DEPENDENCY_DEFINITION_SECTION_IDS, DEPENDENCY_DETAIL_COPY,
  DEPENDENCY_INTEGRATION_COPY,
} from '@/constants/dependencyInsights'
import { useDependencyInsightsStore } from '@/stores/dependencyInsights'
import { useSettingsStore } from '@/stores/settings'
import type { DependencyInsight } from '@/types/generated/bindings'

vi.mock('@/api/dependencyInsights', async (importOriginal) => ({
  ...await importOriginal<typeof import('@/api/dependencyInsights')>(),
  analyzeDependencies: vi.fn(), scanDependenciesOnline: vi.fn(), getDependencyInsight: vi.fn(),
  compareDependencies: vi.fn(), getAdvisoryCorpusStatus: vi.fn(), syncAdvisoryCorpus: vi.fn(),
}))

enableAutoUnmount(afterEach)
beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
  vi.stubGlobal('ResizeObserver', class { observe(): void {} disconnect(): void {} })
})
afterEach(() => { vi.unstubAllGlobals(); document.body.innerHTML = '' })

const MINIMUM_SECTIONS = 2
const GREEN_CLASS = 'text-green'

interface DefinitionPair {
  section: string
  label: string
  value: string
}

function sharedPairs(root: ParentNode): DefinitionPair[] {
  const shared: readonly string[] = DEPENDENCY_DEFINITION_SECTION_IDS
  const pairs: DefinitionPair[] = []
  for (const section of Array.from(root.querySelectorAll('[data-definition-section]'))) {
    const id = section.getAttribute('data-definition-section')
    if (id === null || !shared.includes(id)) continue
    const terms = Array.from(section.querySelectorAll('[data-definition-term]'))
    const values = Array.from(section.querySelectorAll('[data-definition-value]'))
    expect(values).toHaveLength(terms.length)
    for (const [index, term] of terms.entries()) {
      pairs.push({
        section: id,
        label: term.textContent?.trim() ?? '',
        value: values[index]?.textContent?.trim() ?? '',
      })
    }
  }
  return pairs
}

function mountPopover(insight: DependencyInsight) {
  const anchor = document.createElement('button')
  anchor.textContent = insight.identity.name
  document.body.append(anchor)
  return mount(GcDependencyPopover, {
    props: {
      id: 'dependency-parity',
      target: { version: insight.resolved?.version ?? null, identity: { ...insight.identity }, anchor, anchorText: anchor.textContent, anchorRect: anchor.getBoundingClientRect() },
      loading: false, pinned: false, insight,
    },
    attachTo: document.body,
  })
}

function popoverPanel(): HTMLElement {
  const value = document.querySelector<HTMLElement>('[data-dependency-popover]')
  if (value === null) throw new Error('Missing dependency popover')
  return value
}

describe('dependency definition surfaces', () => {
  it('renders the same label and value pairs in the popover and the expanded pane', async () => {
    const insight = dependencyInsight()
    vi.mocked(api.getDependencyInsight).mockResolvedValue(insight)
    await useDependencyInsightsStore().select(dependencySelection(), insight)
    const pane = mount(GcDependencyDetailPane)
    await flushPromises()
    mountPopover(insight)
    await flushPromises()

    const panePairs = sharedPairs(pane.element)
    const popoverPairs = sharedPairs(popoverPanel())
    const paneSections = new Set(panePairs.map((pair) => pair.section))

    expect(DEPENDENCY_DEFINITION_SECTION_IDS.length).toBeGreaterThanOrEqual(MINIMUM_SECTIONS)
    expect(panePairs.length).toBeGreaterThan(paneSections.size)
    expect(paneSections.size).toBe(DEPENDENCY_DEFINITION_SECTION_IDS.length)
    expect(popoverPairs).toEqual(panePairs)

    const manifestPair = panePairs.find((pair) => pair.label === DEPENDENCY_DETAIL_COPY.manifestPath)
    if (manifestPair === undefined) throw new Error('Missing manifest pair')
    expect(manifestPair.value).toBe(insight.identity.manifestPath)
    for (const pair of panePairs) expect(pair.value.length).toBeGreaterThan(0)
  })

  it('offers both resolving actions when advisory matching is only unconfigured', async () => {
    const insight = dependencyInsight()
    vi.mocked(api.getDependencyInsight).mockResolvedValue(insight)
    await useDependencyInsightsStore().select(dependencySelection(), insight)
    const settings = useSettingsStore()
    settings.loaded = true
    const wrapper = mount(GcDependencyDetailPane)
    await flushPromises()

    const notice = wrapper.get('[data-advisory-configuration]')
    expect(notice.attributes('data-state')).toBe('notConfigured')
    expect(notice.text()).toContain(ADVISORY_CONFIGURATION_COPY.notConfigured.title)
    expect(notice.text()).not.toContain(ADVISORY_CONFIGURATION_COPY.failed.title)

    const actions = wrapper.get('[data-advisory-actions]')
    const buttons = actions.findAll('button')
    expect(buttons.length).toBeGreaterThanOrEqual(MINIMUM_SECTIONS)
    expect(actions.get('[data-sync-corpus]').text()).toContain(DEPENDENCY_DETAIL_COPY.sync)
    expect(actions.get('[data-scan-dependency]').text()).toContain(DEPENDENCY_INTEGRATION_COPY.onlineScan)
    expect(actions.get('[data-sync-corpus]').attributes('disabled')).toBeUndefined()
    for (const button of buttons) expect(button.classes()).not.toContain(GREEN_CLASS)
    expect(notice.classes()).not.toContain(GREEN_CLASS)
    expect(notice.find(`.${GREEN_CLASS}`).exists()).toBe(false)
  })

  it('marks a failed analysis distinctly and withholds the configuration actions from it', async () => {
    const store = useDependencyInsightsStore()
    const settings = useSettingsStore()
    settings.loaded = true
    const wrapper = mount(GcDependencyDetailPane)
    await flushPromises()

    const unconfigured = wrapper.get('[data-advisory-configuration]')
    const unconfiguredState = unconfigured.attributes('data-state')
    const unconfiguredIcon = unconfigured.get('svg').html()
    expect(unconfiguredState).toBe('notConfigured')
    expect(wrapper.find('[data-advisory-actions]').exists()).toBe(true)

    store.detail = { status: 'failed', data: null, message: null, refusal: null }
    await flushPromises()

    const failed = wrapper.get('[data-advisory-configuration]')
    expect(failed.attributes('data-state')).toBe('failed')
    expect(failed.attributes('data-state')).not.toBe(unconfiguredState)
    expect(failed.text()).not.toContain(ADVISORY_CONFIGURATION_COPY.failed.title)
    expect(failed.text()).not.toContain(ADVISORY_CONFIGURATION_COPY.notConfigured.title)
    expect(failed.find('svg').exists()).toBe(false)
    expect(unconfiguredIcon.length).toBeGreaterThan(0)
    expect(failed.classes()).not.toContain(GREEN_CLASS)
    expect(failed.find(`.${GREEN_CLASS}`).exists()).toBe(false)

    expect(wrapper.find('[data-advisory-actions]').exists()).toBe(false)
    expect(wrapper.find('[data-sync-corpus]').exists()).toBe(false)
    expect(wrapper.find('[data-scan-dependency]').exists()).toBe(false)
    expect(wrapper.find('[data-refresh-dependency]').exists()).toBe(true)
  })
})
