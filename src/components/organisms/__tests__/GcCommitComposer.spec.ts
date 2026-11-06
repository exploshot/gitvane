import { useMessagesStore } from '@/stores/messages'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia, type Pinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import { setTestHostPlatform } from '@/tests/support/hostPlatform'

import GcCommitComposer from '@/components/organisms/GcCommitComposer.vue'
import GcCouplingWarnings from '@/components/organisms/GcCouplingWarnings.vue'
import GcRepositoryCommands from '@/components/organisms/GcRepositoryCommands.vue'
import { COMMIT_SHORTCUT } from '@/constants/keyboardShortcuts'
import { IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { CREDENTIAL_STORE_PENDING_CODE } from '@/constants/credentialStore'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { MESSAGE_INSIGHTS_RETRY_MS, REPOSITORY_COMMAND_COPY as copy, REPOSITORY_COMMAND_SHORTCUTS } from '@/constants/repositoryCommands'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'
import type { CommitIdentity, IpcError, RepositoryStatus, Result } from '@/types/generated/bindings'

import { mockRepositoryCommandOptions } from '@/tests/support/repositoryCommandOptions'
const commands = vi.hoisted(() => ({ getCommitIdentity: vi.fn(), getMessageInsights: vi.fn(), getRepositoryCoupling: vi.fn(), createCommit: vi.fn(), amendCommit: vi.fn(), listRemotes: vi.fn(), getRepositoryCommandOptions: vi.fn(), setRepositoryCommandOptions: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)
const MINIMUM_REMOTE_SHORTCUTS = 3
const sha = 'a'.repeat(40)
const nextSha = 'b'.repeat(40)
const REPO = '/repo'
const OTHER = '/other'
const configured = { name: 'Configured Author', email: 'configured@example.test' }
const otherIdentity = { name: 'Other Repository', email: 'other@example.test' }
const field = (name: string) => `[data-ui="commit.${name}"]`
const statusOf = (headSha: string | null): RepositoryStatus => ({
  head: 'main', headSha, detached: false,
  entries: [{ path: 'a.ts', origPath: null, indexStatus: 'modified', worktreeStatus: 'unmodified' }],
})
function setup() {
  const pinia = createPinia()
  setActivePinia(pinia)
  const repository = useRepositoryStore(pinia)
  const workspace = useWorkspaceStore(pinia)
  const tab = workspace.openRepositoryTab(REPO)
  repository.$patch({ repoPath: REPO, loadState: 'ready', status: statusOf(sha) })
  const refresh = vi.spyOn(repository, 'refreshRepository').mockResolvedValue(true)
  return { pinia, repository, workspace, refresh, tab }
}
type Context = ReturnType<typeof setup>
function mountComposer(pinia: Pinia, active = true) {
  return mount(GcCommitComposer, { props: { active }, global: { plugins: [pinia] } })
}
function composer(active = true) {
  const context = setup()
  return { ...context, wrapper: mountComposer(context.pinia, active) }
}
function openTab(context: Context, path: string) {
  const id = context.workspace.openRepositoryTab(path)
  context.repository.$patch({ repoPath: path, loadState: 'ready', status: statusOf(sha) })
  return id
}
function activateTab(context: Context, id: string, path: string) {
  context.workspace.activateTab(id)
  context.repository.$patch({ repoPath: path, loadState: 'ready', status: statusOf(sha) })
}
function value(wrapper: ReturnType<typeof mountComposer>, name: string) {
  return (wrapper.get(field(name)).element as HTMLInputElement | HTMLTextAreaElement).value
}
function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>(done => { resolve = done })
  return { promise, resolve }
}
function deferredIdentity() {
  return deferred<Result<CommitIdentity | null, IpcError>>()
}
function deferredCommit() {
  return deferred<Result<{ commitOid: string }, IpcError>>()
}
function suggestedInsights(type: string | null, scope: string | null) {
  return { status: 'ok', data: {
    availability: 'available', unavailableReason: null, historyComplete: true, sampledCommits: 1, conventionalPercent: 100,
    conventional: true, scopes: ['editor'], ticketKeys: [], ticketPosition: null,
    subjectLengths: [20], subjectLimit: 50, suggestedType: type, suggestedScope: scope, warnings: [],
  } }
}
beforeEach(() => {
  localStorage.clear()
  vi.resetAllMocks()
  mockRepositoryCommandOptions(commands)
  commands.getCommitIdentity.mockResolvedValue({ status: 'ok', data: configured })
  commands.getMessageInsights.mockResolvedValue({ status: 'ok', data: {
    availability: 'noHistory', unavailableReason: null, historyComplete: true, sampledCommits: 0, conventionalPercent: 0,
    conventional: false, scopes: [], ticketKeys: [], ticketPosition: null, subjectLengths: [],
    subjectLimit: null, suggestedType: null, suggestedScope: null, warnings: [],
  } })
  commands.createCommit.mockResolvedValue({ status: 'ok', data: { commitOid: sha } })
  commands.amendCommit.mockResolvedValue({ status: 'ok', data: { commitOid: sha } })
  commands.getRepositoryCoupling.mockResolvedValue({ status: 'ok', data: { status: 'ready', windowCommits: 0, eligibleCommits: 0, observedPaths: ['a.ts'], unobservedPaths: [], relations: [], missing: [] } })
})
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks() })

