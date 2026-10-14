import { parse } from 'vue/compiler-sfc'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import type { VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import type { Pinia } from 'pinia'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h, ref } from 'vue'
import type { Component } from 'vue'

import GcExplorerAction from '@/components/atoms/GcExplorerAction.vue'
import GcIconAction from '@/components/atoms/GcIconAction.vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import GcCommitHash from '@/components/molecules/GcCommitHash.vue'
import GcWorkspaceSidebarHeader from '@/components/organisms/GcWorkspaceSidebarHeader.vue'
import { available, entry, inspection } from '@/composables/__tests__/submoduleFixtures'
import { diffFile, mixedHunk } from '@/components/molecules/__tests__/diffFixtures'
import { childCommit, FIXTURE_NOW_MS, makeBranch } from '@/components/molecules/__tests__/repositoryFixtures'
import { COMMIT_GRAPH_VISIBLE_LANE_LIMIT } from '@/constants/graph'
import { ISSUE_FILTER_IDS, ISSUE_SORT_IDS, ISSUE_SOURCE_IDS, ISSUE_STATE_IDS } from '@/constants/repositoryIssues'
import { REVIEW_DIFF_COPY } from '@/constants/reviewDiff'
import { REPOSITORY_COMMAND_KINDS } from '@/constants/repositoryCommands'
import { SHORT_OID_LENGTH } from '@/constants/oid'
import { commands } from '@/types/generated/bindings'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { useRepositoryStore } from '@/stores/repository'
import { useRecentRepositories } from '@/stores/recentRepositories'
import { useSettingsStore } from '@/stores/settings'

enableAutoUnmount(afterEach)
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals() })

const sources = import.meta.glob('../**/*.vue', {
  eager: true,
  import: 'default',
  query: '?raw',
}) as Record<string, string>
const components = import.meta.glob('../**/*.vue', { import: 'default' }) as Record<string, () => Promise<Component>>

const oid = 'a'.repeat(40)
const title = 'native title must not render'
const expectedConsumers = 18
const expectedDeclarations = 31
const switcherRepoPath = '/repo'
const switcherBranch = makeBranch('main', childCommit.sha)

type Fixture = {
  props?: Record<string, unknown>
  stubs?: Record<string, boolean>
  trigger?: string
  instances?: number
  prepare?: (pinia: Pinia) => void
  exercise?: (wrapper: VueWrapper) => Promise<void>
  cases?: { declaration: number; trigger: string; props?: Record<string, unknown>; exercise?: (wrapper: VueWrapper) => Promise<void> }[]
}

const contextLineCount = 30
const contextLine = 'x\n'
const contextLineBytes = Array.from(new TextEncoder().encode(contextLine))
const firstJobSequence = 1
const oldPathBytes = Array.from(new TextEncoder().encode('before.ts'))
const newPathBytes = Array.from(new TextEncoder().encode('after.ts'))
const contextFile = {
  ...diffFile,
  context: { id: oid, target: { kind: 'workdirToIndex' as const }, oldPathBytes, newPathBytes,
    oldLineCount: contextLineCount, newLineCount: contextLineCount },
}
const gap = { id: 0, oldStart: 1, newStart: 1, count: mixedHunk.oldStart - 1, head: [], tail: [], loading: false, error: null,
  allowUp: true, allowDown: true }
