import { SHORT_OID_LENGTH, shortOid } from '@/constants/oid'
import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'

const commands = vi.hoisted(() => ({
  checkStartPullRequest: vi.fn(), startPullRequestInBrowser: vi.fn(), inspectContextTarget: vi.fn(), getRebaseAvailability: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands, ISSUE_TRACKER_CONSTANTS: { maxPrefixes: 16 } }))

import GcContextMenu from '@/components/molecules/GcContextMenu.vue'
import GcRefChip from '@/components/atoms/GcRefChip.vue'
import GcResizeHandle from '@/components/atoms/GcResizeHandle.vue'
import GcCommitGraphHeader from '@/components/molecules/GcCommitGraphHeader.vue'
import GcCommitGraphRow from '@/components/organisms/GcCommitGraphRow.vue'
import GcUncommittedRow from '@/components/molecules/GcUncommittedRow.vue'
import { GRAPH_COLUMN_DEFAULTS, GRAPH_WORKSPACE_COPY } from '@/constants/graphWorkspace'
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy'
import { COMMIT_ROW_SELECT_ATTRIBUTE } from '@/constants/graphRefMenu'
import { COMMIT_ROW_KEYS } from '@/constants/commitGraphRow'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import { CONTEXT_MENU_COPY } from '@/constants/contextMenu'
import type { ContextMenuAction } from '@/constants/contextMenu'
import { CHERRY_PICK_COPY } from '@/constants/cherryPick'
import { COMMIT_ACTION_IDS, EMITTED_COMMIT_ACTIONS } from '@/constants/commitActions'
import type { CommitActionRequest } from '@/constants/commitActions'
import { childCommit, FIXTURE_NOW_MS, makeBranch, rootCommit } from './repositoryFixtures'
import { useRepositoryStore } from '@/stores/repository'
import { useProvidersStore } from '@/stores/providers'
import { useMessagesStore } from '@/stores/messages'

const CHANGE_COUNT = 3
const ELAPSED_HOURS = 1
const REPOSITORY_KEY = '/tmp/next-git-gui'
const CONTEXT_KEY = 'context-key'
const HEAD_SHA = 'f'.repeat(40)
const MERGE_SHA = 'e'.repeat(40)
const EXPECTED_DISABLED_IDS = ['pull-request']

beforeEach(() => {
  setActivePinia(createPinia())
  commands.checkStartPullRequest.mockReset().mockResolvedValue({ status: 'ok', data: null })
  commands.startPullRequestInBrowser.mockReset().mockResolvedValue({ status: 'ok', data: null })
  commands.inspectContextTarget.mockReset().mockResolvedValue({ status: 'ok', data: {
    rewriteReachable: true, interactiveRebaseRange: true, replayBlocked: false,
    hasParent: true, hasOlderNeighbor: true, branchMerged: null, branchMergeTarget: null, branchCheckedOut: null,
  } })
  commands.getRebaseAvailability.mockReset().mockResolvedValue({ status: 'ok', data: { kind: 'available' } })
})

function mountRow(refs = [] as ReturnType<typeof makeBranch>[], selected = false) {
  return mount(GcCommitGraphRow, {
    props: { commit: childCommit, refs, selected, now: FIXTURE_NOW_MS },
  })
}

function mountCommitRow(overrides: Record<string, unknown> = {}) {
  return mount(GcCommitGraphRow, {
    props: {
      commit: childCommit,
      refs: [],
      selected: false,
      now: FIXTURE_NOW_MS,
      repositoryKey: REPOSITORY_KEY,
      contextKey: CONTEXT_KEY,
      ...overrides,
    },
  })
}

async function inspectedRow(overrides: Record<string, unknown> = {}) {
  useRepositoryStore().repoPath = REPOSITORY_KEY
  const wrapper = mountCommitRow(overrides)
  await wrapper.trigger('contextmenu', { clientX: 20, clientY: 20 })
  await flushPromises()
  return wrapper
}

function commitMenuActions(wrapper: ReturnType<typeof mountCommitRow>): ContextMenuAction[] {
  const menus = wrapper.findAllComponents(GcContextMenu)
  expect(menus.length).toBeGreaterThan(0)
  const root = menus[0]
  if (root === undefined) throw new Error(CONTEXT_MENU_COPY.label)
  return [...root.props('actions')]
}

function commandIds(actions: readonly ContextMenuAction[]): string[] {
  return actions.filter((action) => action.kind === 'command').map((action) => action.id)
}

function disabledIds(actions: readonly ContextMenuAction[]): string[] {
  return actions.filter((action) => action.kind === 'disabled').map((action) => action.id)
}

function disabledReason(actions: readonly ContextMenuAction[], id: string): string | null {
  const action = actions.find((entry) => entry.kind === 'disabled' && entry.id === id)
  return action !== undefined && action.kind === 'disabled' ? action.reason : null
}

