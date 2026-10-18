import { defineStore } from 'pinia'
import { computed, ref } from 'vue'
import { MESSAGE_CLIPBOARD_FAILURE_KEY, MESSAGE_COPY, MESSAGE_DEDUPE_WINDOW_MS, MESSAGE_LIMIT } from '@/constants/messages'
import type { BackgroundTaskKind } from '@/constants/backgroundTasks'
import { TOAST_COPY, useToastStore, type ToastInput } from '@/stores/toasts'
import { CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { isJobSuperseded } from '@/utils/ipcError'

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
  if (input.failure?.code !== undefined) return { kind: 'message', subject: JSON.stringify([input.failure.code, text]) }
  if (input.failure === undefined) return { kind: 'message', subject: JSON.stringify([input.severity, text]) }
  return { kind: 'message', subject: JSON.stringify([input.failure.kind, input.failure.provider ?? null,
    input.failure.repository ?? null, text]) }
}

export const useMessagesStore = defineStore('messages', () => {
  const items = ref<Message[]>([])
  const sequence = ref(0)
  const credentialStoreReported = ref(false)
  const credentialStoreReportedAccounts = ref<string[]>([])
  const toasts = useToastStore()
  const unread = computed(() => ({
    error: items.value.filter(item => !item.read && item.severity === 'error').length,
    warning: items.value.filter(item => !item.read && item.severity === 'warning').length,
    info: items.value.filter(item => !item.read && item.severity === 'info').length,
  }))

  function add(input: MessageInput, options: { toast?: boolean } = {}): number {
    if (isJobSuperseded(input.failure)) return 0
    if (input.failure?.code === CREDENTIAL_STORE_UNAVAILABLE_CODE) {
      if (input.identity?.kind === 'provider-account') {
        if (credentialStoreReportedAccounts.value.includes(input.identity.subject)) {
          if (input.action === undefined) return 0
        } else {
          credentialStoreReportedAccounts.value.push(input.identity.subject)
          credentialStoreReported.value = true
        }
      } else if (input.identity?.kind !== 'review-analysis') {
        if (credentialStoreReported.value && input.action === undefined) return 0
        credentialStoreReported.value = true
      }
    }
    const timestamp = Date.now()
    const key = input.key
    const identity = failureIdentity(input)
    const previous = items.value.find(item => (item.key === key || (input.identity !== undefined || input.failure !== undefined)
      && item.identity.kind === identity.kind && item.identity.subject === identity.subject)
      && (input.identity !== undefined || input.failure !== undefined || timestamp - item.timestamp < MESSAGE_DEDUPE_WINDOW_MS))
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
      previous.onDismiss = input.onDismiss
      previous.identity = identity
      items.value = [...items.value.filter(item => item.id !== previous.id), previous]
      if (options.toast !== false) {
        const toast = { key: previous.key, kind: input.severity === 'info' ? 'success' as const : input.severity,
          message: `${input.text} (${MESSAGE_COPY.repeated(previous.count)})`, details: input.detail, action: previous.action,
          journaled: true }
        if (toasts.items.some(item => item.key === previous.key)) toasts.update(toast)
        else toasts.show(toast)
      } else toasts.remove(previous.key)
      return previous.id
    }
    const id = ++sequence.value
    items.value = [...items.value, { ...input, key, identity, id, count: 1, timestamp, read: false, busy: false }].slice(-MESSAGE_LIMIT)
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
  function dismissKey(key: string): void {
    items.value = items.value.filter(item => item.key !== key)
    toasts.remove(key)
  }
  function resetCredentialStoreReportedAccount(connectionId: string): void {
    credentialStoreReportedAccounts.value = credentialStoreReportedAccounts.value.filter(account => account !== connectionId)
  }
  function clear(): void {
    const removed = items.value
    items.value = []
    for (const item of removed) {
      toasts.remove(item.key)
      item.onDismiss?.()
    }
  }
  async function copyDetail(item: Message): Promise<void> {
    try {
      await navigator.clipboard.writeText(item.detail ?? item.text)
    } catch {
      add({ key: MESSAGE_CLIPBOARD_FAILURE_KEY, severity: 'error', source: MESSAGE_COPY.heading, text: MESSAGE_COPY.copyFailed })
    }
  }
  async function act(id: number): Promise<void> {
    const item = items.value.find(message => message.id === id)
    if (item === undefined || item.busy || item.action === undefined || item.action.disabled?.()) return
    item.busy = true
    try { await item.action.run() }
    catch (reason: unknown) {
      if (!isJobSuperseded(reason)) add({ key: `message-action:${item.key}`, severity: 'error', source: item.source, text: TOAST_COPY.actionFailed })
    }
    finally { item.busy = false }
  }
  return { items, sequence, credentialStoreReported, credentialStoreReportedAccounts, unread,
    add, markRead, dismiss, dismissKey, resetCredentialStoreReportedAccount, clear, copyDetail, act }
})
