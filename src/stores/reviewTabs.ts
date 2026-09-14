import { defineStore } from 'pinia'
import { PROVIDER_COPY, PROVIDER_PAGE_LIMIT } from '@/constants/providers'
import { useProvidersStore } from '@/stores/providers'
import { commands } from '@/types/generated/bindings'
import type { ProviderRepository, ProviderReviewAction, ProviderReviewDetail, ProviderReviewReceipt, ProviderReviewSection, WorkspaceReview } from '@/types/generated/bindings'

export interface ReviewDraft { body: string; action: ProviderReviewAction; revision: number }
export interface ReviewTabState {
  context: WorkspaceReview
  detail: ProviderReviewDetail | null
  busy: boolean
  submitting: boolean
  error: string | null
  generation: number
  pages: number
  drafts: Record<string, ReviewDraft>
  receipt: ProviderReviewReceipt | null
  section: 'files' | 'comments' | 'checks'
  selectedPath: string | null
}
export const REVIEW_TAB_COPY = {
  unavailable: 'This account is unavailable. Connect it from Pull requests, then retry this tab.',
  // see NGG-232: NGG-341 blocks draft persistence today, so state that
  // plainly instead of promising a capability this build cannot deliver.
  runtimeDraft: 'The review verdict, summary and any inline comment drafts on this tab exist only in this '
    + 'session. Nothing is saved to the provider until you submit, and everything is lost if you close the tab.',
  retry: 'Retry review',
  accounts: 'Manage accounts',
}
function repository(context: WorkspaceReview): ProviderRepository {
  return { connectionId: context.connectionId, remoteId: context.remoteId, fullPath: context.fullPath, webUrl: '', canWrite: false }
}
function message(error: unknown): string { return error instanceof Error ? error.message : PROVIDER_COPY.operationFailed }
export const useReviewTabsStore = defineStore('reviewTabs', {
  state: () => ({ records: {} as Record<string, ReviewTabState>, sequence: 0 }),
  actions: {
    register(id: string, context: WorkspaceReview): void {
      this.records[id] = { context: { ...context }, detail: null, busy: false, submitting: false, error: null,
        generation: ++this.sequence, pages: 0, drafts: {}, receipt: null, section: 'files', selectedPath: null }
    },
    close(id: string): void { delete this.records[id] },
    available(record: ReviewTabState): boolean {
      return useProvidersStore().accounts.some(account => account.connectionId === record.context.connectionId)
    },
    current(id: string, record: ReviewTabState, generation: number): boolean {
      return this.records[id] === record && record.generation === generation
    },
    draft(id: string): ReviewDraft {
      const record = this.records[id]
      const head = record?.detail?.request.headOid
      return head === undefined ? { body: '', action: 'comment', revision: 0 }
        : record.drafts[head] ?? { body: '', action: 'comment', revision: 0 }
    },
    setDraft(id: string, value: Partial<Pick<ReviewDraft, 'body' | 'action'>>): void {
      const record = this.records[id]
      const head = record?.detail?.request.headOid
      if (!record || head === undefined) return
      record.drafts[head] = { ...this.draft(id), ...value, revision: ++this.sequence }
    },
    async load(id: string): Promise<void> {
      const record = this.records[id]
      if (!record || record.submitting) return
      const generation = ++this.sequence
      record.generation = generation
      if (!this.available(record)) { record.error = REVIEW_TAB_COPY.unavailable; record.busy = false; return }
      record.busy = true
      record.error = null
      try {
        const result = await commands.getProviderReview(repository(record.context), record.context.number)
        if (!this.current(id, record, generation)) return
        if (!this.available(record)) { record.error = REVIEW_TAB_COPY.unavailable; return }
        if (result.status === 'error') { record.error = result.error.message; return }
        if (record.detail?.request.headOid !== result.data.request.headOid) record.receipt = null
        record.detail = result.data
        record.pages = 1
      } catch (error) { if (this.current(id, record, generation)) record.error = message(error) }
      finally { if (this.current(id, record, generation)) record.busy = false }
    },
    async more(id: string, section: ProviderReviewSection): Promise<void> {
      const record = this.records[id]
      const detail = record?.detail
      if (!record || !detail || record.busy || record.submitting) return
      if (!this.available(record)) { record.error = REVIEW_TAB_COPY.unavailable; return }
      const cursor = detail[section].nextCursor
      if (cursor === null) return
      if (record.pages >= PROVIDER_PAGE_LIMIT) { record.error = PROVIDER_COPY.pageLimit; return }
      const generation = record.generation
      record.busy = true
      try {
        const result = await commands.loadProviderReviewPage(repository(record.context), record.context.number, detail.request.headOid, section, cursor)
        if (!this.current(id, record, generation) || record.detail !== detail) return
        if (!this.available(record)) { record.error = REVIEW_TAB_COPY.unavailable; return }
        if (result.status === 'error') { record.error = result.error.message; return }
        const page = result.data
        switch (page.kind) {
          case 'files': detail.files.items.push(...page.page.items); detail.files.nextCursor = page.page.nextCursor; break
          case 'comments': detail.comments.items.push(...page.page.items); detail.comments.nextCursor = page.page.nextCursor; break
          case 'checks': detail.checks.items.push(...page.page.items); detail.checks.nextCursor = page.page.nextCursor; break
          case 'statuses': detail.statuses.items.push(...page.page.items); detail.statuses.nextCursor = page.page.nextCursor; break
        }
        record.pages++
      } catch (error) { if (this.current(id, record, generation)) record.error = message(error) }
      finally { if (this.current(id, record, generation)) record.busy = false }
    },
    async submit(id: string): Promise<void> {
      const record = this.records[id]
      const detail = record?.detail
      if (!record || !detail || record.busy || record.submitting || (record.receipt !== null && !record.receipt.confirmed)) return
      if (!this.available(record)) { record.error = REVIEW_TAB_COPY.unavailable; return }
      const draft = { ...this.draft(id) }
      if (!detail.actions.includes(draft.action)) { record.error = PROVIDER_COPY.reviewUnavailable; return }
      const head = detail.request.headOid
      const generation = record.generation
      record.submitting = true
      record.error = null
      try {
        const result = await commands.submitProviderReview({ repository: repository(record.context), number: record.context.number,
          expectedHead: head, action: draft.action, body: draft.body })
        if (!this.current(id, record, generation)) return
        if (result.status === 'error') { record.error = result.error.message; return }
        record.receipt = result.data
        if (result.data.confirmed && record.drafts[head]?.revision === draft.revision) delete record.drafts[head]
      } catch (error) {
        if (!this.current(id, record, generation)) return
        record.error = message(error)
        record.receipt = { confirmed: false, receiptId: null, detail: PROVIDER_COPY.uncertain }
      } finally { if (this.current(id, record, generation)) record.submitting = false }
    },
  },
})