function commandLabel(actions: readonly ContextMenuAction[], id: string): string | null {
  const action = actions.find((entry) => entry.kind === 'command' && entry.id === id)
  return action !== undefined && action.kind === 'command' ? action.label : null
}

describe('GcCommitGraphHeader', () => {
  it('places a trailing control in the final column', () => {
    const wrapper = mount(GcCommitGraphHeader, {
      slots: { trailing: '<button data-ui="graph-insights.toggle" type="button" />' },
    })
    const toggle = wrapper.get('[data-ui="graph-insights.toggle"]')
    expect(toggle.element.closest('[data-graph-column="sha"]')).not.toBeNull()
    expect(wrapper.findAll('[data-ui="graph-insights.toggle"]')).toHaveLength(1)
  })

  it('keeps collapsed tracks aligned without hidden resize targets', () => {
    const widths = { ...GRAPH_COLUMN_DEFAULTS, when: 0, author: 0 }
    const wrapper = mount(GcCommitGraphHeader, { props: { widths } })
    expect(wrapper.findAll('[data-graph-column]')).toHaveLength(6)
    expect(wrapper.findAllComponents(GcResizeHandle)).toHaveLength(4)
    for (const column of ['when', 'author']) {
      const cell = wrapper.get(`[data-graph-column="${column}"]`)
      expect(cell.attributes('aria-hidden')).toBe('true')
      expect(cell.findComponent(GcResizeHandle).exists()).toBe(false)
      expect(cell.classes()).not.toContain('px-gc-8')
    }
    expect(wrapper.attributes('style')).toContain(`${widths.message}px 0px 0px ${widths.sha}px`)
  })

  it('names the six aligned repository columns in order', () => {
    const wrapper = mount(GcCommitGraphHeader)
    const columns = wrapper.findAll('span')
    expect(columns.length).toBeGreaterThan(0)
    expect(columns.map((column) => column.text())).toEqual([
      GRAPH_WORKSPACE_COPY.refs,
      GRAPH_WORKSPACE_COPY.graph,
      GRAPH_WORKSPACE_COPY.message,
      REPOSITORY_COPY.columnAuthor,
      REPOSITORY_COPY.columnWhen,
      REPOSITORY_COPY.columnSha,
    ])
  })
})

