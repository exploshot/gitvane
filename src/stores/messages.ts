import { defineStore } from 'pinia'
import { MESSAGE_COPY, MESSAGE_DEDUPE_WINDOW_MS, MESSAGE_LIMIT } from '@/constants/messages'
import type { BackgroundTaskKind } from '@/constants/backgroundTasks'
import { TOAST_COPY, useToastStore, type ToastInput } from '@/stores/toasts'
import { REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'

export type MessageSeverity = 'error' | 'warning' | 'info'
export type MessageOperationKind = BackgroundTaskKind
  | 'message' | 'toast' | 'repository-open' | 'repository-provider-link' | 'remote-connect' | 'remote-disconnect' | 'agent-run' | 'agent-bus-delivery' | 'review-analysis' | 'review-ownership' | 'review-draft-submit' | 'provider-check' | 'stack-submission' | 'stack-submission-preview' | 'stack-discovery' | 'stack-import' | 'stack-restore' | 'stack-projection' | 'stack-branch-summary' | 'stack-reconciliation' | 'saved-pr-view' | 'rebase-recovery' | 'branch-integration-recovery' | 'submodule-inspection' | 'provider-account' | 'worktree-inspection' | 'pr-inbox-ranking' | 'pr-inbox-load' | 'pr-inbox-status-refresh' | 'pr-inbox-sync' | 'pr-inbox-account' | 'dependency-insight' | 'dependency-corpus' | 'dependency-popover' | 'history-purge' | 'branch-delete'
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

export const useMessagesStore = defineStore('messages', {
  state: () => ({ items: [] as Message[], sequence: 0, credentialStoreAccounts: [] as string[] }),
  getters: {
    unread: state => ({
      error: state.items.filter(item => !item.read && item.severity === 'error').length,
      warning: state.items.filter(item => !item.read && item.severity === 'warning').length,
      info: state.items.filter(item => !item.read && item.severity === 'info').length,
    }),
  },
  actions: {
    add(input: MessageInput): number {
      if (input.failure?.code !== undefined && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(input.failure.code)) return 0
      const credentialAccount = input.failure?.code === CREDENTIAL_STORE_UNAVAILABLE_CODE
        ? input.failure.provider ?? input.failure.repository ?? input.key : null
      if (credentialAccount !== null) {
        if (this.credentialStoreAccounts.includes(credentialAccount)) return 0
        this.credentialStoreAccounts.push(credentialAccount)
      }
      const timestamp = Date.now()
      const key = input.key
      const identity = failureIdentity(input)
      const previous = this.items.find(item => (credentialAccount === null || credentialAccount === (item.failure?.provider ?? item.failure?.repository ?? item.key))
        && (item.key === key || item.identity.kind === identity.kind && item.identity.subject === identity.subject)
        && (input.identity !== undefined || input.failure !== undefined || timestamp - item.timestamp < MESSAGE_DEDUPE_WINDOW_MS))
      if (previous !== undefined) {
        previous.count += 1
        previous.timestamp = timestamp
        previous.read = false
        previous.text = input.text
        previous.detail = input.detail
        previous.severity = input.severity
        if (input.failure === undefined || previous.source === MESSAGE_COPY.operationSource) previous.source = input.source
        previous.action = input.action
        previous.identity = identity
        this.items = [...this.items.filter(item => item.id !== previous.id), previous]
        useToastStore().update({
          key: previous.key, kind: input.severity === 'info' ? 'success' : input.severity,
          message: `${input.text} (${MESSAGE_COPY.repeated(previous.count)})`, details: input.detail, action: input.action,
          journaled: true,
        })
        return previous.id
      }
      const id = ++this.sequence
      this.items = [...this.items, { ...input, key, identity, id, count: 1, timestamp, read: false, busy: false }].slice(-MESSAGE_LIMIT)
      useToastStore().show({ key, kind: input.severity === 'info' ? 'success' : input.severity,
        message: input.text, details: input.detail, action: input.action, journaled: true })
      return id
    },
    markRead(): void { for (const item of this.items) item.read = true },
    dismiss(id: number): void { this.items = this.items.filter(item => item.id !== id) },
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
