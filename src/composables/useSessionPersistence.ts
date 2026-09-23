import { watch } from 'vue'

import { DEFAULT_REPOSITORY_SURFACE, REPOSITORY_SURFACES } from '@/constants/repositoryView'
import type { RepositorySurface } from '@/constants/repositoryView'
import {
  LOCAL_PULL_REQUEST_SESSION_PREFIX,
  localPullRequestIdFromSurface,
  localPullRequestSessionSurface,
} from '@/constants/localPullRequests'
import { SETTINGS_COPY } from '@/constants/settings'
import { useRepositoryStore } from '@/stores/repository'
import { useSettingsStore } from '@/stores/settings'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import type { TabId } from '@/stores/workspace'
import type { WorkspaceSession, WorkspaceTab } from '@/types/generated/bindings'
import { commands } from '@/types/generated/bindings'

export const SESSION_READ_MAX_ATTEMPTS = 2

let restoreSettled = false
let saveInFlight: Promise<boolean> | null = null
let savePending = false

function reasonText(reason: unknown): string {
  return reason instanceof Error ? reason.message : String(reason)
}

function knownSurface(value: string): RepositorySurface {
  const match = REPOSITORY_SURFACES.find((surface) => surface.id === value)
  return match === undefined ? DEFAULT_REPOSITORY_SURFACE : match.id
}

function surfaceFor(shell: ReturnType<typeof useShellStore>, tabId: TabId): RepositorySurface {
  if (shell.activeTabId === tabId) return shell.repositorySurface
  return shell.tabStates[tabId]?.repositorySurface ?? DEFAULT_REPOSITORY_SURFACE
}

export function sessionSnapshot(): WorkspaceSession {
  const workspace = useWorkspaceStore()
  const shell = useShellStore()
  const tabs: WorkspaceTab[] = workspace.tabs.map((tab) => ({
    id: tab.id,
    title: tab.label,
    repositoryPath: tab.repoPath,
    surface: tab.kind === 'review'
      ? tab.reviewSource === 'local'
        ? localPullRequestSessionSurface(tab.localReview.localPullRequestId)
        : 'review'
      : surfaceFor(shell, tab.id),
    review: tab.kind === 'review' && tab.reviewSource === 'provider' ? tab.review : null,
  }))
  return { tabs, activeTabId: workspace.activeTabId }
}

async function writeSession(): Promise<boolean> {
  const settings = useSettingsStore()
  try {
    const result = await commands.saveWorkspaceSession(sessionSnapshot())
    if (result.status === 'error') {
      settings.reportSessionError(`${SETTINGS_COPY.sessionSaveFailed} ${result.error.message}`)
      return false
    }
  } catch (reason: unknown) {
    settings.reportSessionError(`${SETTINGS_COPY.sessionSaveFailed} ${reasonText(reason)}`)
    return false
  }
  settings.clearSessionError()
  return true
}

async function drainSessionWrites(): Promise<boolean> {
  let outcome = false
  while (savePending) {
    savePending = false
    outcome = await writeSession()
  }
  saveInFlight = null
  return outcome
}

export function persistSession(): Promise<boolean> {
  savePending = true
  if (saveInFlight !== null) return saveInFlight
  saveInFlight = drainSessionWrites()
  return saveInFlight
}

async function readSession(): Promise<WorkspaceSession | null | undefined> {
  const settings = useSettingsStore()
  try {
    const result = await commands.getWorkspaceSession()
    if (result.status === 'error') {
      settings.reportSessionError(`${SETTINGS_COPY.sessionLoadFailed} ${result.error.message}`)
      return undefined
    }
    return result.data
  } catch (reason: unknown) {
    settings.reportSessionError(`${SETTINGS_COPY.sessionLoadFailed} ${reasonText(reason)}`)
    return undefined
  }
}