describe('GcCommitComposer', () => {
  it.each(['returned', 'rejected'] as const)('waits for a %s busy commit identity', async outcome => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const busy = { code: 'store_busy', message: 'Store is busy' }
    if (outcome === 'returned') commands.getCommitIdentity.mockResolvedValueOnce({ status: 'error', error: busy })
    else commands.getCommitIdentity.mockRejectedValueOnce(busy)
    const { pinia, wrapper } = composer()
    await vi.advanceTimersByTimeAsync(0)

    expect(commands.getCommitIdentity).toHaveBeenCalledTimes(1)
    expect(useBackgroundTasksStore(pinia).tasks.filter(task => task.subject === copy.loadingIdentity)).toHaveLength(1)
    expect(useMessagesStore(pinia).items.filter(item => item.text === busy.message)).toHaveLength(0)

    await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
    await wrapper.vm.$nextTick()
    expect(commands.getCommitIdentity).toHaveBeenCalledTimes(2)
    expect(wrapper.get(field('identity')).text()).toBe(copy.identity(configured.name, configured.email))
    expect(useBackgroundTasksStore(pinia).tasks.filter(task => task.subject === copy.loadingIdentity)).toHaveLength(0)
    expect(useMessagesStore(pinia).items.filter(item => item.text === busy.message)).toHaveLength(0)
  })

  it.each(['returned', 'rejected'] as const)('keeps a %s superseded identity silent', async outcome => {
    const failure = { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older identity read was superseded' }
    if (outcome === 'returned') commands.getCommitIdentity.mockResolvedValueOnce({ status: 'error', error: failure })
    else commands.getCommitIdentity.mockRejectedValueOnce(failure)
    const { pinia, wrapper } = composer()
    await flushPromises()
    expect(commands.getCommitIdentity).toHaveBeenCalledOnce()
    expect(wrapper.text()).not.toContain(failure.message)
    expect(useMessagesStore(pinia).items).toHaveLength(0)
    expect(useBackgroundTasksStore(pinia).failures).toHaveLength(0)
  })

  it.each([
    ['superseded', IPC_JOB_SUPERSEDED_ERROR_CODE, 'returned'],
    ['superseded', IPC_JOB_SUPERSEDED_ERROR_CODE, 'rejected'],
    ['busy', 'history_index_retry', 'returned'],
    ['busy', 'history_index_retry', 'rejected'],
    ['pending', CREDENTIAL_STORE_PENDING_CODE, 'returned'],
    ['pending', CREDENTIAL_STORE_PENDING_CODE, 'rejected'],
  ] as const)('retries a %s insight when %s is %s without publishing a failure', async (_kind, code, outcome) => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const failure = { code, message: 'Insight is pending' }
    if (outcome === 'returned') commands.getMessageInsights.mockResolvedValueOnce({ status: 'error', error: failure })
    else commands.getMessageInsights.mockRejectedValueOnce(failure)
    commands.getMessageInsights.mockResolvedValue(suggestedInsights('feat', 'editor'))
    const { pinia, wrapper } = composer()
    await vi.advanceTimersByTimeAsync(0)
    await flushPromises()
    expect(commands.getMessageInsights).toHaveBeenCalledOnce()
    expect(useMessagesStore(pinia).items).toHaveLength(0)
    expect(useBackgroundTasksStore(pinia).failures).toHaveLength(0)
    const waiting = useBackgroundTasksStore(pinia).tasks.filter(task => task.subject === copy.loadingMessageInsights)
    expect(waiting).toHaveLength(1)
    expect(waiting[0]?.outcome).toBeNull()
    await vi.advanceTimersByTimeAsync(MESSAGE_INSIGHTS_RETRY_MS)
    await flushPromises()
    expect(commands.getMessageInsights).toHaveBeenCalledTimes(2)
    expect(wrapper.get(field('suggestion')).text()).toContain('feat(editor)')
    const settled = useBackgroundTasksStore(pinia).tasks.filter(task => task.subject === copy.loadingMessageInsights)
    expect(settled).toHaveLength(0)
    expect(useMessagesStore(pinia).items).toHaveLength(0)
    expect(useBackgroundTasksStore(pinia).failures).toHaveLength(0)
  })

  it('keeps the clean-tree composer compact and restores the description when staging', async () => {
    const context = setup()
    context.repository.$patch({ status: { ...statusOf(sha), entries: [] } })
    const wrapper = mountComposer(context.pinia)
    expect(wrapper.find(field('summary')).exists()).toBe(true)
    expect(wrapper.find(field('description')).exists()).toBe(false)
    expect(wrapper.text()).toContain(copy.noStaged)
    context.repository.$patch({ status: statusOf(sha) })
    await nextTick()
    expect(wrapper.find(field('description')).exists()).toBe(true)
  })

  it('keeps a typed unavailable insight visible while a changed subject loads', async () => {
    commands.getMessageInsights.mockResolvedValueOnce({ status: 'ok', data: {
      availability: 'unavailable', unavailableReason: 'repository', historyComplete: false,
      sampledCommits: 0, conventionalPercent: 0, conventional: false, scopes: [], ticketKeys: [],
      ticketPosition: null, subjectLengths: [], subjectLimit: null, suggestedType: null,
      suggestedScope: null, warnings: [],
    } }).mockImplementationOnce(() => new Promise<never>(() => {}))
    const { wrapper } = composer()
    await vi.waitFor(() => expect(useMessagesStore().items.some(item => item.text === copy.messageInsightsUnavailable)).toBe(true))
    await wrapper.get(field('summary')).setValue('Changed subject')
    expect(wrapper.find(field('insightsUnavailable')).exists()).toBe(false)
  })

  it('shows a typed insight scope refusal as an error', async () => {
    commands.getMessageInsights.mockResolvedValue({ status: 'error', error: {
      code: 'repository_not_in_session', message: 'Repository is not open in this session',
    } })
    const { wrapper } = composer()
    await vi.waitFor(() => expect(useMessagesStore().items.some(item => item.text.includes('not open in this session'))).toBe(true))
    expect(wrapper.find(field('insightsUnavailable')).exists()).toBe(false)
    expect(wrapper.find(field('insightsError')).exists()).toBe(false)
  })

  it('refreshes the type and scope suggestion as staged paths change without editing the subject', async () => {
    const context = setup()
    commands.getMessageInsights.mockImplementation(() => {
      const staged = context.repository.status?.entries.find(entry => entry.indexStatus !== 'unmodified')
      return Promise.resolve(staged?.path === 'a.test.ts' ? suggestedInsights('test', null)
        : staged ? suggestedInsights('feat', 'editor') : suggestedInsights(null, null))
    })
    const wrapper = mountComposer(context.pinia)
    await wrapper.get(field('summary')).setValue('Plain subject')
    await vi.waitFor(() => expect(wrapper.get(field('suggestion')).text()).toContain('feat(editor)'))
    const initialReads = commands.getMessageInsights.mock.calls.length
    expect(initialReads).toBeGreaterThan(0)

    context.repository.$patch({ status: {
      ...statusOf(sha), entries: statusOf(sha).entries.map(entry => ({ ...entry, indexStatus: 'unmodified' as const })),
    } })
    await vi.waitFor(() => expect(commands.getMessageInsights.mock.calls.length).toBeGreaterThan(initialReads))
    await vi.waitFor(() => expect(wrapper.find(field('suggestion')).exists()).toBe(false))
    const unstagedReads = commands.getMessageInsights.mock.calls.length

    context.repository.$patch({ status: {
      ...statusOf(sha), entries: statusOf(sha).entries.map(entry => ({ ...entry, path: 'a.test.ts', indexStatus: 'added' as const })),
    } })
    await vi.waitFor(() => expect(commands.getMessageInsights.mock.calls.length).toBeGreaterThan(unstagedReads))
    await vi.waitFor(() => expect(wrapper.get(field('suggestion')).text()).toContain('test'))
    expect(value(wrapper, 'summary')).toBe('Plain subject')
  })

  it('rereads insights for a new repository generation and discards the old reply', async () => {
    const stale = deferred<ReturnType<typeof suggestedInsights>>()
    const fresh = deferred<ReturnType<typeof suggestedInsights>>()
    commands.getMessageInsights.mockReturnValueOnce(stale.promise).mockReturnValueOnce(fresh.promise)
    const context = setup()
    const wrapper = mountComposer(context.pinia)
    await vi.waitFor(() => expect(commands.getMessageInsights).toHaveBeenCalledTimes(1))
    context.repository.loadGeneration += 1
    await vi.waitFor(() => expect(commands.getMessageInsights).toHaveBeenCalledTimes(2))
    fresh.resolve(suggestedInsights('test', null))
    await flushPromises()
    expect(wrapper.get(field('suggestion')).text()).toContain('test')
    stale.resolve(suggestedInsights('feat', 'editor'))
    await flushPromises()
    expect(wrapper.get(field('suggestion')).text()).toContain('test')
  })

  it('suggests a prefix and keeps message warnings advisory', async () => {
    commands.getMessageInsights.mockResolvedValue({ status: 'ok', data: {
      availability: 'available', unavailableReason: null, historyComplete: true, sampledCommits: 4, conventionalPercent: 100,
      conventional: true, scopes: ['editor'], ticketKeys: [], ticketPosition: null,
      subjectLengths: [20, 25, 30, 35], subjectLimit: 50,
      suggestedType: 'feat', suggestedScope: 'editor', warnings: ['expectedConventional'],
    } })
    const { wrapper } = composer()
    await vi.waitFor(() => expect(wrapper.find(field('suggestion')).exists()).toBe(true))
    await wrapper.get(field('summary')).setValue('Plain subject')
    await vi.waitFor(() => expect(useMessagesStore().items.some(item => item.text === copy.messageExpectedConventional)).toBe(true))
    await vi.waitFor(() => expect(wrapper.find(field('suggestion')).exists()).toBe(true))
    expect(wrapper.find(field('messageWarning')).exists()).toBe(false)
    expect(wrapper.get(field('submit')).attributes('disabled')).toBeUndefined()
    await wrapper.get(field('suggestion')).find('button').trigger('click')
    expect(value(wrapper, 'summary')).toBe('feat(editor): Plain subject')
  })

  it('applies a suggestion after an existing ticket prefix', async () => {
    commands.getMessageInsights.mockResolvedValue({ status: 'ok', data: {
      availability: 'available', unavailableReason: null, historyComplete: true, sampledCommits: 4, conventionalPercent: 100,
      conventional: true, scopes: ['editor'], ticketKeys: ['NGG'], ticketPosition: 'prefix',
      subjectLengths: [20, 25, 30, 35], subjectLimit: 50,
      suggestedType: 'feat', suggestedScope: 'editor', warnings: [],
    } })
    const { wrapper } = composer()
    await wrapper.get(field('summary')).setValue('[NGG-123] Fix editor')
    await vi.waitFor(() => expect(wrapper.find(field('suggestion')).exists()).toBe(true))
    await wrapper.get(field('suggestion')).find('button').trigger('click')
    expect(value(wrapper, 'summary')).toBe('[NGG-123] feat(editor): Fix editor')
  })

  it('preserves a colon-delimited ticket prefix when applying a suggestion', async () => {
    commands.getMessageInsights.mockResolvedValue({ status: 'ok', data: {
      availability: 'available', unavailableReason: null, historyComplete: true, sampledCommits: 4, conventionalPercent: 100,
      conventional: true, scopes: ['editor'], ticketKeys: ['NGG'], ticketPosition: 'prefix',
      subjectLengths: [20, 25, 30, 35], subjectLimit: 50,
      suggestedType: 'feat', suggestedScope: 'editor', warnings: [],
    } })
    const { wrapper } = composer()
    await wrapper.get(field('summary')).setValue('[NGG-123]: Fix editor')
    await vi.waitFor(() => expect(wrapper.find(field('suggestion')).exists()).toBe(true))
    await wrapper.get(field('suggestion')).find('button').trigger('click')
    expect(value(wrapper, 'summary')).toBe('[NGG-123]: feat(editor): Fix editor')
  })

  it('does not suggest a second conventional prefix after a colon-delimited ticket', async () => {
    commands.getMessageInsights.mockImplementation((_path: string, message: string | null) => Promise.resolve({ status: 'ok', data: {
      availability: 'available', unavailableReason: null, historyComplete: true, sampledCommits: 4, conventionalPercent: 100,
      conventional: true, scopes: ['editor'], ticketKeys: ['NGG'], ticketPosition: 'prefix',
      subjectLengths: [20, 25, 30, 35], subjectLimit: 50,
      suggestedType: message?.includes('fix(editor):') ? null : 'feat', suggestedScope: null, warnings: [],
    } }))
    const { wrapper } = composer()
    await wrapper.get(field('summary')).setValue('[NGG-123]: fix(editor): Keep draft')
    await vi.waitFor(() => expect(commands.getMessageInsights).toHaveBeenCalledWith(REPO, '[NGG-123]: fix(editor): Keep draft'))
    await flushPromises()
    expect(wrapper.find(field('suggestion')).exists()).toBe(false)
    expect(value(wrapper, 'summary')).toBe('[NGG-123]: fix(editor): Keep draft')
  })

  it('does not offer a suggestion over an existing conventional prefix', async () => {
    commands.getMessageInsights.mockImplementation((_path: string, message: string | null) => Promise.resolve({ status: 'ok', data: {
      availability: 'available', unavailableReason: null, historyComplete: true, sampledCommits: 4, conventionalPercent: 100,
      conventional: true, scopes: ['editor'], ticketKeys: ['NGG'], ticketPosition: 'prefix',
      subjectLengths: [20, 25, 30, 35], subjectLimit: 50,
      suggestedType: message?.includes('fix(editor):') ? null : 'feat', suggestedScope: null, warnings: [],
    } }))
    const { wrapper } = composer()
    await wrapper.get(field('summary')).setValue('[NGG-123] fix(editor): Keep draft')
    await vi.waitFor(() => expect(commands.getMessageInsights).toHaveBeenCalledWith(REPO, '[NGG-123] fix(editor): Keep draft'))
    await flushPromises()
    expect(wrapper.find(field('suggestion')).exists()).toBe(false)
    expect(value(wrapper, 'summary')).toBe('[NGG-123] fix(editor): Keep draft')
  })

  it('shows unavailable guidance without preventing a commit', async () => {
    commands.getMessageInsights.mockResolvedValue({ status: 'ok', data: {
      availability: 'unavailable', unavailableReason: 'repository', historyComplete: false,
      sampledCommits: 0, conventionalPercent: 0, conventional: false, scopes: [], ticketKeys: [],
      ticketPosition: null, subjectLengths: [], subjectLimit: null, suggestedType: null,
      suggestedScope: null, warnings: [],
    } })
    const { wrapper } = composer()
    await vi.waitFor(() => expect(useMessagesStore().items.some(item => item.text === copy.messageInsightsUnavailable)).toBe(true))
    await wrapper.get(field('summary')).setValue('Commit anyway')
    expect(wrapper.get(field('submit')).attributes('disabled')).toBeUndefined()
    expect(wrapper.find(field('messageWarning')).exists()).toBe(false)
  })

  it('renders unavailable guidance when the repository path is missing', () => {
    const context = setup()
    context.repository.$patch({ repoPath: null, loadState: 'error', status: null })
    const wrapper = mountComposer(context.pinia)
    expect(wrapper.find(field('insightsUnavailable')).exists()).toBe(false)
    expect(commands.getMessageInsights).not.toHaveBeenCalled()
  })

  it('checks coupling for the staged set', async () => {
    const { wrapper } = composer()
    await flushPromises()
    expect(wrapper.getComponent(GcCouplingWarnings).props('paths')).toEqual(['a.ts'])
    expect(commands.getRepositoryCoupling).toHaveBeenCalledWith(REPO, ['a.ts'])
  })
  it('checks both names of a staged rename', async () => {
    const { wrapper, repository } = composer()
    repository.$patch({ status: { ...statusOf(sha), entries: [
      { path: 'renamed.ts', origPath: 'companion.ts', indexStatus: 'renamed', worktreeStatus: 'unmodified' },
    ] } })
    await flushPromises()
    expect(repository.status?.entries.length).toBeGreaterThan(0)
    expect(wrapper.getComponent(GcCouplingWarnings).props('paths')).toEqual(['renamed.ts', 'companion.ts'])
    expect(commands.getRepositoryCoupling).toHaveBeenCalledWith(REPO, ['renamed.ts', 'companion.ts'])
  })
  it('shows warnings from a successful commit hook', async () => {
    commands.createCommit.mockResolvedValue({ status: 'ok', data: {
      commitOid: sha, stdout: 'stdout warning\n', stderr: 'stderr warning\n',
    } })
    const { wrapper } = composer()
    await flushPromises()
    await wrapper.get(field('summary')).setValue('Commit with warning')
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    const warnings = useMessagesStore().items.filter(item => item.text === 'stdout warning' || item.text === 'stderr warning')
    expect(warnings).toHaveLength(1)
    expect(warnings[0]).toMatchObject({ text: 'stderr warning', count: 2 })
  })

  it('publishes the empty staged commit refusal once', async () => {
    const context = setup()
    context.repository.$patch({ status: { ...statusOf(sha), entries: [] } })
    const wrapper = mountComposer(context.pinia)
    await flushPromises()
    await wrapper.get(field('summary')).setValue('Commit without staged files')
    await wrapper.get('form').trigger('submit')
    const published = useMessagesStore().items.filter(item => item.text === copy.invalidInput)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(commands.createCommit).not.toHaveBeenCalled()
  })

  it('does not publish commit hook output after its composer unmounts', async () => {
    const result = deferred<Result<{ commitOid: string; stdout: string }, IpcError>>()
    commands.createCommit.mockReturnValue(result.promise)
    const { wrapper } = composer()
    await flushPromises()
    await wrapper.get(field('summary')).setValue('Commit with late hook')
    await wrapper.get('form').trigger('submit')
    wrapper.unmount()
    result.resolve({ status: 'ok', data: { commitOid: sha, stdout: 'late hook warning' } })
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.text === 'late hook warning')).toHaveLength(0)
  })

  it('uses effective Git identity with collapsed options and joins summary and description', async () => {
    const { wrapper, refresh } = composer()
    await flushPromises()
    expect(commands.getCommitIdentity).toHaveBeenCalledTimes(1)
    expect(commands.getCommitIdentity).toHaveBeenCalledWith(REPO)
    expect(wrapper.get(field('identity')).text()).toBe(copy.identity(configured.name, configured.email))
    expect(wrapper.find(field('authorName')).exists()).toBe(false)
    expect(wrapper.get('details').attributes('open')).toBeUndefined()
    await wrapper.get(field('summary')).setValue('  Add configured identity  ')
    await wrapper.get(field('description')).setValue('Keep the effective repository author.\nAllow an explicit override.')
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(commands.createCommit).toHaveBeenCalledTimes(1)
    expect(commands.createCommit).toHaveBeenCalledWith(REPO, {
      message: 'Add configured identity\n\nKeep the effective repository author.\nAllow an explicit override.',
      author: { ...configured, timestamp: expect.any(Number), offsetMinutes: expect.any(Number) },
      authorDate: null, committerDate: null, noVerify: false,
    })
    expect(commands.amendCommit).not.toHaveBeenCalled()
    expect(refresh).toHaveBeenCalledTimes(1)
    expect(wrapper.emitted('committed')).toHaveLength(1)
    expect(value(wrapper, 'summary')).toBe('')
  })

  it('allows an explicit author override and amend without changing configured identity', async () => {
    const { wrapper } = composer()
    await flushPromises()
    await wrapper.get(field('editIdentity')).trigger('click')
    expect(wrapper.get('details').attributes('open')).toBeDefined()
    await wrapper.get(field('authorName')).setValue('Other Author')
    await wrapper.get(field('authorEmail')).setValue('other@example.test')
    await wrapper.get(field('summary')).setValue('Amended summary')
    await wrapper.get(field('amend')).setValue(true)
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(commands.createCommit).not.toHaveBeenCalled()
    expect(commands.amendCommit).toHaveBeenCalledTimes(1)
    expect(commands.amendCommit).toHaveBeenCalledWith(REPO, {
      message: 'Amended summary', author: { name: 'Other Author', email: 'other@example.test',
        timestamp: expect.any(Number), offsetMinutes: expect.any(Number) },
      authorDate: null, committerDate: null, noVerify: false,
    })
    expect(commands.getCommitIdentity).toHaveBeenCalledTimes(2)
    expect(wrapper.get(field('identity')).text()).toContain(configured.email)
    expect(wrapper.find(field('authorName')).exists()).toBe(false)
  })

  it('explains missing Git configuration and requires a manual author', async () => {
    commands.getCommitIdentity.mockResolvedValue({ status: 'ok', data: null })
    const { wrapper } = composer()
    await flushPromises()
    expect(wrapper.text()).toContain(copy.identityMissing)
    expect(wrapper.get('details').attributes('open')).toBeDefined()
    expect(value(wrapper, 'authorName')).toBe('')
    await wrapper.get(field('summary')).setValue('First commit')
    expect(wrapper.get(field('submit')).attributes('disabled')).toBeDefined()
    await wrapper.get('form').trigger('submit')
    expect(commands.createCommit).not.toHaveBeenCalled()
    await wrapper.get(field('authorName')).setValue('Manual Author')
    await wrapper.get(field('authorEmail')).setValue('manual@example.test')
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(commands.createCommit).toHaveBeenCalledTimes(1)
    expect(commands.createCommit.mock.calls[0]?.[1].author).toMatchObject({ name: 'Manual Author', email: 'manual@example.test' })
  })

  it('rejects an empty summary even when description has content', async () => {
    const { wrapper } = composer()
    await flushPromises()
    await wrapper.get(field('description')).setValue('Description without a summary')
    await wrapper.get('form').trigger('submit')
    expect(commands.createCommit).not.toHaveBeenCalled()
  })

  it('discards a late identity response for the previous tab and keeps that tab draft', async () => {
    const previous = deferredIdentity()
    const fresh = deferredIdentity()
    commands.getCommitIdentity.mockImplementation((path: string) => path === OTHER ? fresh.promise : previous.promise)
    const context = setup()
    const wrapper = mountComposer(context.pinia)
    await wrapper.get(field('summary')).setValue('Draft from the first tab')
    const second = openTab(context, OTHER)
    await nextTick()
    expect(commands.getCommitIdentity).toHaveBeenLastCalledWith(OTHER)
    fresh.resolve({ status: 'ok', data: otherIdentity })
    await flushPromises()
    previous.resolve({ status: 'ok', data: configured })
    await flushPromises()
    expect(wrapper.get(field('identity')).text()).toContain(otherIdentity.email)
    expect(wrapper.text()).not.toContain(configured.email)
    expect(value(wrapper, 'summary')).toBe('')
    expect(context.workspace.commitDrafts[context.tab]?.summary).toBe('Draft from the first tab')
    await wrapper.get(field('summary')).setValue('Second tab commit')
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(commands.createCommit).toHaveBeenCalledTimes(1)
    expect(commands.createCommit.mock.calls[0]?.[0]).toBe(OTHER)
    expect(commands.createCommit.mock.calls[0]?.[1].author.email).toBe(otherIdentity.email)
    expect(context.workspace.commitDrafts[second]).toBeUndefined()
    expect(context.workspace.commitDrafts[context.tab]?.summary).toBe('Draft from the first tab')
  })

  it('invalidates a pending request on close and rereads config when activated again', async () => {
    const old = deferredIdentity()
    const fresh = deferredIdentity()
    commands.getCommitIdentity.mockImplementationOnce(() => old.promise).mockImplementationOnce(() => fresh.promise)
    const { wrapper } = composer(false)
    expect(commands.getCommitIdentity).not.toHaveBeenCalled()
    await wrapper.get('form').trigger('submit')
    expect(commands.createCommit).not.toHaveBeenCalled()
    await wrapper.setProps({ active: true })
    await wrapper.setProps({ active: false })
    await wrapper.setProps({ active: true })
    old.resolve({ status: 'ok', data: configured })
    await flushPromises()
    expect(wrapper.text()).not.toContain(copy.loadingIdentity)
    expect(wrapper.find(field('identity')).exists()).toBe(false)
    fresh.resolve({ status: 'ok', data: { name: 'Updated Author', email: 'updated@example.test' } })
    await flushPromises()
    expect(wrapper.get(field('identity')).text()).toContain('updated@example.test')
    expect(commands.getCommitIdentity).toHaveBeenCalledTimes(2)
  })

  it.each(['typed', 'rejected', 'malformed'])('shows a %s lookup error without inventing an author', async kind => {
    if (kind === 'typed') commands.getCommitIdentity.mockResolvedValue({ status: 'error', error: { code: 'commit', message: 'Invalid configured identity' } })
    else if (kind === 'rejected') commands.getCommitIdentity.mockRejectedValue(new Error('Config read failed'))
    else commands.getCommitIdentity.mockResolvedValue({ status: 'ok', data: { name: '', email: configured.email } })
    const { wrapper } = composer()
    await flushPromises()
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    const expected = kind === 'typed' ? 'Invalid configured identity' : kind === 'rejected' ? 'Config read failed' : copy.invalid
    expect(useMessagesStore().items.some(item => item.text === expected)).toBe(true)
    expect(wrapper.get('details').attributes('open')).toBeDefined()
    expect(value(wrapper, 'authorEmail')).toBe('')
    expect(wrapper.get(field('submit')).attributes('disabled')).toBeDefined()
    expect(commands.createCommit).not.toHaveBeenCalled()
  })

  it.each(['repository_not_in_session', 'commit'])('publishes identity failures by typed code: %s', async code => {
    commands.getCommitIdentity.mockResolvedValue({ status: 'error', error: { code, message: 'Identity failed' } })
    composer()
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.text === 'Identity failed'))
      .toHaveLength(1)
    expect(useMessagesStore().items.find(item => item.text === 'Identity failed')?.failure?.code).toBe(code)
  })
})

