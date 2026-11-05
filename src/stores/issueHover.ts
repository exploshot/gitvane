import { defineStore } from 'pinia'
import { commands } from '@/api/ipcCommands'
import { getIssueTrackerPreview, warmIssueTrackerPreviews } from '@/api/issuePreview'
import { classifyProviderRepositoryError } from '@/composables/providerRepositoryErrors'
import { isRecord } from '@/composables/validation'
import { resolveRepositoryIssueProviderLink } from '@/composables/repositoryProviderLink'
import { sanitizeIssueBindings } from '@/composables/issueReferences'
import type { RepositoryProviderLink } from '@/composables/repositoryProviderLink'
import { bootstrapProviderAccounts } from '@/composables/useProviderAccountsBootstrap'
import type { IssueHoverOutcome, IssueHoverReference } from '@/composables/useIssueHovercard'
import { ISSUE_HOVER, ISSUE_HOVER_COPY, TRACKER_COLOR_CHANNEL_MAX, TRACKER_SUBTASK_COUNT_MAX } from '@/constants/issueHover'
import { ISSUE_RELATION_SOURCE_IDS, ISSUE_STATE_IDS, REPOSITORY_ISSUES_COPY, TRACKER_HOVER_LOOKUP_CONCURRENCY } from '@/constants/repositoryIssues'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import { useProvidersStore } from '@/stores/providers'
import type { ProviderRepository, RepositoryTrackerBinding, TrackerIssueOutcome, TrackerIssuePreview } from '@/types/generated/bindings'
import { ipcErrorCode, isNonFailureOperation, isTransientBusy } from '@/utils/ipcError'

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
const REPOSITORY_PROVIDER_FAILURE_OPERATIONS: ReadonlySet<string> = new Set(['hover', 'hover-facts', 'open', 'mapping'])
function sourceMessageKey(source: 'provider' | 'tracker', path: string | null,
  connectionId: string, operation: string, subject: string): string {
  return `issue-source:${JSON.stringify([source, path, connectionId, operation, subject])}`
}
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

function isProviderCheckPage(value: unknown): boolean {
  return isRecord(value) && Array.isArray(value.items)
    && value.items.every((check: unknown) => isRecord(check) && isText(check.status)
      && (check.conclusion === null || isText(check.conclusion)))
    && (value.nextCursor === null || isText(value.nextCursor))
    && isList(value.diagnostics, diagnostic => isRecord(diagnostic)
      && isText(diagnostic.runId) && isText(diagnostic.message))
}

const PROVIDER_REQUEST_STATES = new Set(['open', 'closed', 'merged', 'locked'])
const PROVIDER_REVIEW_DECISIONS = new Set(['approved', 'changesRequested', 'reviewRequired'])
const PROVIDER_REVIEW_DIAGNOSTICS = new Set(['files', 'comments', 'checks', 'statuses', 'approvals', 'tokenScope'])
const isProviderReviewDiagnostic = (value: unknown): boolean => isRecord(value)
  && isText(value.kind) && PROVIDER_REVIEW_DIAGNOSTICS.has(value.kind) && isText(value.message)

