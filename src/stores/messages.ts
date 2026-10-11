import { defineStore } from 'pinia'
import { MESSAGE_COPY, MESSAGE_DEDUPE_MS, MESSAGE_LIMIT } from '@/constants/messages'
import { TOAST_COPY, useToastStore, type ToastInput } from '@/stores/toasts'

export type MessageSeverity = 'error' | 'warning' | 'info'
export interface MessageInput {
  key: string
  severity: MessageSeverity
  source: string
  text: string
  detail?: string
  action?: ToastInput['action']
}
export interface Message extends MessageInput {
  id: number
  count: number
  timestamp: number
  read: boolean
  busy: boolean
}

export const useMessagesStore = defineStore('messages', {
  state: () => ({ items: [] as Message[], sequence: 0 }),
  getters: {
    unread: state => ({
      error: state.items.filter(item => !item.read && item.severity === 'error').length,
      warning: state.items.filter(item => !item.read && item.severity === 'warning').length,
      info: state.items.filter(item => !item.read && item.severity === 'info').length,
    }),
  },
  actions: {
    add(input: MessageInput): number {
      const timestamp = Date.now()
      const duplicate = this.items.find(item => item.key !== input.key && item.text === input.text
        && item.detail === input.detail && timestamp - item.timestamp < MESSAGE_DEDUPE_MS)
      if (duplicate !== undefined) {
        if (input.action !== undefined) duplicate.action = input.action
        return duplicate.id
      }
      const previous = this.items.find(item => item.key === input.key && timestamp - item.timestamp < MESSAGE_DEDUPE_MS)
      if (previous !== undefined) {
        previous.count += 1
        previous.timestamp = timestamp
        previous.read = false
        previous.text = input.text
        previous.detail = input.detail
        previous.severity = input.severity
        previous.source = input.source
        previous.action = input.action
        this.items = [...this.items.filter(item => item.id !== previous.id), previous]
        useToastStore().show({
          key: input.key, kind: input.severity === 'info' ? 'success' : input.severity,
          message: `${input.text} (${MESSAGE_COPY.repeated(previous.count)})`, details: input.detail, action: input.action,
        })
        return previous.id
      }
      const id = ++this.sequence
      this.items = [...this.items, { ...input, id, count: 1, timestamp, read: false, busy: false }].slice(-MESSAGE_LIMIT)
      useToastStore().show({ key: input.key, kind: input.severity === 'info' ? 'success' : input.severity,
        message: input.text, details: input.detail, action: input.action })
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
