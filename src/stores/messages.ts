import { defineStore } from 'pinia'
import { computed, ref, toRaw } from 'vue'
import { MESSAGE_CLIPBOARD_FAILURE_KEY, MESSAGE_COPY, MESSAGE_DEDUPE_WINDOW_MS, MESSAGE_LIMIT } from '@/constants/messages'
import type { BackgroundTaskKind } from '@/constants/backgroundTasks'
import { TOAST_COPY, useToastStore, type ToastInput } from '@/stores/toasts'
import { isNonFailureOperation } from '@/utils/ipcError'
import { isRetryableTransient } from '@/utils/transientErrors'
import type { IndexedHistoryError } from '@/types/indexedHistory'

export type MessageSeverity = 'error' | 'warning' | 'info'
export type MessageOperationKind = BackgroundTaskKind
  | 'message' | 'toast' | 'repository-open' | 'repository-provider-link' | 'remote-connect' | 'remote-disconnect' | 'agent-run' | 'agent-bus-delivery' | 'review-analysis' | 'review-ownership' | 'review-draft-submit' | 'provider-check' | 'stack-submission' | 'stack-submission-preview' | 'stack-discovery' | 'stack-import' | 'stack-restore' | 'stack-projection' | 'stack-branch-summary' | 'stack-reconciliation' | 'saved-pr-view' | 'rebase-recovery' | 'branch-integration-recovery' | 'submodule-inspection' | 'provider-account' | 'worktree-inspection' | 'pr-inbox-ranking' | 'pr-inbox-load' | 'pr-inbox-status-refresh' | 'pr-inbox-sync' | 'pr-inbox-account' | 'pr-fact-refresh' | 'dependency-insight' | 'dependency-corpus' | 'dependency-popover' | 'history-purge'
export interface MessageIdentity { kind: MessageOperationKind; subject: string }
export interface MessageFailure { kind: string; code?: string; provider?: string | null; repository?: string | null }
export interface MessageInput {
  key: string
  identity?: MessageIdentity
  failure?: MessageFailure
  severity: MessageSeverity
  source: string
  text: string
  detail?: string
  action?: ToastInput['action']
  onDismiss?: () => void
}
export interface MessageOwner {
  key: string
  identities: readonly MessageIdentity[]
  failureKinds: readonly string[]
  input: MessageInput
  count: number
  timestamp: number
}
export interface Message extends MessageInput {
  identity: MessageIdentity
  ownerKey: string
  owners: readonly MessageOwner[]
  id: number
  count: number
  timestamp: number
  read: boolean
  busy: boolean
}
export interface MessageRow { item: Message; members: Message[]; count: number }
export interface IndexedRangeFailure {
  repo: string
  key: string
  snapshot: string
  first: number
  count: number
  message: string
  ipc: IndexedHistoryError | null
  attempts: number
  failureId: number | null
}

function failureIdentity(input: MessageInput): MessageIdentity {
  if (input.identity !== undefined) return input.identity
  const text = input.text.trim().replace(/\s+/g, ' ').toLocaleLowerCase()
  if (input.failure !== undefined) return { kind: 'message', subject: JSON.stringify([
    input.failure.kind, input.key, input.failure.provider ?? null, input.failure.repository ?? null,
  ]) }
  if (input.severity === 'error') return { kind: 'message', subject: input.key }
  return { kind: 'message', subject: JSON.stringify([input.severity, text]) }
}

function sameIdentity(left: MessageIdentity, right: MessageIdentity): boolean {
  return left.kind === right.kind && left.subject === right.subject
}

