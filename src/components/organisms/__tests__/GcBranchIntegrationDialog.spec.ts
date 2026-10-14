import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcModal from '@/components/atoms/GcModal.vue'
import GcBranchIntegrationDialog from '@/components/organisms/GcBranchIntegrationDialog.vue'
import { BRANCH_INTEGRATION_COPY } from '@/constants/branchIntegration'
import { useBranchIntegrationStore } from '@/stores/branchIntegration'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'
import { useRepositoryStore } from '@/stores/repository'
import { useSettingsStore } from '@/stores/settings'
import type { BranchRef } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  previewBranchIntegration: vi.fn(), integrateBranches: vi.fn(), undoBranchIntegration: vi.fn(),
  listBranchIntegrationMovedCommits: vi.fn(),
  listBranchIntegrationSessions: vi.fn(),
  continueBranchIntegrationMerge: vi.fn(), abortBranchIntegrationMerge: vi.fn(),
  continueBranchIntegrationRebase: vi.fn(), abortBranchIntegrationRebase: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)

const base = 'a'.repeat(40)
const feature = 'b'.repeat(40)
const remoteEndpoint = 'remote://17-session_a_1234567-incarnation_12345/grant_12345678901'
const main: BranchRef = { name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null, targetSha: base, isHead: true, upstream: null, ahead: 0, behind: 0 }
const source: BranchRef = { ...main, name: 'feature', fullName: 'refs/heads/feature', targetSha: feature, isHead: false }
let pinia: ReturnType<typeof createPinia>

function candidate(fastForward: boolean) {
  return {
    targetRef: main.fullName, targetOid: base, fastForward,
    blockedReason: null, rebaseReason: null, sourceCommitCount: 2, targetCommitCount: fastForward ? 0 : 1,
    movedCommitIds: [feature, base],
  }
}

function mountDialog() {
  return mount(GcBranchIntegrationDialog, { attachTo: document.body, global: { plugins: [pinia], stubs: { teleport: true } } })
}

beforeEach(() => {
  vi.resetAllMocks()
  pinia = createPinia()
  setActivePinia(pinia)
  useRepositoryStore().$patch({ repoPath: '/repo', loadState: 'ready' })
  vi.spyOn(useRepositoryStore(), 'refreshRepository').mockResolvedValue(true)
  commands.previewBranchIntegration.mockResolvedValue({ status: 'ok', data: {
    sourceRef: source.fullName, sourceOid: feature, candidates: [candidate(false)],
  } })
  commands.integrateBranches.mockResolvedValue({ status: 'ok', data: {
    kind: 'applied', operation: 'merge', branchRef: main.fullName,
    previousOid: base, resultOid: feature, movedCommits: 2, movedCommitIds: [feature, base], undoRef: `${main.fullName}@{1}`,
  } })
  commands.undoBranchIntegration.mockResolvedValue({ status: 'ok', data: {
    kind: 'undone', branchRef: main.fullName, previousOid: feature, resultOid: base,
  } })
  commands.listBranchIntegrationSessions.mockResolvedValue({ status: 'ok', data: [] })
})