const fixtures: Record<string, Fixture> = {
  GcIconAction: { props: { label: 'Icon action', icon: 'copy', variant: 'icon', title }, trigger: 'button[aria-label="Icon action"]' },
  GcProviderCheckGroup: { props: { group: { name: 'Checks', counts: { failure: 0, pending: 0, success: 1, skipped: 0, cancelled: 0 },
    rows: [{ source: 'check', state: 'success', jobId: null, check: { id: 'check', name: 'Check', status: 'completed',
      conclusion: 'success', headOid: oid, workflow: 'Checks', jobId: null, webUrl: 'https://example.test/check',
      startedAt: null, completedAt: null } }] }, headOid: oid, log: null, unavailableJobLogs: {} }, trigger: '.check-link' },
  GcRepositoryDiffPanel: {
    props: { file: contextFile, path: 'after.ts', repoPath: '/repo', comparison: 'Working tree to index', focused: false },
    trigger: '[data-ui="repo.diff.less-context"]',
    prepare: () => {
      vi.spyOn(commands, 'issueJobSequence').mockResolvedValue({ status: 'ok', data: firstJobSequence })
      vi.spyOn(commands, 'getDiffContext').mockImplementation(async (_path, request) => ({ status: 'ok', data:
        Array.from({ length: request.count }, (_, index) => ({ origin: 'context' as const,
          oldLineno: request.oldStart + index, newLineno: request.newStart + index,
          content: contextLine, rawContent: contextLineBytes })) }))
    },
    exercise: async wrapper => { await wrapper.get('[data-context-up]').trigger('click'); await flushPromises() },
  },
  GcPullRequestDashboard: {
    props: { repository: { connectionId: 'github|account-1', remoteId: '42', fullPath: 'group/project',
      webUrl: 'https://github.com/group/project', canWrite: true } }, trigger: '[data-ui="pull-request.sync"]',
    prepare: pinia => {
      const store = usePullRequestDashboardStore(pinia)
      vi.spyOn(store, 'setRepository').mockImplementation(() => undefined)
      vi.spyOn(store, 'nextAutomaticSyncAt').mockReturnValue(null)
    },
  },
  GcSubmoduleInspector: { props: { path: 'vendor/child', entry: entry(), inspection: null, state: 'ready',
    error: null, issues: [], openable: false, subtrees: [], subtreeState: 'ready', subtreeError: null,
    isSubtreePullPending: () => false, actionPending: false }, cases: [
      { declaration: 0, trigger: '[data-ui="submodule-inspector.head-pin-help"]' },
      { declaration: 1, trigger: '[data-ui="submodule-inspector.index-pin-help"]' },
      { declaration: 2, trigger: '[data-ui="submodule-inspector.detached-help"]',
        props: { inspection: inspection({ checkout: available({ head: { kind: 'detached', oid } }) }) } },
    ] },
  GcPrDiffViewer: { props: { files: [] }, cases: [
    { declaration: 0, trigger: `button[aria-label="${REVIEW_DIFF_COPY.previousFile}"]` },
    { declaration: 1, trigger: `button[aria-label="${REVIEW_DIFF_COPY.nextFile}"]` },
    { declaration: 2, trigger: `button[aria-label="${REVIEW_DIFF_COPY.previousHunk}"]` },
    { declaration: 3, trigger: `button[aria-label="${REVIEW_DIFF_COPY.nextHunk}"]` },
  ] },
  GcCommitGraphList: { props: { commits: [childCommit],
    layout: [{ sha: childCommit.sha, row: 0, lane: COMMIT_GRAPH_VISIBLE_LANE_LIMIT, edges: [] }],
    refsBySha: new Map(), selectedSha: null, now: FIXTURE_NOW_MS }, stubs: { GcCommitGraphCanvas: true }, trigger: '[data-graph-overflow-node]',
    prepare: () => { vi.stubGlobal('ResizeObserver', class { observe() {} unobserve() {} disconnect() {} }) } },
  GcOidToken: { props: { oid }, cases: [
    { declaration: 0, trigger: '[data-ui="oid-token.value"]', props: { mode: 'short' } },
    { declaration: 1, trigger: '[data-ui="oid-token.value"]', props: { mode: 'token' } },
    { declaration: 2, trigger: '[data-ui="oid-token.copy"]', props: { mode: 'token' } },
  ] },
  GcCommitDetailPanel: { props: { now: FIXTURE_NOW_MS }, trigger: 'dt .cursor-help', prepare: pinia => {
    useRepositoryStore(pinia).$patch({ commitGraph: [childCommit], selectedSha: childCommit.sha })
  } },
  GcDependencyDiffInsights: { props: { context: { repoPath: null, reviewTabId: null, headRevision: null,
    baseRevision: null, path: 'package.json', hunks: [mixedHunk], surface: 'history' } },
    prepare: pinia => {
      const settings = useSettingsStore(pinia)
      settings.$patch({ loaded: true, settings: { ...settings.settings, dependencyInsights: {
        ...settings.settings.dependencyInsights, offlineOnly: false, onlineScanEnabled: true,
      } } })
    }, cases: [
      { declaration: 0, trigger: '[data-dependency-history]' },
      { declaration: 1, trigger: '[data-dependency-online-status]' },
      { declaration: 2, trigger: '[data-dependency-scan]' },
      { declaration: 3, trigger: '[data-dependency-settings-link]' },
    ] },
  GcRepositorySwitchers: {
    prepare: pinia => {
      useRepositoryStore(pinia).$patch({ repoPath: switcherRepoPath, loadState: 'ready', branchesLoaded: true,
        branches: [switcherBranch] })
      useRecentRepositories(pinia).recordRepository(switcherRepoPath)
    }, cases: [
      { declaration: 0, trigger: '[data-ui="repo.switch"]' },
      { declaration: 1, trigger: '[data-ui="branch.switch"]' },
    ],
  },
  GcRepositoryCommands: { trigger: '[data-ui^="repo.command."]', instances: REPOSITORY_COMMAND_KINDS.length },
  GcIssueIntakeToolbar: { props: { repoPath: '/repo', search: '', source: ISSUE_SOURCE_IDS.all,
    filter: ISSUE_FILTER_IDS.open, sort: ISSUE_SORT_IDS.updated, issueState: ISSUE_STATE_IDS.open,
    syncTooltip: 'Sync issues', syncIndicator: 'idle', loading: false, trackerLoading: false }, trigger: '[data-ui="issues.refresh"]' },
  GcDiffComparisonLabels: { props: { target: { kind: 'treeToTree', oldSha: oid, newSha: 'b'.repeat(40) } }, trigger: 'code[data-diff-label-side="before"][aria-label]' },
  GcVirtualDiff: { props: { hunks: [mixedHunk], gaps: [gap] }, cases: [
    { declaration: 0, trigger: '[data-context-up]' },
    { declaration: 1, trigger: '[data-context-down]' },
  ] },
  GcCommitHash: { props: { sha: childCommit.sha }, cases: [
    { declaration: 0, trigger: '[data-ui="commit-hash.reveal"]' },
    { declaration: 1, trigger: '[data-ui="commit-hash.copy"]' },
  ] },
  GcExplorerWorktreeControl: { props: { path: '/repo', dirtyCount: 0 }, trigger: '[data-ui="explorer-worktree-badge"]' },
  GcExplorerRefRow: { props: { branch: switcherBranch }, trigger: '[data-ui="explorer-select-ref"]' },
}

