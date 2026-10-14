import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick, type EffectScope } from 'vue'

import {
  persistSession,
  resetSessionPersistence,
  retrySessionPersistence,
  restoreSession,
  SESSION_READ_MAX_ATTEMPTS,
  sessionSnapshot,
  useSessionPersistence,
} from '@/composables/useSessionPersistence'
import { SETTINGS_COPY, SETTINGS_TOAST_KEYS } from '@/constants/settings'
import { MESSAGE_COPY } from '@/constants/messages'
import { localPullRequestSessionSurface } from '@/constants/localPullRequests'
import { useRepositoryStore } from '@/stores/repository'
import { useSettingsStore } from '@/stores/settings'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'

const commands = vi.hoisted(() => ({
  getWorkspaceSession: vi.fn(), saveWorkspaceSession: vi.fn(), getStoreIdentity: vi.fn(), getApplicationIdentity: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const PRESENT_REPO = '/Volumes/repos/next-git-gui'
const ABSENT_REPO = '/Volumes/repos/detached-drive'
const SESSION_TAB_POPULATION_FLOOR = 1
const session = {
  tabs: [
    { id: 'tab-1', title: 'next-git-gui', repositoryPath: PRESENT_REPO, surface: 'rebase' },
    { id: 'tab-2', title: 'detached-drive', repositoryPath: ABSENT_REPO, surface: 'conflicts' },
  ],
  activeTabId: 'tab-2',
}
let persistenceScope: EffectScope | null = null

function watchSession(): void {
  persistenceScope = effectScope()
  persistenceScope.run(useSessionPersistence)
}

afterEach(() => {
  persistenceScope?.stop()
  persistenceScope = null
})

function stubLoadRepository(failingPath: string | null): void {
  const repository = useRepositoryStore()
  vi.spyOn(repository, 'loadRepository').mockImplementation(async (repoPath: string) => {
    if (repoPath === failingPath) {
      repository.loadState = 'error'
      repository.error = { code: 'repo', message: 'no such directory' }
      return { status: 'unavailable', error: repository.error }
    }
    repository.loadState = 'ready'
    repository.error = null
    return { status: 'ready' }
  })
}

function enableRestore(): void {
  useSettingsStore().settings.general.restoreSessionOnLaunch = true
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  resetSessionPersistence()
  useSettingsStore().loaded = true
  commands.getWorkspaceSession.mockResolvedValue({ status: 'ok', data: session })
  commands.saveWorkspaceSession.mockResolvedValue({ status: 'ok', data: null })
  commands.getStoreIdentity.mockResolvedValue({ status: 'ok', data: null })
  commands.getApplicationIdentity.mockResolvedValue({ status: 'ok', data: null })
})

describe('session restore', () => {
  it('keeps persistence disarmed when settings could not be read', async () => {
    useSettingsStore().loaded = false
    watchSession()
    expect(await restoreSession()).toBe(false)
    useWorkspaceStore().openRepositoryTab(PRESENT_REPO)
    await nextTick()
    expect(commands.getWorkspaceSession).not.toHaveBeenCalled()
    expect(commands.saveWorkspaceSession).not.toHaveBeenCalled()
  })

  it('retains an unread session after bounded retries and supports an explicit restore retry', async () => {
    enableRestore()
    stubLoadRepository(null)
    commands.getWorkspaceSession.mockRejectedValue(new Error('corrupt record'))
    watchSession()
    expect(await restoreSession()).toBe(false)
    expect(commands.getWorkspaceSession).toHaveBeenCalledTimes(SESSION_READ_MAX_ATTEMPTS)
    useWorkspaceStore().openRepositoryTab('/Volumes/repos/new-work')
    await nextTick()
    expect(commands.saveWorkspaceSession).not.toHaveBeenCalled()
    expect(useToastStore().items.find(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRestore)?.message)
      .toBe(`${SETTINGS_COPY.sessionRestoreFailed} (${MESSAGE_COPY.repeated(SESSION_READ_MAX_ATTEMPTS)})`)
    commands.getWorkspaceSession.mockResolvedValue({ status: 'ok', data: session })
    expect(await retrySessionPersistence()).toBe(true)
    const paths = useWorkspaceStore().tabs.map(tab => tab.repoPath)
    expect(paths.length).toBeGreaterThan(session.tabs.length)
    expect(paths).toEqual(expect.arrayContaining(session.tabs.map(tab => tab.repositoryPath)))
    expect(useToastStore().items.some(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRestore)).toBe(false)
  })

  it('does not restore when the setting is off', async () => {
    expect(await restoreSession()).toBe(false)
    expect(commands.getWorkspaceSession).not.toHaveBeenCalled()
    expect(useWorkspaceStore().tabCount).toBe(0)
  })

  it('retries a Settings read without saving an empty session after restore is skipped', async () => {
    expect(await restoreSession()).toBe(false)
    commands.getWorkspaceSession.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'locked' } })
    const settings = useSettingsStore()
    await settings.loadIdentities()
    const readToast = useToastStore().items.find(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRead)
    expect(readToast?.message).toBe(SETTINGS_COPY.sessionReadFailed)
    if (readToast === undefined) throw new Error('Missing saved-session read toast')

    await useToastStore().act(readToast.id)

    expect(commands.getWorkspaceSession).toHaveBeenCalledTimes(2)
    expect(commands.saveWorkspaceSession).not.toHaveBeenCalled()
    expect(useToastStore().items.some(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRead)).toBe(false)
    expect(settings.savedWorkspaceTabCount).toBe(session.tabs.length)
  })

  it('restores every tab, its surface, and loads the stored active repository', async () => {
    enableRestore()
    stubLoadRepository(null)

    expect(await restoreSession()).toBe(true)

    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const active = workspace.repositoryTabFor(ABSENT_REPO)
    expect(workspace.tabCount).toBe(session.tabs.length)
    expect(workspace.activeTabId).toBe(active?.id)
    expect(shell.repositorySurface).toBe('conflicts')
    expect(shell.tabStates[workspace.repositoryTabFor(PRESENT_REPO)?.id ?? '']?.repositorySurface).toBe('rebase')
    expect(useRepositoryStore().loadRepository).toHaveBeenCalledWith(ABSENT_REPO, active?.id)
  })

  it('keeps restoration on its original workspace when the active Pinia changes during the read', async () => {
    const original = createPinia()
    setActivePinia(original)
    useSettingsStore(original).loaded = true
    enableRestore()
    stubLoadRepository(null)
    const pendingRead = { resolve: (_value: unknown): void => {} }
    commands.getWorkspaceSession.mockImplementationOnce(() => new Promise(resolve => { pendingRead.resolve = resolve }))
    const restoring = restoreSession()
    expect(commands.getWorkspaceSession).toHaveBeenCalledTimes(1)
    setActivePinia(createPinia())
    pendingRead.resolve({ status: 'ok', data: { ...session, activeTabId: 'tab-2' } })
    expect(await restoring).toBe(true)
    expect(session.tabs.length).toBeGreaterThanOrEqual(SESSION_TAB_POPULATION_FLOOR)
    expect(useWorkspaceStore(original).tabCount).toBe(session.tabs.length)
    expect(useWorkspaceStore(original).activeTab?.repoPath).toBe(ABSENT_REPO)
  })

  it('restores different surfaces to each tab when the first tab is active', async () => {
    enableRestore()
    stubLoadRepository(null)
    commands.getWorkspaceSession.mockResolvedValue({
      status: 'ok',
      data: { ...session, activeTabId: 'tab-1' },
    })

    expect(await restoreSession()).toBe(true)

    const workspace = useWorkspaceStore()
    const shell = useShellStore()
    const first = workspace.repositoryTabFor(PRESENT_REPO)
    const second = workspace.repositoryTabFor(ABSENT_REPO)
    expect(workspace.activeTabId).toBe(first?.id)
    expect(shell.repositorySurface).toBe('rebase')
    expect(shell.tabStates[second?.id ?? '']?.repositorySurface).toBe('conflicts')
  })

  it('retains a tab whose repository fails to load and surfaces the reason', async () => {
    enableRestore()
    stubLoadRepository(ABSENT_REPO)

    expect(await restoreSession()).toBe(true)

    const workspace = useWorkspaceStore()
    expect(workspace.tabCount).toBe(session.tabs.length)
    expect(workspace.repositoryTabFor(ABSENT_REPO)?.available).toBe(false)
    expect(useToastStore().items.find(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRestore)?.message)
      .toBe(SETTINGS_COPY.sessionRestoreFailed)
  })

  it('uses complete copy when a restored tab is unavailable', async () => {
    enableRestore()
    stubLoadRepository(ABSENT_REPO)

    await restoreSession()

    expect(useToastStore().items.find(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRestore)?.message)
      .toBe(SETTINGS_COPY.sessionRestoreFailed)
    expect(SETTINGS_COPY.sessionRestoreFailed).not.toMatch(/—\s*$/)
  })

  it('rejects an unknown stored surface instead of trusting the durable payload', async () => {
    enableRestore()
    stubLoadRepository(null)
    commands.getWorkspaceSession.mockResolvedValue({
      status: 'ok',
      data: { tabs: [{ id: 'tab-1', title: 'x', repositoryPath: PRESENT_REPO, surface: '../../etc' }], activeTabId: 'tab-1' },
    })

    expect(await restoreSession()).toBe(true)
    expect(useShellStore().repositorySurface).toBe('graph')
  })

  it('surfaces a rejected read instead of reporting a restored session', async () => {
    enableRestore()
    commands.getWorkspaceSession.mockRejectedValue(new Error('bridge closed'))

    expect(await restoreSession()).toBe(false)
    expect(useWorkspaceStore().tabCount).toBe(0)
    expect(useToastStore().items.find(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRestore)?.message)
      .toBe(`${SETTINGS_COPY.sessionRestoreFailed} (${MESSAGE_COPY.repeated(SESSION_READ_MAX_ATTEMPTS)})`)
  })

  it('keeps the cause of a rejected string while restoring the session', async () => {
    enableRestore()
    commands.getWorkspaceSession.mockRejectedValue('bridge closed')

    expect(await restoreSession()).toBe(false)
    expect(useMessagesStore().items.at(-1)).toMatchObject({ source: SETTINGS_COPY.sessionRestoreSource,
      text: SETTINGS_COPY.sessionRestoreFailed, detail: 'bridge closed' })
  })

  it('keeps the recovery action when Settings repeats a startup session failure', async () => {
    enableRestore()
    commands.getWorkspaceSession.mockRejectedValue(new Error('bridge closed'))

    await restoreSession()
    await useSettingsStore().loadIdentities()

    const sessionToasts = useToastStore().items.filter(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRestore)
    expect(sessionToasts).toHaveLength(1)
    expect(sessionToasts[0]?.message).toBe(`${SETTINGS_COPY.sessionRestoreFailed} (${MESSAGE_COPY.repeated(2)})`)
    expect(sessionToasts[0]?.action?.label).toBe(SETTINGS_COPY.retrySession)
    const readToasts = useToastStore().items.filter(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRead)
    expect(readToasts).toHaveLength(1)
    expect(readToasts[0]?.message).toBe(SETTINGS_COPY.sessionReadFailed)
    expect(readToasts[0]?.action?.label).toBe(SETTINGS_COPY.retrySessionRead)
  })

  it('dismisses the session failure toast after a successful recovery retry', async () => {
    enableRestore()
    stubLoadRepository(null)
    commands.getWorkspaceSession.mockRejectedValue(new Error('bridge closed'))
    expect(await restoreSession()).toBe(false)
    expect(useToastStore().items.some(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRestore)).toBe(true)

    commands.getWorkspaceSession.mockResolvedValue({ status: 'ok', data: session })
    expect(await retrySessionPersistence()).toBe(true)
    expect(useToastStore().items.some(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRestore)).toBe(false)
  })
})

