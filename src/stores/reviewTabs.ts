import { defineStore } from 'pinia'
import { PROVIDER_COPY, PROVIDER_PAGE_LIMIT } from '@/constants/providers'
import { REVIEW_TAB_COPY } from '@/constants/reviewTabs'
import { providerReviewTaskKey, useBackgroundTasksStore, retryAlways } from '@/stores/backgroundTasks'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import { useProvidersStore } from '@/stores/providers'
import { useReviewAnalysisStore } from '@/stores/reviewAnalysis'
import { commands } from '@/types/generated/bindings'
import type { ProviderRepository, ProviderReviewAction, ProviderReviewDetail, ProviderReviewReceipt, ProviderReviewSection, WorkspaceReview } from '@/types/generated/bindings'

import { errorMessage } from '@/utils/ipcError'

export type ReviewTabSection = 'files' | 'comments' | 'checks' | 'constellation'

export interface ReviewDraft { body: string; action: ProviderReviewAction; revision: number }
export interface ReviewTabState {
  context: WorkspaceReview
  identityKey: string | null
  detail: ProviderReviewDetail | null
  busy: boolean
  submitting: boolean
  error: string | null
  generation: number
  pages: number
  drafts: Record<string, ReviewDraft>
  receipt: ProviderReviewReceipt | null
  section: ReviewTabSection
  selectedPath: string | null
  filesPageError: string | null
  filesAutoPaging: boolean
  filesPagingGeneration: number | null
  filesTaskId: BackgroundTaskId | null
  loadTaskId: BackgroundTaskId | null
}
function repository(context: WorkspaceReview): ProviderRepository {
  return { connectionId: context.connectionId, remoteId: context.remoteId, fullPath: context.fullPath, webUrl: '', canWrite: false }
}
function taskSubject(context: WorkspaceReview): string {
  return `${context.fullPath}#${context.number}`
}
function taskIdentity(context: WorkspaceReview): string {
  const account = useProvidersStore().accounts.find(candidate => candidate.connectionId === context.connectionId) ?? null
  return providerReviewTaskKey(context, account)
}
export const useReviewTabsStore = defineStore('reviewTabs', {
  state: () => ({ records: {} as Record<string, ReviewTabState>, sequence: 0 }),
  actions: {
    register(id: string, context: WorkspaceReview): void {
      const account = useProvidersStore().accounts.find(candidate => candidate.connectionId === context.connectionId) ?? null
      this.records[id] = { context: { ...context }, identityKey: account === null ? null : providerReviewTaskKey(context, account),
        detail: null, busy: false, submitting: false, error: null,
        generation: ++this.sequence, pages: 0, drafts: {}, receipt: null, section: 'files', selectedPath: null,
        filesPageError: null, filesAutoPaging: false, filesPagingGeneration: null, filesTaskId: null, loadTaskId: null }
    },
    invalidateTasks(record: ReviewTabState): void {
      if (record.identityKey !== null) useBackgroundTasksStore().abandonOwner(record.identityKey)
      record.filesTaskId = null
      record.loadTaskId = null
      record.filesAutoPaging = false
      record.filesPagingGeneration = null
    },
    close(id: string): void {
      const record = this.records[id]
      if (record === undefined) return
      this.invalidateTasks(record)
      useReviewAnalysisStore().closeReview(record.context)
      delete this.records[id]
    },
    async sync(id: string): Promise<boolean> {
      const record = this.records[id]
      if (!record || record.busy || record.submitting) return false
      if (!this.available(record)) { record.error = REVIEW_TAB_COPY.unavailable; return false }
      record.identityKey ??= taskIdentity(record.context)
      const generation = ++this.sequence
      record.generation = generation
      this.invalidateTasks(record)
      record.busy = true
      record.error = null
      try {
        const result = await commands.syncPullRequests(repository(record.context))
        if (!this.current(id, record, generation)) return false
        if (result.status === 'error') { record.error = result.error.message; return false }
        return true
      } catch (error) {
        if (this.current(id, record, generation)) record.error = errorMessage(error, PROVIDER_COPY.operationFailed)
        return false
      } finally { if (this.current(id, record, generation)) record.busy = false }
    },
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
      this.invalidateTasks(record)
      if (!this.available(record)) {
        const providers = useProvidersStore()
        if (!providers.accountsLoading) { providers.error = null; await providers.loadAccounts() }
        if (!this.current(id, record, generation)) return
        if (!this.available(record)) { record.error = providers.error ?? REVIEW_TAB_COPY.unavailable; record.busy = false; return }
      }
      record.identityKey = taskIdentity(record.context)
      record.busy = true
      record.error = null
      const tasks = useBackgroundTasksStore()
      const identityKey = record.identityKey ?? taskIdentity(record.context)
      const taskId = tasks.begin({ kind: 'pr-load', subject: taskSubject(record.context), identityKey })
      record.loadTaskId = taskId
      try {
        const result = await commands.getProviderReview(repository(record.context), record.context.number)
        if (!this.current(id, record, generation)) return
        if (!this.available(record)) {
          const message = REVIEW_TAB_COPY.unavailable
          record.error = message
          tasks.fail(taskId, message, retryAlways(() => { void this.load(id) }))
          return
        }
        if (result.status === 'error') {
          record.error = result.error.message
          tasks.fail(taskId, result.error.message, retryAlways(() => { void this.load(id) }))
          return
        }
        if (record.detail?.request.headOid !== result.data.request.headOid) record.receipt = null
        record.detail = result.data
        record.pages = 1
      } catch (error) {
        if (this.current(id, record, generation)) {
          const message = errorMessage(error, PROVIDER_COPY.operationFailed)
          record.error = message
          tasks.fail(taskId, message, retryAlways(() => { void this.load(id) }))
        }
      }
      finally {
        if (this.current(id, record, generation)) record.busy = false
        if (this.current(id, record, generation) && record.loadTaskId === taskId) {
          record.loadTaskId = null
          if (tasks.tasks.some(task => task.id === taskId)) tasks.settle(taskId)
        }
      }
    },
    setSectionError(record: ReviewTabState, section: ProviderReviewSection, value: string): void {
      if (section === 'files') record.filesPageError = value
      else record.error = value
    },
    async more(id: string, section: ProviderReviewSection): Promise<boolean> {
      const record = this.records[id]
      const detail = record?.detail
      if (!record || !detail || record.busy || record.submitting) return false
      if (!this.available(record)) { record.error = REVIEW_TAB_COPY.unavailable; return false }
      const cursor = detail[section].nextCursor
      if (cursor === null) return false
      if (record.pages >= PROVIDER_PAGE_LIMIT) { this.setSectionError(record, section, PROVIDER_COPY.pageLimit); return false }
      const generation = record.generation
      record.busy = true
      try {
        const result = await commands.loadProviderReviewPage(repository(record.context), record.context.number, detail.request.headOid, section, cursor)
        if (!this.current(id, record, generation) || record.detail !== detail) return false
        if (!this.available(record)) { record.error = REVIEW_TAB_COPY.unavailable; return false }
        if (result.status === 'error') { this.setSectionError(record, section, result.error.message); return false }
        const page = result.data
        switch (page.kind) {
          case 'files': detail.files.items.push(...page.page.items); detail.files.nextCursor = page.page.nextCursor; break
          case 'comments': detail.comments.items.push(...page.page.items); detail.comments.nextCursor = page.page.nextCursor; break
          case 'checks': detail.checks.items.push(...page.page.items); detail.checks.nextCursor = page.page.nextCursor; break
          case 'statuses': detail.statuses.items.push(...page.page.items); detail.statuses.nextCursor = page.page.nextCursor; break
        }
        record.pages++
        return true
      } catch (error) {
        if (this.current(id, record, generation)) this.setSectionError(record, section, errorMessage(error, PROVIDER_COPY.operationFailed))
        return false
      } finally { if (this.current(id, record, generation)) record.busy = false }
    },
    async autoPageFiles(id: string): Promise<void> {
      const record = this.records[id]
      if (!record || record.busy || record.detail?.files.nextCursor == null) return
      const generation = record.generation
      if (record.filesPagingGeneration === generation) return
      record.filesAutoPaging = true
      record.filesPagingGeneration = generation
      record.filesPageError = null
      const tasks = useBackgroundTasksStore()
      const total = record.detail?.request.changedFiles ?? null
      const taskId = tasks.begin({ kind: 'pr-files', subject: taskSubject(record.context),
        identityKey: record.identityKey ?? taskIdentity(record.context) })
      record.filesTaskId = taskId
      tasks.report(taskId, record.detail?.files.items.length ?? 0, total)
      try {
        while (this.current(id, record, generation)) {
          const detail = record.detail
          const cursor = detail?.files.nextCursor ?? null
          if (cursor === null) {
            tasks.settle(taskId)
            return
          }
          const loaded = await this.more(id, 'files')
          if (!this.current(id, record, generation)) return
          if (!loaded) {
            if (record.filesPageError !== null) {
              tasks.fail(taskId, record.filesPageError, retryAlways(() => { void this.retryFilesAutoPage(id) }))
            } else tasks.abandon(taskId)
            return
          }
          tasks.report(taskId, detail?.files.items.length ?? 0, total)
        }
      } finally {
        if (record.filesTaskId === taskId) {
          record.filesTaskId = null
          record.filesAutoPaging = false
          record.filesPagingGeneration = null
          if (tasks.tasks.some(task => task.id === taskId)) tasks.abandon(taskId)
        }
      }
    },
    retryFilesAutoPage(id: string): void {
      const record = this.records[id]
      if (!record) return
      record.filesPageError = null
      void this.autoPageFiles(id)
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
        record.error = errorMessage(error, PROVIDER_COPY.operationFailed)
        record.receipt = { confirmed: false, receiptId: null, detail: PROVIDER_COPY.uncertain }
      } finally { if (this.current(id, record, generation)) record.submitting = false }
    },
  },
})
