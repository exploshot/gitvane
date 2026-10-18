import { shortOid } from '@/constants/oid'
import { useMessagesStore } from '@/stores/messages'
import { createPinia, setActivePinia } from 'pinia'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'

import GcDestructiveConfirmation from '@/components/organisms/GcDestructiveConfirmation.vue'
import { useDestructiveConfirmation } from '@/composables/useDestructiveConfirmation'
import { DESTRUCTIVE_CONFIRMATION_COPY, DESTRUCTIVE_CONFIRMATION_FAILURE_KEY, LOCAL_DELETE_COPY, MAINLINE_PICKER_MINIMUM } from '@/constants/destructiveConfirmation'
import type { ConfirmationOperation, DestructiveConfirmationFailure, MainlineCandidate } from '@/constants/destructiveConfirmation'
import type { DestructiveOperation, IpcError, OperationConsequence, Result } from '@/types/generated/bindings'
import { childCommit, commitSha, parentSha, rootCommit } from './repositoryFixtures'

const { previewDestructiveOperation } = vi.hoisted(() => ({ previewDestructiveOperation: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: { previewDestructiveOperation } }))

enableAutoUnmount(afterEach)
beforeEach(() => { previewDestructiveOperation.mockReset(); setActivePinia(createPinia()) })
afterEach(() => { document.body.innerHTML = '' })

const BINDINGS_PATH = 'src/types/generated/bindings.ts'
const BINDINGS_SOURCE = readFileSync(resolve(process.cwd(), BINDINGS_PATH), 'utf8')
const KIND_LITERAL = /kind: "([A-Za-z]+)"/g
const REPO_PATH = '/repo'
const WORKTREE_PATH = '/repo/worktrees/feature'
const BRANCH_NAME = 'feature'
const EXPECTED_BLOCKER_KINDS = 7
const EXPECTED_OPERATION_KINDS = 4
const MINIMUM_VARIANTS = 2

function generatedKinds(alias: string): string[] {
  const declaration = BINDINGS_SOURCE.split('\n').find(line => line.startsWith(`export type ${alias} = `))
  if (declaration === undefined) throw new Error(`${alias} is not declared in the generated bindings`)
  return [...declaration.matchAll(KIND_LITERAL)].map(match => match[1]).sort()
}

function makeConsequence(operation: DestructiveOperation, overrides: Partial<OperationConsequence> = {}): OperationConsequence {
  return {
    operation,
    discardedCommits: [],
    deletedRefs: [],
    discardedPaths: [],
    changedPaths: [],
    removedWorktreePaths: [],
    truncated: false,
    blockers: [],
    ...overrides,
  }
}

const OPERATIONS = {
  resetHard: { kind: 'resetHard', branchName: BRANCH_NAME, targetOid: parentSha },
  dropCommit: { kind: 'dropCommit', commitOid: commitSha },
  revertCommit: { kind: 'revertCommit', commitOid: commitSha, mainlineParentIndex: 1 },
  removeWorktreeWithBranch: { kind: 'removeWorktreeWithBranch', worktreePath: WORKTREE_PATH, branchName: BRANCH_NAME },
} as const satisfies Record<DestructiveOperation['kind'], DestructiveOperation>

const CONSEQUENCES: Record<DestructiveOperation['kind'], OperationConsequence> = {
  resetHard: makeConsequence(OPERATIONS.resetHard, { discardedCommits: [childCommit], discardedPaths: ['src/main.ts'] }),
  dropCommit: makeConsequence(OPERATIONS.dropCommit, { discardedCommits: [childCommit] }),
  revertCommit: makeConsequence(OPERATIONS.revertCommit, { changedPaths: ['src/revert.ts'] }),
  removeWorktreeWithBranch: makeConsequence(OPERATIONS.removeWorktreeWithBranch, { removedWorktreePaths: [WORKTREE_PATH], deletedRefs: [`refs/heads/${BRANCH_NAME}`] }),
}

const MERGE_CANDIDATES: readonly MainlineCandidate[] = [
  { index: 1, oid: parentSha, summary: rootCommit.summary },
  { index: 2, oid: commitSha, summary: null },
]

interface Overrides {
  consequence?: OperationConsequence | null
  mainlineCandidates?: readonly MainlineCandidate[]
  selectedMainlineIndex?: number | null
  error?: DestructiveConfirmationFailure | null
  pending?: boolean
}