describe('session persistence', () => {
  it('serializes the live tabs into the durable session payload', async () => {
    const workspace = useWorkspaceStore()
    const first = workspace.openRepositoryTab(PRESENT_REPO)

    expect(await persistSession()).toBe(true)

    const snapshot = sessionSnapshot()
    expect(snapshot.tabs.map((tab) => tab.repositoryPath)).toEqual([PRESENT_REPO])
    expect(snapshot.activeTabId).toBe(first)
    expect(commands.saveWorkspaceSession).toHaveBeenCalledWith(snapshot)
    expect(useSettingsStore().savedWorkspaceTabCount).toBe(1)
  })

  it('clears persistence and Settings read failures after a successful session write', async () => {
    const settings = useSettingsStore()
    settings.reportSessionError('save')
    settings.publishSessionReadFailure()
    useWorkspaceStore().openRepositoryTab(PRESENT_REPO)

    expect(await persistSession()).toBe(true)

    expect(useToastStore().items.some(toast => toast.key === SETTINGS_TOAST_KEYS.sessionSave)).toBe(false)
    expect(useToastStore().items.some(toast => toast.key === SETTINGS_TOAST_KEYS.sessionRead)).toBe(false)
  })

  it('surfaces a failed write instead of reporting a saved session', async () => {
    commands.saveWorkspaceSession.mockResolvedValue({ status: 'error', error: { code: 'store', message: 'disk full' } })
    useWorkspaceStore().openRepositoryTab(PRESENT_REPO)

    expect(await persistSession()).toBe(false)
    expect(useToastStore().items.find(toast => toast.key === SETTINGS_TOAST_KEYS.sessionSave)?.message)
      .toBe(SETTINGS_COPY.sessionSaveFailed)
    expect(useMessagesStore().items.at(-1)).toMatchObject({ source: SETTINGS_COPY.sessionSaveSource,
      text: SETTINGS_COPY.sessionSaveFailed, detail: 'disk full' })
  })

  it('surfaces a rejected write promise', async () => {
    commands.saveWorkspaceSession.mockRejectedValue(new Error('bridge closed'))
    useWorkspaceStore().openRepositoryTab(PRESENT_REPO)

    expect(await persistSession()).toBe(false)
    expect(useToastStore().items.find(toast => toast.key === SETTINGS_TOAST_KEYS.sessionSave)?.message)
      .toBe(SETTINGS_COPY.sessionSaveFailed)
    expect(useMessagesStore().items.at(-1)?.detail).toBe('bridge closed')
  })

  it('keeps the cause of a rejected string while saving the session', async () => {
    commands.saveWorkspaceSession.mockRejectedValue('disk full')
    useWorkspaceStore().openRepositoryTab(PRESENT_REPO)

    expect(await persistSession()).toBe(false)
    expect(useMessagesStore().items.at(-1)).toMatchObject({ source: SETTINGS_COPY.sessionSaveSource,
      text: SETTINGS_COPY.sessionSaveFailed, detail: 'disk full' })
  })

  it('collapses concurrent saves and writes the latest snapshot last', async () => {
    const workspace = useWorkspaceStore()
    const writes: unknown[] = []
    let release = (): void => undefined
    const gate = new Promise<void>((resolve) => { release = resolve })
    commands.saveWorkspaceSession.mockImplementation(async (payload: { tabs: unknown[] }) => {
      writes.push(payload.tabs.length)
      await gate
      return { status: 'ok', data: null }
    })

    workspace.openRepositoryTab(PRESENT_REPO)
    const first = persistSession()
    workspace.openRepositoryTab(ABSENT_REPO)
    const second = persistSession()
    release()

    expect(await first).toBe(true)
    expect(await second).toBe(true)
    expect(writes).toEqual([1, 2])
  })

  it('persists a moveTab reorder through the same tabs snapshot', async () => {
    const workspace = useWorkspaceStore()
    workspace.openRepositoryTab(PRESENT_REPO)
    const second = workspace.openRepositoryTab(ABSENT_REPO)

    expect(workspace.moveTab(second, 0)).toBe(true)
    expect(await persistSession()).toBe(true)

    const snapshot = sessionSnapshot()
    expect(snapshot.tabs.map((tab) => tab.repositoryPath)).toEqual([ABSENT_REPO, PRESENT_REPO])
    expect(commands.saveWorkspaceSession).toHaveBeenCalledWith(snapshot)
  })

  it('does not write a partial session before restoration has settled', async () => {
    enableRestore()
    stubLoadRepository(null)
    watchSession()

    useWorkspaceStore().openRepositoryTab(PRESENT_REPO)
    await nextTick()
    expect(commands.saveWorkspaceSession).not.toHaveBeenCalled()

    await restoreSession()
    useWorkspaceStore().openRepositoryTab('/Volumes/repos/late')
    await nextTick()
    await persistSession()

    const written = commands.saveWorkspaceSession.mock.calls.at(-1)?.[0]
    expect(written.tabs.map((tab: { repositoryPath: string }) => tab.repositoryPath)).toContain('/Volumes/repos/late')
  })
})