describe('GcCommitGraphRow', () => {
  it('exposes current selection on the commit button and clears it when selection moves', async () => {
    const wrapper = mountRow([], true)
    const button = wrapper.get(`button[${COMMIT_ROW_SELECT_ATTRIBUTE}]`)
    expect(button.attributes('aria-current')).toBe('true')
    expect(button.attributes('aria-label')).toContain(childCommit.summary)
    expect(button.attributes('aria-pressed')).toBe('true')
    expect(button.attributes('title')).toBeUndefined()
    await wrapper.setProps({ selected: false })
    expect(button.attributes('aria-current')).toBeUndefined()
    expect(button.attributes('aria-pressed')).toBe('false')
  })

  it('marks multi-selection membership separately from the active commit', () => {
    const wrapper = mount(GcCommitGraphRow, {
      props: { commit: childCommit, refs: [], selected: true, current: false, selectionMember: true, now: FIXTURE_NOW_MS },
    })
    const button = wrapper.get(`button[${COMMIT_ROW_SELECT_ATTRIBUTE}]`)
    expect(button.attributes('aria-pressed')).toBe('true')
    expect(button.attributes('aria-current')).toBeUndefined()
    expect(wrapper.get('[data-commit-row]').attributes('data-selection-member')).toBe('true')
  })

  it('exposes a selected grid row with its commit name and interactive cells', () => {
    const branch = makeBranch('feature/a11y', childCommit.sha, 'localBranch')
    const wrapper = mountRow([branch], true)
    expect(wrapper.attributes('role')).toBe('row')
    expect(wrapper.attributes('aria-selected')).toBe('true')
    expect(wrapper.attributes('aria-label')).toContain(branch.name)
    expect(wrapper.attributes('aria-label')).toContain(childCommit.author.name)
    expect(wrapper.findAll('[role="gridcell"]')).toHaveLength(2)
    expect(wrapper.get(`button[${COMMIT_ROW_SELECT_ATTRIBUTE}]`).attributes('aria-pressed')).toBe('true')
  })

  it('names the commit button with subject, refs, author, date and short sha', () => {
    const branch = makeBranch('feature/a11y', childCommit.sha, 'localBranch')
    const wrapper = mountRow([branch])
    const name = wrapper.get(`button[${COMMIT_ROW_SELECT_ATTRIBUTE}]`).attributes('aria-label') ?? ''
    expect(name).toContain(childCommit.summary)
    expect(name).toContain('feature/a11y')
    expect(name).toContain(childCommit.author.name)
    expect(name).toContain(wrapper.get('[data-graph-column="when"]').text())
    expect(name).toContain(shortOid(childCommit.sha, 'compact'))
  })

  it('keeps the ref trigger out of the tab order and reaches it with arrow keys', async () => {
    const branch = makeBranch('feature/a11y', childCommit.sha, 'localBranch')
    const wrapper = mount(GcCommitGraphRow, {
      props: { commit: childCommit, refs: [branch], selected: false, now: FIXTURE_NOW_MS },
      attrs: { tabindex: 0 },
      attachTo: document.body,
    })
    const trigger = wrapper.get('[data-ref-menu-trigger]')
    const select = wrapper.get(`button[${COMMIT_ROW_SELECT_ATTRIBUTE}]`)
    expect(select.attributes('tabindex')).toBe('0')
    expect(trigger.attributes('tabindex')).toBe('-1')
    await select.trigger('keydown', { key: COMMIT_ROW_KEYS.focusRefs })
    expect(document.activeElement).toBe(trigger.element)
    await trigger.trigger('keydown', { key: COMMIT_ROW_KEYS.focusCommit })
    expect(document.activeElement).toBe(select.element)
    wrapper.unmount()
  })

  it('keeps issue links out of the tab order and reaches them with arrow keys', async () => {
    const branch = makeBranch('feature/a11y', childCommit.sha, 'localBranch')
    const binding = { repositoryPath: REPOSITORY_KEY, connectionId: 'work', prefixes: ['NGG'] }
    const wrapper = mount(GcCommitGraphRow, {
      props: { commit: { ...childCommit, summary: 'Fix NGG-978 then NGG-979' }, refs: [branch], selected: false, now: FIXTURE_NOW_MS },
      attrs: { tabindex: 0 }, attachTo: document.body,
      global: { provide: { [ISSUE_HOVER_CONTEXT as symbol]: {
        bindings: ref([binding]), provider: ref(null), id: 'issue-card', active: () => false,
        enter: vi.fn(), leave: vi.fn(), dismiss: vi.fn(), focusCard: vi.fn(),
      } } },
    })
    const select = wrapper.get(`button[${COMMIT_ROW_SELECT_ATTRIBUTE}]`)
    const trigger = wrapper.get('[data-ref-menu-trigger]')
    const pills = wrapper.findAll('.issue-pill')
    expect(pills).toHaveLength(2)
    for (const pill of pills) expect(pill.get('[data-ui="status-pill"]').text()).toMatch(/^NGG-/)
    expect(wrapper.element.querySelectorAll('[tabindex="0"]')).toHaveLength(1)
    for (const pill of pills) expect(pill.attributes('tabindex')).toBe('-1')
    await select.trigger('keydown', { key: COMMIT_ROW_KEYS.focusRefs })
    expect(document.activeElement).toBe(trigger.element)
    await trigger.trigger('keydown', { key: COMMIT_ROW_KEYS.focusRefs })
    expect(document.activeElement).toBe(pills[0]!.element)
    await pills[0]!.trigger('keydown', { key: COMMIT_ROW_KEYS.focusRefs })
    expect(document.activeElement).toBe(pills[1]!.element)
    await pills[1]!.trigger('keydown', { key: COMMIT_ROW_KEYS.focusCommit })
    expect(document.activeElement).toBe(pills[0]!.element)
    await pills[0]!.trigger('keydown', { key: COMMIT_ROW_KEYS.focusCommit })
    expect(document.activeElement).toBe(trigger.element)
    wrapper.unmount()
  })

  it('keeps a detached worktree marker separate from unrelated refs', () => {
    const unrelated = makeBranch('v1', childCommit.sha, 'tag')
    const wrapper = mountCommitRow({ refs: [unrelated], worktreePaths: ['/detached'],
      worktreeBranches: [{ path: '/detached', branchName: null }] })
    const chips = wrapper.findAllComponents(GcRefChip)
    expect(chips).toHaveLength(1)
    expect(chips[0]?.find('[data-worktree-marker]').exists()).toBe(false)
    expect(wrapper.get('[data-ref-column] > [data-worktree-marker]').attributes('title')).toBe('/detached')
  })

  it('puts a linked worktree marker on its branch pill', () => {
    const unrelated = makeBranch('other', childCommit.sha)
    const linked = makeBranch('topic', childCommit.sha)
    const wrapper = mountCommitRow({ refs: [unrelated, linked], worktreePaths: ['/topic'],
      worktreeBranches: [{ path: '/topic', branchName: 'topic' }] })
    const chips = wrapper.findAllComponents(GcRefChip)
    expect(chips).toHaveLength(1)
    expect(chips[0]?.props('label')).toBe('topic')
    expect(chips[0]?.get('[data-worktree-marker]').attributes('title')).toBe('/topic')
    expect(wrapper.find('[data-ref-column] > [data-worktree-marker]').exists()).toBe(false)
  })

  it('keeps detached and hidden branch worktree markers separate', () => {
    const main = makeBranch('main', childCommit.sha)
    const topic = makeBranch('topic', childCommit.sha)
    const wrapper = mountCommitRow({ refs: [main, topic], worktreePaths: ['/main', '/topic', '/detached'],
      worktreeBranches: [{ path: '/main', branchName: 'main' }, { path: '/topic', branchName: 'topic' }] })
    const chips = wrapper.findAllComponents(GcRefChip)
    expect(chips).toHaveLength(1)
    expect(chips[0]?.get('[data-worktree-marker]').attributes('title')).toBe('/main')
    expect(wrapper.get('[data-ref-column] > [data-worktree-marker]').attributes('title')).toBe('/topic, /detached')
  })

  it('renders the summary, author, relative time and short sha', () => {
    const wrapper = mountRow()
    expect(wrapper.attributes('data-selected')).toBe('false')
    expect(wrapper.text()).toContain(childCommit.summary)
    expect(wrapper.text()).toContain(childCommit.author.name)
    expect(wrapper.text()).toContain(REPOSITORY_COPY.elapsed(ELAPSED_HOURS, 'h'))
    const shortSha = shortOid(childCommit.sha, 'compact')
    expect(shortSha).toHaveLength(SHORT_OID_LENGTH - 1)
    expect(wrapper.get('span.font-mono').text()).toBe(shortSha)
  })

  it('keeps refs in a dedicated single-line column with accessible overflow names', () => {
    const names = ['main', 'origin/main']
    const refs = [makeBranch(names[0]!, childCommit.sha), makeBranch(names[1]!, childCommit.sha, 'remoteBranch')]
    const wrapper = mountRow(refs)
    const chips = wrapper.findAllComponents(GcRefChip)
    expect(chips.length).toBeGreaterThan(0)
    expect(chips).toHaveLength(1)
    expect(chips.map((chip: VueWrapper<InstanceType<typeof GcRefChip>>) => [chip.props('label'), chip.props('tone')]))
      .toEqual([[names[0], 'untracked']])
    expect(wrapper.get('[data-ref-column]').attributes('title')).toContain(names[1])
    expect(wrapper.get('[data-ref-overflow]').text()).toBe('+1')
    expect(wrapper.get('[data-ref-overflow]').attributes('title')).toBe(refs[1]!.fullName)
    expect(mountRow().findAllComponents(GcRefChip)).toHaveLength(0)
  })

  it('keeps the last branch path segment visible with a full-name tooltip', () => {
    const branch = makeBranch('feature/history/branch/readable-tail', childCommit.sha)
    const wrapper = mountRow([branch])
    const chip = wrapper.getComponent(GcRefChip)
    expect(chip.props('label')).toContain('…')
    expect(chip.props('label')).toContain('readable-tail')
    expect(chip.attributes('title')).toBe(branch.fullName)
  })

  it('emits the commit sha on click and marks the selected row', async () => {
    const wrapper = mountRow([], true)
    expect(wrapper.attributes('data-selected')).toBe('true')
    await wrapper.trigger('click')
    expect(wrapper.emitted('select')).toEqual([[childCommit.sha]])
  })
})

