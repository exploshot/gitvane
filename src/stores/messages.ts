import { defineStore } from 'pinia'
import { computed, ref } from 'vue'
import { MESSAGE_COPY, MESSAGE_DEDUPE_WINDOW_MS, MESSAGE_LIMIT } from '@/constants/messages'
import type { BackgroundTaskKind } from '@/constants/backgroundTasks'
import { TOAST_COPY, useToastStore, type ToastInput } from '@/stores/toasts'
import { isPendingOperation } from '@/utils/ipcError'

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
}
export interface Message extends MessageInput {
  identity: MessageIdentity
  id: number
  count: number
  timestamp: number
  read: boolean
  busy: boolean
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

export const useMessagesStore = defineStore('messages', () => {
  const items = ref<Message[]>([])
  const sequence = ref(0)
  const toasts = useToastStore()
  const unread = computed(() => ({
    error: items.value.filter(item => !item.read && item.severity === 'error').length,
    warning: items.value.filter(item => !item.read && item.severity === 'warning').length,
    info: items.value.filter(item => !item.read && item.severity === 'info').length,
  }))

  function add(input: MessageInput, options: { toast?: boolean } = {}): number {
    if (isPendingOperation(input.failure)) return 0
    const timestamp = Date.now()
    const identity = failureIdentity(input)
    const scoped = input.identity !== undefined || input.failure !== undefined || input.severity === 'error'
    const previous = items.value.find(item => scoped
      ? item.identity.kind === identity.kind && item.identity.subject === identity.subject
        && (input.failure === undefined || item.failure !== undefined
          && item.failure.kind === input.failure.kind && item.failure.provider === input.failure.provider
          && item.failure.repository === input.failure.repository)
        || input.identity === undefined && input.failure === undefined && item.key === input.key
      : item.key === input.key && timestamp - item.timestamp < MESSAGE_DEDUPE_WINDOW_MS)
    if (previous !== undefined) {
      const sameFailureCode = previous.failure?.code === input.failure?.code
      previous.count += 1
      previous.timestamp = timestamp
      previous.read = false
      previous.text = input.text
      previous.detail = input.detail
      previous.failure = input.failure
      previous.severity = input.severity
      if (input.failure === undefined || previous.source === MESSAGE_COPY.operationSource) previous.source = input.source
      previous.action = input.action ?? (sameFailureCode ? previous.action : undefined)
      previous.identity = identity
      items.value = [...items.value.filter(item => item.id !== previous.id), previous]
      if (options.toast !== false) {
        const toast = { key: previous.key, kind: input.severity === 'info' ? 'success' as const : input.severity,
          message: `${input.text} (${MESSAGE_COPY.repeated(previous.count)})`, details: input.detail, action: previous.action,
          journaled: true }
        toasts.show(toast)
      }
      return previous.id
    }
    const id = ++sequence.value
    const key = scoped && items.value.some(item => item.key === input.key)
      ? JSON.stringify([input.key, identity.kind, identity.subject, input.failure?.provider ?? null,
        input.failure?.repository ?? null]) : input.key
    items.value = [...items.value, { ...input, key, identity, id, count: 1, timestamp, read: false, busy: false }].slice(-MESSAGE_LIMIT)
    if (options.toast !== false) toasts.show({ key, kind: input.severity === 'info' ? 'success' : input.severity,
      message: input.text, details: input.detail, action: input.action, journaled: true })
    return id
  }
  function markRead(): void { for (const item of items.value) item.read = true }
  function dismiss(id: number): void {
    const item = items.value.find(candidate => candidate.id === id)
    items.value = items.value.filter(candidate => candidate.id !== id)
    if (item !== undefined) toasts.remove(item.key)
  }
  function dismissKey(key: string): void {
    items.value = items.value.filter(item => item.key !== key)
    toasts.remove(key)
  }
  function dismissIdentity(identity: MessageIdentity, failure?: MessageFailure): void {
    const matching = items.value.filter(item => item.identity.kind === identity.kind
      && item.identity.subject === identity.subject
      && (failure === undefined ? item.failure === undefined : item.failure !== undefined
        && item.failure.kind === failure.kind && item.failure.provider === failure.provider
        && item.failure.repository === failure.repository))
    for (const item of matching) dismiss(item.id)
  }
  function dismissOperation(kind: MessageOperationKind, repoPath: string | null, subject: string | null,
    identityKey: string | null): void {
    const matching = items.value.filter(item => item.identity.kind === kind
      && item.identity.subject === JSON.stringify([repoPath, subject, identityKey]))
    if (matching.length === 0) return
    items.value = items.value.filter(item => !matching.includes(item))
    for (const item of matching) toasts.remove(item.key)
  }
  function clear(): void {
    for (const item of items.value) toasts.remove(item.key)
    items.value = []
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
      if (!isPendingOperation(reason)) add({ key: `message-action:${item.key}`, severity: 'error', source: item.source, text: TOAST_COPY.actionFailed })
    }
    finally { item.busy = false }
  }
  return { items, sequence, unread, add, markRead, dismiss, dismissKey, dismissIdentity, dismissOperation, clear, act }
})