describe('commit draft retention', () => {
  it('keeps a separate draft per tab across switching back and forth', async () => {
    const context = setup()
    const wrapper = mountComposer(context.pinia)
    await flushPromises()
    await wrapper.get(field('summary')).setValue('First tab summary')
    await wrapper.get(field('description')).setValue('First tab body')

    const second = openTab(context, OTHER)
    await flushPromises()
    expect(value(wrapper, 'summary')).toBe('')
    expect(value(wrapper, 'description')).toBe('')
    await wrapper.get(field('summary')).setValue('Second tab summary')

    activateTab(context, context.tab, REPO)
    await flushPromises()
    expect(value(wrapper, 'summary')).toBe('First tab summary')
    expect(value(wrapper, 'description')).toBe('First tab body')

    activateTab(context, second, OTHER)
    await flushPromises()
    expect(value(wrapper, 'summary')).toBe('Second tab summary')
    expect(context.workspace.commitDrafts[context.tab]?.summary).toBe('First tab summary')
    expect(context.workspace.commitDrafts[second]?.summary).toBe('Second tab summary')
  })

  it('restores the draft when the composer unmounts and mounts again', async () => {
    const context = setup()
    const first = mountComposer(context.pinia)
    await flushPromises()
    await first.get(field('summary')).setValue('Survives navigation')
    await first.get(field('description')).setValue('  spaced body  ')
    first.unmount()

    const second = mountComposer(context.pinia)
    await flushPromises()
    expect(value(second, 'summary')).toBe('Survives navigation')
    expect(value(second, 'description')).toBe('  spaced body  ')
  })

  it('keeps the draft and its revision through a repository refresh', async () => {
    const context = setup()
    const wrapper = mountComposer(context.pinia)
    await flushPromises()
    await wrapper.get(field('summary')).setValue('Kept across a refresh')
    const revision = context.workspace.commitDrafts[context.tab]?.revision

    context.repository.loadGeneration += 1
    await flushPromises()
    expect(value(wrapper, 'summary')).toBe('Kept across a refresh')
    expect(context.workspace.commitDrafts[context.tab]?.revision).toBe(revision)
    expect(commands.getCommitIdentity).toHaveBeenCalledTimes(2)
  })

  it('drops the draft of a closed tab without touching the surviving tab', async () => {
    const context = setup()
    const wrapper = mountComposer(context.pinia)
    await flushPromises()
    await wrapper.get(field('summary')).setValue('Closed tab draft')
    const second = openTab(context, OTHER)
    await flushPromises()
    await wrapper.get(field('summary')).setValue('Surviving draft')

    context.workspace.closeTab(context.tab)
    await flushPromises()
    expect(context.workspace.commitDrafts[context.tab]).toBeUndefined()
    expect(context.workspace.commitDrafts[second]?.summary).toBe('Surviving draft')
  })
})