async function readSessionWithRetry(): Promise<WorkspaceSession | null | undefined> {
  let attempt = 0
  let outcome: WorkspaceSession | null | undefined
  while (attempt < SESSION_READ_MAX_ATTEMPTS) {
    outcome = await readSession()
    if (outcome !== undefined) return outcome
    attempt += 1
  }
  return outcome
}

async function activateRestoredTab(tabId: TabId, repositoryPath: string): Promise<void> {
  const workspace = useWorkspaceStore()
  const repository = useRepositoryStore()
  workspace.activateTab(tabId)
  await repository.loadRepository(repositoryPath, tabId)
  const available = repository.loadState !== 'error'
  workspace.setTabAvailability(tabId, available)
  if (available) return
  const settings = useSettingsStore()
  const detail = repository.error?.message ?? SETTINGS_COPY.sessionUnavailable
  settings.reportSessionError(`${SETTINGS_COPY.sessionTabUnavailable} ${repositoryPath}: ${detail}`)
}

export async function restoreSession(): Promise<boolean> {
  const settings = useSettingsStore()
  if (!settings.loaded) return false
  if (!settings.restoreSessionOnLaunch) {
    restoreSettled = true
    return false
  }
  const session = await readSessionWithRetry()
  if (session === undefined) return false
  settings.clearSessionError()
  if (session === null || session.tabs.length === 0) {
    restoreSettled = true
    return false
  }
  if (session.tabs.some((tab) => {
    const localReviewId = localPullRequestIdFromSurface(tab.surface)
    const hasRepository = tab.repositoryPath !== null && tab.repositoryPath !== undefined
    if (tab.surface.startsWith(LOCAL_PULL_REQUEST_SESSION_PREFIX)) {
      return localReviewId === null || !hasRepository || tab.review != null
    }
    return hasRepository === (tab.review != null)
  })) {
    settings.reportSessionError(`${SETTINGS_COPY.sessionLoadFailed} Invalid workspace tab context.`)
    return false
  }
  const workspace = useWorkspaceStore()
  const shell = useShellStore()
  const restored = new Map<string, TabId>()
  for (const tab of session.tabs) {
    let id: TabId
    const localReviewId = localPullRequestIdFromSurface(tab.surface)
    if (localReviewId !== null && tab.repositoryPath != null) {
      id = workspace.openLocalReviewTab({ repoPath: tab.repositoryPath, localPullRequestId: localReviewId }, tab.title)
    } else if (tab.review != null) id = workspace.openReviewTab(tab.review, tab.title)
    else if (tab.repositoryPath != null) id = workspace.openRepositoryTab(tab.repositoryPath)
    else return false
    restored.set(tab.id, id)
    shell.repositorySurface = knownSurface(tab.surface)
  }
  const firstTab = session.tabs[0]
  const stored = session.activeTabId === null ? undefined : restored.get(session.activeTabId)
  const target = stored ?? (firstTab === undefined ? undefined : restored.get(firstTab.id))
  if (target !== undefined) {
    const tab = workspace.tabFor(target)
    if (tab?.kind === 'repository') await activateRestoredTab(target, tab.repoPath)
    else if (tab?.kind === 'review') {
      workspace.activateTab(target)
      shell.navigate({ view: 'review', surface: shell.repositorySurface })
    }
  }
  restoreSettled = true
  return true
}

export async function retrySessionPersistence(): Promise<boolean> {
  if (restoreSettled) return persistSession()
  const settings = useSettingsStore()
  if (!settings.loaded) await settings.load()
  return restoreSession()
}

export function resetSessionPersistence(): void {
  restoreSettled = false
  saveInFlight = null
  savePending = false
}

export function useSessionPersistence(): void {
  const workspace = useWorkspaceStore()
  const shell = useShellStore()
  watch(
    () => [
      JSON.stringify(workspace.tabs.map(tab => [tab.id, tab.repoPath,
        tab.kind === 'review' ? [tab.review, tab.localReview] : null])),
      workspace.activeTabId,
      shell.repositorySurface,
    ],
    () => {
      if (!restoreSettled) return
      void persistSession()
    },
  )
}
