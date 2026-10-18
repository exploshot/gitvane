import { defineStore } from 'pinia'
import { commands } from '@/api/ipcCommands'
import { getIssueTrackerPreview, warmIssueTrackerPreviews } from '@/api/issuePreview'
import { classifyProviderRepositoryError } from '@/composables/providerRepositoryErrors'
import { isRecord } from '@/composables/validation'
import { resolveRepositoryIssueProviderLink } from '@/composables/repositoryProviderLink'
import type { RepositoryProviderLink } from '@/composables/repositoryProviderLink'
import { bootstrapProviderAccounts } from '@/composables/useProviderAccountsBootstrap'
import type { IssueHoverOutcome, IssueHoverReference } from '@/composables/useIssueHovercard'
import { ISSUE_HOVER_COPY, TRACKER_COLOR_CHANNEL_MAX, TRACKER_SUBTASK_COUNT_MAX } from '@/constants/issueHover'
import { ISSUE_RELATION_SOURCE_IDS, ISSUE_STATE_IDS, REPOSITORY_ISSUES_COPY, TRACKER_HOVER_LOOKUP_CONCURRENCY, trackerIssueToastKey } from '@/constants/repositoryIssues'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import { useProvidersStore } from '@/stores/providers'
import type { ProviderRepository, TrackerIssueOutcome, TrackerIssuePreview } from '@/types/generated/bindings'

const isText = (value: unknown): value is string => typeof value === 'string'
const isInteger = (value: unknown): value is number => typeof value === 'number' && Number.isSafeInteger(value)
const isUnsignedInteger = (value: unknown): value is number => isInteger(value) && value >= 0
const isSubtaskCount = (value: unknown): boolean => isUnsignedInteger(value) && value <= TRACKER_SUBTASK_COUNT_MAX
const isNullableText = (value: unknown): boolean => value === null || isText(value)
const isNullableInteger = (value: unknown): boolean => value === null || isInteger(value)
const isNullableUnsignedInteger = (value: unknown): boolean => value === null || isUnsignedInteger(value)
const isList = (value: unknown, valid: (item: unknown) => boolean): boolean => Array.isArray(value) && value.every(valid)
const isAsset = (value: unknown): boolean => isRecord(value) && isText(value.assetId)
const isNullableAsset = (value: unknown): boolean => value === null || isAsset(value)
const isColor = (value: unknown): boolean => isRecord(value) && [value.red, value.green, value.blue].every(
  channel => isInteger(channel) && channel >= 0 && channel <= TRACKER_COLOR_CHANNEL_MAX)
const isField = (value: unknown): boolean => isRecord(value) && isText(value.name)
  && (value.color === null || isColor(value.color))
const isNullableField = (value: unknown): boolean => value === null || isField(value)
const isAssignee = (value: unknown): boolean => isRecord(value) && isText(value.login)
  && isNullableText(value.name) && isNullableAsset(value.avatar)
const isNullableAssignee = (value: unknown): boolean => value === null || isAssignee(value)
const isLinkedIssue = (value: unknown): boolean => isRecord(value) && isText(value.issueId)
  && isText(value.summary) && isText(value.linkType) && isNullableField(value.state)
  && isNullableInteger(value.resolvedAtMillis)
const isComment = (value: unknown): boolean => isRecord(value) && isText(value.body)
  && isNullableText(value.author) && isInteger(value.createdAtMillis)
const isRelation = (value: unknown): boolean => isRecord(value)
  && Object.values(ISSUE_RELATION_SOURCE_IDS).some(source => source === value.source)
  && isText(value.id) && isText(value.title) && isText(value.relationship)
  && isNullableText(value.webUrl)
const isNullableList = (value: unknown, valid: (item: unknown) => boolean): boolean => value === null || isList(value, valid)
const isDetails = (value: unknown): boolean => value === undefined || value === null || isRecord(value)
  && isNullableText(value.description) && isNullableList(value.comments, isComment)
  && isNullableList(value.linkedIssues, isRelation) && isNullableList(value.linkedPullRequests, isRelation)
  && (value.partial === undefined || typeof value.partial === 'boolean')
const isPreview = (value: unknown): boolean => isRecord(value)
  && isText(value.connectionId) && isText(value.issueId) && isText(value.summary)
  && isRecord(value.project) && isText(value.project.key) && isText(value.project.name)
  && isNullableAsset(value.project.icon) && isNullableField(value.issueType)
  && isNullableField(value.state) && isNullableField(value.priority)
  && Object.values(ISSUE_STATE_IDS).some(state => state === value.stateCategory)
  && isList(value.assignees, isAssignee) && isList(value.labels, isText)
  && isNullableInteger(value.dueDateMillis) && isNullableInteger(value.resolvedAtMillis)
  && isNullableText(value.descriptionExcerpt) && isNullableAssignee(value.reporter)
  && isNullableInteger(value.createdAtMillis) && isNullableInteger(value.updatedAtMillis)
  && isList(value.linkedIssues, isLinkedIssue)
  && (value.subtaskProgress === null || isRecord(value.subtaskProgress)
    && isSubtaskCount(value.subtaskProgress.resolved) && isSubtaskCount(value.subtaskProgress.total))
  && isNullableUnsignedInteger(value.estimateMinutes) && isNullableUnsignedInteger(value.spentMinutes)
  && isNullableUnsignedInteger(value.commentCount)
  && (value.latestComment === null || isRecord(value.latestComment)
    && isNullableAssignee(value.latestComment.author) && isInteger(value.latestComment.createdAtMillis))
  && isDetails(value.details)
const isUnavailableReason = (value: unknown): boolean => isText(value)
  && ['connectionUnavailable', 'permissionDenied', 'network', 'invalidResponse'].includes(value)
  || isRecord(value) && (isRecord(value.rateLimited)
    && isUnsignedInteger(value.rateLimited.retryAfterSeconds)
    || isRecord(value.invalidResponseField) && isText(value.invalidResponseField.fieldPath))

function isTrackerIssueOutcome(value: unknown): value is TrackerIssueOutcome {
  if (!isRecord(value)) return false
  if (value.kind === 'found') return isPreview(value.issue)
  if (value.kind !== 'notFound' && value.kind !== 'signInRequired' && value.kind !== 'unavailable') return false
  return isText(value.connectionId) && isText(value.issueId)
    && (value.kind !== 'unavailable' || isUnavailableReason(value.reason))
}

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
    let invalidResponse = false
    for (const [index, result] of results.entries()) {
      const connectionId = connectionIds[index]
      if (connectionId === undefined) continue
      if (result.status === 'rejected') {
        failed = true
        fail('tracker', connectionId, REPOSITORY_ISSUES_COPY.connectionUnavailable)
        continue
      }
      const response: unknown = result.value
      if (!isRecord(response) || response.status !== 'ok' || !isTrackerIssueOutcome(response.data)) {
        failed = true
        invalidResponse = true
        fail('tracker', connectionId, REPOSITORY_ISSUES_COPY.invalidResponse)
        continue
      }
      const outcome = response.data
      const identity = outcome.kind === 'found' ? outcome.issue : outcome
      if (identity.connectionId !== connectionId || identity.issueId !== reference.issueId) {
        fail('tracker', connectionId, REPOSITORY_ISSUES_COPY.invalidResponse)
        failed = true
        invalidResponse = true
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
    return failed ? { kind: 'unavailable', ...reference, reason: invalidResponse ? 'invalidResponse' : 'connectionUnavailable' }
      : { kind: 'notFound', ...reference }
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