export const useIssueHoverStore = defineStore('issueHover', () => {
  const messages = useMessagesStore()
  const backgroundTasks = useBackgroundTasksStore()
  const mappingFailures = new Map<string, string>()
  const mappingFailureScope = (view: string, path: string | null, connectionId: string): string =>
    JSON.stringify([view, path, connectionId])
  const READ_SUPERSEDED = Symbol('issue-hover-read-superseded')
  async function retryBusyRead<T>(read: () => Promise<T>, failure: (value: T) => unknown,
    current: () => boolean): Promise<T> {
    for (;;) {
      if (!current()) throw READ_SUPERSEDED
      let value: T
      try {
        value = await read()
      } catch (reason: unknown) {
        if (!current()) throw READ_SUPERSEDED
        if (!isTransientBusy(reason)) throw reason
        await new Promise<void>(resolve => setTimeout(resolve, ISSUE_HOVER.delayMs))
        continue
      }
      if (!current()) throw READ_SUPERSEDED
      if (!isTransientBusy(failure(value))) return value
      await new Promise<void>(resolve => setTimeout(resolve, ISSUE_HOVER.delayMs))
    }
  }

  function sourceFailure(view: string, path: string | null, source: 'provider' | 'tracker',
    connectionId: string, detail: string, reason?: unknown, operation = 'read', subject = connectionId,
    retry?: () => Promise<void>, isCurrent?: () => boolean): void {
    if (isNonFailureOperation(reason) || isTransientBusy(reason)) return
    if (source === 'provider' && view === 'repository'
      && !REPOSITORY_PROVIDER_FAILURE_OPERATIONS.has(operation)) return
    const key = sourceMessageKey(source, path, connectionId, operation, subject)
    if (operation === 'mapping') mappingFailures.set(mappingFailureScope(view, path, connectionId), key)
    if (messages.items.some(item => item.key === key)) return
    messages.add({ key, failure: { kind: source === 'provider' ? 'issues' : 'tracker-issues',
      code: ipcErrorCode(reason), provider: source === 'tracker' ? connectionId : null, repository: path },
    severity: 'error', source: REPOSITORY_ISSUES_COPY.title,
    text: source === 'provider' ? REPOSITORY_ISSUES_COPY.loadFailed : REPOSITORY_ISSUES_COPY.trackerFailed,
    detail, action: retry === undefined ? undefined : { label: REPOSITORY_ISSUES_COPY.retryDetail,
      disabled: () => isCurrent?.() === false, run: retry } },
    { toast: false })
  }

  function dismissSource(view: string, path: string | null, source: 'provider' | 'tracker',
    connectionId: string, operation = 'read', subject = connectionId): void {
    if (source === 'provider' && view === 'repository'
      && !REPOSITORY_PROVIDER_FAILURE_OPERATIONS.has(operation)) return
    if (operation === 'mapping') mappingFailures.delete(mappingFailureScope(view, path, connectionId))
    messages.dismissKey(sourceMessageKey(source, path, connectionId, operation, subject))
  }

  async function resolveLink(path: string, view: string, isCurrent: () => boolean,
    retry?: () => Promise<void>): Promise<RepositoryProviderLink | null> {
    try {
      const link = await retryBusyRead(() => resolveRepositoryIssueProviderLink(path),
        value => value.kind === 'error' ? value : null, isCurrent)
      if (isCurrent() && link.kind === 'error' && link.publishedBy !== 'providers') {
        sourceFailure(view, path, 'provider', 'provider', REPOSITORY_ISSUES_COPY.providerUnavailable, link,
          'link', path, retry, isCurrent)
      }
      if (isCurrent() && link.kind === 'connected') dismissSource(view, path, 'provider', 'provider', 'link', path)
      return link
    } catch (reason: unknown) {
      if (isCurrent()) sourceFailure(view, path, 'provider', 'provider', REPOSITORY_ISSUES_COPY.providerUnavailable,
        reason, 'link', path, retry, isCurrent)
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
        sourceFailure(view, path, 'provider', connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable, error)
      }
      return false
    }
  }

  async function repositoryBindings(path: string, view: string, isCurrent: () => boolean,
    retry?: () => Promise<void>): Promise<RepositoryTrackerBinding[]> {
    try {
      const result = await retryBusyRead(() => commands.getIssueTrackerBindings(path, false),
        value => value.status === 'error' ? value.error : null, isCurrent)
      if (!isCurrent()) return []
      if (result.status === 'error') throw result.error
      const sanitized = sanitizeIssueBindings(result.data.bindings)
      if (sanitized.failure !== null || sanitized.bindings.some(binding => binding.repositoryPath !== path)) {
        throw new Error(REPOSITORY_ISSUES_COPY.invalidResponse)
      }
      for (const failure of result.data.lookupFailures) sourceFailure(view, path, 'tracker',
        failure.connectionId, REPOSITORY_ISSUES_COPY.connectionUnavailable, failure.reason, 'bindings', failure.projectKey)
      dismissSource(view, path, 'tracker', 'bindings', 'bindings', path)
      return sanitized.bindings
    } catch (reason: unknown) {
      if (isCurrent()) sourceFailure(view, path, 'tracker', 'bindings',
        REPOSITORY_ISSUES_COPY.connectionUnavailable, reason, 'bindings', path, retry, isCurrent)
      return []
    }
  }

  async function mapRepository(connectionId: string, fullPath: string, expectedRemoteId: ProviderRepository['remoteId'] | null,
    path: string | null, view: string, isCurrent: () => boolean,
    retry?: () => Promise<void>, retryAvailable?: () => boolean): Promise<ProviderRepository | null> {
    try {
      const result = await retryBusyRead(() => commands.mapProviderRepository(connectionId, fullPath, expectedRemoteId),
        value => value.status === 'error' ? value.error : null, isCurrent)
      if (!isCurrent()) return null
      if (result.status === 'error') {
        sourceFailure(view, path, 'provider', connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable,
          result.error, 'mapping', fullPath, retry, retryAvailable ?? isCurrent)
        return null
      }
      if (expectedRemoteId !== null && result.data.remoteId !== expectedRemoteId) {
        sourceFailure(view, path, 'provider', connectionId, REPOSITORY_ISSUES_COPY.unverifiedCandidate,
          undefined, 'mapping', fullPath, retry, retryAvailable ?? isCurrent)
        return null
      }
      if (result.data.connectionId !== connectionId || result.data.fullPath !== fullPath) {
        sourceFailure(view, path, 'provider', connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable,
          undefined, 'mapping', fullPath, retry, retryAvailable ?? isCurrent)
        return null
      }
      dismissSource(view, path, 'provider', connectionId, 'mapping', fullPath)
      return result.data
    } catch (error) {
      if (isCurrent()) {
        sourceFailure(view, path, 'provider', connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable,
          error, 'mapping', fullPath, retry, retryAvailable ?? isCurrent)
      }
      return null
    }
  }

  function outcome(path: string | null, context: string, value: IssueHoverOutcome | null,
    retry?: () => Promise<void>, view = 'repository'): void {
    if (value?.kind === 'unavailable') {
      const source = /^[#!]/.test(value.issueId) ? 'provider' : 'tracker'
      const mappingKey = mappingFailures.get(mappingFailureScope(view, path, value.connectionId))
      if (source === 'provider' && mappingKey !== undefined
        && messages.items.some(item => item.key === mappingKey)) return
      sourceFailure(view, path, source,
        value.connectionId, source === 'provider' ? REPOSITORY_ISSUES_COPY.providerUnavailable
          : REPOSITORY_ISSUES_COPY.connectionUnavailable, undefined, 'hover', value.issueId, retry)
      return
    }
    if (value !== null && value.kind !== 'notFound' && value.kind !== 'signInRequired'
      && value.kind !== 'pending') {
      const identity = value.kind === 'found' ? value.issue : value
      for (const kind of ['notFound', 'signInRequired']) {
        messages.dismissKey(`issue-outcome:${JSON.stringify([context, identity.connectionId, identity.issueId, kind])}`)
      }
    }
    if (value?.kind !== 'notFound' && value?.kind !== 'signInRequired') return
    const text = value.kind === 'notFound' ? ISSUE_HOVER_COPY.notFound : ISSUE_HOVER_COPY.signInRequired
    const key = `issue-outcome:${JSON.stringify([context, value.connectionId, value.issueId, value.kind])}`
    if (messages.items.some(item => item.key === key)) return
    messages.add({ key,
      severity: value.kind === 'notFound' ? 'warning' : 'error', source: REPOSITORY_ISSUES_COPY.title,
      text, detail: text, action: retry === undefined ? undefined : { label: REPOSITORY_ISSUES_COPY.retryDetail,
        run: retry } }, { toast: false })
  }

  async function lookup(reference: IssueHoverReference, target: ProviderRepository | null,
    path: string | null, signal: AbortSignal, isCurrent: () => boolean, view: string,
    retry?: () => Promise<void>, retryAvailable?: () => boolean, refresh = false): Promise<IssueHoverOutcome> {
    const referenceIdentity = { connectionId: reference.connectionId, issueId: reference.issueId }
    const fail = (source: 'provider' | 'tracker', connectionId: string, detail: string, reason?: unknown): void => {
      if (!signal.aborted && isCurrent()) sourceFailure(view, path, source, connectionId, detail,
        reason, 'hover', reference.issueId, retry, retryAvailable ?? isCurrent)
    }
    if (reference.issueId.startsWith('#') || reference.issueId.startsWith('!')) {
      if (target === null) {
        const mappingKey = mappingFailures.get(mappingFailureScope(view, path, reference.connectionId))
        if (mappingKey === undefined || !messages.items.some(item => item.key === mappingKey)) {
          fail('provider', reference.connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable)
        }
        return { kind: 'unavailable', ...referenceIdentity, reason: 'connectionUnavailable' }
      }
      const number = Number(reference.issueId.slice(1))
      if (!Number.isSafeInteger(number) || number < 1) {
        fail('provider', reference.connectionId, REPOSITORY_ISSUES_COPY.invalidResponse)
        return { kind: 'unavailable', ...referenceIdentity, reason: 'connectionUnavailable' }
      }
      try {
        const response = await retryBusyRead(
          () => useProvidersStore().getReference(target, number, reference.issueId.startsWith('!')),
          value => value.status === 'error' ? value.error : null,
          () => !signal.aborted && isCurrent())
        if (response.status === 'error') {
          if (isNonFailureOperation(response.error)) return { kind: 'pending', ...referenceIdentity }
          fail('provider', reference.connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable, response.error)
          return { kind: 'unavailable', ...referenceIdentity, reason: 'connectionUnavailable' }
        }
        const result = response.data
        if (!isRecord(result) || (result.kind !== 'issue' && result.kind !== 'pullRequest')) {
          fail('provider', reference.connectionId, REPOSITORY_ISSUES_COPY.invalidResponse)
          return { kind: 'unavailable', ...referenceIdentity, reason: 'connectionUnavailable' }
        }
        const valid = result.kind === 'issue'
          ? isRecord(result.issue) && result.issue.number === number && isText(result.issue.title)
          : isRecord(result.request) && result.request.number === number && isText(result.request.title)
            && isText(result.request.author) && isText(result.request.sourceBranch)
            && isText(result.request.targetBranch) && typeof result.request.draft === 'boolean'
            && isText(result.request.state) && PROVIDER_REQUEST_STATES.has(result.request.state)
            && (result.reviewDecision === null || isText(result.reviewDecision)
              && PROVIDER_REVIEW_DECISIONS.has(result.reviewDecision))
            && (result.checks === null || isProviderCheckPage(result.checks))
            && (result.statuses === null || isProviderCheckPage(result.statuses))
            && isList(result.diagnostics, isProviderReviewDiagnostic)
        if (!valid || reference.issueId.startsWith('!') && result.kind !== 'pullRequest') {
          fail('provider', reference.connectionId, REPOSITORY_ISSUES_COPY.invalidResponse)
          return { kind: 'unavailable', ...referenceIdentity, reason: 'invalidResponse' }
        }
        dismissSource(view, path, 'provider', reference.connectionId, 'hover', reference.issueId)
        if (result.kind === 'pullRequest' && (result.diagnostics.length > 0
          || (result.checks?.diagnostics.length ?? 0) > 0 || (result.statuses?.diagnostics.length ?? 0) > 0)) {
          sourceFailure(view, path, 'provider', reference.connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable,
            undefined, 'hover-facts', reference.issueId, retry, retryAvailable ?? isCurrent)
        } else dismissSource(view, path, 'provider', reference.connectionId, 'hover-facts', reference.issueId)
        return result.kind === 'issue' ? { kind: 'provider', ...referenceIdentity, issue: result.issue }
          : { ...result, ...referenceIdentity }
      } catch (reason: unknown) {
        if (reason === READ_SUPERSEDED || isNonFailureOperation(reason)) return { kind: 'pending', ...referenceIdentity }
        fail('provider', reference.connectionId, REPOSITORY_ISSUES_COPY.providerUnavailable, reason)
        return { kind: 'unavailable', ...referenceIdentity, reason: 'connectionUnavailable' }
      }
    }
    if (path === null) {
      fail('tracker', reference.connectionId, REPOSITORY_ISSUES_COPY.connectionUnavailable)
      return { kind: 'unavailable', ...referenceIdentity, reason: 'connectionUnavailable' }
    }
    const connectionIds = reference.connectionIds ?? [reference.connectionId]
    const results: PromiseSettledResult<Awaited<ReturnType<typeof getIssueTrackerPreview>>>[] = []
    for (let offset = 0; offset < connectionIds.length; offset += TRACKER_HOVER_LOOKUP_CONCURRENCY) {
      if (signal.aborted) break
      const batch = connectionIds.slice(offset, offset + TRACKER_HOVER_LOOKUP_CONCURRENCY)
      results.push(...await Promise.allSettled(batch.map(connectionId =>
        retryBusyRead(() => refresh
          ? getIssueTrackerPreview(path, connectionId, reference.issueId, signal, true)
          : getIssueTrackerPreview(path, connectionId, reference.issueId, signal),
          (value: unknown) => isRecord(value) && value.status === 'error' ? value.error : null,
          () => !signal.aborted && isCurrent()))))
    }
    const outcomes: TrackerIssueOutcome[] = []
    let failed = false
    let pending = false
    let invalidResponse = false
    for (const [index, result] of results.entries()) {
      const connectionId = connectionIds[index]
      if (connectionId === undefined) continue
      if (result.status === 'rejected') {
        if (result.reason === READ_SUPERSEDED || isNonFailureOperation(result.reason)) { pending = true; continue }
        failed = true
        fail('tracker', connectionId, REPOSITORY_ISSUES_COPY.connectionUnavailable, result.reason)
        continue
      }
      const response: unknown = result.value
      if (isRecord(response) && response.status === 'error') {
        if (isNonFailureOperation(response.error)) { pending = true; continue }
        failed = true
        fail('tracker', connectionId, REPOSITORY_ISSUES_COPY.connectionUnavailable, response.error)
        continue
      }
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
      } else if (outcome.kind === 'found') {
        outcomes.push(outcome)
        dismissSource(view, path, 'tracker', connectionId, 'hover', reference.issueId)
      } else if (outcome.kind === 'unavailable') {
        failed = true
        fail('tracker', connectionId, REPOSITORY_ISSUES_COPY.connectionUnavailable)
      } else if (outcome.kind === 'signInRequired') {
        outcomes.push(outcome)
        dismissSource(view, path, 'tracker', connectionId, 'hover', reference.issueId)
      } else {
        outcomes.push(outcome)
        dismissSource(view, path, 'tracker', connectionId, 'hover', reference.issueId)
      }
    }
    return combineTrackerOutcomes(reference, outcomes, failed, pending, invalidResponse)
  }

  function combineTrackerOutcomes(reference: IssueHoverReference, outcomes: readonly TrackerIssueOutcome[],
    failed = false, pending = false, invalidResponse = false): IssueHoverOutcome {
    const identity = { connectionId: reference.connectionId, issueId: reference.issueId }
    const hits = outcomes.flatMap(outcome => outcome.kind === 'found' ? [outcome.issue] : [])
    const signInConnectionId = outcomes.find(outcome => outcome.kind === 'signInRequired')?.connectionId ?? null
    const hasFailure = failed || outcomes.some(outcome => outcome.kind === 'unavailable')
    const [hit] = hits
    if (hits.length === 1 && hit !== undefined) return { kind: 'found', issue: hit }
    if (hits.length > 1) return { kind: 'sourcePicker', ...identity, sources: hits.map(issue => ({ issue,
      label: `${useIssueTrackerStore().connections.find(connection => connection.connectionId === issue.connectionId)?.label ?? issue.connectionId} · ${issue.connectionId}` })) }
    if (signInConnectionId !== null) return { kind: 'signInRequired', connectionId: signInConnectionId,
      issueId: reference.issueId }
    if (pending && !hasFailure) return { kind: 'pending', ...identity }
    return hasFailure ? { kind: 'unavailable', ...identity, reason: invalidResponse ? 'invalidResponse' : 'connectionUnavailable' }
      : { kind: 'notFound', ...identity }
  }

  async function warm(path: string, connectionId: string, issueIds: string[], requestId: string,
    isCurrent: () => boolean, view: string): Promise<TrackerIssueOutcome[] | null> {
    try {
      const outcomes: unknown = await retryBusyRead(() => warmIssueTrackerPreviews(path, connectionId, issueIds, requestId), () => null, isCurrent)
      if (!isCurrent()) return null
      if (!Array.isArray(outcomes) || outcomes.length !== issueIds.length || outcomes.some((outcome, index) => {
        if (!isTrackerIssueOutcome(outcome)) return true
        const identity = outcome.kind === 'found' ? outcome.issue : outcome
        return identity.connectionId !== connectionId || identity.issueId !== issueIds[index]
      })) throw new Error(REPOSITORY_ISSUES_COPY.invalidResponse)
      for (const outcome of outcomes as TrackerIssueOutcome[]) {
        const identity = outcome.kind === 'found' ? outcome.issue : outcome
        if (outcome.kind === 'unavailable') {
          sourceFailure(view, path, 'tracker', connectionId, REPOSITORY_ISSUES_COPY.connectionUnavailable,
            undefined, 'warm', outcome.issueId)
        } else dismissSource(view, path, 'tracker', connectionId, 'warm', identity.issueId)
      }
      if (isCurrent()) dismissSource(view, path, 'tracker', connectionId, 'warm', JSON.stringify(issueIds))
      return outcomes as TrackerIssueOutcome[]
    } catch (reason: unknown) {
      if (isCurrent()) {
        if (isNonFailureOperation(reason)) return null
        backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: path,
          subject: ISSUE_HOVER_COPY.prefetch, identityKey: JSON.stringify([connectionId, issueIds]) },
        REPOSITORY_ISSUES_COPY.connectionUnavailable, null, false, ipcErrorCode(reason))
        sourceFailure(view, path, 'tracker', connectionId, REPOSITORY_ISSUES_COPY.connectionUnavailable,
          reason, 'warm', JSON.stringify(issueIds),
          () => warm(path, connectionId, issueIds, crypto.randomUUID(), isCurrent, view).then(() => undefined), isCurrent)
      }
      return null
    }
  }

  async function open(reference: IssueHoverReference, providerIssue: boolean, pullRequest: boolean, target: ProviderRepository | null, path: string | null,
    view: string, isCurrent: () => boolean): Promise<void> {
    try {
      if (providerIssue) {
        if (target === null) return
        const number = Number(reference.issueId.slice(1))
        if (!Number.isSafeInteger(number) || number < 1) return
        const result = pullRequest
          ? await commands.openChangeRequestInBrowser(target.connectionId, target.remoteId, number)
          : await commands.openProviderIssueInBrowser(target, number)
        if (isCurrent() && result.status === 'error') sourceFailure(view, path, 'provider', reference.connectionId,
          REPOSITORY_ISSUES_COPY.providerUnavailable, result.error, 'open', reference.issueId,
          () => open(reference, providerIssue, pullRequest, target, path, view, isCurrent), isCurrent)
        else if (isCurrent()) dismissSource(view, path, 'provider', reference.connectionId, 'open', reference.issueId)
        return
      }
      if (path === null) return
      const result = await commands.openIssueTrackerIssue(path, reference.connectionId, reference.issueId)
      if (isCurrent() && result.status === 'error') sourceFailure(view, path, 'tracker', reference.connectionId,
        REPOSITORY_ISSUES_COPY.connectionUnavailable, result.error, 'open', reference.issueId,
        () => open(reference, providerIssue, pullRequest, target, path, view, isCurrent), isCurrent)
      else if (isCurrent()) dismissSource(view, path, 'tracker', reference.connectionId, 'open', reference.issueId)
    } catch (reason: unknown) {
      if (isCurrent()) sourceFailure(view, path, providerIssue ? 'provider' : 'tracker', reference.connectionId,
        providerIssue ? REPOSITORY_ISSUES_COPY.providerUnavailable : REPOSITORY_ISSUES_COPY.connectionUnavailable,
        reason, 'open', reference.issueId,
        () => open(reference, providerIssue, pullRequest, target, path, view, isCurrent), isCurrent)
    }
  }

  return { sourceFailure, ensureAccount, resolveLink, repositoryBindings, mapRepository, outcome, lookup, combineTrackerOutcomes, warm, open }
})
