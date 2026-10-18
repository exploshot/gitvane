import { shortOid } from '@/constants/oid'
import { graphData } from '@/tests/support/graphData'
import { createPinia, setActivePinia } from 'pinia'
import { useMessagesStore } from '@/stores/messages'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import type { DOMWrapper, VueWrapper } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick, ref } from 'vue'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'

import { clearGraphPins, graphPinFor, seedGraphPin } from '@/composables/graphPin'

import { BRANCH_ACTION_COPY } from '@/constants/branchActions'
import { DEFAULT_STALE_AFTER_DAYS } from '@/constants/branchHealth'
import { CONTEXT_MENU_COPY } from '@/constants/contextMenu'
import { consequenceBlockerSentence, LOCAL_DELETE_COPY, REMOTE_DELETE_COPY } from '@/constants/destructiveConfirmation'
import { HISTORY_ACTION_COPY } from '@/constants/historyActions'
import { PUSH_WARNING_COPY } from '@/constants/pushWarnings'
import type {
  BranchRef, CommitNode, ConsequenceBlocker, DestructiveOperation, OperationConsequence,
  RebaseExecution, RepositoryStatus, Signature,
} from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  getCommitGraph: vi.fn(),
  listBranches: vi.fn(),
  getRepositoryStatus: vi.fn(),
  listWorktrees: vi.fn(),
  getWorktreeState: vi.fn(),
  previewDestructiveOperation: vi.fn(),
  resetBranch: vi.fn(),
  revertCommit: vi.fn(),
  applyHistoryEdit: vi.fn(),
  renameBranch: vi.fn(),
  setBranchUpstream: vi.fn(),
  deleteRemoteBranch: vi.fn(),
  deleteBranch: vi.fn(),
  inspectContextTarget: vi.fn(),
  openChangeRequestInBrowser: vi.fn(),
  checkStartPullRequest: vi.fn(),
  startPullRequestInBrowser: vi.fn(),
  createTag: vi.fn(),
  applyPatch: vi.fn(),
  getCommitIdentity: vi.fn(),
  resolveRemoteBranchReview: vi.fn(),
  previewBranchIntegration: vi.fn(),
  classifyBranchHygiene: vi.fn(),
  removeBranchAndWorktree: vi.fn(),
  undoBranchRemoval: vi.fn(),
}))

vi.mock('@/types/generated/bindings', () => ({
  commands,
  PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 },
  ISSUE_TRACKER_CONSTANTS: { maxPrefixes: 16 },
}))

const { useProvidersStore } = await import('@/stores/providers')
const { useRepositoryStore } = await import('@/stores/repository')
const { useIssueTrackerStore } = await import('@/stores/issueTracker')
const { useWorkspaceStore } = await import('@/stores/workspace')
const { useReviewTabsStore } = await import('@/stores/reviewTabs')
const { useToastStore } = await import('@/stores/toasts')
const GcExplorerRefRow = (await import('@/components/organisms/GcExplorerRefRow.vue')).default

const { labels } = CONTEXT_MENU_COPY
const writeText = vi.fn()
const REPO_PATH = '/repo'

const signature: Signature = { name: 'Ada', email: 'ada@example.com', timestamp: 0, offsetMinutes: 0 }
const providerAccount = {
  connectionId: 'github|account-1', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
  apiOrigin: 'https://api.github.com:443', webOrigin: 'https://github.com:443', serverVersion: null,
  providerAccountId: 'provider-account:1',
} as const
const status: RepositoryStatus = { head: 'main', headSha: 'f00dbeef', detached: false, entries: [] }

function commitNode(sha: string, parents: string[], summary: string): CommitNode {
  return { sha, parents, author: signature, committer: signature, summary, body: null }
}

const remoteBranch: BranchRef = {
  name: 'origin/topic', fullName: 'refs/remotes/origin/topic', kind: 'remoteBranch',
  remoteName: 'origin',
  targetSha: 'a1b2c3', isHead: false, upstream: null, ahead: 0, behind: 0,
}
const remoteHead: BranchRef = { ...remoteBranch, name: 'origin/HEAD', fullName: 'refs/remotes/origin/HEAD' }
const localBranch: BranchRef = {
  name: 'topic', fullName: 'refs/heads/topic', kind: 'localBranch',
  remoteName: null,
  targetSha: 'a1b2c3', isHead: false, upstream: 'origin/topic', ahead: 1, behind: 2,
}
const MUTATION_ENTRY_LABELS = [
  labels.resetCurrentBranchSoft, labels.resetCurrentBranchMixed, labels.resetCurrentBranchHard,
  labels.editCommitMessage, labels.revertCommit, labels.dropCommit, labels.moveCommitDown,
  labels.applyPatch, labels.renameRef(localBranch.name), labels.setUpstream, labels.createTag,
  labels.createAnnotatedTag, labels.deleteRef(localBranch.name),
]
const headBranch: BranchRef = {
  name: 'main', fullName: 'refs/heads/main', kind: 'localBranch',
  remoteName: null,
  targetSha: 'f00dbeef', isHead: true, upstream: null, ahead: 0, behind: 0,
}
const mergeBranch: BranchRef = { ...localBranch, name: 'merge', fullName: 'refs/heads/merge', targetSha: 'mmmmmm' }
const rootBranch: BranchRef = { ...localBranch, name: 'root', fullName: 'refs/heads/root', targetSha: 'rrrrrr' }

const GRAPH: CommitNode[] = [
  commitNode('a1b2c3', ['p1p1p1'], 'topic tip'),
  commitNode('p1p1p1', [], 'first parent'),
  commitNode('mmmmmm', ['p1p1p1', 'p2p2p2'], 'merge tip'),
  commitNode('p2p2p2', [], 'second parent'),
  commitNode('rrrrrr', [], 'root commit'),
  commitNode('f00dbeef', ['a1b2c3'], 'head'),
]

function consequence(operation: DestructiveOperation, blockers: ConsequenceBlocker[] = []): OperationConsequence {
  return {
    operation,
    discardedCommits: [],
    deletedRefs: [],
    discardedPaths: [],
    changedPaths: [],
    removedWorktreePaths: [],
    truncated: false,
    blockers,
  }
}

enableAutoUnmount(afterEach)

const COMPLETED_HISTORY_EDIT: RebaseExecution = { sequencerHeadOid: 'a1b2c3', appliedStepCount: 1, pause: null }
const PAUSED_EDIT_OID = 'a1b2c3d4e5f6'
const PAUSED_HISTORY_EDIT: RebaseExecution = {
  sequencerHeadOid: 'a1b2c3', appliedStepCount: 0,
  pause: { sequencerPath: '/repo/.git/rebase-merge', editCommitOid: PAUSED_EDIT_OID, nextStepIndex: 0 },
}