function tooltipDeclarations(node: unknown): number {
  if (typeof node !== 'object' || node === null || !('children' in node) || !Array.isArray(node.children)) return 0
  return Number('tag' in node && node.tag === 'GcTooltip')
    + node.children.reduce((count: number, child: unknown) => count + tooltipDeclarations(child), 0)
}

describe('tooltip title contract', () => {
  it('mounts every GcTooltip consumer and checks its rendered trigger subtree', async () => {
    const consumers: string[] = []
    const declarationsByConsumer = new Map<string, number>()
    let declarations = 0
    for (const [path, source] of Object.entries(sources)) {
      const template = parse(source).descriptor.template
      if (template === null) continue
      const count = tooltipDeclarations(template.ast)
      if (count === 0) continue
      consumers.push(path)
      declarationsByConsumer.set(path, count)
      declarations += count
    }
    expect(consumers).toHaveLength(expectedConsumers)
    expect(declarations).toBe(expectedDeclarations)
    expect(consumers.map(path => path.split('/').at(-1)?.replace(/\.vue$/, '')).sort()).toEqual(Object.keys(fixtures).sort())
    let inspected = 0
    for (const path of consumers) {
      const name = path.split('/').at(-1)?.replace(/\.vue$/, '')
      if (name === undefined) throw new Error(`Missing component name for ${path}`)
      const fixture = fixtures[name]
      const load = components[path]
      if (fixture === undefined || load === undefined) throw new Error(`Missing mounted fixture for ${path}`)
      const count = declarationsByConsumer.get(path)
      if (count === undefined) throw new Error(`Missing tooltip declarations for ${path}`)
      const cases = fixture.cases ?? (count === 1 && fixture.trigger !== undefined
        ? [{ declaration: 0, trigger: fixture.trigger }] : [])
      expect(cases.map(state => state.declaration).sort((a, b) => a - b), path)
        .toEqual(Array.from({ length: count }, (_, index) => index))
      for (const state of cases) {
        const pinia = createPinia()
        fixture.prepare?.(pinia)
        const wrapper = mount(await load(), { props: { ...fixture.props, ...state.props },
          global: { plugins: [pinia], stubs: fixture.stubs } })
        await fixture.exercise?.(wrapper)
        await state.exercise?.(wrapper)
        const tooltips = wrapper.findAllComponents(GcTooltip)
        const matches = tooltips.filter(tooltip => tooltip.find(state.trigger).exists())
        expect(matches, `${path} declaration ${state.declaration}`).toHaveLength(fixture.instances ?? 1)
        for (const tooltip of matches) {
          const trigger = tooltip.get('span')
          expect(trigger.findAll('[title]'), path).toHaveLength(0)
          for (let ancestor = trigger.element.parentElement; ancestor !== null; ancestor = ancestor.parentElement) {
            expect(ancestor.hasAttribute('title'), path).toBe(false)
          }
        }
        inspected++
        wrapper.unmount()
        vi.restoreAllMocks()
        vi.unstubAllGlobals()
      }
    }
    expect(inspected).toBe(declarations)
  })

  it('shows one tooltip when hovering the commit hash OID', async () => {
    const wrapper = mount(GcCommitHash, { props: { sha: oid } })
    const oidTooltips = wrapper.findAllComponents(GcTooltip)
      .filter(tooltip => tooltip.find('[data-ui="oid-token.value"]').exists())
    expect(oidTooltips.length).toBeGreaterThan(0)
    for (const tooltip of oidTooltips) await tooltip.get('span').trigger('mouseenter')
    await flushPromises()
    expect(document.querySelectorAll('[role="tooltip"]')).toHaveLength(1)
  })

  it.each(['short', 'compact', 'token'] as const)('shows the full OID on %s mode hover', async mode => {
    const wrapper = mount(GcOidToken, { props: { oid, mode } })
    const valueTooltip = wrapper.findAllComponents(GcTooltip)
      .find(tooltip => tooltip.find('[data-ui="oid-token.value"]').exists())
    expect(valueTooltip).toBeDefined()
    if (valueTooltip === undefined) return
    expect(valueTooltip.get('span').findAll('[title]')).toHaveLength(0)
    expect(valueTooltip.get('[data-ui="oid-token.value"]').text()).toHaveLength(mode === 'compact' ? SHORT_OID_LENGTH - 1 : SHORT_OID_LENGTH)
    await valueTooltip.get('span').trigger('mouseenter')
    await flushPromises()
    expect(document.querySelector('[role="tooltip"]')?.textContent).toBe(oid)
  })

  it('uses the GcIconButton custom tooltip without forwarding a native title', async () => {
    const wrapper = mount(GcIconButton, {
      props: { label: 'Close panel', icon: 'close' },
      attrs: { title: 'native title must not render' },
    })
    expect(wrapper.get('button').attributes('title')).toBeUndefined()
    expect(wrapper.get('span').findAll('[title]')).toHaveLength(0)
    await wrapper.get('span').trigger('mouseenter')
    await flushPromises()
    expect(document.querySelector('[role="tooltip"]')?.textContent).toBe('Close panel')
  })

  it('forwards changing aria states through GcIconButton without a native title', async () => {
    const expanded = ref(false)
    const pressed = ref(false)
    const host = defineComponent({ setup: () => () => h(GcIconButton, {
      label: 'Toggle panel', icon: 'close', title,
      'aria-expanded': expanded.value, 'aria-pressed': pressed.value,
      onClick: () => { expanded.value = !expanded.value; pressed.value = !pressed.value },
    }) })
    const wrapper = mount(host)
    const button = wrapper.get('button')
    expect(button.attributes('aria-expanded')).toBe('false')
    expect(button.attributes('aria-pressed')).toBe('false')
    expect(button.attributes('title')).toBeUndefined()
    await button.trigger('click')
    expect(button.attributes('aria-expanded')).toBe('true')
    expect(button.attributes('aria-pressed')).toBe('true')
    expect(button.attributes('title')).toBeUndefined()
  })

  it('uses one outer tooltip and forwards button events when the icon action has no tooltip text', async () => {
    const pressed = ref(false)
    const host = defineComponent({ setup: () => () => h(GcTooltip, { text: 'Navigate' }, {
      default: () => h(GcIconButton, { label: 'Navigate', icon: 'close', tooltip: true, title,
        'aria-pressed': pressed.value, onClick: () => { pressed.value = !pressed.value } }),
    }) })
    const wrapper = mount(host)
    expect(wrapper.findAllComponents(GcTooltip)).toHaveLength(1)
    const button = wrapper.get('button')
    expect(button.attributes('title')).toBeUndefined()
    expect(button.attributes('aria-pressed')).toBe('false')
    await button.trigger('click')
    expect(button.attributes('aria-pressed')).toBe('true')
  })

  it('uses the GcExplorerAction custom tooltip on icon-only rail controls', async () => {
    const wrapper = mount(GcExplorerAction, {
      props: { label: 'Worktrees', icon: 'worktree', iconOnly: true },
      attrs: { title: 'native title must not render' },
    })
    expect(wrapper.get('button').attributes('title')).toBeUndefined()
    expect(wrapper.get('button').attributes('aria-label')).toBe('Worktrees')
    await wrapper.get('span').trigger('mouseenter')
    await flushPromises()
    expect(document.querySelector('[role="tooltip"]')?.textContent).toBe('Worktrees')
  })

  it('omits the trailing slot span for a labelled action without slot content', () => {
    const wrapper = mount(GcExplorerAction, {
      props: { label: 'Refresh', icon: 'refresh' },
    })
    expect(wrapper.get('button').text()).toContain('Refresh')
    expect(wrapper.find('button > span.ml-auto').exists()).toBe(false)
  })

  it('updates the explorer collapse button aria state and rotation class', async () => {
    const collapsed = ref(false)
    const host = defineComponent({ setup: () => () => h(GcWorkspaceSidebarHeader, {
      collapsed: collapsed.value, displayRepositoryPath: null, displayRepositoryName: 'Repository',
      headTarget: null, repoPath: null, fetchPending: false, remoteNames: [], tagCount: 0,
      managingWorktrees: false, submoduleState: 'ready',
      onToggleCollapsed: () => { collapsed.value = !collapsed.value },
    }) })
    const wrapper = mount(host)
    const button = wrapper.get('[data-ui="explorer-toggle-collapse"]')
    expect(button.attributes('aria-expanded')).toBe('true')
    expect(button.classes()).toContain('rotate-90')
    expect(button.attributes('title')).toBeUndefined()
    await button.trigger('click')
    expect(button.attributes('aria-expanded')).toBe('false')
    expect(button.classes()).toContain('-rotate-90')
    expect(button.classes()).not.toContain('rotate-90')
    expect(button.attributes('title')).toBeUndefined()
  })
})
