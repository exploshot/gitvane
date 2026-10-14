import { defineStore, type Pinia } from 'pinia'
import { MESSAGE_COPY, MESSAGE_DEDUPE_WINDOW_MS, MESSAGE_LIMIT } from '@/constants/messages'
import type { BackgroundTaskKind } from '@/constants/backgroundTasks'
import { TOAST_COPY, useToastStore, type ToastInput } from '@/stores/toasts'
import { CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'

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
  if (input.failure?.code !== undefined) return { kind: 'message', subject: JSON.stringify([input.failure.code, text]) }
  if (input.failure === undefined) return { kind: 'message', subject: JSON.stringify([input.severity, text]) }
  return { kind: 'message', subject: JSON.stringify([input.failure.kind, input.failure.provider ?? null,
    input.failure.repository ?? null, text]) }
}

const messageToasts = new WeakMap<object, ReturnType<typeof useToastStore>>()

function ownedToasts(store: object): ReturnType<typeof useToastStore> {
  const toasts = messageToasts.get(store)
  if (toasts === undefined) throw new Error('Message store has no toast owner')
  return toasts
}

const createMessagesStore = defineStore('messages', {
  state: () => ({ items: [] as Message[], sequence: 0, credentialStoreReported: false, credentialStoreReportedAccounts: [] as string[] }),
  getters: {
    unread: state => ({
      error: state.items.filter(item => !item.read && item.severity === 'error').length,
      warning: state.items.filter(item => !item.read && item.severity === 'warning').length,
      info: state.items.filter(item => !item.read && item.severity === 'info').length,
    }),
  },
  actions: {
    add(input: MessageInput, options: { toast?: boolean } = {}): number {
      if (input.failure?.code === CREDENTIAL_STORE_UNAVAILABLE_CODE) {
        if (input.identity?.kind === 'provider-account') {
          if (this.credentialStoreReportedAccounts.includes(input.identity.subject)) {
            if (input.action === undefined) return 0
          } else {
            this.credentialStoreReportedAccounts.push(input.identity.subject)
            this.credentialStoreReported = true
          }
        } else if (input.identity?.kind !== 'review-analysis') {
          if (this.credentialStoreReported && input.action === undefined) return 0
          this.credentialStoreReported = true
        }
      }
      const timestamp = Date.now()
      const key = input.key
      const identity = failureIdentity(input)
      const previous = this.items.find(item => (item.key === key || (input.identity !== undefined || input.failure !== undefined)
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
        previous.identity = identity
        this.items = [...this.items.filter(item => item.id !== previous.id), previous]
        if (options.toast !== false) {
          const toast = { key: previous.key, kind: input.severity === 'info' ? 'success' as const : input.severity,
            message: `${input.text} (${MESSAGE_COPY.repeated(previous.count)})`, details: input.detail, action: previous.action,
            journaled: true }
          const toasts = ownedToasts(this)
          if (toasts.items.some(item => item.key === previous.key)) toasts.update(toast)
          else toasts.show(toast)
        }
        return previous.id
      }
      const id = ++this.sequence
      this.items = [...this.items, { ...input, key, identity, id, count: 1, timestamp, read: false, busy: false }].slice(-MESSAGE_LIMIT)
      if (options.toast !== false) ownedToasts(this).show({ key, kind: input.severity === 'info' ? 'success' : input.severity,
        message: input.text, details: input.detail, action: input.action, journaled: true })
      return id
    },
    markRead(): void { for (const item of this.items) item.read = true },
    dismiss(id: number): void { this.items = this.items.filter(item => item.id !== id) },
    dismissKey(key: string): void { this.items = this.items.filter(item => item.key !== key) },
    resetCredentialStoreReportedAccount(connectionId: string): void {
      this.credentialStoreReportedAccounts = this.credentialStoreReportedAccounts.filter(account => account !== connectionId)
    },
    clear(): void { this.items = [] },
    async act(id: number): Promise<void> {
      const item = this.items.find(message => message.id === id)
      if (item === undefined || item.busy || item.action === undefined || item.action.disabled?.()) return
      item.busy = true
      try { await item.action.run() }
      catch { this.add({ key: `message-action:${item.key}`, severity: 'error', source: item.source, text: TOAST_COPY.actionFailed }) }
      finally { item.busy = false }
    },
  },
})

export function useMessagesStore(pinia?: Pinia) {
  const store = createMessagesStore(pinia)
  messageToasts.set(store, useToastStore(pinia))
  return store
}