beforeEach(() => {
  clearGraphPins()
  setActivePinia(createPinia())
  writeText.mockReset().mockResolvedValue(undefined)
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } })
  Object.values(commands).forEach((command) => command.mockReset())
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData(GRAPH) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [headBranch, localBranch] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: status })
  commands.listWorktrees.mockResolvedValue({ status: 'ok', data: [] })
  commands.previewDestructiveOperation.mockImplementation((_path: string, operation: DestructiveOperation) =>
    Promise.resolve({ status: 'ok', data: consequence(operation) }))
  commands.resetBranch.mockResolvedValue({ status: 'ok', data: { commitOid: 'f00dbeef' } })
  commands.revertCommit.mockResolvedValue({ status: 'ok', data: { commitOid: 'f00dbeef' } })
  commands.applyHistoryEdit.mockResolvedValue({ status: 'ok', data: COMPLETED_HISTORY_EDIT })
  commands.deleteRemoteBranch.mockResolvedValue({ status: 'ok', data: { remoteName: 'origin', branchName: 'topic', deletedRemoteOid: remoteBranch.targetSha, warnings: [] } })
  commands.deleteBranch.mockResolvedValue({ status: 'ok', data: null })
  commands.inspectContextTarget.mockImplementation((_path: string, oid: string, branchName: string | null) => Promise.resolve({
    status: 'ok', data: { rewriteReachable: true, interactiveRebaseRange: true, replayBlocked: false,
      hasParent: oid !== rootBranch.targetSha,
      hasOlderNeighbor: oid !== rootBranch.targetSha, branchMerged: branchName === null ? null : true,
      branchMergeTarget: branchName === null ? null : 'refs/remotes/origin/topic',
      branchCheckedOut: branchName === null ? null : false },
  }))
  commands.openChangeRequestInBrowser.mockResolvedValue({ status: 'ok', data: null })
  commands.checkStartPullRequest.mockResolvedValue({ status: 'error', error: {
    code: 'pull_request_start_refused', message: 'Remote is not linked',
    refusal: { kind: 'pullRequestStart', reason: 'remoteNotLinked' },
  } })
  commands.startPullRequestInBrowser.mockResolvedValue({ status: 'ok', data: null })
  commands.setBranchUpstream.mockResolvedValue({ status: 'ok', data: null })
  commands.renameBranch.mockResolvedValue({ status: 'ok', data: null })
  commands.createTag.mockResolvedValue({ status: 'ok', data: { tagName: 'v1', tagOid: 't1', targetOid: 'a1b2c3', annotated: false } })
  commands.applyPatch.mockResolvedValue({ status: 'ok', data: { appliedPaths: ['a.txt'], conflictedPaths: [], skippedPaths: [] } })
  commands.getCommitIdentity.mockResolvedValue({ status: 'ok', data: { name: 'Ada', email: 'ada@example.com' } })
  commands.resolveRemoteBranchReview.mockResolvedValue({
    status: 'ok', data: { kind: 'unavailable', reason: 'noMatchingOpenPullRequest' },
  })
  commands.previewBranchIntegration.mockImplementation((_path: string, sourceRef: string) => Promise.resolve({
    status: 'ok', data: {
      sourceRef, sourceOid: sourceRef === headBranch.fullName ? headBranch.targetSha : localBranch.targetSha,
      candidates: [{
        targetRef: sourceRef === headBranch.fullName ? localBranch.fullName : headBranch.fullName,
        targetOid: sourceRef === headBranch.fullName ? localBranch.targetSha : headBranch.targetSha,
        fastForward: false, blockedReason: null, rebaseReason: null,
        sourceCommitCount: 1, targetCommitCount: 1, movedCommitIds: [localBranch.targetSha],
      }],
    },
  }))
})

function primeStore(): void {
  const store = useRepositoryStore()
  store.repoPath = REPO_PATH
  store.loadState = 'ready'
  store.branches = [headBranch, localBranch]
  store.commitGraph = GRAPH
  store.status = status
}

function mountRow(branch: BranchRef) {
  primeStore()
  return mount(GcExplorerRefRow, { props: { branch }, global: { stubs: { teleport: true } } })
}

it.each([
  { cleanliness: 'clean', verdictKind: 'landed' },
  { cleanliness: 'ignored', verdictKind: 'landed' },
  { cleanliness: 'clean', verdictKind: 'fresh' },
  { cleanliness: 'ignored', verdictKind: 'fresh' },
] as const)('deletes a $cleanliness linked $verdictKind branch from its context menu and offers undo', async ({ cleanliness, verdictKind }) => {
  primeStore()
  const repository = useRepositoryStore()
  vi.spyOn(repository, 'refreshRepository').mockResolvedValue(true)
  const worktreePath = '/repo-topic'
  const removableBranch = verdictKind === 'fresh'
    ? { ...localBranch, targetSha: headBranch.targetSha }
    : localBranch
  const worktrees = [{ row: { worktree: { path: worktreePath, branchName: localBranch.name,
    headOid: removableBranch.targetSha, locked: false, lockReason: null, prunable: false }, state: null, error: null },
  dirtyCount: 0, missing: false }]
  const verdict = verdictKind === 'fresh'
    ? { kind: 'fresh' }
    : { kind: 'landed', evidence: { equivalence: 'reachable', baseTipOid: headBranch.targetSha, matched: [] } }
  commands.classifyBranchHygiene.mockResolvedValue({ status: 'ok', data: { entries: [{
    branchName: localBranch.name, tipOid: removableBranch.targetSha, verdict,
    worktrees: [{ path: worktreePath, isCurrent: false, locked: false, cleanliness }],
  }] } })
  commands.removeBranchAndWorktree.mockResolvedValue({ status: 'ok', data: {
    branchName: localBranch.name, removedWorktreePath: worktreePath, backupRef: 'refs/ngg/branch-removal/topic',
  } })
  commands.undoBranchRemoval.mockResolvedValue({ status: 'ok', data: {
    branchName: localBranch.name, restoredTipOid: removableBranch.targetSha,
  } })
  const wrapper = mount(GcExplorerRefRow, { props: { branch: removableBranch, worktrees }, global: { stubs: { teleport: true } } })
  await wrapper.get('[data-ui="explorer-ref"]').trigger('contextmenu', { clientX: 20, clientY: 20 })
  await itemFor(wrapper.findAll('[role="menuitem"]'), BRANCH_ACTION_COPY.removeLinkedBranch).trigger('click')
  await flushPromises()
  expect(commands.classifyBranchHygiene).toHaveBeenCalledWith(REPO_PATH, headBranch.fullName, DEFAULT_STALE_AFTER_DAYS)
  await wrapper.get('[data-ui="branch-action.confirm-removal"]').trigger('click')
  await flushPromises()
  expect(commands.removeBranchAndWorktree).toHaveBeenCalledWith(REPO_PATH, headBranch.fullName, {
    branchName: localBranch.name, observedTipOid: removableBranch.targetSha, observedVerdict: verdict,
  })
  const toast = useToastStore().items.find(item => item.action?.label === BRANCH_ACTION_COPY.restoreBranch)
  expect(toast).toBeDefined()
  await useToastStore().act(toast!.id)
  expect(commands.undoBranchRemoval).toHaveBeenCalledWith(REPO_PATH, localBranch.name)
})

it.each(['feature/NGG-978', 'issue/NGG-978-fix'])('shows one branch issue chip for %s when two trackers resolve the same key', async name => {
  primeStore()
  const binding = { repositoryPath: REPO_PATH, connectionId: 'work', prefixes: ['NGG'] }
  const other = { ...binding, connectionId: 'personal' }
  useIssueTrackerStore().bindings = [binding, other]
  const enter = vi.fn()
  const wrapper = mount(GcExplorerRefRow, { props: { branch: { ...localBranch, name } },
    global: { stubs: { teleport: true }, provide: { [ISSUE_HOVER_CONTEXT as symbol]: {
      bindings: ref([binding, other]), provider: ref(null), id: 'issue-card', active: () => false, enter, leave: vi.fn(),
      dismiss: vi.fn(), focusCard: vi.fn(),
    } } },
  })
  expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
  expect(wrapper.get('.issue-pill').text()).toBe('NGG-978')
  await wrapper.get('.issue-pill').trigger('focus')
  expect(enter).toHaveBeenCalledWith(expect.objectContaining({ issueId: 'NGG-978', connectionIds: ['work', 'personal'] }), expect.any(HTMLElement))
})

it.each(['gitHub', 'gitLab'] as const)('shows a %s issue chip on a branch created by Start work', async kind => {
  primeStore()
  const connectionId = kind === 'gitHub' ? 'github' : 'gitlab'
  const enter = vi.fn()
  const wrapper = mount(GcExplorerRefRow, { props: { branch: { ...localBranch, name: 'issue/973-fix' } },
    global: { stubs: { teleport: true }, provide: { [ISSUE_HOVER_CONTEXT as symbol]: {
      bindings: ref([]), provider: ref({ connectionId, fullPath: 'owner/repo' }), id: 'issue-card',
      active: () => false, enter, leave: vi.fn(), dismiss: vi.fn(), focusCard: vi.fn(),
    } } },
  })
  expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
  expect(wrapper.get('.issue-pill').text()).toBe('973')
  await wrapper.get('.issue-pill').trigger('focus')
  expect(enter).toHaveBeenCalledWith(expect.objectContaining({
    kind: 'provider', issueId: '#973', repository: null, connectionId,
  }), expect.any(HTMLElement))
})

it.each(['origin', 'team/fork'])('shows a Start work issue chip on a remote-only branch from %s', async remoteName => {
  primeStore()
  const enter = vi.fn()
  const name = `${remoteName}/issue/973-fix`
  const branch = { ...remoteBranch, name, fullName: `refs/remotes/${name}`, remoteName }
  useRepositoryStore().branches = [headBranch, branch]
  const wrapper = mount(GcExplorerRefRow, { props: { branch },
  global: { stubs: { teleport: true }, provide: { [ISSUE_HOVER_CONTEXT as symbol]: {
    bindings: ref([]), provider: ref({ connectionId: 'github', fullPath: 'owner/repo' }), id: 'issue-card',
    active: () => false, enter, leave: vi.fn(), dismiss: vi.fn(), focusCard: vi.fn(),
  } } },
  })
  expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
  expect(wrapper.get('.issue-pill').text()).toBe('973')
  await wrapper.get('.issue-pill').trigger('focus')
  expect(enter).toHaveBeenCalledWith(expect.objectContaining({ issueId: '#973', connectionId: 'github' }), expect.any(HTMLElement))
})