function mountConfirmation(operation: ConfirmationOperation, overrides: Overrides = {}) {
  return mount(GcDestructiveConfirmation, {
    props: {
      operation,
      consequence: overrides.consequence ?? null,
      mainlineCandidates: overrides.mainlineCandidates ?? [],
      selectedMainlineIndex: overrides.selectedMainlineIndex ?? null,
      error: overrides.error ?? null,
      pending: overrides.pending ?? false,
    },
    global: { stubs: { teleport: true } },
  })
}

function deferred() {
  let resolve!: (result: Result<OperationConsequence, IpcError>) => void
  const promise = new Promise<Result<OperationConsequence, IpcError>>(done => { resolve = done })
  return { resolve, promise }
}

describe('GcDestructiveConfirmation', () => {
  it('requires confirmation and warns when a local branch is unmerged', async () => {
    const checkedRef = 'refs/remotes/origin/main'
    const wrapper = mountConfirmation({ kind: 'deleteLocalBranch', branchName: BRANCH_NAME, merged: false, checkedRef })
    expect(wrapper.get('[data-ui="destructive-confirmation.description"]').text()).toBe(LOCAL_DELETE_COPY.description(BRANCH_NAME))
    expect(wrapper.get('[data-ui="destructive-confirmation.unmerged"]').text()).toBe(LOCAL_DELETE_COPY.unmerged(BRANCH_NAME, checkedRef))
    expect(useMessagesStore().items).toHaveLength(0)
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    expect(wrapper.emitted('confirm')).toHaveLength(1)
  })
  it('covers every generated ConsequenceBlocker variant with its own sentence', () => {
    const generated = generatedKinds('ConsequenceBlocker')
    expect(generated.length).toBeGreaterThanOrEqual(MINIMUM_VARIANTS)
    expect(generated).toHaveLength(EXPECTED_BLOCKER_KINDS)
    expect(Object.keys(DESTRUCTIVE_CONFIRMATION_COPY.blockers).sort()).toEqual(generated)
  })

  it('covers every generated DestructiveOperation variant with a title and a description', () => {
    const generated = generatedKinds('DestructiveOperation')
    expect(generated.length).toBeGreaterThanOrEqual(MINIMUM_VARIANTS)
    expect(generated).toHaveLength(EXPECTED_OPERATION_KINDS)
    expect(Object.keys(OPERATIONS).sort()).toEqual(generated)
    expect(Object.keys(DESTRUCTIVE_CONFIRMATION_COPY.titles).sort()).toEqual(generated)
    expect(Object.keys(DESTRUCTIVE_CONFIRMATION_COPY.descriptions).sort()).toEqual(generated)
  })

  it('renders the engine consequence of every destructive operation with its counts', () => {
    const kinds = Object.keys(OPERATIONS) as (keyof typeof OPERATIONS)[]
    expect(kinds).toHaveLength(EXPECTED_OPERATION_KINDS)
    for (const kind of kinds) {
      const consequence = CONSEQUENCES[kind]
      const wrapper = mountConfirmation(OPERATIONS[kind], { consequence })
      const text = wrapper.text()
      expect(text).toContain(DESTRUCTIVE_CONFIRMATION_COPY.titles[kind])
      expect(wrapper.get('[data-ui="destructive-confirmation.warning"]').text()).toBe(DESTRUCTIVE_CONFIRMATION_COPY.warning)
      expect(useMessagesStore().items).toHaveLength(0)
      const populated = [
        ['discardedCommits', consequence.discardedCommits.length],
        ['deletedRefs', consequence.deletedRefs.length],
        ['discardedPaths', consequence.discardedPaths.length],
        ['changedPaths', consequence.changedPaths.length],
        ['removedWorktreePaths', consequence.removedWorktreePaths.length],
      ] as const
      expect(populated.filter(([, count]) => count > 0).length).toBeGreaterThan(0)
      for (const [section, count] of populated) {
        const rendered = wrapper.find(`[data-ui="destructive-confirmation.${section}"]`)
        expect(rendered.exists()).toBe(count > 0)
        if (count > 0) expect(rendered.text()).toContain(DESTRUCTIVE_CONFIRMATION_COPY.sections[section](count))
      }
      for (const commit of consequence.discardedCommits) expect(text).toContain(DESTRUCTIVE_CONFIRMATION_COPY.commitEntry(commit.sha, commit.summary))
      for (const path of consequence.discardedPaths) expect(text).toContain(path)
      for (const path of consequence.changedPaths) expect(text).toContain(path)
      for (const path of consequence.removedWorktreePaths) expect(text).toContain(path)
      for (const reference of consequence.deletedRefs) expect(text).toContain(reference)
      expect(wrapper.find('[data-ui="destructive-confirmation.confirm"]').attributes('disabled')).toBeUndefined()
      wrapper.unmount()
    }
  })

  it('disables confirm and names every blocker the engine reported', () => {
    const blockers = [
      { kind: 'worktreeIsCurrent' },
      { kind: 'branchUnmerged', branchName: BRANCH_NAME, checkedRef: 'refs/remotes/origin/main' },
      { kind: 'branchCheckedOutElsewhere', worktreePath: WORKTREE_PATH },
    ] as const
    const wrapper = mountConfirmation(OPERATIONS.removeWorktreeWithBranch, {
      consequence: makeConsequence(OPERATIONS.removeWorktreeWithBranch, { removedWorktreePaths: [WORKTREE_PATH], blockers: [...blockers] }),
    })
    expect(blockers.length).toBeGreaterThanOrEqual(MINIMUM_VARIANTS)
    expect(wrapper.findAll('[data-ui="destructive-confirmation.blocker"]')).toHaveLength(blockers.length)
    expect(wrapper.text()).toContain(DESTRUCTIVE_CONFIRMATION_COPY.blockers.branchUnmerged(BRANCH_NAME, 'refs/remotes/origin/main'))
    expect(wrapper.text()).toContain(DESTRUCTIVE_CONFIRMATION_COPY.blockers.branchCheckedOutElsewhere(WORKTREE_PATH))
    expect(useMessagesStore().items).toHaveLength(0)
    expect(wrapper.get('[data-ui="destructive-confirmation.confirm"]').attributes('disabled')).toBeDefined()
  })

  it('names the checked upstream in a worktree branch blocker', () => {
    const wrapper = mountConfirmation(OPERATIONS.removeWorktreeWithBranch, {
      consequence: makeConsequence(OPERATIONS.removeWorktreeWithBranch, {
        blockers: [{ kind: 'branchUnmerged', branchName: BRANCH_NAME,
          checkedRef: 'refs/remotes/origin/main' }],
      }),
    })

    expect(wrapper.get('[data-ui="destructive-confirmation.blocker"]').text()).toBe(
      DESTRUCTIVE_CONFIRMATION_COPY.blockers.branchUnmerged(BRANCH_NAME, 'refs/remotes/origin/main'))
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('lists ignored output as discarded in a worktree removal confirmation', () => {
    const consequence = makeConsequence(OPERATIONS.removeWorktreeWithBranch, {
      discardedPaths: ['build/'],
      removedWorktreePaths: [WORKTREE_PATH],
    })
    const wrapper = mountConfirmation(OPERATIONS.removeWorktreeWithBranch, { consequence })
    const discarded = wrapper.get('[data-ui="destructive-confirmation.discardedPaths"]')
    expect(discarded.text()).toContain('1 path discarded')
    expect(discarded.text()).toContain('build/')
    expect(discarded.text()).not.toContain('uncommitted changes')
  })

  it('disables confirm while the preview is pending and while no consequence is known', async () => {
    const pending = mountConfirmation(OPERATIONS.dropCommit, { consequence: CONSEQUENCES.dropCommit, pending: true })
    expect(pending.get('[data-ui="destructive-confirmation.confirm"]').attributes('disabled')).toBeDefined()
    expect(pending.get('[role="status"]').text()).toBe(DESTRUCTIVE_CONFIRMATION_COPY.pending)

    const unknown = mountConfirmation(OPERATIONS.dropCommit)
    expect(unknown.get('[data-ui="destructive-confirmation.confirm"]').attributes('disabled')).toBeDefined()
    await unknown.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    expect(unknown.emitted('confirm')).toBeUndefined()
  })

  it('keeps cancel live and autofocused on a blocked operation', async () => {
    const wrapper = mountConfirmation(OPERATIONS.resetHard, {
      consequence: makeConsequence(OPERATIONS.resetHard, { blockers: [{ kind: 'dirtyWorktree' }] }),
    })
    const cancel = wrapper.get('[data-ui="destructive-confirmation.cancel"]')
    expect(cancel.attributes('disabled')).toBeUndefined()
    expect(cancel.attributes('autofocus')).toBeDefined()
    await cancel.trigger('click')
    expect(wrapper.emitted('cancel')).toHaveLength(1)
  })

  it('says the consequence list was capped without publishing an error prop', () => {
    const wrapper = mountConfirmation(OPERATIONS.resetHard, {
      consequence: makeConsequence(OPERATIONS.resetHard, { discardedCommits: [childCommit], truncated: true }),
      error: { code: 'reset_refused', message: 'the branch moved' },
    })
    expect(wrapper.get('[data-ui="destructive-confirmation.truncated"]').text()).toBe(DESTRUCTIVE_CONFIRMATION_COPY.truncated)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === 'the branch moved')).toBe(false)

    const complete = mountConfirmation(OPERATIONS.resetHard, { consequence: CONSEQUENCES.resetHard })
    expect(complete.find('[data-ui="destructive-confirmation.truncated"]').exists()).toBe(false)
    expect(complete.find('[role="alert"]').exists()).toBe(false)
  })

  it('does not republish a store-reported removal failure', () => {
    const error: DestructiveConfirmationFailure = {
      code: 'worktree', message: 'Branch removal failed', alreadyPublished: true,
    }
    const wrapper = mountConfirmation(OPERATIONS.removeWorktreeWithBranch, {
      consequence: CONSEQUENCES.removeWorktreeWithBranch, error,
    })

    expect(wrapper.find('[data-ui="destructive-confirmation.confirm"]').exists()).toBe(true)
    expect(useMessagesStore().items.filter(item => item.text === error.message)).toHaveLength(0)
  })

  it('hides the mainline picker for a single-parent commit', () => {
    const single: readonly MainlineCandidate[] = [{ index: 1, oid: parentSha, summary: rootCommit.summary }]
    expect(single.length).toBeLessThan(MAINLINE_PICKER_MINIMUM)
    const wrapper = mountConfirmation(OPERATIONS.revertCommit, { consequence: CONSEQUENCES.revertCommit, mainlineCandidates: single, selectedMainlineIndex: 1 })
    expect(wrapper.find('[data-ui="destructive-confirmation.mainline"]').exists()).toBe(false)
    expect(wrapper.findAll('[data-ui="destructive-confirmation.mainline-option"]')).toHaveLength(0)
  })

  it('renders a revert consequence in changedPaths with copy distinct from discardedPaths', () => {
    expect(CONSEQUENCES.revertCommit.discardedPaths).toHaveLength(0)
    expect(CONSEQUENCES.revertCommit.changedPaths.length).toBeGreaterThan(0)
    const wrapper = mountConfirmation(OPERATIONS.revertCommit, { consequence: CONSEQUENCES.revertCommit })
    expect(wrapper.find('[data-ui="destructive-confirmation.discardedPaths"]').exists()).toBe(false)
    const changed = wrapper.get('[data-ui="destructive-confirmation.changedPaths"]')
    expect(changed.text()).toContain(DESTRUCTIVE_CONFIRMATION_COPY.sections.changedPaths(CONSEQUENCES.revertCommit.changedPaths.length))
    expect(DESTRUCTIVE_CONFIRMATION_COPY.sections.changedPaths(1)).not.toContain('discarded')
    expect(DESTRUCTIVE_CONFIRMATION_COPY.sections.changedPaths(1)).not.toContain('uncommitted')
    for (const path of CONSEQUENCES.revertCommit.changedPaths) expect(changed.text()).toContain(path)

    const resetHardWrapper = mountConfirmation(OPERATIONS.resetHard, { consequence: CONSEQUENCES.resetHard })
    expect(resetHardWrapper.find('[data-ui="destructive-confirmation.changedPaths"]').exists()).toBe(false)
  })

  it('offers one option per parent of a merge commit and reports the chosen mainline', async () => {
    expect(MERGE_CANDIDATES.length).toBeGreaterThanOrEqual(MAINLINE_PICKER_MINIMUM)
    const wrapper = mountConfirmation(OPERATIONS.revertCommit, { consequence: CONSEQUENCES.revertCommit, mainlineCandidates: MERGE_CANDIDATES, selectedMainlineIndex: 1 })
    const picker = wrapper.get('[data-ui="destructive-confirmation.mainline"]')
    expect(picker.text()).toContain(DESTRUCTIVE_CONFIRMATION_COPY.mainlineLegend)
    const options = wrapper.findAll('[data-ui="destructive-confirmation.mainline-option"]')
    expect(options).toHaveLength(MERGE_CANDIDATES.length)
    for (const candidate of MERGE_CANDIDATES) {
      expect(picker.text()).toContain(shortOid(candidate.oid, 'compact'))
      if (candidate.summary !== null) expect(picker.text()).toContain(candidate.summary)
    }
    expect((options[0].element as HTMLInputElement).checked).toBe(true)
    expect((options[1].element as HTMLInputElement).checked).toBe(false)

    await options[1].trigger('change')
    expect(wrapper.emitted('update:selectedMainlineIndex')).toEqual([[MERGE_CANDIDATES[1].index]])
  })
})