describe('branch integration recovery', () => {
  it('marks remote recovery unavailable without calling the local session command', async () => {
    const integration = useBranchIntegrationStore()
    useRepositoryStore().$patch({ repoPath: remoteEndpoint })
    await integration.recover(remoteEndpoint)

    expect(commands.listBranchIntegrationSessions).not.toHaveBeenCalled()
    expect(integration.recoveryUnavailable).toBe('remoteRepository')
    expect(useMessagesStore().items.some(item => item.text === BRANCH_INTEGRATION_COPY.recoveryRemoteUnavailable)).toBe(true)
    expect(integration.sessions).toEqual([])

    useRepositoryStore().$patch({ repoPath: '/repo' })
    await integration.recover('/repo')
    expect(commands.listBranchIntegrationSessions).toHaveBeenCalledWith('/repo')
    expect(integration.recoveryUnavailable).toBeNull()
  })

  it('keeps a late local recovery result out of a remote repository', async () => {
    const request = {
      sourceRef: source.fullName, targetRef: main.fullName,
      expectedSourceOid: feature, expectedTargetOid: base, operation: 'merge' as const,
    }
    const lateSession = { request, worktreePath: '/repo', sourceWorktreePath: null, pause: null }
    let resolveRecovery!: (result: { status: 'ok'; data: typeof lateSession[] }) => void
    commands.listBranchIntegrationSessions.mockImplementationOnce(() => new Promise((resolve) => { resolveRecovery = resolve }))
    const integration = useBranchIntegrationStore()
    const pending = integration.recover('/repo')

    useRepositoryStore().$patch({ repoPath: remoteEndpoint })
    await integration.recover(remoteEndpoint)
    resolveRecovery({ status: 'ok', data: [lateSession] })
    await pending

    expect(integration.recoveryUnavailable).toBe('remoteRepository')
    expect(integration.sessions).toEqual([])
    expect(integration.mergeRequest).not.toEqual(request)
    expect(useMessagesStore().items.some(item => item.text === BRANCH_INTEGRATION_COPY.recoveryRemoteUnavailable)).toBe(true)
  })

  it('discards a pending moved commit page after switching repositories', async () => {
    let resolvePage!: (result: { status: 'ok'; data: string[] }) => void
    commands.listBranchIntegrationMovedCommits.mockImplementationOnce(() => new Promise((resolve) => { resolvePage = resolve }))
    const integration = useBranchIntegrationStore()
    const request = {
      sourceRef: source.fullName, targetRef: main.fullName,
      expectedSourceOid: feature, expectedTargetOid: base, operation: 'merge' as const,
    }
    integration.repositoryPath = '/repo'
    integration.movedRequest = request
    integration.movedCommitIds = [feature]
    integration.movedCommitCount = 2
    expect(integration.movedCommitIds.length).toBeGreaterThan(0)
    const loadingPage = integration.loadMoreCommits()

    useRepositoryStore().$patch({ repoPath: '/repo-two' })
    await integration.recover('/repo-two')
    resolvePage({ status: 'ok', data: [base] })
    await loadingPage

    expect(integration.movedCommitIds).toEqual([])
  })

  it('discards a failed moved commit page after switching repositories', async () => {
    let rejectPage!: (reason: Error) => void
    commands.listBranchIntegrationMovedCommits.mockImplementationOnce(() => new Promise((_resolve, reject) => { rejectPage = reject }))
    const integration = useBranchIntegrationStore()
    integration.repositoryPath = '/repo'
    integration.movedRequest = {
      sourceRef: source.fullName, targetRef: main.fullName,
      expectedSourceOid: feature, expectedTargetOid: base, operation: 'merge',
    }
    integration.movedCommitIds = [feature]
    integration.movedCommitCount = 2
    const loadingPage = integration.loadMoreCommits()

    useRepositoryStore().$patch({ repoPath: '/repo-two' })
    await integration.recover('/repo-two')
    rejectPage(new Error('old repository failed'))
    await loadingPage

    expect(integration.error).toBeNull()
    expect(integration.movedCommitIds).toEqual([])
  })

  it.each([
    { result: { status: 'error', error: { message: 'Session read failed' } }, message: 'Session read failed' },
    { result: new Error('Session lookup failed'), message: 'Session lookup failed' },
  ])('keeps a failed session recovery out of the result modal: $message', async ({ result, message }) => {
    if (result instanceof Error) commands.listBranchIntegrationSessions.mockRejectedValueOnce(result)
    else commands.listBranchIntegrationSessions.mockResolvedValueOnce(result)
    const integration = useBranchIntegrationStore()
    const dialog = mountDialog()
    await integration.recover('/repo')
    expect(commands.listBranchIntegrationSessions).toHaveBeenCalledTimes(1)
    expect(useMessagesStore().items.find(item => item.detail === message)?.text).toBe(BRANCH_INTEGRATION_COPY.recoveryFailed)
    expect(useMessagesStore().items.find(item => item.detail === message)?.source).toBe(BRANCH_INTEGRATION_COPY.recoveryFailed)
    expect(useToastStore().items).toHaveLength(1)
    expect(integration.error).toBeNull()
    expect(dialog.getComponent(GcModal).props('open')).toBe(false)
  })

  it('recovers a merge request after store creation and clears it on repository switch', async () => {
    const request = {
      sourceRef: source.fullName, targetRef: main.fullName,
      expectedSourceOid: feature, expectedTargetOid: base, operation: 'merge',
    }
    commands.listBranchIntegrationSessions.mockResolvedValueOnce({ status: 'ok', data: [{
      request, worktreePath: '/repo', sourceWorktreePath: null, pause: null,
    }] }).mockResolvedValueOnce({ status: 'ok', data: [] })
    const integration = useBranchIntegrationStore()
    await integration.recover('/repo')
    expect(integration.sessions).toHaveLength(1)
    expect(integration.mergeRequest).toEqual(request)
    expect(integration.mergeWorktreePath).toBe('/repo')
    useRepositoryStore().$patch({ repoPath: '/repo-two' })
    await integration.recover('/repo-two')
    expect(integration.sessions).toHaveLength(0)
    expect(integration.mergeRequest).toBeNull()
  })

  it('selects a healthy recovered session after an unavailable worktree entry', async () => {
    const request = {
      sourceRef: source.fullName, targetRef: main.fullName,
      expectedSourceOid: feature, expectedTargetOid: base, operation: 'merge' as const,
    }
    commands.listBranchIntegrationSessions.mockResolvedValueOnce({ status: 'ok', data: [
      { request, worktreePath: '/missing', sourceWorktreePath: null, pause: null, unavailableReason: 'missing' },
      { request, worktreePath: '/repo', sourceWorktreePath: null, pause: null },
    ] })
    const integration = useBranchIntegrationStore()
    await integration.recover('/repo')

    expect(integration.sessions).toHaveLength(2)
    expect(integration.selectSession(0)).toBeNull()
    expect(integration.mergeWorktreePath).toBe('/repo')
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it.each(['continue', 'abort'] as const)('keeps the second rebase conflict current after session selection before %s', async action => {
    const sourceWorktreePath = '/repo/.gitvane-integration-rebase'
    const firstPause = { sequencerPath: `${sourceWorktreePath}/.git/rebase`, editCommitOid: feature, nextStepIndex: 1 }
    const secondPause = { ...firstPause, editCommitOid: 'c'.repeat(40), nextStepIndex: 2 }
    const request = {
      sourceRef: source.fullName, targetRef: main.fullName,
      expectedSourceOid: feature, expectedTargetOid: base, operation: 'rebase' as const,
    }
    commands.listBranchIntegrationSessions.mockResolvedValueOnce({ status: 'ok', data: [{
      request, worktreePath: firstPause.sequencerPath, sourceWorktreePath, pause: firstPause,
    }] })
    commands.continueBranchIntegrationRebase.mockResolvedValueOnce({ status: 'ok', data: {
      kind: 'conflicted', operation: 'rebase', worktreePath: secondPause.sequencerPath,
      sourceWorktreePath, paths: ['second.txt'], pause: secondPause,
    } }).mockResolvedValueOnce({ status: 'ok', data: {
      kind: 'applied', operation: 'rebase', branchRef: source.fullName,
      previousOid: feature, resultOid: secondPause.editCommitOid,
      movedCommits: 2, movedCommitIds: [feature, secondPause.editCommitOid], undoRef: `${source.fullName}@{1}`,
    } })
    commands.abortBranchIntegrationRebase.mockResolvedValue({ status: 'ok', data: null })
    const integration = useBranchIntegrationStore()
    await integration.recover('/repo')
    expect(await integration.continueRebase()).toMatchObject({ kind: 'conflicted', pause: secondPause })
    expect(integration.sessions[0]?.pause).toEqual(secondPause)
    expect(integration.selectSession(0)?.pause).toEqual(secondPause)
    expect(integration.rebasePause).toEqual(secondPause)

    if (action === 'continue') {
      await expect(integration.continueRebase()).resolves.toMatchObject({ kind: 'applied' })
      expect(commands.continueBranchIntegrationRebase).toHaveBeenLastCalledWith('/repo', sourceWorktreePath, request, secondPause)
    } else {
      await expect(integration.abortRebase()).resolves.toBe(true)
      expect(commands.abortBranchIntegrationRebase).toHaveBeenCalledWith('/repo', sourceWorktreePath, request, secondPause)
    }
    expect(integration.sessions).toEqual([])
    expect(integration.error).toBeNull()
  })

  it('keeps continue failures in the conflict banner', async () => {
    const integration = useBranchIntegrationStore()
    integration.mergeRequest = {
      sourceRef: source.fullName, targetRef: main.fullName,
      expectedSourceOid: feature, expectedTargetOid: base, operation: 'merge',
    }
    integration.mergeWorktreePath = '/repo'
    integration.error = 'Could not complete the merge.'
    const dialog = mountDialog()
    expect(dialog.getComponent(GcModal).props('open')).toBe(false)
  })
})

describe('branch integration copy', () => {
  it.each([
    { operation: 'rebase', title: 'Rebase f/left onto main' },
    { operation: 'merge', title: 'Merge f/left into main' },
    { operation: 'fastForward', title: 'Fast-forward main to f/left' },
  ] as const)('NGG-938 titles the selected $operation with its branch direction', async ({ operation, title }) => {
    const left = { ...source, name: 'f/left', fullName: 'refs/heads/f/left' }
    commands.previewBranchIntegration.mockResolvedValue({ status: 'ok', data: {
      sourceRef: left.fullName, sourceOid: feature, candidates: [candidate(true)],
    } })
    const integration = useBranchIntegrationStore()
    const dialog = mountDialog()
    await integration.choose(left, main.fullName, operation)
    await flushPromises()

    expect(dialog.getComponent(GcModal).props('title')).toBe(title)
    expect(dialog.get('[role="radiogroup"]').attributes('aria-label')).toBe(title)
    expect(dialog.get(`[data-integration-option="${operation}"] input`).element).toHaveProperty('checked', true)
  })

  it('NGG-938 updates the title when the selected strategy changes', async () => {
    commands.previewBranchIntegration.mockResolvedValue({ status: 'ok', data: {
      sourceRef: source.fullName, sourceOid: feature, candidates: [candidate(true)],
    } })
    const integration = useBranchIntegrationStore()
    const dialog = mountDialog()
    await integration.choose(source, main.fullName, 'merge')
    await flushPromises()

    await dialog.get('[data-integration-option="rebase"] input').setValue(true)
    expect(dialog.getComponent(GcModal).props('title')).toBe('Rebase feature onto main')
    expect(dialog.get('[role="radiogroup"]').attributes('aria-label')).toBe('Rebase feature onto main')

    await dialog.get('[data-integration-option="fastForward"] input').setValue(true)
    expect(dialog.getComponent(GcModal).props('title')).toBe('Fast-forward main to feature')

    await dialog.get('[data-integration-option="merge"] input').setValue(true)
    expect(dialog.getComponent(GcModal).props('title')).toBe('Merge feature into main')
  })

  it.each([
    { operation: 'rebase', label: 'Original commits before rebase' },
    { operation: 'merge', label: 'Integrated commits' },
    { operation: 'fastForward', label: 'Integrated commits' },
  ] as const)('NGG-928 labels the original commit identities after $operation', async ({ operation, label }) => {
    const resultOid = 'c'.repeat(40)
    const branchRef = operation === 'rebase' ? source.fullName : main.fullName
    const previousOid = operation === 'rebase' ? feature : base
    commands.previewBranchIntegration.mockResolvedValue({ status: 'ok', data: {
      sourceRef: source.fullName, sourceOid: feature, candidates: [candidate(true)],
    } })
    commands.integrateBranches.mockResolvedValue({ status: 'ok', data: {
      kind: 'applied', operation, branchRef, previousOid, resultOid,
      movedCommits: 2, movedCommitIds: [feature, base], undoRef: `${branchRef}@{1}`,
    } })
    const integration = useBranchIntegrationStore()
    const dialog = mountDialog()
    await integration.choose(source, main.fullName, operation)
    await integration.run(operation)
    await flushPromises()

    const list = dialog.get('[data-integration-moved-commits]')
    const rows = list.findAll('li')
    expect(rows).toHaveLength(2)
    expect(rows.map(row => row.text())).toEqual([feature, base])
    const heading = dialog.get('[data-integration-commit-list-label]')
    expect(heading.text()).toBe(label)
    expect(list.attributes('aria-labelledby')).toBe(heading.attributes('id'))
    if (operation === 'rebase') {
      const published = useMessagesStore().items.filter(item => item.text === 'Rebase completed on feature; 2 commits replayed.')
      expect(published).toHaveLength(1)
      expect(published[0]?.count).toBe(1)
    }

    await dialog.get('[data-integration-undo-action]').trigger('click')
    await flushPromises()
    expect(commands.undoBranchIntegration).toHaveBeenCalledWith('/repo', branchRef, resultOid, previousOid)
  })

  it.each([true, false])('rejects unavailable fast-forward with branch-specific error copy when showMenu is %s', async showMenu => {
    const integration = useBranchIntegrationStore()
    const dialog = mountDialog()
    await integration.choose(source, main.fullName, 'merge')
    expect(commands.previewBranchIntegration).toHaveBeenCalledTimes(1)
    expect(commands.previewBranchIntegration).toHaveBeenCalledWith('/repo', source.fullName)
    expect(integration.choice?.candidate.fastForward).toBe(false)
    expect(integration.choice?.candidate.blockedReason).toBeNull()
    integration.showMenu = showMenu

    await integration.run('fastForward')
    await flushPromises()

    const expected = 'Fast-forward is not possible: main is not a strict ancestor of feature.'
    expect(integration.error).toBe(expected)
    expect(dialog.find('[role="alert"]').exists()).toBe(false)
    const published = useMessagesStore().items.filter(item => item.text === expected)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(commands.integrateBranches).not.toHaveBeenCalled()
    expect(useRepositoryStore().refreshRepository).not.toHaveBeenCalled()
    expect(integration.pending).toBe(false)
    expect(integration.outcome).toBeNull()
    expect(dialog.getComponent(GcModal).props('open')).toBe(showMenu)
    if (showMenu) expect(integration.choice?.candidate.targetRef).toBe(main.fullName)
    else expect(integration.choice).toBeNull()
  })

  it.each([true, false])('keeps an operation failure in the message centre when showMenu is %s', async showMenu => {
    const integration = useBranchIntegrationStore()
    const dialog = mountDialog()
    await integration.choose(source, main.fullName, 'merge')
    integration.showMenu = showMenu
    commands.integrateBranches.mockResolvedValue({ status: 'error', error: { code: 'merge', message: 'Merge unavailable' } })

    await integration.run('merge')
    await flushPromises()

    const failure = `${BRANCH_INTEGRATION_COPY.operationFailed} Merge unavailable`
    expect(integration.error).toBe(failure)
    expect(integration.outcome).toBeNull()
    expect(dialog.getComponent(GcModal).props('open')).toBe(showMenu)
    expect(dialog.find('[role="alert"]').exists()).toBe(false)
    const published = useMessagesStore().items.filter(item => item.text === failure)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  it.each(['merge', 'rebase'] as const)('shows a neutral fast-forward hint from the %s context action', async operation => {
    const integration = useBranchIntegrationStore()
    const dialog = mountDialog()
    await integration.choose(source, main.fullName, operation)
    await flushPromises()
    const hint = dialog.get('[data-integration-option="fastForward"] [data-integration-disabled-reason]')
    expect(hint.text()).toBe('Fast-forward is not possible: main is not a strict ancestor of feature.')
    expect(hint.classes()).toContain('text-tx2')
    expect(hint.classes()).not.toContain('text-red')
    expect(dialog.get('[data-integration-option="fastForward"] input').attributes('disabled')).toBeDefined()
    expect(dialog.get(`[data-integration-option="${operation}"] input`).element).toHaveProperty('checked', true)
  })

  it('uses short branch names and singular commit counts', () => {
    expect(BRANCH_INTEGRATION_COPY.title('merge', source.fullName, main.fullName)).toBe('Merge feature into main')
    expect(BRANCH_INTEGRATION_COPY.moved(1)).toBe('1 commit will be integrated')
    expect(BRANCH_INTEGRATION_COPY.applied('merge', 1, main.fullName))
      .toBe('Merge completed on main; 1 commit integrated and a merge commit created.')
    expect(BRANCH_INTEGRATION_COPY.applied('rebase', 1, source.fullName))
      .toBe('Rebase completed on feature; 1 commit replayed.')
  })

  it('keeps the sequencer path out of the conflict announcement', async () => {
    const path = '/repo/.git/worktrees/integration/ngg-rebase-sequencer-secret'
    const integration = useBranchIntegrationStore()
    const dialog = mountDialog()
    integration.recordOutcome({
      kind: 'conflicted', operation: 'rebase', worktreePath: path,
      sourceWorktreePath: '/repo', paths: ['file.txt'], pause: null,
    })
    await flushPromises()
    expect(dialog.text()).not.toContain(path)
    expect(dialog.get('[data-integration-inspect-conflicts]').text()).toBe(BRANCH_INTEGRATION_COPY.inspectConflicts)
    const published = useMessagesStore().items.filter(item => item.text === BRANCH_INTEGRATION_COPY.conflicted)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  it('NGG-1656 puts every operation radio in one named group', async () => {
    const integration = useBranchIntegrationStore()
    mount(GcBranchIntegrationDialog, { attachTo: document.body, global: { plugins: [pinia] } })
    await integration.start(source)
    await integration.drop(main.fullName)
    await flushPromises()
    const radios = [...document.body.querySelectorAll<HTMLInputElement>('[role="radiogroup"] input[type="radio"]')]
    expect(radios.length).toBe(document.body.querySelectorAll('[data-integration-option]').length)
    expect(radios.length).toBeGreaterThan(1)
    const names = new Set(radios.map(radio => radio.name))
    expect(names.size).toBe(1)
    expect([...names][0]).toBeTruthy()
    const merge = document.body.querySelector<HTMLInputElement>('[data-integration-option="merge"] input')
    const rebase = document.body.querySelector<HTMLInputElement>('[data-integration-option="rebase"] input')
    if (merge === null || rebase === null) throw new Error('Operation radios are missing')
    merge.click()
    merge.focus()
    expect(document.activeElement).toBe(merge)
    merge.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true, cancelable: true }))
    await flushPromises()
    expect(rebase.checked).toBe(true)
    expect(document.activeElement).toBe(rebase)
  })

  it('closes the conflict result while the post-operation refresh is still running', async () => {
    let finishRefresh!: (value: boolean) => void
    vi.spyOn(useRepositoryStore(), 'refreshRepository').mockReturnValue(new Promise<boolean>(resolve => { finishRefresh = resolve }))
    commands.integrateBranches.mockResolvedValue({ status: 'ok', data: {
      kind: 'conflicted', operation: 'merge', worktreePath: '/repo/.gitvane-integration-conflict',
      sourceWorktreePath: null, paths: ['file.txt'], pause: null,
    } })
    const integration = useBranchIntegrationStore()
    const dialog = mountDialog()
    await integration.start(source)
    await integration.drop(main.fullName)
    await integration.run('merge')
    await flushPromises()

    expect(useRepositoryStore().refreshRepository).toHaveBeenCalledTimes(1)
    expect(integration.pending).toBe(false)
    await dialog.get('[data-integration-inspect-conflicts]').trigger('click')
    expect(dialog.emitted('inspectConflicts')).toHaveLength(1)
    expect(integration.outcome).toBeNull()
    expect(dialog.findComponent(GcModal).props('open')).toBe(false)
    finishRefresh(true)
  })

  it('shows short refs and keeps each operation label beside its radio', async () => {
    const integration = useBranchIntegrationStore()
    const dialog = mountDialog()
    await integration.start(source)
    await integration.drop(main.fullName)
    await flushPromises()
    expect(dialog.getComponent(GcModal).props('title')).toBe('Merge feature into main')
    const options = dialog.findAll('[data-integration-option]')
    expect(options.length).toBeGreaterThan(0)
    for (const option of options) {
      expect(option.get('label').classes()).toContain('gc-segmented-radio')
      expect(option.get('input').element.parentElement).toBe(option.get('label').element)
    }
  })
})

const branchIntegrationSource = Object.values(import.meta.glob<string>('/src/stores/branchIntegration.ts', { query: '?raw', import: 'default', eager: true }))

type IntegrationStore = ReturnType<typeof useBranchIntegrationStore>

interface PostOperationAction {
  name: string
  arm: (integration: IntegrationStore) => void | Promise<void>
  run: (integration: IntegrationStore) => Promise<unknown>
}

const integrationRequest = {
  sourceRef: source.fullName, targetRef: main.fullName,
  expectedSourceOid: feature, expectedTargetOid: base, operation: 'merge' as const,
}
const rebasePause = { sequencerPath: '/repo/.git/sequencer', editCommitOid: feature, nextStepIndex: 1 }
const appliedOutcome = {
  kind: 'applied' as const, operation: 'merge' as const, branchRef: main.fullName,
  previousOid: base, resultOid: feature, movedCommits: 2, movedCommitIds: [feature, base], undoRef: `${main.fullName}@{1}`,
}

const postOperationActions: PostOperationAction[] = [
  {
    name: 'run',
    arm: async integration => {
      await integration.start(source)
      await integration.drop(main.fullName)
    },
    run: integration => integration.run('merge'),
  },
  {
    name: 'continueMerge',
    arm: integration => {
      commands.continueBranchIntegrationMerge.mockResolvedValue({ status: 'ok', data: appliedOutcome })
      integration.repositoryPath = '/repo'
      integration.mergeWorktreePath = '/repo/.gitvane-integration'
      integration.mergeRequest = integrationRequest
    },
    run: integration => integration.continueMerge(),
  },
  {
    name: 'continueRebase',
    arm: integration => {
      commands.continueBranchIntegrationRebase.mockResolvedValue({ status: 'ok', data: appliedOutcome })
      integration.repositoryPath = '/repo'
      integration.rebaseSourceWorktreePath = '/repo'
      integration.rebaseRequest = { ...integrationRequest, operation: 'rebase' }
      integration.rebasePause = rebasePause
    },
    run: integration => integration.continueRebase(),
  },
  {
    name: 'abortMerge',
    arm: integration => {
      commands.abortBranchIntegrationMerge.mockResolvedValue({ status: 'ok', data: null })
      integration.repositoryPath = '/repo'
      integration.mergeWorktreePath = '/repo/.gitvane-integration'
      integration.mergeRequest = integrationRequest
    },
    run: integration => integration.abortMerge(),
  },
  {
    name: 'abortRebase',
    arm: integration => {
      commands.abortBranchIntegrationRebase.mockResolvedValue({ status: 'ok', data: null })
      integration.repositoryPath = '/repo'
      integration.rebaseSourceWorktreePath = '/repo'
      integration.rebaseRequest = { ...integrationRequest, operation: 'rebase' }
      integration.rebasePause = rebasePause
    },
    run: integration => integration.abortRebase(),
  },
  {
    name: 'undo',
    arm: integration => {
      integration.repositoryPath = '/repo'
      integration.outcome = appliedOutcome
    },
    run: integration => integration.undo(),
  },
]

describe('branch integration post-operation refresh', () => {
  it('covers every action that refreshes after an operation', () => {
    const [storeSource] = branchIntegrationSource
    const callSites = (storeSource?.match(/^\s+refreshAfterOperation\(\)$/gm) ?? []).length
    expect(branchIntegrationSource).toHaveLength(1)
    expect(callSites).toBeGreaterThan(0)
    expect(postOperationActions).toHaveLength(callSites)
    expect(new Set(postOperationActions.map(action => action.name)).size).toBe(callSites)
  })

  it.each(postOperationActions)('$name resolves and clears pending while the refresh never settles', async ({ arm, run }) => {
    vi.spyOn(useRepositoryStore(), 'refreshRepository').mockReturnValue(new Promise<boolean>(() => undefined))
    const integration = useBranchIntegrationStore()
    await arm(integration)

    const outcome = await Promise.race([run(integration).then(() => 'resolved'), flushPromises().then(() => 'blocked')])

    expect(outcome).toBe('resolved')
    expect(useRepositoryStore().refreshRepository).toHaveBeenCalledTimes(1)
    expect(integration.pending).toBe(false)
  })

  it.each(postOperationActions)('$name supersedes an in-flight refresh before starting its own', async ({ arm, run }) => {
    const repository = useRepositoryStore()
    const cancel = vi.spyOn(repository, 'cancelRepositoryRefresh')
    const integration = useBranchIntegrationStore()
    await arm(integration)

    await run(integration)
    await flushPromises()

    expect(cancel).toHaveBeenCalledTimes(1)
    expect(repository.refreshRepository).toHaveBeenCalledTimes(1)
    expect(cancel.mock.invocationCallOrder[0]).toBeLessThan(vi.mocked(repository.refreshRepository).mock.invocationCallOrder[0]!)
  })
})

describe('branch integration drag and drop', () => {
  it('does not highlight a checked-out target and explains a refused drop', async () => {
    useSettingsStore().settings.branchIntegration = { defaultOperation: 'fastForwardOrMerge', showChoiceMenu: false }
    commands.previewBranchIntegration.mockResolvedValue({ status: 'ok', data: {
      sourceRef: source.fullName, sourceOid: feature,
      candidates: [{ ...candidate(false), blockedReason: { kind: 'checkedOutElsewhere', branchRef: main.fullName, path: '/repo/other' } }],
    } })
    await useBranchIntegrationStore().start(source)
    await flushPromises()
    expect(String(useBranchIntegrationStore().validTarget(main.fullName))).toBe('false')
    expect(useBranchIntegrationStore().targetReason(main.fullName)).toContain('another worktree')
    await useBranchIntegrationStore().drop(main.fullName)
    expect(useBranchIntegrationStore().error).toContain('another worktree')
    expect(commands.integrateBranches).not.toHaveBeenCalled()
  })
  it('highlights a checked-out target in the choice menu when the source can still rebase onto it', async () => {
    commands.previewBranchIntegration.mockResolvedValue({ status: 'ok', data: {
      sourceRef: source.fullName, sourceOid: feature,
      candidates: [{ ...candidate(false), blockedReason: { kind: 'checkedOutElsewhere', branchRef: main.fullName, path: '/repo/other' } }],
    } })
    const dialog = mountDialog()
    await useBranchIntegrationStore().start(source)
    await flushPromises()
    expect(String(useBranchIntegrationStore().validTarget(main.fullName))).toBe('true')
    await useBranchIntegrationStore().drop(main.fullName)
    await flushPromises()
    expect(dialog.get('[data-integration-option="merge"] [data-integration-disabled-reason]').text()).toContain('another worktree')
    expect(dialog.get('[data-integration-option="rebase"] input').element).toHaveProperty('checked', true)
    expect(commands.integrateBranches).not.toHaveBeenCalled()
  })
  it('precomputes targets once, highlights a legal target, and shows inline fast-forward refusal', async () => {
    const dialog = mountDialog()
    await useBranchIntegrationStore().start(source)
    await flushPromises()
    expect(commands.previewBranchIntegration).toHaveBeenCalledTimes(1)
    expect(String(useBranchIntegrationStore().validTarget(main.fullName))).toBe('true')
    await useBranchIntegrationStore().drop(main.fullName)
    await flushPromises()
    expect(useBranchIntegrationStore().choice?.candidate.targetRef).toBe(main.fullName)
    expect(dialog.get('[data-integration-option="fastForward"] input').attributes('disabled')).toBeDefined()
    expect(dialog.get('[data-integration-option="fastForward"] [data-integration-disabled-reason]').text()).toContain('strict ancestor')
    const hint = dialog.get('[data-integration-option="fastForward"] [data-integration-disabled-reason]')
    expect(hint.text()).toBe('Fast-forward is not possible: main is not a strict ancestor of feature.')
    expect(hint.classes()).toContain('text-tx2')
    expect(hint.classes()).not.toContain('text-red')
    expect(dialog.get('[data-integration-option="merge"] input').element).toHaveProperty('checked', true)
    expect(dialog.get('[data-integration-moved-commits]').text()).toContain(feature)
    expect(commands.integrateBranches).not.toHaveBeenCalled()
  })

  it('runs the configured default immediately when the menu is off and reports the reflog undo path', async () => {
    useSettingsStore().settings.branchIntegration = { defaultOperation: 'fastForwardOrMerge', showChoiceMenu: false }
    commands.previewBranchIntegration.mockResolvedValue({ status: 'ok', data: {
      sourceRef: source.fullName, sourceOid: feature, candidates: [candidate(true)],
    } })
    const dialog = mountDialog()
    await useBranchIntegrationStore().start(source)
    await flushPromises()
    await useBranchIntegrationStore().drop(main.fullName)
    await flushPromises()
    expect(commands.integrateBranches).toHaveBeenCalledWith('/repo', expect.objectContaining({ operation: 'fastForward' }))
    expect(useMessagesStore().items.at(-1)?.text).toContain('2 commits integrated')
    expect(dialog.get('[data-integration-undo]').text()).toContain(BRANCH_INTEGRATION_COPY.undoReference(`${main.fullName}@{1}`))
    expect(dialog.get('[data-integration-moved-commits]').text()).toContain(feature)
    expect(useBranchIntegrationStore().choice).toBeNull()
    await dialog.get('[data-integration-undo-action]').trigger('click')
    await flushPromises()
    expect(commands.undoBranchIntegration).toHaveBeenCalledWith('/repo', main.fullName, feature, base)
    expect(useMessagesStore().items.at(-1)?.text).toContain(main.name)
  })
  it('highlights only rebase-ready targets when the menu is off and rebase is the default', async () => {
    useSettingsStore().settings.branchIntegration = { defaultOperation: 'rebase', showChoiceMenu: false }
    commands.previewBranchIntegration.mockResolvedValue({ status: 'ok', data: {
      sourceRef: source.fullName, sourceOid: feature,
      candidates: [{ ...candidate(false), rebaseReason: { kind: 'mergeCommitReplay' } }],
    } })
    await useBranchIntegrationStore().start(source)
    await flushPromises()
    expect(String(useBranchIntegrationStore().validTarget(main.fullName))).toBe('false')
    expect(useBranchIntegrationStore().targetReason(main.fullName)).toContain('merge commits')
    await useBranchIntegrationStore().drop(main.fullName)
    expect(commands.integrateBranches).not.toHaveBeenCalled()
  })
  it('loads every moved commit identity through the paginated detail command', async () => {
    const third = 'c'.repeat(40)
    commands.previewBranchIntegration.mockResolvedValue({ status: 'ok', data: {
      sourceRef: source.fullName, sourceOid: feature,
      candidates: [{ ...candidate(false), sourceCommitCount: 3, movedCommitIds: [feature] }],
    } })
    commands.listBranchIntegrationMovedCommits.mockResolvedValue({ status: 'ok', data: [base, third] })
    const dialog = mountDialog()
    await useBranchIntegrationStore().start(source)
    await flushPromises()
    await useBranchIntegrationStore().drop(main.fullName)
    await flushPromises()
    await dialog.get('[data-integration-more-commits]').trigger('click')
    await flushPromises()
    expect(commands.listBranchIntegrationMovedCommits).toHaveBeenCalledWith('/repo', feature, base, 1, 256)
    expect(dialog.get('[data-integration-moved-commits]').text()).toContain(third)
    expect(dialog.find('[data-integration-more-commits]').exists()).toBe(false)
  })
  it('retains the original merge request for conflict continuation and abort', async () => {
    const worktreePath = '/repo/.gitvane-integration-conflict'
    commands.integrateBranches.mockResolvedValue({ status: 'ok', data: {
      kind: 'conflicted', operation: 'merge', worktreePath, sourceWorktreePath: null,
      paths: ['file.txt'], pause: null,
    } })
    commands.continueBranchIntegrationMerge.mockResolvedValue({ status: 'ok', data: {
      kind: 'applied', operation: 'merge', branchRef: main.fullName,
      previousOid: base, resultOid: feature, movedCommits: 2, movedCommitIds: [feature, base], undoRef: `${main.fullName}@{1}`,
    } })
    const integration = useBranchIntegrationStore()
    await integration.start(source)
    await integration.drop(main.fullName)
    await integration.run('merge')
    expect(integration.mergeRequest?.targetRef).toBe(main.fullName)
    integration.dismiss()
    await expect(integration.continueMerge()).resolves.toBe(true)
    expect(commands.continueBranchIntegrationMerge).toHaveBeenCalledWith('/repo', worktreePath,
      expect.objectContaining({ sourceRef: source.fullName, targetRef: main.fullName, operation: 'merge' }))
    expect(integration.outcome?.kind).toBe('applied')
    expect(integration.mergeRequest).toBeNull()
  })
  it('aborts a paused branch rebase through its retained worktree command', async () => {
    const sourceWorktreePath = '/repo/.gitvane-integration-rebase'
    const pause = { sequencerPath: '/repo/.gitvane-integration-rebase/.git/rebase', editCommitOid: feature, nextStepIndex: 1 }
    commands.integrateBranches.mockResolvedValue({ status: 'ok', data: {
      kind: 'conflicted', operation: 'rebase', worktreePath: pause.sequencerPath,
      sourceWorktreePath, paths: ['file.txt'], pause,
    } })
    commands.abortBranchIntegrationRebase.mockResolvedValue({ status: 'ok', data: null })
    const integration = useBranchIntegrationStore()
    await integration.start(source)
    await integration.drop(main.fullName)
    await integration.run('rebase')
    integration.dismiss()
    expect(integration.rebasePause).toEqual(pause)
    await expect(integration.abortRebase()).resolves.toBe(true)
    expect(commands.abortBranchIntegrationRebase).toHaveBeenCalledWith('/repo', sourceWorktreePath,
      expect.objectContaining({ sourceRef: source.fullName, targetRef: main.fullName, operation: 'rebase' }), pause)
    expect(integration.rebaseRequest).toBeNull()
  })
})