it('keeps an unresolvable Start work number as plain branch text', () => {
  primeStore()
  const wrapper = mount(GcExplorerRefRow, { props: { branch: { ...localBranch, name: 'issue/973-fix' } },
    global: { stubs: { teleport: true }, provide: { [ISSUE_HOVER_CONTEXT as symbol]: {
      bindings: ref([]), provider: ref(null), id: 'issue-card',
      active: () => false, enter: vi.fn(), leave: vi.fn(), dismiss: vi.fn(), focusCard: vi.fn(),
    } } },
  })
  expect(wrapper.get('[data-ui="explorer-select-ref"]').text()).toContain('issue/973-fix')
  expect(wrapper.findAll('.issue-text')).toHaveLength(0)
  expect(wrapper.findAll('.issue-pill')).toHaveLength(0)
})

it('does not show a branch issue chip on a tag', () => {
  const binding = { repositoryPath: REPO_PATH, connectionId: 'work', prefixes: ['NGG'] }
  primeStore()
  useIssueTrackerStore().bindings = [binding]
  const wrapper = mount(GcExplorerRefRow, { props: { branch: { ...localBranch, name: 'release/NGG-978', kind: 'tag' } },
    global: { stubs: { teleport: true }, provide: { [ISSUE_HOVER_CONTEXT as symbol]: {
      bindings: ref([binding]), provider: ref(null), id: 'issue-card', active: () => false, enter: vi.fn(), leave: vi.fn(),
      dismiss: vi.fn(), focusCard: vi.fn(),
    } } },
  })
  expect(wrapper.findAll('.issue-pill')).toHaveLength(0)
})

it('keeps a qualified branch issue in its repository without linking the current repository', async () => {
  primeStore()
  const enter = vi.fn()
  const wrapper = mount(GcExplorerRefRow, { props: { branch: { ...localBranch, name: 'other/repo#973' } },
    global: { stubs: { teleport: true }, provide: { [ISSUE_HOVER_CONTEXT as symbol]: {
      bindings: ref([]), provider: ref({ connectionId: 'github', fullPath: 'owner/repo' }), id: 'issue-card',
      active: () => false, enter, leave: vi.fn(), dismiss: vi.fn(), focusCard: vi.fn(),
    } } },
  })
  expect(wrapper.get('[data-ui="explorer-select-ref"]').text()).toContain('other/repo#973')
  expect(wrapper.findAll('.issue-text')).toHaveLength(0)
  expect(wrapper.findAll('.issue-pill')).toHaveLength(0)
  expect(enter).not.toHaveBeenCalled()
})

it('shows a qualified branch issue chip for the connected repository', async () => {
  primeStore()
  const enter = vi.fn()
  const wrapper = mount(GcExplorerRefRow, { props: { branch: { ...localBranch, name: 'owner/repo#973' } },
    global: { stubs: { teleport: true }, provide: { [ISSUE_HOVER_CONTEXT as symbol]: {
      bindings: ref([]), provider: ref({ connectionId: 'github', fullPath: 'owner/repo' }), id: 'issue-card',
      active: () => false, enter, leave: vi.fn(), dismiss: vi.fn(), focusCard: vi.fn(),
    } } },
  })
  expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
  expect(wrapper.get('.issue-pill').text()).toBe('owner/repo#973')
  await wrapper.get('.issue-pill').trigger('focus')
  expect(enter).toHaveBeenCalledWith(expect.objectContaining({
    kind: 'provider', issueId: '#973', repository: 'owner/repo', connectionId: 'github',
  }), expect.any(HTMLElement))
})

async function openMenu(branch: BranchRef, remoteUrl = 'https://github.com/group/repo.git') {
  const wrapper = mountRow(branch)
  useRepositoryStore().remoteEntries = [{ name: 'origin', sanitizedUrl: remoteUrl }]
  await wrapper.get('[data-ui="explorer-ref"]').trigger('contextmenu', { clientX: 20, clientY: 20 })
  await nextTick()
  await flushPromises()
  const items = wrapper.findAll('[role="menuitem"]')
  expect(items.length).toBeGreaterThan(0)
  return { wrapper, items }
}

async function reopenMenu(wrapper: VueWrapper) {
  await wrapper.get('[data-ui="explorer-ref"]').trigger('contextmenu', { clientX: 20, clientY: 20 })
  await nextTick()
  const items = wrapper.findAll('[role="menuitem"]')
  expect(items.length).toBeGreaterThan(0)
  return items
}

function menuReasons(wrapper: VueWrapper): string[] {
  return [...wrapper.element.querySelectorAll('[data-ui="context-menu"] [id^="gc-menu-reason-"]')]
    .map(element => element.textContent ?? '')
}

function itemFor(items: DOMWrapper<Element>[], label: string): DOMWrapper<Element> {
  const match = items.find((item) => item.text() === label)
  if (match === undefined) throw new Error(`Missing context-menu item: ${label}`)
  return match
}

async function chooseFromMenu(branch: BranchRef, label: string) {
  const { wrapper, items } = await openMenu(branch)
  const entry = itemFor(items, label)
  expect(entry.attributes('aria-disabled')).toBeUndefined()
  await entry.trigger('click')
  await flushPromises()
  return wrapper
}

async function submitPrompt(wrapper: VueWrapper, value: string, annotation: string | null = null) {
  await wrapper.get('[data-ui="branch-action.value"]').setValue(value)
  if (annotation !== null) await wrapper.get('[data-ui="branch-action.annotation"]').setValue(annotation)
  await wrapper.get('[data-ui="branch-action.form"]').trigger('submit')
  await flushPromises()
}