describe('commit draft receipt', () => {
  it('clears only the submitted draft when the commit confirms after a tab switch', async () => {
    const pending = deferredCommit()
    commands.createCommit.mockReturnValue(pending.promise)
    const context = setup()
    const wrapper = mountComposer(context.pinia)
    await flushPromises()
    await wrapper.get(field('summary')).setValue('Submitted from the first tab')
    const submitted = context.workspace.commitDrafts[context.tab]?.revision
    await wrapper.get('form').trigger('submit')

    const second = openTab(context, OTHER)
    await flushPromises()
    await wrapper.get(field('summary')).setValue('Untouched second tab draft')
    pending.resolve({ status: 'ok', data: { commitOid: sha } })
    await flushPromises()

    expect(submitted).not.toBeUndefined()
    expect(context.workspace.commitDrafts[context.tab]).toBeUndefined()
    expect(context.workspace.commitDrafts[second]?.summary).toBe('Untouched second tab draft')
    expect(value(wrapper, 'summary')).toBe('Untouched second tab draft')
  })

  it('keeps a newer draft revision recorded while the commit was in flight', async () => {
    const pending = deferredCommit()
    commands.createCommit.mockReturnValue(pending.promise)
    const context = setup()
    const wrapper = mountComposer(context.pinia)
    await flushPromises()
    await wrapper.get(field('summary')).setValue('Submitted text')
    await wrapper.get('form').trigger('submit')
    const submitted = context.workspace.commitDrafts[context.tab]?.revision
    expect(submitted).not.toBeUndefined()
    expect(wrapper.get(field('summary')).attributes('disabled')).toBeDefined()
    context.workspace.setCommitDraft(context.tab, {
      repoPath: REPO, summary: 'Newer draft', description: '', amend: false,
      amendHeadSha: null, amendStale: false, authorOverride: null,
    })
    const newer = context.workspace.commitDrafts[context.tab]?.revision
    expect(newer).not.toBe(submitted)
    pending.resolve({ status: 'ok', data: { commitOid: sha } })
    await flushPromises()

    expect(context.workspace.commitDrafts[context.tab]?.summary).toBe('Newer draft')
    expect(context.workspace.commitDrafts[context.tab]?.revision).toBe(newer)
  })

  it('clears a composer remounted while the commit was still in flight', async () => {
    const pending = deferredCommit()
    commands.createCommit.mockReturnValue(pending.promise)
    const context = setup()
    const first = mountComposer(context.pinia)
    await flushPromises()
    await first.get(field('summary')).setValue('Submitted before leaving')
    await first.get('form').trigger('submit')
    first.unmount()

    const second = mountComposer(context.pinia)
    await flushPromises()
    expect(value(second, 'summary')).toBe('Submitted before leaving')
    pending.resolve({ status: 'ok', data: { commitOid: sha } })
    await flushPromises()

    expect(context.workspace.commitDrafts[context.tab]).toBeUndefined()
    expect(value(second, 'summary')).toBe('')
  })

  it('keeps text typed after a remount when the earlier commit confirms', async () => {
    const pending = deferredCommit()
    commands.createCommit.mockReturnValue(pending.promise)
    const context = setup()
    const first = mountComposer(context.pinia)
    await flushPromises()
    await first.get(field('summary')).setValue('Submitted before leaving')
    await first.get('form').trigger('submit')
    first.unmount()

    const second = mountComposer(context.pinia)
    await flushPromises()
    await second.get(field('summary')).setValue('Typed after coming back')
    pending.resolve({ status: 'ok', data: { commitOid: sha } })
    await flushPromises()

    expect(context.workspace.commitDrafts[context.tab]?.summary).toBe('Typed after coming back')
    expect(value(second, 'summary')).toBe('Typed after coming back')
  })

  it.each([
    ['a typed refusal', { status: 'error', error: { code: 'commit', message: 'Refused' } }],
    ['a malformed response', { status: 'ok', data: { commitOid: 'not-an-oid' } }],
  ])('retains the draft after %s', async (_case, response) => {
    commands.createCommit.mockResolvedValue(response)
    const context = setup()
    const wrapper = mountComposer(context.pinia)
    await flushPromises()
    await wrapper.get(field('summary')).setValue('Retained after failure')
    await wrapper.get('form').trigger('submit')
    await flushPromises()

    expect(context.workspace.commitDrafts[context.tab]?.summary).toBe('Retained after failure')
    expect(value(wrapper, 'summary')).toBe('Retained after failure')
    expect(wrapper.emitted('committed')).toBeUndefined()
    const failures = useMessagesStore().items.filter(item => item.severity === 'error')
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
  })

  it('clears the submitted draft even when the refresh after a successful commit fails', async () => {
    const context = setup()
    context.refresh.mockResolvedValue(false)
    const wrapper = mountComposer(context.pinia)
    await flushPromises()
    await wrapper.get(field('summary')).setValue('Committed with a failed refresh')
    await wrapper.get('form').trigger('submit')
    await flushPromises()

    expect(commands.createCommit).toHaveBeenCalledTimes(1)
    expect(context.workspace.commitDrafts[context.tab]).toBeUndefined()
    expect(value(wrapper, 'summary')).toBe('')
    expect(wrapper.text()).not.toContain(copy.refreshFailed)
    expect(useMessagesStore().items.some(item => item.text === copy.refreshFailed)).toBe(true)
  })
})