describe('mixed repository and review restoration', () => {
  it('round-trips a local review identity through the durable session fields', async () => {
    enableRestore()
    const localReviewId = 'local-review-1'
    const localReviewSurface = localPullRequestSessionSurface(localReviewId)
    commands.getWorkspaceSession.mockResolvedValue({ status: 'ok', data: {
      tabs: [{ id: 'local', title: 'Local review', repositoryPath: PRESENT_REPO,
        surface: localReviewSurface, review: null }], activeTabId: 'local',
    } })

    expect(await restoreSession()).toBe(true)
    const workspace = useWorkspaceStore()
    expect(workspace.tabs.length).toBeGreaterThanOrEqual(SESSION_TAB_POPULATION_FLOOR)
    expect(workspace.activeTab).toMatchObject({
      kind: 'review',
      reviewSource: 'local',
      repoPath: PRESENT_REPO,
      localReview: { repoPath: PRESENT_REPO, localPullRequestId: localReviewId },
    })
    expect(sessionSnapshot().tabs).toEqual([{
      id: workspace.activeTabId,
      title: 'Local review',
      repositoryPath: PRESENT_REPO,
      surface: localReviewSurface,
      review: null,
    }])
  })

  it('restores old repository records and missing-account review tabs without persisting runtime drafts', async () => {
    enableRestore()
    const context = { connectionId: 'missing-account', remoteId: '42', fullPath: 'owner/repo', number: 13 }
    commands.getWorkspaceSession.mockResolvedValue({ status: 'ok', data: {
      tabs: [{ id: 'old', title: 'repo', repositoryPath: PRESENT_REPO, surface: 'history' },
        { id: 'review', title: '#13', repositoryPath: null, surface: 'review', review: context }], activeTabId: 'review',
    } })
    expect(await restoreSession()).toBe(true)
    const workspace = useWorkspaceStore()
    expect(workspace.tabs).toHaveLength(2)
    expect(workspace.activeTab).toMatchObject({ kind: 'review', review: context, available: true })
    expect(workspace.activateTab(workspace.activeTabId ?? '')).toBe(true)
    const snapshot = sessionSnapshot()
    expect(snapshot.tabs[1].review).toEqual(context)
    expect(JSON.stringify(snapshot)).not.toContain('drafts')
  })
  it('does not overwrite a session with invalid both/neither contexts', async () => {
    enableRestore()
    commands.getWorkspaceSession.mockResolvedValue({ status: 'ok', data: {
      tabs: [{ id: 'invalid', title: 'invalid', repositoryPath: null, surface: 'history' }], activeTabId: 'invalid',
    } })
    expect(await restoreSession()).toBe(false)
    expect(useWorkspaceStore().tabs).toHaveLength(0)
    expect(commands.saveWorkspaceSession).not.toHaveBeenCalled()
  })
})