describe('GcExplorerRefRow', () => {
  it('does not render native or forwarded titles inside the custom tooltip trigger', async () => {
    const wrapper = mountRow(localBranch)
    await wrapper.setProps({ treeItem: { title: 'native title must not render' } })
    const trigger = wrapper.get('[data-ui="explorer-select-ref"]').element.parentElement
    expect(trigger).not.toBeNull()
    expect(trigger?.querySelectorAll('[title]')).toHaveLength(0)
  })

  it('toggles the explorer pin in the shared worktree view state without mutating refs', async () => {
    seedGraphPin('/other', headBranch.fullName)
    const { wrapper, items } = await openMenu(localBranch)
    const pin = itemFor(items, labels.pinToLeft)
    expect(pin.attributes('aria-disabled')).toBeUndefined()
    await pin.trigger('click')
    await nextTick()
    expect(graphPinFor(REPO_PATH)).toBe(localBranch.fullName)
    expect(graphPinFor('/other')).toBe(headBranch.fullName)
    const reopened = await reopenMenu(wrapper)
    await itemFor(reopened, labels.unpinFromLeft).trigger('click')
    await nextTick()
    expect(graphPinFor(REPO_PATH)).toBeNull()
    expect(graphPinFor('/other')).toBe(headBranch.fullName)
    expect(commands.resetBranch).not.toHaveBeenCalled()
    expect(commands.applyHistoryEdit).not.toHaveBeenCalled()
    expect(commands.renameBranch).not.toHaveBeenCalled()
  })

  it('compares the explorer ref target against the working directory through the existing viewer', async () => {
    const { items } = await openMenu(localBranch)
    const store = useRepositoryStore()
    const select = vi.spyOn(store, 'selectUncommitted')
    const target = vi.spyOn(store, 'setDiffTarget')
    const load = vi.spyOn(store, 'loadDiff').mockResolvedValue(undefined)
    const compare = itemFor(items, labels.compareWithWorkingDirectory)
    expect(items.length).toBeGreaterThan(0)
    expect(compare.attributes('aria-disabled')).toBeUndefined()
    await compare.trigger('click')
    await flushPromises()
    expect(select).toHaveBeenCalledTimes(1)
    expect(target).toHaveBeenCalledTimes(1)
    expect(target).toHaveBeenCalledWith({ kind: 'treeToWorkdir', sha: localBranch.targetSha })
    expect(load).toHaveBeenCalledTimes(1)
    expect(commands.resetBranch).not.toHaveBeenCalled()
    expect(commands.applyHistoryEdit).not.toHaveBeenCalled()
  })

  it('checks out a remote-tracking ref by its full name', async () => {
    const { wrapper, items } = await openMenu(remoteBranch)
    const checkout = itemFor(items, labels.checkout(remoteBranch.fullName))
    expect(checkout.attributes('aria-disabled')).toBeUndefined()
    await checkout.trigger('click')
    expect(wrapper.emitted('checkoutBranch')).toEqual([[remoteBranch.fullName]])
  })

  it('offers checkout and worktree creation on a local branch', async () => {
    const { wrapper, items } = await openMenu(localBranch)
    await itemFor(items, labels.checkout(localBranch.name)).trigger('click')
    expect(wrapper.emitted('checkoutBranch')).toEqual([[localBranch.fullName]])
    const reopened = await reopenMenu(wrapper)
    await itemFor(reopened, labels.createWorktreeFrom(localBranch.name)).trigger('click')
    expect(wrapper.emitted('createWorktree')).toEqual([[localBranch.name]])
  })

  it.each([
    { label: labels.mergeIntoCurrent, source: localBranch, target: headBranch, operation: 'merge' },
    { label: labels.rebaseCurrentOnto, source: headBranch, target: localBranch, operation: 'rebase' },
  ])('opens the integration choice for $label from the keyboard menu', async ({ label, source, target, operation }) => {
    const { items } = await openMenu(localBranch)
    const action = itemFor(items, label)
    expect(action.attributes('aria-disabled')).toBeUndefined()
    await action.trigger('click')
    await flushPromises()
    const integration = (await import('@/stores/branchIntegration')).useBranchIntegrationStore()
    expect(commands.previewBranchIntegration).toHaveBeenCalledWith(REPO_PATH, source.fullName)
    expect(integration.choice?.candidate.targetRef).toBe(target.fullName)
    expect(integration.selectedOperation).toBe(operation)
    expect(integration.showMenu).toBe(true)
  })

  it('refuses to check out a remote HEAD pointer', async () => {
    const { wrapper, items } = await openMenu(remoteHead)
    const checkout = itemFor(items, labels.checkout(remoteHead.fullName))
    expect(checkout.attributes('aria-disabled')).toBe('true')
    await checkout.trigger('click')
    expect(wrapper.emitted('checkoutBranch')).toBeUndefined()
  })

  it('resolves View pull request only after its remote menu opens and opens the returned workspace review', async () => {
    let resolve!: (value: unknown) => void
    commands.resolveRemoteBranchReview.mockReturnValue(new Promise(value => { resolve = value }))
    const providers = useProvidersStore()
    providers.accounts = [providerAccount]
    const workspace = useWorkspaceStore()
    const openReviewTab = vi.spyOn(workspace, 'openReviewTab').mockReturnValue('review-tab')
    const { wrapper, items } = await openMenu(remoteBranch)
    expect(commands.resolveRemoteBranchReview).toHaveBeenCalledWith({
      repoPath: REPO_PATH, remoteRefName: remoteBranch.fullName, expectedOid: remoteBranch.targetSha,
    })
    expect(itemFor(items, labels.viewPullRequestOnGitHub).attributes('aria-disabled')).toBe('true')
    resolve({
      status: 'ok', data: {
        kind: 'resolved', review: { connectionId: providerAccount.connectionId, remoteId: '42', fullPath: 'group/repo', number: 7 },
      },
    })
    await flushPromises()
    const view = itemFor(wrapper.findAll('[role="menuitem"]'), labels.viewPullRequestOnGitHub)
    expect(view.attributes('aria-disabled')).toBeUndefined()
    expect(itemFor(wrapper.findAll('[role="menuitem"]'), labels.pullRequestTo(remoteBranch.fullName)).attributes('aria-disabled')).toBe('true')
    await view.trigger('click')
    expect(openReviewTab).toHaveBeenCalledWith({
      connectionId: providerAccount.connectionId, remoteId: '42', fullPath: 'group/repo', number: 7,
    }, '#7')
  })

  it('copies the branch name', async () => {
    const { items } = await openMenu(localBranch)
    const copy = itemFor(items, labels.copyBranchName)
    await copy.trigger('click')
    expect(writeText).toHaveBeenCalledTimes(1)
    expect(writeText).toHaveBeenCalledWith(localBranch.fullName)
  })

  it('emits the target sha when the commit is selected from the menu', async () => {
    const { wrapper, items } = await openMenu(localBranch)
    await itemFor(items, labels.selectCommit).trigger('click')
    expect(wrapper.emitted('select')).toEqual([[localBranch.targetSha]])
  })

  it('enables every backed mutation and leaves the unbacked entries disabled', async () => {
    const { items } = await openMenu(localBranch)
    const enabled = items.filter((item) => item.attributes('aria-disabled') === undefined).map((item) => item.text())
    const disabled = items.filter((item) => item.attributes('aria-disabled') !== undefined).map((item) => item.text())
    expect(items.length).toBe(enabled.length + disabled.length)
    expect(enabled.length).toBeGreaterThan(0)
    expect(disabled.length).toBeGreaterThan(0)

    const backed = [
      labels.resetCurrentBranchSoft, labels.resetCurrentBranchMixed, labels.resetCurrentBranchHard,
      labels.editCommitMessage, labels.revertCommit, labels.dropCommit, labels.moveCommitDown,
      labels.applyPatch, labels.renameRef(localBranch.name), labels.createTag, labels.createAnnotatedTag,
    ]
    expect(new Set(backed).size).toBe(backed.length)
    backed.forEach((label) => expect(enabled).toContain(label))
    expect(enabled.length).toBeGreaterThanOrEqual(backed.length)

    const unbacked = [labels.setUpstream, labels.startPullRequest]
    expect(new Set(unbacked).size).toBe(unbacked.length)
    unbacked.forEach((label) => expect(disabled).toContain(label))
  })

  it('offers no permanently disabled placeholders and no empty separator groups', async () => {
    const { wrapper, items } = await openMenu(localBranch)
    const texts = items.map((item) => item.text())
    const removedPlaceholders = ['Pull (fast-forward if possible)', 'Push', 'Recompose commit with AI (Preview)', 'Explain Branch Changes (Preview)']
    expect(texts.length).toBeGreaterThan(0)
    removedPlaceholders.forEach((label) => expect(texts).not.toContain(label))
    const children = Array.from(wrapper.get('[role="menu"]').element.children)
    expect(children.length).toBeGreaterThan(0)
    const roles = children.map((child) => child.getAttribute('role'))
    expect(roles[0]).not.toBe('separator')
    expect(roles.at(-1)).not.toBe('separator')
    roles.forEach((role, index) => {
      if (role === 'separator') expect(roles[index - 1]).not.toBe('separator')
    })
  })

  it('resets the current branch straight through for a soft reset', async () => {
    await chooseFromMenu(localBranch, labels.resetCurrentBranchSoft)
    expect(commands.previewDestructiveOperation).not.toHaveBeenCalled()
    expect(commands.resetBranch).toHaveBeenCalledTimes(1)
    expect(commands.resetBranch).toHaveBeenCalledWith(REPO_PATH, {
      branchName: headBranch.name, targetOid: localBranch.targetSha, targetExpression: null, mode: 'soft',
    })
  })

  it('never resets hard without a previewed consequence the user confirmed', async () => {
    const wrapper = await chooseFromMenu(localBranch, labels.resetCurrentBranchHard)
    expect(commands.resetBranch).not.toHaveBeenCalled()
    expect(commands.previewDestructiveOperation).toHaveBeenCalledWith(REPO_PATH, {
      kind: 'resetHard', branchName: headBranch.name, targetOid: localBranch.targetSha,
    })
    expect(wrapper.find('[data-ui="destructive-confirmation.description"]').exists()).toBe(true)
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    expect(commands.resetBranch).toHaveBeenCalledTimes(1)
    expect(commands.resetBranch).toHaveBeenCalledWith(REPO_PATH, {
      branchName: headBranch.name, targetOid: localBranch.targetSha, targetExpression: null, mode: 'hard',
    })
  })

  it('never drops a commit without a previewed consequence the user confirmed', async () => {
    const wrapper = await chooseFromMenu(localBranch, labels.dropCommit)
    expect(commands.applyHistoryEdit).not.toHaveBeenCalled()
    expect(commands.previewDestructiveOperation).toHaveBeenCalledWith(REPO_PATH, {
      kind: 'dropCommit', commitOid: localBranch.targetSha,
    })
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    expect(commands.applyHistoryEdit).toHaveBeenCalledTimes(1)
    expect(commands.applyHistoryEdit).toHaveBeenCalledWith(REPO_PATH, {
      kind: 'drop', commitOid: localBranch.targetSha,
    })
  })

  it('never reverts a commit without a previewed consequence the user confirmed', async () => {
    const wrapper = await chooseFromMenu(localBranch, labels.revertCommit)
    expect(commands.revertCommit).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="destructive-confirmation.mainline"]').exists()).toBe(false)
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    expect(commands.revertCommit).toHaveBeenCalledTimes(1)
    expect(commands.revertCommit).toHaveBeenCalledWith(REPO_PATH, {
      commitOid: localBranch.targetSha, mainlineParentIndex: 1,
    })
  })

  it('makes the user pick a mainline parent before reverting a merge commit', async () => {
    const wrapper = await chooseFromMenu(mergeBranch, labels.revertCommit)
    const options = wrapper.findAll('[data-ui="destructive-confirmation.mainline-option"]')
    expect(options.length).toBe(2)
    expect(commands.previewDestructiveOperation).toHaveBeenLastCalledWith(REPO_PATH, {
      kind: 'revertCommit', commitOid: mergeBranch.targetSha, mainlineParentIndex: 1,
    })
    await options[1]!.setValue(true)
    await flushPromises()
    expect(commands.previewDestructiveOperation).toHaveBeenLastCalledWith(REPO_PATH, {
      kind: 'revertCommit', commitOid: mergeBranch.targetSha, mainlineParentIndex: 2,
    })
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    expect(commands.revertCommit).toHaveBeenCalledWith(REPO_PATH, {
      commitOid: mergeBranch.targetSha, mainlineParentIndex: 2,
    })
  })

  it('refuses to revert a root commit and says why', async () => {
    const { wrapper, items } = await openMenu(rootBranch)
    const revert = itemFor(items, labels.revertCommit)
    expect(revert.attributes('aria-disabled')).toBe('true')
    const reasons = menuReasons(wrapper)
    expect(reasons.length).toBeGreaterThan(0)
    expect(reasons).toContain(CONTEXT_MENU_COPY.unavailable.revertRootCommit)
    await revert.trigger('click')
    await flushPromises()
    expect(commands.previewDestructiveOperation).not.toHaveBeenCalled()
    expect(commands.revertCommit).not.toHaveBeenCalled()
  })

  it('blocks confirmation when the engine reports blockers', async () => {
    commands.previewDestructiveOperation.mockImplementation((_path: string, operation: DestructiveOperation) =>
      Promise.resolve({ status: 'ok', data: consequence(operation, [{ kind: 'dirtyWorktree' }]) }))
    const wrapper = await chooseFromMenu(localBranch, labels.dropCommit)
    const blockers = useMessagesStore().items.filter(item => item.text === consequenceBlockerSentence({ kind: 'dirtyWorktree' }))
    expect(blockers).toHaveLength(1)
    const confirm = wrapper.get('[data-ui="destructive-confirmation.confirm"]')
    expect(confirm.attributes('disabled')).toBeDefined()
    await confirm.trigger('click')
    await flushPromises()
    expect(commands.applyHistoryEdit).not.toHaveBeenCalled()
  })

  it('renames the branch from the prompt', async () => {
    const wrapper = await chooseFromMenu(localBranch, labels.renameRef(localBranch.name))
    await submitPrompt(wrapper, 'renamed-topic')
    expect(commands.renameBranch).toHaveBeenCalledWith(REPO_PATH, {
      currentName: localBranch.name, newName: 'renamed-topic',
    })
  })

  it('rewords the commit message from the prompt', async () => {
    const wrapper = await chooseFromMenu(localBranch, labels.editCommitMessage)
    await submitPrompt(wrapper, 'a better summary')
    expect(commands.applyHistoryEdit).toHaveBeenCalledWith(REPO_PATH, {
      kind: 'reword', commitOid: localBranch.targetSha, message: 'a better summary',
    })
  })

  it('reports a paused history edit instead of claiming success', async () => {
    commands.applyHistoryEdit.mockResolvedValue({ status: 'ok', data: PAUSED_HISTORY_EDIT })
    await chooseFromMenu(localBranch, labels.moveCommitDown)
    await flushPromises()
    const notice = (useMessagesStore().items.filter(item => item.severity === 'info').at(-1)?.text ?? '')
    expect(notice).toContain(shortOid(PAUSED_EDIT_OID, 'compact'))
    expect(notice).not.toBe(HISTORY_ACTION_COPY.outcomes.moved)
  })

  it('moves the commit toward the older side of the history', async () => {
    await chooseFromMenu(localBranch, labels.moveCommitDown)
    expect(commands.applyHistoryEdit).toHaveBeenCalledWith(REPO_PATH, {
      kind: 'move', commitOid: localBranch.targetSha, direction: 'older',
    })
  })

  it('creates a lightweight tag with no annotation', async () => {
    const wrapper = await chooseFromMenu(localBranch, labels.createTag)
    await submitPrompt(wrapper, 'v1.0.0')
    expect(commands.getCommitIdentity).not.toHaveBeenCalled()
    expect(commands.createTag).toHaveBeenCalledWith(REPO_PATH, {
      tagName: 'v1.0.0', targetOid: localBranch.targetSha, annotation: null,
    })
  })

  it('sends an annotated tag message without client identity or time', async () => {
    const wrapper = await chooseFromMenu(localBranch, labels.createAnnotatedTag)
    await submitPrompt(wrapper, 'v2.0.0', 'the release')
    expect(commands.getCommitIdentity).not.toHaveBeenCalled()
    expect(commands.createTag).toHaveBeenCalledTimes(1)
    expect(commands.createTag).toHaveBeenCalledWith(REPO_PATH, {
      tagName: 'v2.0.0', targetOid: localBranch.targetSha, annotation: { message: 'the release' },
    })
  })

  it('surfaces the engine refusal when an annotated tag has no configured identity', async () => {
    const message = 'configure repository user.name and user.email before creating an annotated tag'
    commands.createTag.mockResolvedValue({ status: 'error', error: { code: 'validation', message } })
    const wrapper = await chooseFromMenu(localBranch, labels.createAnnotatedTag)
    await submitPrompt(wrapper, 'v3.0.0', 'the release')
    expect(commands.getCommitIdentity).not.toHaveBeenCalled()
    expect(commands.createTag).toHaveBeenCalledOnce()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toBe(message)
  })

  it('applies a patch and reports what the engine did with each path', async () => {
    const wrapper = await chooseFromMenu(localBranch, labels.applyPatch)
    await submitPrompt(wrapper, 'diff --git a/a.txt b/a.txt\n')
    expect(commands.applyPatch).toHaveBeenCalledWith(REPO_PATH, { patchText: 'diff --git a/a.txt b/a.txt\n' })
    expect((useMessagesStore().items.filter(item => item.severity === 'info').at(-1)?.text ?? '')).toContain(BRANCH_ACTION_COPY.patchApplied(1))
  })

  it('surfaces an engine refusal instead of reporting success', async () => {
    commands.renameBranch.mockResolvedValue({ status: 'error', error: { code: 'branch_rename_refused', message: 'name taken' } })
    const wrapper = await chooseFromMenu(localBranch, labels.renameRef(localBranch.name))
    await submitPrompt(wrapper, 'taken')
    const published = useMessagesStore().items.filter(item => item.text === 'name taken')
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(wrapper.find('[data-ui="branch-action.notice"]').exists()).toBe(false)
  })

  it('does not publish a branch failure after its row unmounts', async () => {
    let finishRename: ((result: { status: 'error'; error: { code: 'branch_rename_refused'; message: string } }) => void) | undefined
    commands.renameBranch.mockReturnValueOnce(new Promise(resolve => { finishRename = resolve }))
    const wrapper = await chooseFromMenu(localBranch, labels.renameRef(localBranch.name))
    await wrapper.get('[data-ui="branch-action.value"]').setValue('taken')
    await wrapper.get('[data-ui="branch-action.form"]').trigger('submit')
    expect(commands.renameBranch).toHaveBeenCalledOnce()
    wrapper.unmount()
    if (finishRename === undefined) throw new Error('Missing rename completion')
    finishRename({ status: 'error', error: { code: 'branch_rename_refused', message: 'name taken' } })
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.text === 'name taken')).toHaveLength(0)
  })

  it('disables every mutation entry while a confirmation is open', async () => {
    const wrapper = await chooseFromMenu(localBranch, labels.dropCommit)
    const items = await reopenMenu(wrapper)
    expect(items.length).toBeGreaterThan(12)
    for (const label of MUTATION_ENTRY_LABELS) expect(itemFor(items, label).attributes('aria-disabled')).toBe('true')
    const reasons = menuReasons(wrapper)
    expect(reasons.filter((reason) => reason === BRANCH_ACTION_COPY.unavailable.busy)).toHaveLength(MUTATION_ENTRY_LABELS.length)
  })
  it('keeps a confirmed reset result with its originating repository tab', async () => {
    primeStore()
    useRepositoryStore().registerTab('tab-a')
    const wrapper = await chooseFromMenu(localBranch, labels.resetCurrentBranchHard)
    const repository = useRepositoryStore()
    repository.registerTab('tab-b')
    const secondTab = repository.tabStates['tab-b']
    if (secondTab === undefined) throw new Error('Missing second repository tab')
    secondTab.repoPath = '/other'
    secondTab.loadState = 'ready'
    const refresh = vi.spyOn(repository, 'refreshRepository').mockResolvedValue(true)
    let finishReset: ((result: { status: 'ok'; data: { commitOid: string } }) => void) | undefined
    commands.resetBranch.mockReturnValueOnce(new Promise(resolve => { finishReset = resolve }))

    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await nextTick()
    repository.activateTab('tab-b')
    finishReset?.({ status: 'ok', data: { commitOid: localBranch.targetSha } })
    await flushPromises()

    expect(refresh).toHaveBeenCalledTimes(1)
    expect(refresh).toHaveBeenCalledWith('tab-a')
    expect(wrapper.find('[data-ui="branch-action.notice"]').exists()).toBe(false)
  })
  it('does not show a stale refresh error after switching repository tabs', async () => {
    primeStore()
    useRepositoryStore().registerTab('tab-a')
    const wrapper = await chooseFromMenu(localBranch, labels.resetCurrentBranchHard)
    const repository = useRepositoryStore()
    repository.registerTab('tab-b')
    const secondTab = repository.tabStates['tab-b']
    if (secondTab === undefined) throw new Error('Missing second repository tab')
    secondTab.repoPath = '/other'
    secondTab.loadState = 'ready'
    let finishRefresh: ((refreshed: boolean) => void) | undefined
    const refresh = vi.spyOn(repository, 'refreshRepository').mockReturnValueOnce(new Promise(resolve => { finishRefresh = resolve }))
    commands.resetBranch.mockResolvedValueOnce({ status: 'ok', data: { commitOid: localBranch.targetSha } })

    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    expect(refresh).toHaveBeenCalledWith('tab-a')
    repository.activateTab('tab-b')
    finishRefresh?.(false)
    await flushPromises()

    expect(wrapper.find('[data-ui="branch-action.error"]').exists()).toBe(false)
  })
})