function withOwner(owners: readonly MessageOwner[], input: MessageInput, identity: MessageIdentity,
  timestamp: number): MessageOwner[] {
  const kinds = input.failure === undefined ? [] : [input.failure.kind]
  const existing = owners.find(owner => owner.key === input.key)
  if (existing === undefined) return [...owners, { key: input.key, identities: [identity], failureKinds: kinds,
    input, count: 1, timestamp }]
  const updated = {
    key: input.key,
    identities: existing.identities.some(known => sameIdentity(known, identity))
      ? existing.identities : [...existing.identities, identity],
    failureKinds: [...new Set([...existing.failureKinds, ...kinds])],
    input,
    count: existing.count + 1,
    timestamp,
  }
  return owners.map(owner => owner === existing ? updated : owner)
}

function sameFailureScope(previous: Message, input: MessageInput): boolean {
  if (previous.failure === undefined || input.failure === undefined) {
    return previous.failure === undefined && input.failure === undefined
  }
  return previous.failure.kind === input.failure.kind
    && previous.failure.provider === input.failure.provider
    && previous.failure.repository === input.failure.repository
}

function sameCodedFailure(previous: Message, input: MessageInput): boolean {
  if (input.failure === undefined || previous.failure === undefined || input.failure.code === undefined
    || previous.failure.code !== input.failure.code
    || previous.source !== input.source || previous.failure.provider !== input.failure.provider
    || previous.failure.repository !== input.failure.repository) return false
  if (input.failure.kind === 'worktree-inspection') return previous.failure.kind === input.failure.kind
    && input.identity === undefined && previous.identity.kind === 'message'
    && previous.action === undefined && input.action === undefined
  if (previous.action !== undefined || input.action !== undefined) return false
  return (input.failure.kind === 'component-progress' && previous.failure.kind === 'issues')
    || (input.failure.kind === 'issues' && previous.failure.kind === 'component-progress')
}

function sameMessageAction(previous: MessageInput['action'], incoming: MessageInput['action']): boolean {
  if (previous?.label !== incoming?.label) return false
  if ((previous?.disabled?.() ?? false) !== (incoming?.disabled?.() ?? false)) return false
  if (previous?.identity !== undefined || incoming?.identity !== undefined) {
    return previous?.identity !== undefined && previous.identity === incoming?.identity
  }
  return previous?.run === incoming?.run && previous?.disabled === incoming?.disabled
}

function sameOperationAction(previous: MessageInput['action'], incoming: MessageInput['action']): boolean {
  if (previous?.label !== incoming?.label) return false
  if (previous?.identity !== undefined || incoming?.identity !== undefined) {
    return previous?.identity !== undefined && previous.identity === incoming?.identity
  }
  return previous?.run === incoming?.run
}

export function groupMessageRows(items: Message[]): MessageRow[] {
  const grouped: MessageRow[] = []
  for (const item of [...items].reverse()) {
    const row = grouped.find(candidate => candidate.item.severity === item.severity
      && candidate.item.source === item.source && candidate.item.text === item.text
      && candidate.item.detail === item.detail
      && candidate.item.failure?.kind === item.failure?.kind
      && sameMessageAction(candidate.item.action, item.action)
      && candidate.item.failure?.provider === item.failure?.provider
      && candidate.item.failure?.repository === item.failure?.repository
      && (item.failure?.kind !== 'worktree-inspection'
        || candidate.item.identity.kind === item.identity.kind && candidate.item.identity.subject === item.identity.subject
        || item.action !== undefined && candidate.item.action !== undefined)
      && candidate.item.timestamp - item.timestamp < MESSAGE_DEDUPE_WINDOW_MS)
    if (row === undefined) grouped.push({ item, members: [item], count: item.count })
    else { row.members.push(item); row.count += item.count }
  }
  return grouped
}