describe('GcCommitGraphRow context menu', () => {
  it('offers commit checkout, detached worktree, and patch actions without a ref', () => {
    const actions = commitMenuActions(mountCommitRow({ refs: [] }))
    const enabled = commandIds(actions)
    expect(enabled.length).toBeGreaterThan(0)
    for (const id of [
      COMMIT_ACTION_IDS.checkoutCommit,
      COMMIT_ACTION_IDS.createWorktree,
      COMMIT_ACTION_IDS.applyPatch,
      COMMIT_ACTION_IDS.createPatch,
    ]) expect(enabled).toContain(id)
  })
  const remote = {
    ...makeBranch('origin/topic', childCommit.sha, 'remoteBranch'),
    fullName: 'refs/remotes/origin/topic',
  }
  const account = {
    connectionId: 'cloud-1', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
    apiOrigin: 'https://api.github.com:443', webOrigin: 'https://github.com:443', serverVersion: null,
    providerAccountId: 'provider-account:1',
  } as const
  const request = { repoPath: REPOSITORY_KEY, remoteRefName: remote.fullName, expectedOid: remote.targetSha }

  async function openedRemoteRow(remoteUrl = 'https://github.com/group/repo.git') {
    useRepositoryStore().repoPath = REPOSITORY_KEY
    useRepositoryStore().remoteEntries = [{ name: 'origin', sanitizedUrl: remoteUrl }]
    const wrapper = mountCommitRow({ refs: [remote] })
    await wrapper.trigger('contextmenu', { clientX: 20, clientY: 20 })
    await flushPromises()
    return wrapper
  }

  it.each(['gitHub', 'gitLab'] as const)('starts a %s pull request from the graph row', async kind => {
    useProvidersStore().accounts = [{ ...account, kind }]
    const wrapper = await openedRemoteRow()
    const actions = commitMenuActions(wrapper)
    expect(commandIds(actions)).toContain('pull-request')
    expect(commands.checkStartPullRequest).toHaveBeenCalledWith(request)
    const menu = wrapper.findAllComponents(GcContextMenu)[0]
    expect(menu).toBeDefined()
    menu?.vm.$emit('select', 'pull-request')
    await flushPromises()
    expect(commands.startPullRequestInBrowser).toHaveBeenCalledTimes(1)
    expect(commands.startPullRequestInBrowser).toHaveBeenCalledWith(request)
  })

  it.each([
    ['gitHub', 'https://ghe.example.com/group/repo.git', CONTEXT_MENU_COPY.unavailable.githubEnterpriseStartPr],
    ['gitLab', 'https://gitlab.example.com/group/repo.git', CONTEXT_MENU_COPY.unavailable.selfHostedStartPr],
  ] as const)('disables %s self-hosted start in the graph row', async (kind, remoteUrl, reason) => {
    useProvidersStore().accounts = [{ ...account, kind, deployment: 'selfHosted' }]
    commands.checkStartPullRequest.mockResolvedValueOnce({ status: 'error', error: {
      code: 'pull_request_start_refused', message: 'Unsupported provider host',
      refusal: { kind: 'pullRequestStart', reason: 'unsupportedHost' },
    } })
    const actions = commitMenuActions(await openedRemoteRow(remoteUrl))
    expect(disabledReason(actions, 'pull-request')).toBe(reason)
    expect(commands.startPullRequestInBrowser).not.toHaveBeenCalled()
  })

  it('keeps a checked request ready when the graph replaces a ref object with identical values', async () => {
    useProvidersStore().accounts = [account]
    const wrapper = await openedRemoteRow()
    await wrapper.setProps({ refs: [{ ...remote }] })
    const actions = commitMenuActions(wrapper)
    expect(commandIds(actions)).toContain('pull-request')
    const menu = wrapper.findAllComponents(GcContextMenu)[0]
    menu?.vm.$emit('select', 'pull-request')
    await flushPromises()
    expect(commands.startPullRequestInBrowser).toHaveBeenCalledWith(request)
  })

  it('completes a pending check after the graph replaces an identical ref object', async () => {
    useProvidersStore().accounts = [account]
    let complete: ((value: { status: 'ok'; data: null }) => void) | undefined
    commands.checkStartPullRequest.mockImplementationOnce(() => new Promise(resolve => { complete = resolve }))
    useRepositoryStore().repoPath = REPOSITORY_KEY
    const wrapper = mountCommitRow({ refs: [remote] })
    await wrapper.trigger('contextmenu', { clientX: 20, clientY: 20 })
    await wrapper.setProps({ refs: [{ ...remote }] })
    complete?.({ status: 'ok', data: null })
    await flushPromises()
    expect(commandIds(commitMenuActions(wrapper))).toContain('pull-request')
  })

  it('does not leave a pending check loading after the selected branch changes', async () => {
    useProvidersStore().accounts = [account]
    let complete: ((value: { status: 'ok'; data: null }) => void) | undefined
    commands.checkStartPullRequest.mockImplementationOnce(() => new Promise(resolve => { complete = resolve }))
    useRepositoryStore().repoPath = REPOSITORY_KEY
    const wrapper = mountCommitRow({ refs: [remote] })
    await wrapper.trigger('contextmenu', { clientX: 20, clientY: 20 })
    expect(disabledReason(commitMenuActions(wrapper), 'pull-request')).toBe(CONTEXT_MENU_COPY.unavailable.reviewLoading)
    await wrapper.setProps({ refs: [{ ...remote, targetSha: 'changed' }] })
    complete?.({ status: 'ok', data: null })
    await flushPromises()
    expect(disabledReason(commitMenuActions(wrapper), 'pull-request')).toBe(CONTEXT_MENU_COPY.unavailable.staleRemoteBranch)
  })

  it('requires a connected provider account in the graph row', async () => {
    const actions = commitMenuActions(await openedRemoteRow())
    expect(disabledReason(actions, 'pull-request')).toBe(CONTEXT_MENU_COPY.unavailable.connectProviderAccount)
    expect(commands.checkStartPullRequest).not.toHaveBeenCalled()
  })

  it('shows a failed check separately from an unlinked remote', async () => {
    useProvidersStore().accounts = [account]
    commands.checkStartPullRequest.mockResolvedValueOnce({ status: 'error', error: {
      code: 'git', message: 'Could not read the remote configuration', refusal: null,
    } })
    const actions = commitMenuActions(await openedRemoteRow())
    expect(disabledReason(actions, 'pull-request')).toBe('Could not read the remote configuration')
  })

  it('disables starting a pull request from the provider default branch', async () => {
    useProvidersStore().accounts = [account]
    commands.checkStartPullRequest.mockResolvedValueOnce({ status: 'error', error: {
      code: 'pull_request_start_refused', message: 'The source is the default branch',
      refusal: { kind: 'pullRequestStart', reason: 'defaultBranch' },
    } })
    const actions = commitMenuActions(await openedRemoteRow())
    expect(disabledReason(actions, 'pull-request')).toBe(CONTEXT_MENU_COPY.unavailable.defaultBranchStartPr)
    expect(commands.startPullRequestInBrowser).not.toHaveBeenCalled()
  })

  it.each(['tag', 'localBranch'] as const)('explains why a %s without upstream cannot start a pull request', async kind => {
    useProvidersStore().accounts = [account]
    useRepositoryStore().repoPath = REPOSITORY_KEY
    const branch = { ...makeBranch('topic', childCommit.sha), kind }
    const wrapper = mountCommitRow({ refs: [branch] })
    await wrapper.trigger('contextmenu', { clientX: 20, clientY: 20 })
    await flushPromises()
    expect(disabledReason(commitMenuActions(wrapper), 'pull-request'))
      .toBe(CONTEXT_MENU_COPY.unavailable.startPrRequiresRemoteBranch)
    expect(commands.checkStartPullRequest).not.toHaveBeenCalled()
  })

  it('publishes one start refusal while the graph row is mounted', async () => {
    useProvidersStore().accounts = [account]
    commands.startPullRequestInBrowser.mockResolvedValueOnce({ status: 'error', error: {
      code: 'pull_request_start_refused', message: 'Default branch disappeared',
      refusal: { kind: 'pullRequestStart', reason: 'missingDefaultBranch' },
    } })
    const wrapper = await openedRemoteRow()
    const menu = wrapper.findAllComponents(GcContextMenu)[0]
    expect(menu).toBeDefined()
    menu?.vm.$emit('select', 'pull-request')
    await flushPromises()
    const published = useMessagesStore().items.filter(item => item.text === 'Default branch disappeared')
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  async function openedHeadRow(overrides: Record<string, unknown> = {}) {
    const repository = useRepositoryStore()
    repository.repoPath = REPOSITORY_KEY
    repository.branches = [{ ...makeBranch('main', HEAD_SHA), isHead: true }]
    const wrapper = mountCommitRow(overrides)
    await wrapper.trigger('contextmenu', { clientX: 20, clientY: 20 })
    await flushPromises()
    return wrapper
  }

  it('offers interactive rebase when the backend reports the range as available', async () => {
    const wrapper = await openedHeadRow()
    expect(commands.getRebaseAvailability).toHaveBeenCalledWith(REPOSITORY_KEY, childCommit.sha, HEAD_SHA)
    expect(commandIds(commitMenuActions(wrapper))).toContain(COMMIT_ACTION_IDS.rebaseInteractive)
  })

  it('disables interactive rebase below a merge commit and names the merge', async () => {
    commands.getRebaseAvailability.mockResolvedValue({
      status: 'ok', data: { kind: 'blockedByMergeCommit', mergeOid: MERGE_SHA },
    })
    const actions = commitMenuActions(await openedHeadRow())
    expect(commandIds(actions)).not.toContain(COMMIT_ACTION_IDS.rebaseInteractive)
    expect(disabledIds(actions)).toContain(COMMIT_ACTION_IDS.rebaseInteractive)
    expect(disabledReason(actions, COMMIT_ACTION_IDS.rebaseInteractive)).toBe(
      CONTEXT_MENU_COPY.unavailable.rebaseRangeContainsMerge(shortOid(MERGE_SHA, 'compact')),
    )
  })

  it('keeps interactive rebase disabled with the backend message when the check fails', async () => {
    commands.getRebaseAvailability.mockResolvedValue({
      status: 'error', error: { code: 'revision_not_found', message: 'revision not found' },
    })
    const actions = commitMenuActions(await openedHeadRow())
    expect(disabledReason(actions, COMMIT_ACTION_IDS.rebaseInteractive)).toBe('revision not found')
  })

  it('keeps interactive rebase disabled while the check is pending', async () => {
    commands.getRebaseAvailability.mockReturnValue(new Promise(() => {}))
    const actions = commitMenuActions(await openedHeadRow())
    expect(disabledReason(actions, COMMIT_ACTION_IDS.rebaseInteractive)).toBe(CONTEXT_MENU_COPY.unavailable.rebaseChecking)
  })

  it('enables every backend-backed entry and leaves only the unimplemented ones disabled', async () => {
    const wrapper = await openedHeadRow({ refs: [makeBranch('main', childCommit.sha)] })
    const actions = commitMenuActions(wrapper)
    const enabled = commandIds(actions)
    const disabled = disabledIds(actions)
    expect(enabled.length + disabled.length).toBeGreaterThanOrEqual(EMITTED_COMMIT_ACTIONS.length)
    expect(enabled).toContain(COMMIT_ACTION_IDS.select)
    expect(enabled).toContain(COMMIT_ACTION_IDS.copySha)
    for (const id of EMITTED_COMMIT_ACTIONS) expect(enabled).toContain(id)
    expect(disabled).toEqual(EXPECTED_DISABLED_IDS)
    expect(actions.map((action) => action.id)).not.toContain('hide')
    expect(actions.map((action) => action.id)).not.toContain('solo')
  })

  it('offers commit checkout, detached worktree, and patch actions without a ref', () => {
    const actions = commitMenuActions(mountCommitRow({ refs: [] }))
    const enabled = commandIds(actions)
    expect(enabled.length).toBeGreaterThan(0)
    for (const id of [
      COMMIT_ACTION_IDS.checkoutCommit,
      COMMIT_ACTION_IDS.createWorktree,
      COMMIT_ACTION_IDS.applyPatch,
      COMMIT_ACTION_IDS.createPatch,
    ]) expect(enabled).toContain(id)
  })

  it('marks reset-hard, revert and drop destructive so the confirmation path is required', () => {
    const actions = commitMenuActions(mountCommitRow({ refs: [makeBranch('main', childCommit.sha)] }))
    const destructive = actions
      .filter((action) => action.kind !== 'separator' && action.destructive)
      .map((action) => action.id)
    expect(destructive).toEqual([COMMIT_ACTION_IDS.resetHard, COMMIT_ACTION_IDS.revert, COMMIT_ACTION_IDS.drop])
  })

  it('disables rewrite actions on a non-HEAD tip with the core reachability reason', async () => {
    commands.inspectContextTarget.mockResolvedValue({ status: 'ok', data: {
      rewriteReachable: false, interactiveRebaseRange: false, replayBlocked: false,
      hasParent: true, hasOlderNeighbor: true, branchMerged: null, branchMergeTarget: null, branchCheckedOut: null,
    } })
    const actions = commitMenuActions(await inspectedRow())
    for (const id of [COMMIT_ACTION_IDS.editMessage, COMMIT_ACTION_IDS.drop, COMMIT_ACTION_IDS.moveDown]) {
      expect(disabledReason(actions, id)).toBe(CONTEXT_MENU_COPY.unavailable.rewriteOutsideHead)
    }
    expect(commands.inspectContextTarget).toHaveBeenCalledWith(REPOSITORY_KEY, childCommit.sha, null)
  })

  it('disables rewrites when core reachability is unavailable', async () => {
    commands.inspectContextTarget.mockResolvedValue({ status: 'error', error: {
      code: 'repository_unavailable', message: 'Repository missing',
    } })
    const actions = commitMenuActions(await inspectedRow())
    expect(disabledReason(actions, COMMIT_ACTION_IDS.drop)).toBe(CONTEXT_MENU_COPY.unavailable.targetUnavailable)
  })

  it('disables moving a commit when it has no older neighbor', async () => {
    commands.inspectContextTarget.mockResolvedValue({ status: 'ok', data: {
      rewriteReachable: true, interactiveRebaseRange: false, replayBlocked: false,
      hasParent: true, hasOlderNeighbor: false, branchMerged: null, branchMergeTarget: null, branchCheckedOut: null,
    } })
    const actions = commitMenuActions(await inspectedRow())
    expect(disabledReason(actions, COMMIT_ACTION_IDS.moveDown)).toBe(CONTEXT_MENU_COPY.unavailable.moveWithoutOlderNeighbor)
    expect(commandIds(actions)).toContain(COMMIT_ACTION_IDS.editMessage)
  })

  it('offers cherry-pick for root commits without a ref', () => {
    const actions = commitMenuActions(mountCommitRow({ commit: rootCommit, refs: [] }))
    expect(actions.length).toBeGreaterThan(0)
    expect(commandIds(actions)).toContain(COMMIT_ACTION_IDS.cherryPick)
  })

  it('disables cherry-pick for merge commits and rejects direct menu emission', async () => {
    const commit = { ...childCommit, parents: [rootCommit.sha, HEAD_SHA] }
    const wrapper = mountCommitRow({ commit })
    const actions = commitMenuActions(wrapper)
    expect(actions.length).toBeGreaterThan(0)
    expect(disabledReason(actions, COMMIT_ACTION_IDS.cherryPick)).toBe(CHERRY_PICK_COPY.mergeUnsupported)
    expect(commandIds(actions)).not.toContain(COMMIT_ACTION_IDS.cherryPick)
    wrapper.getComponent(GcContextMenu).vm.$emit('select', COMMIT_ACTION_IDS.cherryPick)
    await wrapper.vm.$nextTick()
    expect(wrapper.emitted('commitAction')).toBeUndefined()
  })

  it('disables revert on a root commit and renders no clickable control for it', () => {
    const wrapper = mountCommitRow({ commit: rootCommit })
    const actions = commitMenuActions(wrapper)
    expect(actions.length).toBeGreaterThan(0)
    expect(commandIds(actions)).not.toContain(COMMIT_ACTION_IDS.revert)
    expect(disabledIds(actions)).toContain(COMMIT_ACTION_IDS.revert)
    expect(disabledReason(actions, COMMIT_ACTION_IDS.revert)).toBe(CONTEXT_MENU_COPY.unavailable.revertRootCommit)
  })

  it('emits every enabled action with the repository scope, sha and pinned ref name', async () => {
    const branch = makeBranch('main', childCommit.sha)
    const wrapper = await openedHeadRow({ refs: [branch] })
    const menus = wrapper.findAllComponents(GcContextMenu)
    const menu = menus[0]
    if (menu === undefined) throw new Error(CONTEXT_MENU_COPY.label)
    for (const id of EMITTED_COMMIT_ACTIONS) menu.vm.$emit('select', id)
    await wrapper.vm.$nextTick()
    const emitted = (wrapper.emitted('commitAction') ?? []) as [CommitActionRequest][]
    expect(emitted).toHaveLength(EMITTED_COMMIT_ACTIONS.length)
    expect(emitted.map(([request]) => request.action)).toEqual([...EMITTED_COMMIT_ACTIONS])
    for (const [request] of emitted) {
      expect(request.repositoryKey).toBe(REPOSITORY_KEY)
      expect(request.contextKey).toBe(CONTEXT_KEY)
      expect(request.sha).toBe(childCommit.sha)
      expect(request.fullName).toBe(branch.fullName)
    }
  })

  it('offers pin only with a ref and flips the label once that ref is pinned', () => {
    const branch = makeBranch('main', childCommit.sha)
    const withoutRef = commitMenuActions(mountCommitRow())
    expect(disabledIds(withoutRef)).toContain(COMMIT_ACTION_IDS.pin)
    expect(disabledReason(withoutRef, COMMIT_ACTION_IDS.pin)).toBe(CONTEXT_MENU_COPY.unavailable.pinRequiresRef)
    expect(commandLabel(commitMenuActions(mountCommitRow({ refs: [branch] })), COMMIT_ACTION_IDS.pin))
      .toBe(CONTEXT_MENU_COPY.labels.pinToLeft)
    expect(commandLabel(commitMenuActions(mountCommitRow({ refs: [branch], pinnedRef: branch.fullName })), COMMIT_ACTION_IDS.pin))
      .toBe(CONTEXT_MENU_COPY.labels.unpinFromLeft)
  })
})

describe('GcUncommittedRow', () => {
  it('pins the working tree above the graph with its change count', async () => {
    const wrapper = mount(GcUncommittedRow, { props: { changeCount: CHANGE_COUNT, selected: false } })
    expect(wrapper.attributes('data-uncommitted-row')).toBeDefined()
    expect(wrapper.attributes('data-selected')).toBe('false')
    expect(wrapper.text()).toContain(GRAPH_WORKSPACE_COPY.wip)
    expect(wrapper.text()).toContain(SHELL_COPY.changes(CHANGE_COUNT))

    await wrapper.trigger('click')
    expect(wrapper.emitted('select')).toHaveLength(1)
  })

  it('marks itself selected when the working tree is the active surface', () => {
    const wrapper = mount(GcUncommittedRow, { props: { changeCount: 0, selected: true } })
    expect(wrapper.attributes('data-selected')).toBe('true')
    expect(wrapper.attributes('role')).toBe('row')
    expect(wrapper.attributes('aria-selected')).toBe('true')
    expect(wrapper.findAll('[role="gridcell"]')).toHaveLength(6)
    expect(wrapper.classes()).toContain('bg-acbg')
  })

  it('reaches the open action through the WIP row without another tab stop', async () => {
    const wrapper = mount(GcUncommittedRow, { props: { changeCount: CHANGE_COUNT, selected: false }, attachTo: document.body })
    const open = wrapper.get('[data-open-worktree]')
    expect(wrapper.attributes('tabindex')).toBe('0')
    expect(open.attributes('tabindex')).toBe('-1')
    await wrapper.trigger('keydown', { key: COMMIT_ROW_KEYS.focusRefs })
    expect(document.activeElement).toBe(open.element)
    await open.trigger('keydown', { key: COMMIT_ROW_KEYS.focusCommit })
    expect(document.activeElement).toBe(wrapper.element)
    wrapper.unmount()
  })
})

describe('commit row hover lineage state', () => {
  it('marks only the hovered origin distinctly from dimmed and highlighted rows', () => {
    const states = [
      { props: { hoverOrigin: true, highlighted: true, dimmed: false }, origin: 'true', dimmed: 'false' },
      { props: { highlighted: true, dimmed: false }, origin: 'false', dimmed: 'false' },
      { props: { dimmed: true }, origin: 'false', dimmed: 'true' },
    ] as const
    const rendered = states.map(state => {
      const row = mountCommitRow(state.props).get('[data-commit-row]')
      return { origin: row.attributes('data-hover-origin'), dimmed: row.attributes('data-hover-dimmed') }
    })
    expect(rendered.filter(row => row.origin !== undefined && row.dimmed !== undefined)).toHaveLength(states.length)
    expect(rendered.filter(row => row.origin === 'true')).toHaveLength(1)
    expect(rendered).toEqual(states.map(({ origin, dimmed }) => ({ origin, dimmed })))
  })
})
