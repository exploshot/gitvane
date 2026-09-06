import { defineStore } from 'pinia'

import { isRebaseAction, isRebaseExecution, isRebasePlan } from '@/composables/useRebasePlan'
import { isIpcErrorCode } from '@/composables/useWorktrees'
import { REBASE_COPY } from '@/constants/rebase'
import { NO_TAB_INDEX, SINGLE_TAB_REMOVAL } from '@/constants/workspace'
import { useRepositoryStore } from '@/stores/repository'
import type { TabId } from '@/stores/workspace'
import { commands } from '@/types/generated/bindings'
import type { IpcError, RebaseExecution, RebasePlan } from '@/types/generated/bindings'

interface RebaseSession {
  generation: number
  busy: boolean
  upstreamOid: string
  headOid: string
  plan: RebasePlan | null
  execution: RebaseExecution | null
  error: IpcError | null
  executionFailed: boolean
}

interface RebaseStoreState {
  sessions: Record<string, RebaseSession>
  activeTabId: TabId | null
  tabs: TabId[]
}

function rejectedError(reason: unknown): IpcError {
  if (typeof reason === 'object' && reason !== null && 'code' in reason &&
    'message' in reason && typeof reason.code === 'string' && typeof reason.message === 'string') {
    return { code: isIpcErrorCode(reason.code) ? reason.code : 'ipc', message: reason.message }
  }
  return { code: 'ipc', message: reason instanceof Error ? reason.message : REBASE_COPY.failed }
}

function invalidError(): IpcError {
  return { code: 'validation', message: REBASE_COPY.invalid }
}

function editable(session: RebaseSession): boolean {
  return !session.busy && session.execution === null && !session.executionFailed
}

export const useRebaseStore = defineStore('rebase', {
  state: (): RebaseStoreState => ({ sessions: {}, activeTabId: null, tabs: [] }),
  actions: {
    resolveTab(tabId: TabId | null): TabId | null {
      const scope = tabId ?? this.activeTabId
      return scope !== null && this.tabs.includes(scope) ? scope : null
    },
    registerTab(tabId: TabId): boolean {
      if (this.tabs.includes(tabId)) return false
      this.tabs.push(tabId)
      if (this.activeTabId === null) this.activeTabId = tabId
      return true
    },
    activateTab(tabId: TabId): boolean {
      if (!this.tabs.includes(tabId)) return false
      this.activeTabId = tabId
      return true
    },
    discardTab(tabId: TabId): void {
      const index = this.tabs.indexOf(tabId)
      if (index !== NO_TAB_INDEX) this.tabs.splice(index, SINGLE_TAB_REMOVAL)
      if (this.activeTabId === tabId) this.activeTabId = null
    },
    sessionFor(repoPath: string): RebaseSession {
      if (!Object.hasOwn(this.sessions, repoPath)) {
        this.sessions[repoPath] = {
          generation: 0, busy: false, upstreamOid: '', headOid: '', plan: null,
          execution: null, error: null, executionFailed: false,
        }
      }
      return this.sessions[repoPath]
    },
    changeAction(repoPath: string, index: number, action: unknown): void {
      const session = this.sessionFor(repoPath)
      if (!editable(session)) return
      const step = session.plan?.steps[index]
      if (!step || !isRebaseAction(action)) {
        session.error = invalidError()
        return
      }
      step.action = action
      step.message = action === 'reword' ? '' : null
    },
    changeMessage(repoPath: string, index: number, message: string): void {
      const session = this.sessionFor(repoPath)
      if (!editable(session)) return
      const step = session.plan?.steps[index]
      if (!step || step.action !== 'reword') {
        session.error = invalidError()
        return
      }
      step.message = message
    },
    moveStep(repoPath: string, index: number, offset: number): void {
      const session = this.sessionFor(repoPath)
      if (!editable(session)) return
      const steps = session.plan?.steps
      const destination = index + offset
      if (!steps || !Number.isInteger(index) || !Number.isInteger(destination) ||
        !steps[index] || !steps[destination]) {
        session.error = invalidError()
        return
      }
      const [step] = steps.splice(index, 1)
      steps.splice(destination, 0, step)
    },
    async buildPlan(repoPath: string): Promise<void> {
      const session = this.sessionFor(repoPath)
      if (session.busy || session.execution?.pause || session.executionFailed) return
      const generation = ++session.generation
      session.busy = true
      session.error = null
      try {
        const result = await commands.buildRebasePlan(repoPath, session.upstreamOid, session.headOid)
        if (generation !== session.generation) return
        if (result.status === 'error') session.error = result.error
        else if (!isRebasePlan(result.data)) session.error = invalidError()
        else {
          session.plan = result.data
          session.execution = null
        }
      } catch (reason: unknown) {
        if (generation === session.generation) session.error = rejectedError(reason)
      } finally {
        if (generation === session.generation) session.busy = false
      }
    },
    async executePlan(repoPath: string, tabId: TabId | null = null): Promise<void> {
      const session = this.sessionFor(repoPath)
      if (!editable(session) || !session.plan) return
      const generation = ++session.generation
      session.busy = true
      session.error = null
      let executing = false
      try {
        const candidate: RebasePlan = {
          ...session.plan, steps: session.plan.steps.map((step) => ({ ...step })),
        }
        const parsed = await commands.parseRebasePlan(repoPath, candidate)
        if (generation !== session.generation) return
        if (parsed.status === 'error') {
          session.error = parsed.error
          return
        }
        if (!isRebasePlan(parsed.data)) {
          session.error = invalidError()
          return
        }
        executing = true
        const result = await commands.executeRebasePlan(repoPath, parsed.data)
        if (generation !== session.generation) return
        if (result.status === 'error') {
          session.error = result.error
          session.executionFailed = true
        } else if (!isRebaseExecution(result.data)) {
          session.error = invalidError()
          session.executionFailed = true
        } else {
          session.execution = result.data
          await this.refreshCompletedRepository(repoPath, result.data, tabId)
        }
      } catch (reason: unknown) {
        if (generation === session.generation) {
          session.error = rejectedError(reason)
          session.executionFailed = executing
        }
      } finally {
        if (generation === session.generation) session.busy = false
      }
    },
    async continuePlan(repoPath: string, tabId: TabId | null = null): Promise<void> {
      const session = this.sessionFor(repoPath)
      const pause = session.execution?.pause
      if (session.busy || !pause) return
      const generation = ++session.generation
      session.busy = true
      session.error = null
      try {
        const result = await commands.continueRebasePlan(repoPath, pause)
        if (generation !== session.generation) return
        if (result.status === 'error') session.error = result.error
        else if (!isRebaseExecution(result.data)) session.error = invalidError()
        else {
          session.execution = result.data
          session.executionFailed = false
          await this.refreshCompletedRepository(repoPath, result.data, tabId)
        }
      } catch (reason: unknown) {
        if (generation === session.generation) session.error = rejectedError(reason)
      } finally {
        if (generation === session.generation) session.busy = false
      }
    },
    async refreshCompletedRepository(
      repoPath: string, execution: RebaseExecution, tabId: TabId | null = null,
    ): Promise<void> {
      if (execution.pause !== null) return
      if (tabId !== null && this.resolveTab(tabId) === null) return
      const repository = useRepositoryStore()
      const target = repository.resolveTab(tabId)
      if (target === null || target.state.repoPath !== repoPath) return
      await repository.loadRepository(repoPath, tabId)
    },
  },
})