describe('commit draft author override', () => {
  it('keeps a manual author through deactivation, remount and a refresh while a commit is pending', async () => {
    const pending = deferredCommit()
    commands.createCommit.mockReturnValue(pending.promise)
    const context = setup()
    const first = mountComposer(context.pinia)
    await flushPromises()
    await first.get(field('editIdentity')).trigger('click')
    await first.get(field('authorName')).setValue('Manual Author')
    await first.get(field('authorEmail')).setValue('manual@example.test')
    await first.get(field('summary')).setValue('Manual author draft')
    await first.get('form').trigger('submit')
    const submitted = context.workspace.commitDrafts[context.tab]?.revision

    await first.setProps({ active: false })
    await flushPromises()
    await first.setProps({ active: true })
    await flushPromises()
    expect(value(first, 'authorName')).toBe('Manual Author')
    context.repository.loadGeneration += 1
    await flushPromises()
    expect(value(first, 'authorName')).toBe('Manual Author')
    first.unmount()

    const second = mountComposer(context.pinia)
    await flushPromises()
    expect(value(second, 'authorName')).toBe('Manual Author')
    expect(value(second, 'authorEmail')).toBe('manual@example.test')
    expect(context.workspace.commitDrafts[context.tab]?.revision).toBe(submitted)

    pending.resolve({ status: 'ok', data: { commitOid: sha } })
    await flushPromises()
    expect(context.workspace.commitDrafts[context.tab]).toBeUndefined()
    expect(second.get(field('identity')).text()).toContain(configured.email)
  })

  it('keeps an emptied manual author as an invalid retained draft', async () => {
    const context = setup()
    const first = mountComposer(context.pinia)
    await flushPromises()
    await first.get(field('editIdentity')).trigger('click')
    await first.get(field('authorName')).setValue('')
    await first.get(field('summary')).setValue('Needs an author')
    await first.get('form').trigger('submit')
    await flushPromises()

    expect(commands.createCommit).not.toHaveBeenCalled()
    expect(first.get(field('submit')).attributes('disabled')).toBeDefined()
    expect(context.workspace.commitDrafts[context.tab]?.authorOverride).toEqual({ name: '', email: configured.email })
    first.unmount()

    const second = mountComposer(context.pinia)
    await flushPromises()
    expect(value(second, 'authorName')).toBe('')
    expect(value(second, 'summary')).toBe('Needs an author')
    expect(commands.createCommit).not.toHaveBeenCalled()
  })

  it('does not write a draft when the configured identity loads without a user edit', async () => {
    const context = setup()
    const wrapper = mountComposer(context.pinia)
    await flushPromises()
    expect(context.workspace.commitDrafts[context.tab]).toBeUndefined()
    await wrapper.get(field('summary')).setValue('Only the summary was typed')
    const revision = context.workspace.commitDrafts[context.tab]?.revision
    expect(context.workspace.commitDrafts[context.tab]?.authorOverride).toBeNull()

    context.repository.loadGeneration += 1
    await flushPromises()
    expect(context.workspace.commitDrafts[context.tab]?.revision).toBe(revision)
    expect(context.workspace.commitDrafts[context.tab]?.authorOverride).toBeNull()
  })
})

