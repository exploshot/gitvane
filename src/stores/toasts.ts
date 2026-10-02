import { defineStore } from 'pinia'
import { TOAST_COPY, TOAST_LIMIT } from '@/constants/toasts'
export { TOAST_COPY, TOAST_SUCCESS_MS, TOAST_LIMIT } from '@/constants/toasts'

export type ToastKind = 'error' | 'warning' | 'success'
export interface ToastInput {
  key: string
  kind: ToastKind
  message: string
  details?: string
  action?: { label: string; run: () => Promise<void>; disabled?: () => boolean }
}
export interface Toast extends ToastInput { id: number; busy: boolean }


export const useToastStore = defineStore('toasts', {
  state: () => ({ items: [] as Toast[], sequence: 0 }),
  actions: {
    show(input: ToastInput): number {
      const id = ++this.sequence
      this.items = [...this.items.filter(item => item.key !== input.key), { ...input, id, busy: false }]
        .slice(-TOAST_LIMIT)
      return id
    },
    dismiss(id: number): void { this.items = this.items.filter(item => item.id !== id) },
    remove(key: string): void { this.items = this.items.filter(item => item.key !== key) },
    async act(id: number): Promise<void> {
      const toast = this.items.find(item => item.id === id)
      if (toast === undefined || toast.busy || toast.action === undefined || toast.action.disabled?.()) return
      toast.busy = true
      try { await toast.action.run() }
      catch { if (this.items.some(item => item.id === id)) this.show({ key: toast.key, kind: 'error', message: TOAST_COPY.actionFailed, action: toast.action }) }
      finally { const current = this.items.find(item => item.id === id); if (current !== undefined) current.busy = false }
    },
  },
})
