import { defineStore } from 'pinia'
import { MESSAGE_COPY } from '@/constants/messages'
import { TOAST_COPY, TOAST_DURATION_MS, TOAST_LIMIT } from '@/constants/toasts'
import { useMessagesStore, type MessageFailure } from '@/stores/messages'
import { isJobSuperseded } from '@/utils/ipcError'
export { TOAST_COPY, TOAST_SUCCESS_MS, TOAST_NOTICE_MS, TOAST_ERROR_MS, TOAST_VISIBLE_LIMIT, TOAST_LIMIT } from '@/constants/toasts'

export type ToastKind = 'error' | 'warning' | 'success'
export interface ToastInput {
  key: string
  failure?: MessageFailure
  kind: ToastKind
  message: string
  source?: string
  details?: string
  action?: { label: string; identity?: string; run: () => Promise<void | boolean>; disabled?: () => boolean }
  journaled?: boolean
}
export interface Toast extends ToastInput { id: number; busy: boolean; expiresAt: number }


export const useToastStore = defineStore('toasts', {
  state: () => ({ items: [] as Toast[], sequence: 0 }),
  actions: {
    update(input: ToastInput): void {
      const toast = this.items.find(item => item.key === input.key)
      if (toast === undefined) return
      if (toast.kind !== input.kind) toast.expiresAt = Date.now() + TOAST_DURATION_MS[input.kind]
      Object.assign(toast, input)
    },
    show(input: ToastInput): number {
      if (!input.journaled && input.kind !== 'success') return useMessagesStore().add({
        key: input.key, identity: input.failure === undefined ? { kind: 'toast', subject: input.key } : undefined,
        failure: input.failure,
        severity: input.kind, source: input.source ?? MESSAGE_COPY.operationSource,
        text: input.message, detail: input.details, action: input.action,
      })
      const id = ++this.sequence
      this.items = [...this.items.filter(item => item.key !== input.key), { ...input, id, busy: false, expiresAt: Date.now() + TOAST_DURATION_MS[input.kind] }]
        .slice(-TOAST_LIMIT)
      return id
    },
    dismiss(id: number): void { this.items = this.items.filter(item => item.id !== id) },
    remove(key: string): void { this.items = this.items.filter(item => item.key !== key) },
    async act(id: number): Promise<void> {
      const toast = this.items.find(item => item.id === id)
      if (toast === undefined || toast.busy || toast.action === undefined || toast.action.disabled?.()) return
      toast.busy = true
      try {
        const recovered = await toast.action.run()
        if (recovered !== false) useMessagesStore().dismissIdentity({ kind: 'toast', subject: toast.key })
      }
      catch (reason: unknown) {
        if (!isJobSuperseded(reason) && this.items.some(item => item.id === id)) {
          this.show({ key: toast.key, kind: 'error', message: TOAST_COPY.actionFailed, action: toast.action })
        }
      }
      finally { const current = this.items.find(item => item.id === id); if (current !== undefined) current.busy = false }
    },
  },
})