export const useMessagesStore = defineStore('messages', () => {
  const items = ref<Message[]>([])
  const sequence = ref(0)
  const toasts = useToastStore()
  const indexedRanges = new Map<string, IndexedRangeFailure>()
  const indexedRangeRetryOwners = new Map<string, Map<symbol, (key: string) => void>>()
  const indexedHistoryRetryOwners = new Map<string, Map<symbol, (code?: string) => void>>()
  function rangeIdentity(repo: string, key: string): string {
    return JSON.stringify([repo, null, key])
  }
  function indexedRangeFailures(repo: string): IndexedRangeFailure[] {
    for (const [identity, range] of indexedRanges) {
      if (!items.value.some(item => item.identity.kind === 'indexing'
        && item.identity.subject === rangeIdentity(range.repo, range.key))) indexedRanges.delete(identity)
    }
    return [...indexedRanges.values()].filter(range => range.repo === repo)
  }
  function indexedRangeFailure(repo: string, key: string): IndexedRangeFailure | undefined {
    return indexedRangeFailures(repo).find(range => range.key === key)
  }
  function rememberIndexedRangeFailure(failure: IndexedRangeFailure): void {
    indexedRanges.set(rangeIdentity(failure.repo, failure.key), failure)
  }
  function resolveIndexedRangeFailure(repo: string, key: string): void {
    indexedRanges.delete(rangeIdentity(repo, key))
  }
  function registerIndexedRangeRetry(repo: string, owner: symbol, retry: (key: string) => void): void {
    const owners = indexedRangeRetryOwners.get(repo) ?? new Map<symbol, (key: string) => void>()
    owners.set(owner, retry)
    indexedRangeRetryOwners.set(repo, owners)
  }
  function unregisterIndexedRangeRetry(repo: string, owner: symbol): void {
    const owners = indexedRangeRetryOwners.get(repo)
    owners?.delete(owner)
    if (owners?.size === 0) indexedRangeRetryOwners.delete(repo)
  }
  function canRetryIndexedRange(repo: string, key: string): boolean {
    return indexedRangeFailure(repo, key) !== undefined && (indexedRangeRetryOwners.get(repo)?.size ?? 0) > 0
  }
  function retryIndexedRange(repo: string, key: string): void {
    if (!canRetryIndexedRange(repo, key)) return
    const owners = indexedRangeRetryOwners.get(repo)
    const retry = owners === undefined ? undefined : [...owners.values()].at(-1)
    retry?.(key)
  }
  function registerIndexedHistoryRetry(repo: string, owner: symbol, retry: (code?: string) => void): void {
    const owners = indexedHistoryRetryOwners.get(repo) ?? new Map<symbol, (code?: string) => void>()
    owners.set(owner, retry)
    indexedHistoryRetryOwners.set(repo, owners)
  }
  function unregisterIndexedHistoryRetry(repo: string, owner: symbol): void {
    const owners = indexedHistoryRetryOwners.get(repo)
    owners?.delete(owner)
    if (owners?.size === 0) indexedHistoryRetryOwners.delete(repo)
  }
  function canRetryIndexedHistory(repo: string): boolean {
    return (indexedHistoryRetryOwners.get(repo)?.size ?? 0) > 0
  }
  function retryIndexedHistory(repo: string, code?: string): void {
    const owners = indexedHistoryRetryOwners.get(repo)
    const retry = owners === undefined ? undefined : [...owners.values()].at(-1)
    retry?.(code)
  }
  const unread = computed(() => {
    const rows = groupMessageRows(items.value).filter(row => row.members.some(item => !item.read))
    return {
      error: rows.filter(row => row.item.severity === 'error').length,
      warning: rows.filter(row => row.item.severity === 'warning').length,
      info: rows.filter(row => row.item.severity === 'info').length,
    }
  })

  function add(rawInput: MessageInput, options: {
    toast?: boolean; update?: boolean; renewExact?: boolean; replace?: boolean; continueExact?: boolean;
    exhaustedTransient?: boolean; stable?: boolean
  } = {}): number {
    const input = rawInput.detail === rawInput.text ? { ...rawInput, detail: undefined } : rawInput
    if (isNonFailureOperation(input.failure)
      || isRetryableTransient(input.failure) && options.exhaustedTransient !== true) return 0
    const timestamp = Date.now()
    const identity = failureIdentity(input)
    const scoped = input.identity !== undefined || input.failure !== undefined || input.severity === 'error'
    const previous = [...items.value].reverse().find(item => {
      const coded = sameCodedFailure(item, input)
      return (coded || (scoped
        ? (item.identity.kind === identity.kind && item.identity.subject === identity.subject
            && sameFailureScope(item, input))
          || (input.identity === undefined && input.failure === undefined && item.ownerKey === input.key)
        : item.ownerKey === input.key))
        && timestamp >= item.timestamp
        && (coded || options.continueExact || options.stable
        || timestamp - item.timestamp < MESSAGE_DEDUPE_WINDOW_MS)
        && item.severity === input.severity
        && item.source === input.source
        && (options.replace || options.stable || coded || item.text === input.text)
        && (options.update || options.renewExact || options.replace || options.continueExact || options.stable
          ? sameOperationAction(item.action, input.action)
          : sameMessageAction(item.action, input.action))
    })
    if (previous !== undefined) {
      if (options.stable !== true) {
        previous.count += 1
        previous.read = false
      }
      previous.timestamp = timestamp
      previous.text = input.text
      previous.detail = input.detail
      previous.failure = input.failure
      previous.action = input.action
      previous.onDismiss = input.onDismiss
      previous.owners = withOwner(previous.owners, input, identity, timestamp)
      previous.identity = identity
      items.value = [...items.value.filter(item => item.id !== previous.id), previous]
      if (options.stable === true) {
        const shown = toasts.items.find(entry => entry.key === previous.key)
        if (shown !== undefined) toasts.update({ ...shown, message: input.text, details: input.detail })
      } else if (options.toast !== false) {
        const toast = { key: previous.key, kind: input.severity === 'info' ? 'success' as const : input.severity,
          message: `${input.text} (${MESSAGE_COPY.repeated(previous.count)})`, details: input.detail, action: previous.action,
          journaled: true }
        toasts.show(toast)
      } else toasts.remove(previous.key)
      return previous.id
    }
    const id = ++sequence.value
    const key = scoped && items.value.some(item => item.key === input.key)
      ? JSON.stringify([input.key, identity.kind, identity.subject, input.failure?.provider ?? null,
        input.failure?.repository ?? null, id]) : input.key
    const next = [...items.value, { ...input, key, ownerKey: input.key, identity,
      owners: withOwner([], input, identity, timestamp),
      id, count: 1, timestamp, read: false, busy: false }]
    const notices = next.filter(item => item.severity !== 'error' && item.failure === undefined
      && item.action === undefined)
    const excess = Math.max(0, notices.length - MESSAGE_LIMIT)
    const obsolete = new Set(notices.slice(0, excess).map(item => item.id))
    items.value = next.filter(item => !obsolete.has(item.id))
    if (options.toast !== false) toasts.show({ key, kind: input.severity === 'info' ? 'success' : input.severity,
      message: input.text, details: input.detail, action: input.action, journaled: true })
    return id
  }
  function markRead(): void { for (const item of items.value) item.read = true }
  function dismiss(id: number): void {
    const item = items.value.find(message => message.id === id)
    if (item === undefined) return
    item.onDismiss?.()
    items.value = items.value.filter(message => message.id !== id)
    toasts.remove(item.key)
  }
  function releaseOwners(item: Message, recovered: (owner: MessageOwner) => boolean): boolean {
    const remaining = item.owners.filter(owner => !recovered(owner))
    if (remaining.length === 0) return true
    item.owners = remaining
    const latest = remaining.at(-1)
    if (latest === undefined) return false
    item.ownerKey = latest.key
    const identity = latest.identities.at(-1)
    if (identity !== undefined) item.identity = identity
    item.count = remaining.reduce((total, owner) => total + owner.count, 0)
    item.timestamp = latest.timestamp
    item.text = latest.input.text
    item.detail = latest.input.detail
    item.failure = latest.input.failure
    item.action = latest.input.action
    item.onDismiss = latest.input.onDismiss
    const toast = toasts.items.find(entry => entry.key === item.key)
    if (toast !== undefined) toasts.update({ ...toast,
      message: item.count === 1 ? item.text : `${item.text} (${MESSAGE_COPY.repeated(item.count)})`,
      details: item.detail, action: item.action })
    return false
  }
  function dropMessages(removed: readonly Message[]): void {
    if (removed.length === 0) return
    items.value = items.value.filter(item => !removed.includes(item))
    for (const item of removed) toasts.remove(item.key)
  }
  function dismissKey(key: string): void {
    dropMessages(items.value.filter(item => item.owners.some(owner => owner.key === key)
      && releaseOwners(item, owner => owner.key === key)))
    if (!items.value.some(item => item.key === key)) toasts.remove(key)
  }
  function retireAction(id: number, action: NonNullable<MessageInput['action']>): void {
    const item = items.value.find(message => message.id === id)
    if (item?.action === undefined || toRaw(item.action) !== toRaw(action)) return
    item.action = undefined
    const toast = toasts.items.find(entry => entry.key === item.key)
    if (toast?.action !== undefined && toRaw(toast.action) === toRaw(action)) toasts.update({ ...toast, action: undefined })
  }
  function dismissIdentity(identity: MessageIdentity, failure?: MessageFailure): void {
    const recovered = (owner: MessageOwner): boolean => owner.identities.some(known => sameIdentity(known, identity))
      && (failure === undefined || owner.failureKinds.includes(failure.kind))
    const matching = items.value.filter(item => item.owners.some(recovered)
      && (failure === undefined ? item.failure === undefined : item.failure !== undefined
        && item.failure.provider === failure.provider
        && item.failure.repository === failure.repository))
    for (const item of matching) if (releaseOwners(item, recovered)) dismiss(item.id)
  }
  function dismissOperation(kind: MessageOperationKind, repoPath: string | null, subject: string | null,
    identityKey: string | null): void {
    const operation = { kind, subject: JSON.stringify([repoPath, subject, identityKey]) }
    const recovered = (owner: MessageOwner): boolean => owner.identities.some(known => sameIdentity(known, operation))
    dropMessages(items.value.filter(item => item.owners.some(recovered) && releaseOwners(item, recovered)))
  }
  function clear(): void {
    const removed = items.value
    items.value = []
    indexedRanges.clear()
    for (const item of removed) {
      toasts.remove(item.key)
      item.onDismiss?.()
    }
  }
  async function copyDetail(item: Message): Promise<void> {
    try {
      await navigator.clipboard.writeText(item.detail ?? item.text)
      dismissKey(MESSAGE_CLIPBOARD_FAILURE_KEY)
    } catch {
      add({ key: MESSAGE_CLIPBOARD_FAILURE_KEY, severity: 'error', source: MESSAGE_COPY.heading, text: MESSAGE_COPY.copyFailed })
    }
  }
  async function act(id: number): Promise<void> {
    const item = items.value.find(message => message.id === id)
    if (item === undefined || item.busy || item.action === undefined || item.action.disabled?.()) return
    item.busy = true
    try {
      await item.action.run()
      dismissKey(`message-action:${item.key}`)
    }
    catch (reason: unknown) {
      if (!isNonFailureOperation(reason)) add({ key: `message-action:${item.key}`, severity: 'error', source: item.source, text: TOAST_COPY.actionFailed })
    }
    finally { item.busy = false }
  }
  return { items, sequence, unread, add, markRead, dismiss, dismissKey, retireAction, dismissIdentity, dismissOperation,
    indexedRangeFailures, indexedRangeFailure, rememberIndexedRangeFailure, resolveIndexedRangeFailure,
    registerIndexedRangeRetry, unregisterIndexedRangeRetry, canRetryIndexedRange, retryIndexedRange,
    registerIndexedHistoryRetry, unregisterIndexedHistoryRetry, canRetryIndexedHistory, retryIndexedHistory,
    clear, copyDetail, act }
})