describe('useDestructiveConfirmation', () => {
  it('previews before it confirms and closes once the mutation succeeds', async () => {
    previewDestructiveOperation.mockResolvedValue({ status: 'ok', data: CONSEQUENCES.dropCommit })
    const confirmation = useDestructiveConfirmation(ref(REPO_PATH))
    const handler = vi.fn().mockResolvedValue(undefined)
    confirmation.onConfirmed(handler)

    confirmation.request(OPERATIONS.dropCommit)
    expect(confirmation.state.value?.pending).toBe(true)
    expect(confirmation.state.value?.consequence).toBeNull()
    await confirmation.confirm()
    expect(handler).not.toHaveBeenCalled()

    await flushPromises()
    expect(previewDestructiveOperation).toHaveBeenCalledWith(REPO_PATH, OPERATIONS.dropCommit)
    expect(confirmation.state.value?.consequence).toEqual(CONSEQUENCES.dropCommit)
    expect(confirmation.state.value?.pending).toBe(false)
    const warnings = useMessagesStore().items.filter(item => item.text === DESTRUCTIVE_CONFIRMATION_COPY.warning)
    expect(warnings).toHaveLength(1)
    expect(warnings[0]?.severity).toBe('warning')
    expect(warnings[0]?.identity.subject).toBe(JSON.stringify([REPO_PATH, OPERATIONS.dropCommit]))

    await confirmation.confirm()
    expect(handler).toHaveBeenCalledWith(OPERATIONS.dropCommit)
    expect(confirmation.state.value).toBeNull()
  })

  it('refuses to confirm an operation the engine blocked', async () => {
    previewDestructiveOperation.mockResolvedValue({ status: 'ok', data: makeConsequence(OPERATIONS.resetHard, { blockers: [{ kind: 'dirtyWorktree' }] }) })
    const confirmation = useDestructiveConfirmation(ref(REPO_PATH))
    const handler = vi.fn().mockResolvedValue(undefined)
    confirmation.onConfirmed(handler)

    confirmation.request(OPERATIONS.resetHard)
    await flushPromises()
    expect(confirmation.state.value?.consequence?.blockers).toHaveLength(1)
    await confirmation.confirm()
    expect(handler).not.toHaveBeenCalled()
    expect(confirmation.state.value).not.toBeNull()
  })

  it('surfaces an IPC refusal from the preview without throwing at the caller', async () => {
    const refusal: IpcError = { code: 'revert_mainline_invalid', message: 'root commits cannot be reverted' }
    previewDestructiveOperation.mockResolvedValue({ status: 'error', error: refusal })
    const confirmation = useDestructiveConfirmation(ref(REPO_PATH))

    confirmation.request(OPERATIONS.revertCommit)
    await flushPromises()
    expect(confirmation.state.value?.error).toEqual(refusal)
    expect(confirmation.state.value?.consequence).toBeNull()
    expect(confirmation.state.value?.pending).toBe(false)
    const entries = useMessagesStore().items.filter(item => item.text === refusal.message)
    expect(previewDestructiveOperation.mock.calls.length).toBeGreaterThan(0)
    expect(entries).toHaveLength(1)
    expect(entries[0]?.count).toBe(1)
  })

  it('keeps the modal open and shows the failure when the mutation is refused', async () => {
    previewDestructiveOperation.mockResolvedValue({ status: 'ok', data: CONSEQUENCES.dropCommit })
    const confirmation = useDestructiveConfirmation(ref(REPO_PATH))
    confirmation.onConfirmed(() => Promise.reject({ code: 'history_edit_refused', message: 'the branch moved' }))

    confirmation.request(OPERATIONS.dropCommit)
    await flushPromises()
    await confirmation.confirm()
    expect(confirmation.state.value?.error).toEqual({ code: 'history_edit_refused', message: 'the branch moved' })
    expect(confirmation.state.value?.pending).toBe(false)
    expect(confirmation.state.value?.consequence).toEqual(CONSEQUENCES.dropCommit)
    const entries = useMessagesStore().items.filter(item => item.text === 'the branch moved')
    expect(previewDestructiveOperation.mock.calls.length).toBeGreaterThan(0)
    expect(entries).toHaveLength(1)
    expect(entries[0]?.count).toBe(1)
  })

  it('publishes one failure from a handler that did not report it', async () => {
    const message = 'The mutation failed before publication'
    previewDestructiveOperation.mockResolvedValue({ status: 'ok', data: CONSEQUENCES.dropCommit })
    const confirmation = useDestructiveConfirmation(ref(REPO_PATH))
    confirmation.onConfirmed(() => Promise.reject(new Error(message)))

    confirmation.request(OPERATIONS.dropCommit)
    await flushPromises()
    await confirmation.confirm()

    expect(confirmation.state.value?.error?.message).toBe(message)
    const failures = useMessagesStore().items.filter(item => item.severity === 'error')
    expect(failures.length).toBeGreaterThan(0)
    expect(failures).toHaveLength(1)
    expect(failures[0]).toMatchObject({
      key: `${DESTRUCTIVE_CONFIRMATION_FAILURE_KEY}:${JSON.stringify([REPO_PATH, 'confirm', OPERATIONS.dropCommit])}`,
      text: message, count: 1,
    })
  })

  it('does not trust a published marker on an external refusal', async () => {
    previewDestructiveOperation.mockResolvedValue({ status: 'ok', data: CONSEQUENCES.removeWorktreeWithBranch })
    const confirmation = useDestructiveConfirmation(ref(REPO_PATH))
    confirmation.onConfirmed(() => Promise.reject({
      code: 'worktree', message: 'Unpublished refusal', alreadyPublished: true,
    }))

    confirmation.request(OPERATIONS.removeWorktreeWithBranch)
    await flushPromises()
    await confirmation.confirm()

    expect(confirmation.state.value?.error).toEqual({ code: 'worktree', message: 'Unpublished refusal' })
  })

  it('re-previews a merge revert per mainline and ignores an out-of-order response', async () => {
    const first = deferred()
    const second = deferred()
    const forSecondParent = makeConsequence({ ...OPERATIONS.revertCommit, mainlineParentIndex: 2 }, { discardedPaths: ['src/second.ts'] })
    previewDestructiveOperation.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise)
    const confirmation = useDestructiveConfirmation(ref(REPO_PATH))

    confirmation.request(OPERATIONS.revertCommit, MERGE_CANDIDATES)
    expect(confirmation.state.value?.selectedMainlineIndex).toBe(MERGE_CANDIDATES[0].index)
    confirmation.selectMainline(MERGE_CANDIDATES[1].index)
    expect(confirmation.state.value?.selectedMainlineIndex).toBe(MERGE_CANDIDATES[1].index)
    expect(previewDestructiveOperation).toHaveBeenCalledTimes(2)
    expect(previewDestructiveOperation).toHaveBeenNthCalledWith(1, REPO_PATH, { ...OPERATIONS.revertCommit, mainlineParentIndex: 1 })
    expect(previewDestructiveOperation).toHaveBeenNthCalledWith(2, REPO_PATH, { ...OPERATIONS.revertCommit, mainlineParentIndex: 2 })

    second.resolve({ status: 'ok', data: forSecondParent })
    await flushPromises()
    first.resolve({ status: 'ok', data: CONSEQUENCES.revertCommit })
    await flushPromises()
    expect(confirmation.state.value?.consequence).toEqual(forSecondParent)
    expect(confirmation.state.value?.pending).toBe(false)
  })

  it('abandons an in-flight preview when the user cancels', async () => {
    const pending = deferred()
    previewDestructiveOperation.mockReturnValue(pending.promise)
    const confirmation = useDestructiveConfirmation(ref(REPO_PATH))

    confirmation.request(OPERATIONS.resetHard)
    confirmation.cancel()
    expect(confirmation.state.value).toBeNull()
    pending.resolve({ status: 'ok', data: CONSEQUENCES.resetHard })
    await flushPromises()
    expect(confirmation.state.value).toBeNull()
  })
})