describe('Set Upstream', () => {
  async function picker() {
    const wrapper = mountRow(localBranch)
    useRepositoryStore().branches.push(remoteBranch, { ...remoteBranch, name: 'other/topic', fullName: 'refs/remotes/other/topic' })
    const items = await reopenMenu(wrapper)
    await itemFor(items, labels.setUpstream).trigger('click')
    await flushPromises()
    return wrapper
  }
  it('requires explicit selection and confirmation and preserves cancellation', async () => {
    const wrapper = await picker()
    const options = wrapper.findAll('select option').filter(option => option.attributes('value') !== '')
    expect(options.length).toBe(useRepositoryStore().branches.filter(branch => branch.kind === 'remoteBranch').length)
    expect(options.length).toBeGreaterThan(1)
    await wrapper.get('select').setValue('refs/remotes/other/topic')
    expect(wrapper.get('[data-ui="branch-action.confirmation"]').text()).toContain(localBranch.fullName)
    expect(wrapper.get('[data-ui="branch-action.confirmation"]').text()).toContain('refs/remotes/other/topic')
    expect(commands.setBranchUpstream).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="branch-action.cancel"]').trigger('click')
    expect(commands.setBranchUpstream).not.toHaveBeenCalled()
  })
  it('submits the exact remote ref and refreshes after success', async () => {
    const wrapper = await picker()
    const refresh = vi.spyOn(useRepositoryStore(), 'refreshRepository').mockResolvedValue(true)
    await submitPrompt(wrapper, 'refs/remotes/other/topic')
    expect(commands.setBranchUpstream).toHaveBeenCalledTimes(1)
    expect(commands.setBranchUpstream).toHaveBeenCalledWith(REPO_PATH, { branchName: 'topic', upstreamRef: 'refs/remotes/other/topic' })
    expect(refresh).toHaveBeenCalledTimes(1)
  })
  it('shows a typed backend refusal without reporting success or refreshing', async () => {
    const wrapper = await picker()
    commands.setBranchUpstream.mockResolvedValueOnce({ status: 'error', error: { code: 'branch_upstream_refused', message: 'Target disappeared', refusal: { kind: 'branchUpstream', reason: 'targetMissing' } } })
    const refresh = vi.spyOn(useRepositoryStore(), 'refreshRepository').mockResolvedValue(true)
    await submitPrompt(wrapper, remoteBranch.fullName)
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toBe('Target disappeared')
    expect(refresh).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="branch-action.notice"]').exists()).toBe(false)
  })
})