describe('commit draft amend target', () => {
  it('does not invalidate either tab from the other repository HEAD while switching', async () => {
    const context = setup()
    const wrapper = mountComposer(context.pinia)
    await flushPromises()
    await wrapper.get(field('summary')).setValue('First repository amend')
    await wrapper.get(field('amend')).setValue(true)
    const second = openTab(context, OTHER)
    context.repository.$patch({ status: statusOf(nextSha) })
    await flushPromises()
    await wrapper.get(field('summary')).setValue('Second repository amend')
    await wrapper.get(field('amend')).setValue(true)
    const firstRevision = context.workspace.commitDrafts[context.tab]?.revision
    const secondRevision = context.workspace.commitDrafts[second]?.revision

    context.workspace.activateTab(context.tab)
    await flushPromises()
    expect(wrapper.find(field('amendStale')).exists()).toBe(false)
    context.workspace.activateTab(second)
    await flushPromises()
    expect(wrapper.find(field('amendStale')).exists()).toBe(false)
    expect(context.workspace.commitDrafts[context.tab]?.revision).toBe(firstRevision)
    expect(context.workspace.commitDrafts[second]?.revision).toBe(secondRevision)
  })

  it('retains observed amend invalidation after HEAD returns and the composer remounts', async () => {
    const context = setup()
    const first = mountComposer(context.pinia)
    await flushPromises()
    await first.get(field('summary')).setValue('Keep the original amend decision')
    await first.get(field('amend')).setValue(true)
    context.repository.$patch({ status: statusOf(nextSha) })
    await flushPromises()
    expect(context.workspace.commitDrafts[context.tab]?.amendStale).toBe(true)
    const invalidatedRevision = context.workspace.commitDrafts[context.tab]?.revision
    first.unmount()
    context.repository.$patch({ status: statusOf(sha) })

    const second = mountComposer(context.pinia)
    await flushPromises()
    expect(useMessagesStore().items.some(item => item.text === copy.amendHeadChanged)).toBe(true)
    expect(second.get(field('submit')).attributes('disabled')).toBeDefined()
    expect(context.workspace.commitDrafts[context.tab]?.revision).toBe(invalidatedRevision)
    await second.get('form').trigger('submit')
    await flushPromises()
    expect(commands.amendCommit).not.toHaveBeenCalled()
    await second.get(field('amendRetarget')).trigger('click')
    expect(context.workspace.commitDrafts[context.tab]?.amendStale).toBe(false)
    await second.get('form').trigger('submit')
    await flushPromises()
    expect(commands.amendCommit).toHaveBeenCalledTimes(1)
  })

  it('persists HEAD drift first observed during hydration without revising unrelated draft fields', async () => {
    const context = setup()
    const first = mountComposer(context.pinia)
    await flushPromises()
    await first.get(field('summary')).setValue('Retain the hydrated message')
    await first.get(field('description')).setValue('Keep this description')
    await first.get(field('amend')).setValue(true)
    const original = context.workspace.commitDrafts[context.tab]
    expect(original).toBeDefined()
    first.unmount()
    context.repository.$patch({ status: statusOf(nextSha) })

    const second = mountComposer(context.pinia)
    await flushPromises()
    expect(context.workspace.commitDrafts[context.tab]).toMatchObject({
      ...original, amendStale: true, revision: expect.any(Number),
    })
    expect(context.workspace.commitDrafts[context.tab]?.revision).not.toBe(original?.revision)
    second.unmount()
    context.repository.$patch({ status: statusOf(sha) })
    const third = mountComposer(context.pinia)
    await flushPromises()
    expect(third.get(field('submit')).attributes('disabled')).toBeDefined()
    expect(value(third, 'summary')).toBe('Retain the hydrated message')
    expect(value(third, 'description')).toBe('Keep this description')
    await third.get('form').trigger('submit')
    await flushPromises()
    expect(commands.amendCommit).not.toHaveBeenCalled()
  })

  it('blocks a stale amend and keeps the message until the user retargets HEAD', async () => {
    const context = setup()
    const wrapper = mountComposer(context.pinia)
    await flushPromises()
    await wrapper.get(field('summary')).setValue('Amend the current commit')
    await wrapper.get(field('amend')).setValue(true)
    context.repository.$patch({ status: statusOf(nextSha) })
    await flushPromises()

    expect(useMessagesStore().items.some(item => item.text === copy.amendHeadChanged)).toBe(true)
    expect(wrapper.get(field('submit')).attributes('disabled')).toBeDefined()
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(commands.amendCommit).not.toHaveBeenCalled()
    expect(commands.createCommit).not.toHaveBeenCalled()
    expect(value(wrapper, 'summary')).toBe('Amend the current commit')

    await wrapper.get(field('amendRetarget')).trigger('click')
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(commands.amendCommit).toHaveBeenCalledTimes(1)
    expect(commands.createCommit).not.toHaveBeenCalled()
  })

  it('turns a stale amend into a normal commit only when the user unchecks amend', async () => {
    const context = setup()
    const wrapper = mountComposer(context.pinia)
    await flushPromises()
    await wrapper.get(field('summary')).setValue('Amend or commit')
    await wrapper.get(field('amend')).setValue(true)
    context.repository.$patch({ status: statusOf(nextSha) })
    await flushPromises()
    await wrapper.get(field('amend')).setValue(false)
    await wrapper.get('form').trigger('submit')
    await flushPromises()

    expect(wrapper.find(field('amendStale')).exists()).toBe(false)
    expect(commands.amendCommit).not.toHaveBeenCalled()
    expect(commands.createCommit).toHaveBeenCalledTimes(1)
  })

  it('submits an unchecked stale amend after an in-flight identity refresh settles', async () => {
    const context = setup()
    const wrapper = mountComposer(context.pinia)
    await flushPromises()
    await wrapper.get(field('summary')).setValue('Commit after identity refresh')
    await wrapper.get(field('amend')).setValue(true)
    context.repository.$patch({ status: statusOf(nextSha) })
    await flushPromises()
    await wrapper.get(field('amend')).setValue(false)

    const pendingIdentity = deferredIdentity()
    commands.getCommitIdentity.mockReturnValue(pendingIdentity.promise)
    context.repository.loadGeneration += 1
    await wrapper.get('form').trigger('submit')
    expect(commands.createCommit).not.toHaveBeenCalled()

    pendingIdentity.resolve({ status: 'ok', data: configured })
    await flushPromises()
    expect(wrapper.find(field('amendStale')).exists()).toBe(false)
    expect(commands.amendCommit).not.toHaveBeenCalled()
    expect(commands.createCommit).toHaveBeenCalledTimes(1)
    expect(commands.createCommit.mock.calls[0]?.[1].message).toBe('Commit after identity refresh')
  })

  it('blocks an amend while HEAD is unknown without inventing a target', async () => {
    const context = setup()
    const wrapper = mountComposer(context.pinia)
    await flushPromises()
    await wrapper.get(field('summary')).setValue('Amend without a head')
    await wrapper.get(field('amend')).setValue(true)
    context.repository.$patch({ status: statusOf(null) })
    await flushPromises()

    expect(useMessagesStore().items.some(item => item.text === copy.amendHeadUnknown)).toBe(true)
    expect(wrapper.find(field('amendRetarget')).exists()).toBe(false)
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(commands.amendCommit).not.toHaveBeenCalled()
    expect(commands.createCommit).not.toHaveBeenCalled()
    expect(value(wrapper, 'summary')).toBe('Amend without a head')
  })

  it('keeps a hydrated amend blocked when HEAD moved while the composer was unmounted', async () => {
    const context = setup()
    const first = mountComposer(context.pinia)
    await flushPromises()
    await first.get(field('summary')).setValue('Amend after remount')
    await first.get(field('amend')).setValue(true)
    first.unmount()
    context.repository.$patch({ status: statusOf(nextSha) })

    const second = mountComposer(context.pinia)
    await flushPromises()
    expect((second.get(field('amend')).element as HTMLInputElement).checked).toBe(true)
    expect(useMessagesStore().items.some(item => item.text === copy.amendHeadChanged)).toBe(true)
    expect(second.get(field('submit')).attributes('disabled')).toBeDefined()
    await second.get('form').trigger('submit')
    await flushPromises()
    expect(commands.amendCommit).not.toHaveBeenCalled()
    expect(commands.createCommit).not.toHaveBeenCalled()
    expect(value(second, 'summary')).toBe('Amend after remount')
  })
})

