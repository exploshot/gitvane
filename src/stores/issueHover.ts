import { defineStore } from 'pinia'
import { commands } from '@/api/ipcCommands'
import { getIssueTrackerPreview, warmIssueTrackerPreviews } from '@/api/issuePreview'
import { classifyProviderRepositoryError } from '@/composables/providerRepositoryErrors'
import { resolveRepositoryIssueProviderLink } from '@/composables/repositoryProviderLink'
import type { RepositoryProviderLink } from '@/composables/repositoryProviderLink'
import { bootstrapProviderAccounts } from '@/composables/useProviderAccountsBootstrap'
import type { IssueHoverOutcome, IssueHoverReference } from '@/composables/useIssueHovercard'
import { ISSUE_HOVER_COPY } from '@/constants/issueHover'
import { REPOSITORY_ISSUES_COPY, TRACKER_HOVER_LOOKUP_CONCURRENCY, trackerIssueToastKey } from '@/constants/repositoryIssues'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import { useProvidersStore } from '@/stores/providers'
import type { ProviderRepository, TrackerIssuePreview } from '@/types/generated/bindings'

export const useIssueHoverStore = defineStore('issueHover', () => {
  function sourceFailure(view: string, path: string | null, source: 'provider' | 'tracker',
    connectionId: string, detail: string): void {
    if (source === 'provider' && view === 'repository') return
    const key = source === 'tracker' && path !== null
      ? trackerIssueToastKey(path, connectionId) : `issue-source:${path}:${connectionId}`
    useMessagesStore().add({ key, failure: { kind: source === 'provider' ? 'issues' : 'tracker-issues',
      provider: source === 'tracker' ? connectionId : null, repository: path },
    severity: 'error', source: REPOSITORY_ISSUES_COPY.title,
    text: source === 'provider' ? REPOSITORY_ISSUES_COPY.loadFailed : REPOSITORY_ISSUES_COPY.trackerFailed,
    detail }, { toast: false })
  }

  async function resolveLink(path: string, view: string, isCurrent: () => boolean): Promise<RepositoryProviderLink | null> {
    try {
      const link = await resolveRepositoryIssueProviderLink(path)
      if (isCurrent() && link.kind === 'error' && link.publishedBy !== 'providers') {
        sourceFailure(view, path, 'provider', 'provider', REPOSITORY_ISSUES_COPY.providerUnavailable)
      }
      return link
    } catch {
      if (isCurrent()) sourceFailure(view, path, 'provider', 'provider', REPOSITORY_ISSUES_COPY.providerUnavailable)
      return null
    }
  }

  async function ensureAccount(connectionId: string, path: string | null,
    view: string, isCurrent: () => boolean): Promise<boolean> {
    try {
      await bootstrapProviderAccounts()
      return isCurrent() && useProvidersStore().accounts.some(account => account.connectionId === connectionId)
    } catch (error) {
      if (isCurrent() && classifyProviderRepositoryError(error) === 'error') {
        sourceFailure(view, path, 'provider', connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable)
      }
      return false
    }
  }

  async function mapRepository(connectionId: string, fullPath: string, expectedRemoteId: ProviderRepository['remoteId'] | null,
    path: string | null, view: string, isCurrent: () => boolean): Promise<ProviderRepository | null> {
    try {
      const result = await commands.mapProviderRepository(connectionId, fullPath)
      if (!isCurrent()) return null
      if (result.status === 'error') {
        if (classifyProviderRepositoryError(result.error) === 'error') {
          sourceFailure(view, path, 'provider', connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable)
        }
        return null
      }
      if (expectedRemoteId !== null && result.data.remoteId !== expectedRemoteId) return null
      if (result.data.connectionId !== connectionId || result.data.fullPath !== fullPath) {
        sourceFailure(view, path, 'provider', connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable)
        return null
      }
      return result.data
    } catch (error) {
      if (isCurrent() && classifyProviderRepositoryError(error) === 'error') {
        sourceFailure(view, path, 'provider', connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable)
      }
      return null
    }
  }

  function outcome(path: string | null, context: string, value: IssueHoverOutcome | null): void {
    if (value?.kind !== 'notFound' && value?.kind !== 'signInRequired') return
    useBackgroundTasksStore().warn({ kind: 'component-progress', repoPath: path,
      subject: ISSUE_HOVER_COPY.loading,
      identityKey: JSON.stringify([context, value.connectionId, value.issueId]) },
    value.kind === 'notFound' ? ISSUE_HOVER_COPY.notFound : ISSUE_HOVER_COPY.signInRequired)
  }

  async function lookup(reference: IssueHoverReference, target: ProviderRepository | null,
    path: string | null, signal: AbortSignal, isCurrent: () => boolean, view: string): Promise<IssueHoverOutcome> {
    const fail = (source: 'provider' | 'tracker', connectionId: string, detail: string): void => {
      if (!signal.aborted && isCurrent()) sourceFailure(view, path, source, connectionId, detail)
    }
    if (reference.issueId.startsWith('#')) {
      if (target === null) return { kind: 'unavailable', ...reference, reason: 'connectionUnavailable' }
      const number = Number(reference.issueId.slice(1))
      if (!Number.isSafeInteger(number) || number < 1) {
        fail('provider', reference.connectionId, REPOSITORY_ISSUES_COPY.invalidResponse)
        return { kind: 'unavailable', ...reference, reason: 'connectionUnavailable' }
      }
      try {
        const result = await useProvidersStore().getIssue(target, number)
        if (result.status === 'error') {
          fail('provider', reference.connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable)
          return { kind: 'unavailable', ...reference, reason: 'connectionUnavailable' }
        }
        if (result.data.number !== number) {
          fail('provider', reference.connectionId, REPOSITORY_ISSUES_COPY.invalidResponse)
          return { kind: 'unavailable', ...reference, reason: 'connectionUnavailable' }
        }
        return { kind: 'provider', ...reference, issue: result.data }
      } catch {
        fail('provider', reference.connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable)
        return { kind: 'unavailable', ...reference, reason: 'connectionUnavailable' }
      }
    }
    if (path === null) return { kind: 'unavailable', ...reference, reason: 'connectionUnavailable' }
    const connectionIds = reference.connectionIds ?? [reference.connectionId]
    const results: PromiseSettledResult<Awaited<ReturnType<typeof getIssueTrackerPreview>>>[] = []
    for (let offset = 0; offset < connectionIds.length; offset += TRACKER_HOVER_LOOKUP_CONCURRENCY) {
      if (signal.aborted) break
      const batch = connectionIds.slice(offset, offset + TRACKER_HOVER_LOOKUP_CONCURRENCY)
      results.push(...await Promise.allSettled(batch.map(connectionId =>
        getIssueTrackerPreview(path, connectionId, reference.issueId, signal))))
    }
    const hits: TrackerIssuePreview[] = []
    let failed = false
    for (const [index, result] of results.entries()) {
      const connectionId = connectionIds[index]
      if (connectionId === undefined) continue
      if (result.status === 'rejected') {
        failed = true
        fail('tracker', connectionId, REPOSITORY_ISSUES_COPY.connectionUnavailable)
        continue
      }
      const outcome = result.value.data
      const identity = outcome.kind === 'found' ? outcome.issue : outcome
      if (identity.connectionId !== connectionId || identity.issueId !== reference.issueId) {
        fail('tracker', connectionId, REPOSITORY_ISSUES_COPY.invalidResponse)
        failed = true
      } else if (outcome.kind === 'found') hits.push(outcome.issue)
      else if (outcome.kind === 'unavailable' || outcome.kind === 'signInRequired') {
        failed = true
        fail('tracker', connectionId, REPOSITORY_ISSUES_COPY.connectionUnavailable)
      }
    }
    const [hit] = hits
    if (hits.length === 1 && hit !== undefined) return { kind: 'found', issue: hit }
    if (hits.length > 1) return { kind: 'sourcePicker', ...reference, sources: hits.map(issue => ({ issue,
      label: `${useIssueTrackerStore().connections.find(connection => connection.connectionId === issue.connectionId)?.label ?? issue.connectionId} · ${issue.connectionId}` })) }
    return failed ? { kind: 'unavailable', ...reference, reason: 'connectionUnavailable' } : { kind: 'notFound', ...reference }
  }

  async function warm(path: string, connectionId: string, issueIds: string[], requestId: string,
    isCurrent: () => boolean, view: string): Promise<void> {
    try { await warmIssueTrackerPreviews(path, connectionId, issueIds, requestId) }
    catch {
      if (isCurrent()) {
        useBackgroundTasksStore().recordFailure({ kind: 'component-progress', repoPath: path,
          subject: ISSUE_HOVER_COPY.prefetch, identityKey: JSON.stringify([connectionId, issueIds]) },
        REPOSITORY_ISSUES_COPY.connectionUnavailable, null, false)
        sourceFailure(view, path, 'tracker', connectionId, REPOSITORY_ISSUES_COPY.connectionUnavailable)
      }
    }
  }

  async function open(reference: IssueHoverReference, providerIssue: boolean, target: ProviderRepository | null, path: string | null,
    view: string, isCurrent: () => boolean): Promise<void> {
    try {
      if (providerIssue) {
        if (target === null) return
        const number = Number(reference.issueId.slice(1))
        if (!Number.isSafeInteger(number) || number < 1) return
        const result = await commands.openProviderIssueInBrowser(target, number)
        if (isCurrent() && result.status === 'error') sourceFailure(view, path, 'provider', reference.connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable)
        return
      }
      if (path === null) return
      const result = await commands.openIssueTrackerIssue(path, reference.connectionId, reference.issueId)
      if (isCurrent() && result.status === 'error') sourceFailure(view, path, 'tracker', reference.connectionId, REPOSITORY_ISSUES_COPY.connectionUnavailable)
    } catch {
      if (isCurrent()) sourceFailure(view, path, providerIssue ? 'provider' : 'tracker', reference.connectionId,
        providerIssue ? REPOSITORY_ISSUES_COPY.providerUnavailable : REPOSITORY_ISSUES_COPY.connectionUnavailable)
    }
  }

  return { sourceFailure, ensureAccount, resolveLink, mapRepository, outcome, lookup, warm, open }
})