describe('Remote branch actions', () => {
  const START_REQUEST = {
    repoPath: REPO_PATH, remoteRefName: remoteBranch.fullName, expectedOid: remoteBranch.targetSha,
  }

  it.each(['gitHub', 'gitLab'] as const)('starts a %s pull request with exact IPC arguments', async kind => {
    useProvidersStore().accounts = [{ ...providerAccount, kind }]
    commands.checkStartPullRequest.mockResolvedValueOnce({ status: 'ok', data: null })
    const { wrapper } = await openMenu(remoteBranch)
    await flushPromises()
    const action = itemFor(wrapper.findAll('[role="menuitem"]'), labels.pullRequestTo(remoteBranch.fullName))
    expect(action.attributes('aria-disabled')).toBeUndefined()
    expect(commands.checkStartPullRequest).toHaveBeenCalledTimes(1)
    expect(commands.checkStartPullRequest).toHaveBeenCalledWith(START_REQUEST)
    await action.trigger('click')
    await flushPromises()
    expect(commands.startPullRequestInBrowser).toHaveBeenCalledTimes(1)
    expect(commands.startPullRequestInBrowser).toHaveBeenCalledWith(START_REQUEST)
  })

  it.each([
    ['gitHub', 'https://ghe.example.com/group/repo.git', CONTEXT_MENU_COPY.unavailable.githubEnterpriseStartPr],
    ['gitLab', 'https://gitlab.example.com/group/repo.git', CONTEXT_MENU_COPY.unavailable.selfHostedStartPr],
  ] as const)('disables %s self-hosted start with its named reason', async (kind, remoteUrl, reason) => {
    useProvidersStore().accounts = [{ ...providerAccount, kind, deployment: 'selfHosted' }]
    commands.checkStartPullRequest.mockResolvedValueOnce({ status: 'error', error: {
      code: 'pull_request_start_refused', message: 'Unsupported provider host',
      refusal: { kind: 'pullRequestStart', reason: 'unsupportedHost' },
    } })
    const { wrapper } = await openMenu(remoteBranch, remoteUrl)
    await flushPromises()
    const action = itemFor(wrapper.findAll('[role="menuitem"]'), labels.pullRequestTo(remoteBranch.fullName))
    expect(action.attributes('aria-disabled')).toBe('true')
    expect(menuReasons(wrapper)).toContain(reason)
    expect(commands.startPullRequestInBrowser).not.toHaveBeenCalled()
  })

  it.each([
    ['https://gitlab.example.com/group/repo.git', [{ ...providerAccount, kind: 'gitHub', deployment: 'selfHosted' }], CONTEXT_MENU_COPY.unavailable.selfHostedStartPr],
    ['https://ghe.example.com/group/repo.git', [providerAccount], CONTEXT_MENU_COPY.unavailable.githubEnterpriseStartPr],
    ['https://bitbucket.org/group/repo.git', [{ ...providerAccount, deployment: 'selfHosted' }], CONTEXT_MENU_COPY.unavailable.unsupportedProviderHost],
  ] as const)('uses the selected remote host for the unavailable reason', async (remoteUrl, accounts, expected) => {
    useProvidersStore().accounts = [...accounts]
    commands.checkStartPullRequest.mockResolvedValueOnce({ status: 'error', error: {
      code: 'pull_request_start_refused', message: 'Unsupported provider host',
      refusal: { kind: 'pullRequestStart', reason: 'unsupportedHost' },
    } })
    const { wrapper } = await openMenu(remoteBranch, remoteUrl)
    await flushPromises()
    expect(menuReasons(wrapper)).toContain(expected)
  })

  it('asks for a connected account before starting a pull request', async () => {
    const { wrapper } = await openMenu(remoteBranch)
    await flushPromises()
    const action = itemFor(wrapper.findAll('[role="menuitem"]'), labels.pullRequestTo(remoteBranch.fullName))
    expect(action.attributes('aria-disabled')).toBe('true')
    expect(menuReasons(wrapper))
      .toContain(CONTEXT_MENU_COPY.unavailable.connectProviderAccount)
    expect(commands.checkStartPullRequest).not.toHaveBeenCalled()
  })

  it('surfaces a start pull request refusal in the row error', async () => {
    useProvidersStore().accounts = [providerAccount]
    commands.checkStartPullRequest.mockResolvedValueOnce({ status: 'ok', data: null })
    commands.startPullRequestInBrowser.mockResolvedValueOnce({ status: 'error', error: {
      code: 'pull_request_start_refused', message: 'Default branch disappeared',
      refusal: { kind: 'pullRequestStart', reason: 'missingDefaultBranch' },
    } })
    const { wrapper } = await openMenu(remoteBranch)
    await flushPromises()
    await itemFor(wrapper.findAll('[role="menuitem"]'), labels.pullRequestTo(remoteBranch.fullName)).trigger('click')
    await flushPromises()
    const published = useMessagesStore().items.filter(item => item.text === 'Default branch disappeared')
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  async function readyMenu() {
    useProvidersStore().accounts = [providerAccount]
    commands.resolveRemoteBranchReview.mockResolvedValue({ status: 'ok', data: { kind: 'resolved', review: {
      connectionId: providerAccount.connectionId, remoteId: '42', fullPath: 'group/repo', number: 7,
    } } })
    const opened = await openMenu(remoteBranch)
    await flushPromises()
    return opened.wrapper
  }

  it('cancels remote deletion without an IPC call', async () => {
    const wrapper = await chooseFromMenu(remoteBranch, labels.deleteRef(remoteBranch.fullName))
    const description = wrapper.get('[data-ui="destructive-confirmation.description"]').text()
    expect(description).toContain('origin')
    expect(description).toContain('topic')
    expect(description).toContain(remoteBranch.targetSha)
    await wrapper.get('[data-ui="destructive-confirmation.cancel"]').trigger('click')
    expect(commands.deleteRemoteBranch).not.toHaveBeenCalled()
  })

  it('confirms deletion of a plain merged local branch through IPC', async () => {
    const wrapper = await chooseFromMenu(localBranch, labels.deleteRef(localBranch.name))
    expect(commands.deleteBranch).not.toHaveBeenCalled()
    vi.spyOn(useRepositoryStore(), 'refreshRepository').mockResolvedValue(true)
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    expect(commands.inspectContextTarget).toHaveBeenCalledWith(REPO_PATH, localBranch.targetSha, localBranch.name)
    expect(commands.deleteBranch).toHaveBeenCalledWith(REPO_PATH, {
      branchName: localBranch.name, force: false, expectedTipOid: localBranch.targetSha,
    })
  })

  it('warns before forcing deletion of an unmerged local branch', async () => {
    commands.inspectContextTarget.mockImplementation((_path: string, _oid: string, branchName: string | null) => Promise.resolve({
      status: 'ok', data: { rewriteReachable: false, interactiveRebaseRange: false, replayBlocked: false,
        hasParent: true, hasOlderNeighbor: true,
        branchMerged: branchName === null ? null : false,
        branchMergeTarget: branchName === null ? null : 'refs/remotes/origin/topic',
        branchCheckedOut: branchName === null ? null : false },
    }))
    const wrapper = await chooseFromMenu(localBranch, labels.deleteRef(localBranch.name))
    expect(wrapper.find('[data-ui="branch-action.unmerged-warning"]').exists()).toBe(false)
    const warnings = useMessagesStore().items.filter(item => item.text === LOCAL_DELETE_COPY.unmerged(localBranch.name, 'refs/remotes/origin/topic'))
    expect(warnings).toHaveLength(1)
    expect(warnings[0]?.count).toBe(1)
    expect(commands.deleteBranch).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    expect(commands.deleteBranch).toHaveBeenCalledWith(REPO_PATH, {
      branchName: localBranch.name, force: true, expectedTipOid: localBranch.targetSha,
    })
  })

  it('names the inspected HEAD fallback in the local delete warning', async () => {
    commands.inspectContextTarget.mockResolvedValue({ status: 'ok', data: {
      rewriteReachable: false, interactiveRebaseRange: false, replayBlocked: false,
      hasParent: true, hasOlderNeighbor: true, branchMerged: false,
      branchMergeTarget: 'HEAD', branchCheckedOut: false,
    } })

    await chooseFromMenu(localBranch, labels.deleteRef(localBranch.name))

    const warnings = useMessagesStore().items.filter(item => item.text === LOCAL_DELETE_COPY.unmerged(localBranch.name, 'HEAD'))
    expect(warnings).toHaveLength(1)
    expect(warnings[0]?.count).toBe(1)
  })

  it('cancels local branch deletion without IPC and refuses a changed merge state', async () => {
    const wrapper = await chooseFromMenu(localBranch, labels.deleteRef(localBranch.name))
    await wrapper.get('[data-ui="destructive-confirmation.cancel"]').trigger('click')
    expect(commands.deleteBranch).not.toHaveBeenCalled()
    const reopened = await chooseFromMenu(localBranch, labels.deleteRef(localBranch.name))
    commands.inspectContextTarget.mockResolvedValueOnce({ status: 'ok', data: {
      rewriteReachable: false, interactiveRebaseRange: false, replayBlocked: false,
      hasParent: true, hasOlderNeighbor: true, branchMerged: false,
      branchMergeTarget: 'refs/remotes/origin/topic', branchCheckedOut: false,
    } })
    await reopened.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    expect(commands.deleteBranch).not.toHaveBeenCalled()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toBe(BRANCH_ACTION_COPY.deleteLocalBranchChanged)
  })

  it('does not delete the confirmed branch after switching tabs during reinspection', async () => {
    primeStore()
    const repository = useRepositoryStore()
    repository.registerTab('tab-a')
    const wrapper = await chooseFromMenu(localBranch, labels.deleteRef(localBranch.name))
    repository.registerTab('tab-b')
    const secondTab = repository.tabStates['tab-b']
    if (secondTab === undefined) throw new Error('Missing second repository tab')
    secondTab.repoPath = '/other'
    secondTab.loadState = 'ready'
    commands.inspectContextTarget.mockImplementationOnce(async () => {
      repository.activateTab('tab-b')
      return { status: 'ok', data: {
        rewriteReachable: false, interactiveRebaseRange: false, replayBlocked: false,
        hasParent: true, hasOlderNeighbor: true, branchMerged: true,
        branchMergeTarget: 'refs/remotes/origin/topic', branchCheckedOut: false,
      } }
    })
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    expect(repository.activeTabId).toBe('tab-b')
    expect(commands.deleteBranch).not.toHaveBeenCalled()
  })

  it('disables rewrite actions when the branch tip is outside HEAD', async () => {
    commands.inspectContextTarget.mockResolvedValue({ status: 'ok', data: {
      rewriteReachable: false, interactiveRebaseRange: false, replayBlocked: false,
      hasParent: true, hasOlderNeighbor: true, branchMerged: false,
      branchMergeTarget: 'refs/remotes/origin/topic', branchCheckedOut: false,
    } })
    const { wrapper, items } = await openMenu(localBranch)
    for (const label of [labels.editCommitMessage, labels.dropCommit, labels.moveCommitDown]) {
      expect(itemFor(items, label).attributes('aria-disabled')).toBe('true')
    }
    expect(menuReasons(wrapper))
      .toContain(CONTEXT_MENU_COPY.unavailable.rewriteOutsideHead)
    expect(commands.applyHistoryEdit).not.toHaveBeenCalled()
  })

  it('disables local deletion when another worktree holds the branch or occupancy is unavailable', async () => {
    for (const branchCheckedOut of [true, null]) {
      commands.inspectContextTarget.mockResolvedValue({ status: 'ok', data: {
        rewriteReachable: false, interactiveRebaseRange: false, replayBlocked: false,
        hasParent: true, hasOlderNeighbor: true,
        branchMerged: true, branchMergeTarget: 'refs/remotes/origin/topic', branchCheckedOut,
      } })
      const { wrapper, items } = await openMenu(localBranch)
      expect(itemFor(items, labels.deleteRef(localBranch.name)).attributes('aria-disabled')).toBe('true')
      expect(menuReasons(wrapper)).toContain(branchCheckedOut
        ? CONTEXT_MENU_COPY.unavailable.branchDeleteCheckedOut
        : CONTEXT_MENU_COPY.unavailable.branchDeleteWorktreeUnavailable)
    }
    expect(commands.deleteBranch).not.toHaveBeenCalled()
  })

  it('invalidates an open branch menu when the branch tip changes', async () => {
    const { wrapper } = await openMenu(localBranch)
    await wrapper.setProps({ branch: { ...localBranch, targetSha: 'changed-tip' } })
    const items = wrapper.findAll('[role="menuitem"]')
    expect(itemFor(items, labels.deleteRef(localBranch.name)).attributes('aria-disabled')).toBe('true')
    expect(menuReasons(wrapper))
      .toContain(CONTEXT_MENU_COPY.unavailable.targetChanged)
  })

  it('confirms the exact remote deletion snapshot and refreshes refs', async () => {
    const branch = { ...remoteBranch, name: 'origin/feature/x', fullName: 'refs/remotes/origin/feature/x' }
    const wrapper = await chooseFromMenu(branch, labels.deleteRef(branch.fullName))
    const refresh = vi.spyOn(useRepositoryStore(), 'refreshRepository').mockResolvedValue(true)
    expect(commands.deleteRemoteBranch).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    expect(commands.deleteRemoteBranch).toHaveBeenCalledTimes(1)
    expect(commands.deleteRemoteBranch).toHaveBeenCalledWith(REPO_PATH, {
      remoteName: 'origin', branchName: 'feature/x', expectedRemoteOid: remoteBranch.targetSha,
    })
    expect(refresh).toHaveBeenCalledTimes(1)
  })

  it('uses the typed remote name when deleting a branch from a remote with a slash', async () => {
    const branch = { ...remoteBranch, name: 'team/fork/issue/973-fix',
      fullName: 'refs/remotes/team/fork/issue/973-fix', remoteName: 'team/fork' }
    const wrapper = await chooseFromMenu(branch, labels.deleteRef(branch.fullName))
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    expect(commands.deleteRemoteBranch).toHaveBeenCalledWith(REPO_PATH, {
      remoteName: 'team/fork', branchName: 'issue/973-fix', expectedRemoteOid: branch.targetSha,
    })
  })

  it('shows a hook warning after deleting a remote branch', async () => {
    const hookPath = '/repo/hooks/pre-push'
    commands.deleteRemoteBranch.mockResolvedValueOnce({ status: 'ok', data: {
      remoteName: 'origin', branchName: 'topic', deletedRemoteOid: remoteBranch.targetSha,
      warnings: [{ ignoredHook: { path: hookPath } }],
    } })
    const wrapper = await chooseFromMenu(remoteBranch, labels.deleteRef(remoteBranch.fullName))
    vi.spyOn(useRepositoryStore(), 'refreshRepository').mockResolvedValue(true)
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    const warnings = useMessagesStore().items.filter(item => item.text === PUSH_WARNING_COPY.ignoredHook(hookPath))
    const notices = useMessagesStore().items.filter(item => item.text === REMOTE_DELETE_COPY.deleted('origin', 'topic'))
    expect(warnings).toHaveLength(1)
    expect(warnings[0]?.count).toBe(1)
    expect(notices).toHaveLength(1)
    expect(notices[0]?.count).toBe(1)
  })

  it('surfaces a typed remote deletion refusal without refreshing', async () => {
    const wrapper = await chooseFromMenu(remoteBranch, labels.deleteRef(remoteBranch.fullName))
    const refresh = vi.spyOn(useRepositoryStore(), 'refreshRepository').mockResolvedValue(true)
    commands.deleteRemoteBranch.mockResolvedValueOnce({ status: 'error', error: {
      code: 'remote_branch_delete_refused', message: 'Remote branch moved',
    } })
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toBe('Remote branch moved')
    expect(refresh).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="branch-action.notice"]').exists()).toBe(false)
  })

  it('opens pull request changes on files for an existing review tab', async () => {
    const wrapper = await readyMenu()
    const workspace = useWorkspaceStore()
    const id = workspace.openReviewTab({ connectionId: providerAccount.connectionId, remoteId: '42', fullPath: 'group/repo', number: 7 }, '#7')
    const record = useReviewTabsStore().records[id]!
    record.section = 'comments'
    await itemFor(wrapper.findAll('[role="menuitem"]'), labels.viewPullRequestChanges).trigger('click')
    expect(record.section).toBe('files')
    expect(workspace.tabs.filter(tab => tab.kind === 'review')).toHaveLength(1)
  })

  it('opens the resolved pull request in the browser', async () => {
    const wrapper = await readyMenu()
    await itemFor(wrapper.findAll('[role="menuitem"]'), labels.openPullRequestInBrowser).trigger('click')
    await flushPromises()
    expect(commands.openChangeRequestInBrowser).toHaveBeenCalledTimes(1)
    expect(commands.openChangeRequestInBrowser).toHaveBeenCalledWith(providerAccount.connectionId, '42', 7)
  })

  it('disables both provider actions with the resolved unavailable reason', async () => {
    const { wrapper } = await openMenu(remoteBranch)
    await flushPromises()
    const items = wrapper.findAll('[role="menuitem"]')
    expect(items.length).toBeGreaterThan(12)
    expect(itemFor(items, labels.viewPullRequestChanges).attributes('aria-disabled')).toBe('true')
    expect(itemFor(items, labels.openPullRequestInBrowser).attributes('aria-disabled')).toBe('true')
    const reasons = menuReasons(wrapper)
    expect(reasons.length).toBeGreaterThan(2)
    expect(reasons.filter(reason => reason === 'No open pull request matches this remote branch.')).toHaveLength(3)
    expect(commands.openChangeRequestInBrowser).not.toHaveBeenCalled()
  })

  it('disables remote deletion without a selected remote oid', async () => {
    const { wrapper, items } = await openMenu({ ...remoteBranch, targetSha: '' })
    expect(itemFor(items, labels.deleteRef(remoteBranch.fullName)).attributes('aria-disabled')).toBe('true')
    const reasons = menuReasons(wrapper)
    expect(reasons.length).toBeGreaterThan(0)
    expect(reasons).toContain(CONTEXT_MENU_COPY.unavailable.remoteDelete)
    expect(commands.deleteRemoteBranch).not.toHaveBeenCalled()
  })

  it('surfaces a browser command refusal in the row error surface', async () => {
    const wrapper = await readyMenu()
    commands.openChangeRequestInBrowser.mockResolvedValueOnce({ status: 'error', error: {
      code: 'provider', message: 'Pull request URL host does not match the connection',
    } })
    await itemFor(wrapper.findAll('[role="menuitem"]'), labels.openPullRequestInBrowser).trigger('click')
    await flushPromises()
    const published = useMessagesStore().items.filter(item => item.text === 'Pull request URL host does not match the connection')
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(wrapper.find('[data-ui="branch-action.notice"]').exists()).toBe(false)
  })

  it('does not publish a browser refusal after its row unmounts', async () => {
    const wrapper = await readyMenu()
    let finishOpen: ((result: { status: 'error'; error: { code: 'provider'; message: string } }) => void) | undefined
    commands.openChangeRequestInBrowser.mockReturnValueOnce(new Promise(resolve => { finishOpen = resolve }))
    await itemFor(wrapper.findAll('[role="menuitem"]'), labels.openPullRequestInBrowser).trigger('click')
    expect(commands.openChangeRequestInBrowser).toHaveBeenCalledOnce()
    wrapper.unmount()
    if (finishOpen === undefined) throw new Error('Missing browser completion')
    finishOpen({ status: 'error', error: { code: 'provider', message: 'Pull request URL host does not match the connection' } })
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.text === 'Pull request URL host does not match the connection')).toHaveLength(0)
  })

  it('disables remote deletion while another destructive confirmation is open', async () => {
    const wrapper = await chooseFromMenu(remoteBranch, labels.dropCommit)
    const items = await reopenMenu(wrapper)
    expect(items.length).toBeGreaterThan(12)
    expect(itemFor(items, labels.deleteRef(remoteBranch.fullName)).attributes('aria-disabled')).toBe('true')
  })
})