describe('commit toolbar routing', () => {
  it('focuses the inline composer without opening another form', async () => {
    const { pinia } = setup()
    const wrapper = mount(GcRepositoryCommands, { props: { inlineCommit: true }, global: { plugins: [pinia] } })
    await wrapper.get('[data-ui="repo.command.commit"]').trigger('click')
    expect(wrapper.emitted('focusCommit')).toHaveLength(1)
    expect(wrapper.findComponent(GcCommitComposer).exists()).toBe(false)
    expect(commands.getCommitIdentity).not.toHaveBeenCalled()
  })
  it('uses the shared composer when opened as a standalone dialog', async () => {
    const { pinia } = setup()
    const wrapper = mount(GcRepositoryCommands, { global: { plugins: [pinia] } })
    await wrapper.get('[data-ui="repo.command.commit"]').trigger('click')
    await flushPromises()
    expect(wrapper.findComponent(GcCommitComposer).exists()).toBe(true)
    expect(wrapper.get(field('identity')).text()).toContain(configured.email)
    expect(commands.getCommitIdentity).toHaveBeenCalledTimes(1)
  })
})

describe('commit and remote shortcuts', () => {
  it('commits from the summary field with the commit shortcut and not without a summary', async () => {
    const { wrapper } = composer()
    await flushPromises()
    await wrapper.get(field('summary')).trigger('keydown', { key: COMMIT_SHORTCUT.keys[0], metaKey: true })
    await flushPromises()
    expect(commands.createCommit).not.toHaveBeenCalled()
    await wrapper.get(field('summary')).setValue('Shortcut commit')
    await wrapper.get(field('description')).trigger('keydown', { key: COMMIT_SHORTCUT.keys[0], ctrlKey: true })
    await flushPromises()
    expect(commands.createCommit).toHaveBeenCalledTimes(1)
    expect(wrapper.emitted('committed')).toHaveLength(1)
  })

  it('does not commit on a plain Enter in the description', async () => {
    const { wrapper } = composer()
    await flushPromises()
    await wrapper.get(field('summary')).setValue('Plain enter')
    await wrapper.get(field('description')).trigger('keydown', { key: 'Enter' })
    await flushPromises()
    expect(commands.createCommit).not.toHaveBeenCalled()
  })

  it('opens the fetch, pull and push panels from their shortcuts', async () => {
    setTestHostPlatform('macos')
    const { pinia } = setup()
    commands.listRemotes.mockResolvedValue({ status: 'ok', data: [] })
    const wrapper = mount(GcRepositoryCommands, { props: { inlineCommit: true }, attachTo: document.body, global: { plugins: [pinia] } })
    expect(REPOSITORY_COMMAND_SHORTCUTS.length).toBeGreaterThanOrEqual(MINIMUM_REMOTE_SHORTCUTS)
    for (const entry of REPOSITORY_COMMAND_SHORTCUTS) {
      window.dispatchEvent(new KeyboardEvent('keydown', {
        key: entry.shortcut.keys[0], code: entry.shortcut.code, metaKey: true,
        shiftKey: entry.shortcut.modifiers.includes('Shift'), altKey: entry.shortcut.modifiers.includes('Alt'), cancelable: true,
      }))
      await flushPromises()
      expect(wrapper.get(`[data-ui="repo.options.${entry.kind}"]`).attributes('aria-expanded')).toBe('true')
      wrapper.get('section.command-panel header button').element.dispatchEvent(new MouseEvent('click', { bubbles: true }))
      await flushPromises()
    }
  })
})
