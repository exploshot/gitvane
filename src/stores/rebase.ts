import { defineStore } from 'pinia'

import { toIpcError } from '@/utils/ipcError'
import { isRebaseAction, isRebaseExecution, isRebasePlan } from '@/composables/useRebasePlan'
import { isRebaseRecovery, partitionRebaseRecoveryListing } from '@/composables/useRebaseRecovery'
import { isIpcErrorCode } from '@/composables/useWorktrees'
import { REBASE_COPY, REBASE_RECOVERY_UNAVAILABLE_REASONS } from '@/constants/rebase'
import { NO_TAB_INDEX, SINGLE_TAB_REMOVAL } from '@/constants/workspace'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import type { TabId } from '@/stores/workspace'
import { commands } from '@/api/ipcCommands'
import type { IpcError, RebaseExecution, RebasePlan, RebasePause, RebaseRecovery, RebaseRecoveryUnavailable } from '@/types/generated/bindings'

interface RebaseSession {
  generation: number
  busy: boolean
  upstreamOid: string
  headOid: string
  plan: RebasePlan | null
  execution: RebaseExecution | null
  error: IpcError | null
  executionFailed: boolean
  recoveries: RebaseRecovery[]
  unavailableRecoveries: RebaseRecoveryUnavailable[]
  recovery: RebaseRecovery | null
  recoveryGeneration: number
  recoveryState: 'idle' | 'loading' | 'ready' | 'error'
  recoveryError: IpcError | null
  abortConfirmation: { pause: RebasePause; generation: number; recoveryGeneration: number } | null
  replacement: RebaseBase | null
}

export interface RebaseBase {
  upstreamOid: string
  headOid: string
}

export type RebasePlanRequest = 'prepared' | 'incomplete' | 'kept' | 'confirm' | 'blocked'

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
  return toIpcError(reason, REBASE_COPY.failed)
}

function invalidError(): IpcError {
  return { code: 'validation', message: REBASE_COPY.invalid }
}

function clearRebaseError(session: RebaseSession): void {
  session.error = null
}

type RebaseFailureOperation = 'discover' | 'select' | 'abort' | 'action' | 'message' | 'move' | 'build' | 'execute' | 'continue'

function rebaseFailureIdentity(repoPath: string, operation: RebaseFailureOperation, subject: string | null = null) {
  return { kind: 'message' as const, subject: JSON.stringify([repoPath, operation, subject]) }
}

function publishRebaseFailure(repoPath: string, error: IpcError, source: string,
  operation: RebaseFailureOperation, subject: string | null = null): void {
  const identity = rebaseFailureIdentity(repoPath, operation, subject)
  useMessagesStore().add({ key: identity.subject, identity,
    failure: { kind: 'rebase', code: error.code, repository: repoPath },
    severity: 'error', source, text: error.message, detail: error.code })
}

function dismissRebaseFailure(repoPath: string, operation: RebaseFailureOperation, subject: string | null = null): void {
  useMessagesStore().dismissIdentity(rebaseFailureIdentity(repoPath, operation, subject),
    { kind: 'rebase', repository: repoPath })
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
          recoveries: [], unavailableRecoveries: [], recovery: null, recoveryGeneration: 0, recoveryState: 'idle',
          recoveryError: null, abortConfirmation: null, replacement: null,
        }
      }
      return this.sessions[repoPath]
    },
    async loadRecoveries(repoPath: string): Promise<void> {
      const session = this.sessionFor(repoPath)
      if (session.busy) return
      const generation = ++session.recoveryGeneration
      const operationGeneration = session.generation
      session.recoveryState = 'loading'
      session.recoveryError = null
      session.abortConfirmation = null
      try {
        const result = await commands.listRebaseRecoveries(repoPath)
        if (generation !== session.recoveryGeneration || operationGeneration !== session.generation) return
        if (result.status === 'error') {
          session.recoveryError = result.error
          session.recoveryState = 'error'
          publishRebaseFailure(repoPath, result.error, REBASE_COPY.discovering, 'discover')
        } else {
          const listing = partitionRebaseRecoveryListing(result.data)
          if (listing === null) {
            session.recoveryError = invalidError()
            session.recoveryState = 'error'
            publishRebaseFailure(repoPath, session.recoveryError, REBASE_COPY.discovering, 'discover')
          } else {
            session.recoveries = listing.available
            session.unavailableRecoveries = listing.unavailable
            dismissRebaseFailure(repoPath, 'discover')
            for (const recovery of listing.available) {
              const sequencerPath = recovery.execution.pause?.sequencerPath
              if (sequencerPath !== undefined) useMessagesStore().dismissIdentity({
                kind: 'rebase-recovery', subject: `${repoPath}:${sequencerPath}` })
            }
            for (const recovery of listing.unavailable) {
              const subject = recovery.sequencerPath || recovery.registrationPath
              useMessagesStore().add({
                key: `rebase-recovery:${repoPath}:${subject}`,
                identity: { kind: 'rebase-recovery', subject: `${repoPath}:${subject}` },
                severity: 'warning', source: REBASE_COPY.recoveries,
                text: REBASE_RECOVERY_UNAVAILABLE_REASONS[recovery.reason], detail: recovery.detail,
              })
            }
            session.recoveryState = 'ready'
            const currentPath = session.execution?.pause?.sequencerPath
            const current = listing.available.find(recovery => recovery.execution.pause?.sequencerPath === currentPath)
            if (current !== undefined) this.selectRecovery(repoPath, current.execution.pause!.sequencerPath)
            else if (session.plan === null && session.execution === null && listing.available.length === 1 && listing.available[0]!.phase !== 'aborted') {
              this.selectRecovery(repoPath, listing.available[0]!.execution.pause!.sequencerPath)
            }
          }
        }
      } catch (reason: unknown) {
        if (generation === session.recoveryGeneration && operationGeneration === session.generation) {
          session.recoveryError = rejectedError(reason)
          session.recoveryState = 'error'
          publishRebaseFailure(repoPath, session.recoveryError, REBASE_COPY.discovering, 'discover')
        }
      }
    },
    selectRecovery(repoPath: string, sequencerPath: string): void {
      const session = this.sessionFor(repoPath)
      if (session.busy || session.recoveryState !== 'ready') return
      const recovery = session.recoveries.find(item => item.execution.pause?.sequencerPath === sequencerPath)
      if (recovery === undefined) {
        session.error = invalidError()
        publishRebaseFailure(repoPath, session.error, REBASE_COPY.heading, 'select', sequencerPath)
        return
      }
      session.recovery = recovery
      session.plan = recovery.plan
      session.execution = recovery.execution
      session.upstreamOid = recovery.plan.upstreamOid
      session.headOid = recovery.plan.headOid
      session.executionFailed = !recovery.canContinue && recovery.phase !== 'aborted'
      session.abortConfirmation = null
      dismissRebaseFailure(repoPath, 'select', sequencerPath)
    },
    requestAbort(repoPath: string): void {
      const session = this.sessionFor(repoPath)
      session.abortConfirmation = null
      const pause = session.recovery?.execution.pause
      if (session.busy || session.recoveryState !== 'ready' || session.recovery?.canAbort !== true || !pause) return
      session.abortConfirmation = { pause: { ...pause }, generation: session.generation, recoveryGeneration: session.recoveryGeneration }
      useMessagesStore().add({ key: `rebase-abort:${repoPath}`,
        identity: { kind: 'rebase-recovery', subject: `${repoPath}:abort` }, severity: 'warning',
        source: REBASE_COPY.heading, text: REBASE_COPY.abortWarning })
    },
    cancelAbort(repoPath: string): void { this.sessionFor(repoPath).abortConfirmation = null },
    requestPlan(repoPath: string, base: RebaseBase, explicit: boolean): RebasePlanRequest {
      const session = this.sessionFor(repoPath)
      session.replacement = null
      if (session.busy || session.executionFailed || session.execution?.pause || session.recovery !== null) return 'blocked'
      const draft = session.plan !== null && session.execution === null ? session.plan : null
      if (draft !== null) {
        if (!explicit || (draft.upstreamOid === base.upstreamOid && draft.headOid === base.headOid)) return 'kept'
        session.replacement = { ...base }
        return 'confirm'
      }
      if (base.upstreamOid.trim() !== '') session.upstreamOid = base.upstreamOid
      if (base.headOid.trim() !== '') session.headOid = base.headOid
      return session.upstreamOid.trim() !== '' && session.headOid.trim() !== '' ? 'prepared' : 'incomplete'
    },
    canReplaceDraft(repoPath: string): boolean {
      const session = this.sessionFor(repoPath)
      return session.replacement !== null && editable(session) && session.recoveryState !== 'loading'
    },
    async replaceDraft(repoPath: string): Promise<void> {
      const session = this.sessionFor(repoPath)
      const base = session.replacement
      if (base === null || !this.canReplaceDraft(repoPath)) return
      const draft = session.plan
      const previous: RebaseBase = { upstreamOid: session.upstreamOid, headOid: session.headOid }
      session.replacement = null
      session.upstreamOid = base.upstreamOid
      session.headOid = base.headOid
      await this.buildPlan(repoPath)
      if (session.plan !== draft) return
      session.upstreamOid = previous.upstreamOid
      session.headOid = previous.headOid
    },
    keepDraft(repoPath: string): void { this.sessionFor(repoPath).replacement = null },
    discardPlan(repoPath: string): void {
      const session = this.sessionFor(repoPath)
      session.replacement = null
      if (session.busy || session.executionFailed || session.execution?.pause || session.recovery !== null) return
      ++session.generation
      session.plan = null
      session.execution = null
      clearRebaseError(session)
    },
    closeAbortedRecovery(repoPath: string): void {
      const session = this.sessionFor(repoPath)
      if (session.busy || session.recovery?.phase !== 'aborted') return
      ++session.generation
      session.recovery = null
      session.plan = null
      session.execution = null
      session.executionFailed = false
      clearRebaseError(session)
      session.abortConfirmation = null
      void this.loadRecoveries(repoPath)
    },
    async confirmAbort(repoPath: string): Promise<void> {
      const session = this.sessionFor(repoPath)
      const confirmation = session.abortConfirmation
      session.abortConfirmation = null
      if (session.busy || confirmation === null || session.recovery?.canAbort !== true
        || confirmation.generation !== session.generation || confirmation.recoveryGeneration !== session.recoveryGeneration
        || confirmation.pause.sequencerPath !== session.recovery.execution.pause?.sequencerPath) return
      const generation = ++session.generation
      session.busy = true
      session.error = null
      try {
        const result = await commands.abortRebase(repoPath, confirmation.pause)
        if (generation !== session.generation) return
        if (result.status === 'error') session.error = result.error
        else if (!isRebaseRecovery(result.data) || result.data.phase !== 'aborted'
          || result.data.execution.pause?.sequencerPath !== confirmation.pause.sequencerPath) session.error = invalidError()
        else {
          session.recoveries = session.recoveries.map(recovery => recovery.execution.pause?.sequencerPath === confirmation.pause.sequencerPath ? result.data : recovery)
          session.recovery = result.data
          session.plan = result.data.plan
          session.execution = result.data.execution
          session.executionFailed = false
        }
        if (session.error !== null) publishRebaseFailure(repoPath, session.error, REBASE_COPY.abort, 'abort')
        else {
          dismissRebaseFailure(repoPath, 'abort')
          useMessagesStore().dismissIdentity({ kind: 'rebase-recovery', subject: `${repoPath}:abort` })
        }
      } catch (reason: unknown) {
        if (generation === session.generation) {
          session.error = rejectedError(reason)
          publishRebaseFailure(repoPath, session.error, REBASE_COPY.abort, 'abort')
        }
      } finally {
        if (generation === session.generation) session.busy = false
      }
    },
    changeAction(repoPath: string, index: number, action: unknown): void {
      const session = this.sessionFor(repoPath)
      if (!editable(session)) return
      const step = session.plan?.steps[index]
      if (!step || !isRebaseAction(action)) {
        session.error = invalidError()
        publishRebaseFailure(repoPath, session.error, REBASE_COPY.heading, 'action', String(index))
        return
      }
      step.action = action
      step.message = action === 'reword' ? '' : null
      clearRebaseError(session)
      dismissRebaseFailure(repoPath, 'action', String(index))
    },
    changeMessage(repoPath: string, index: number, message: string): void {
      const session = this.sessionFor(repoPath)
      if (!editable(session)) return
      const step = session.plan?.steps[index]
      if (!step || step.action !== 'reword') {
        session.error = invalidError()
        publishRebaseFailure(repoPath, session.error, REBASE_COPY.heading, 'message', String(index))
        return
      }
      step.message = message
      clearRebaseError(session)
      dismissRebaseFailure(repoPath, 'message', String(index))
    },
    moveStep(repoPath: string, index: number, offset: number): void {
      const session = this.sessionFor(repoPath)
      if (!editable(session)) return
      const steps = session.plan?.steps
      const destination = index + offset
      if (!steps || !Number.isInteger(index) || !Number.isInteger(destination) ||
        !steps[index] || !steps[destination]) {
        session.error = invalidError()
        publishRebaseFailure(repoPath, session.error, REBASE_COPY.heading, 'move', JSON.stringify([index, offset]))
        return
      }
      const [step] = steps.splice(index, 1)
      steps.splice(destination, 0, step)
      clearRebaseError(session)
      dismissRebaseFailure(repoPath, 'move', JSON.stringify([index, offset]))
    },
    async buildPlan(repoPath: string): Promise<void> {
      const session = this.sessionFor(repoPath)
      if (session.busy || session.recoveryState === 'loading' || session.execution?.pause || session.executionFailed) return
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
          session.recovery = null
        }
        if (session.error !== null) publishRebaseFailure(repoPath, session.error, REBASE_COPY.build, 'build')
        else dismissRebaseFailure(repoPath, 'build')
      } catch (reason: unknown) {
        if (generation === session.generation) {
          session.error = rejectedError(reason)
          publishRebaseFailure(repoPath, session.error, REBASE_COPY.build, 'build')
        }
      } finally {
        if (generation === session.generation) session.busy = false
      }
    },
    async executePlan(repoPath: string, tabId: TabId | null = null): Promise<void> {
      const session = this.sessionFor(repoPath)
      if (!editable(session) || !session.plan || session.recoveryState === 'loading') return
      if (session.recoveries.some(recovery => recovery.phase !== 'aborted')) {
        session.error = invalidError()
        publishRebaseFailure(repoPath, session.error, REBASE_COPY.heading, 'execute')
        return
      }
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
          publishRebaseFailure(repoPath, session.error, REBASE_COPY.busy, 'execute')
          return
        }
        if (!isRebasePlan(parsed.data)) {
          session.error = invalidError()
          publishRebaseFailure(repoPath, session.error, REBASE_COPY.busy, 'execute')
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
        if (session.error !== null) publishRebaseFailure(repoPath, session.error, REBASE_COPY.busy, 'execute')
        else dismissRebaseFailure(repoPath, 'execute')
      } catch (reason: unknown) {
        if (generation === session.generation) {
          session.error = rejectedError(reason)
          session.executionFailed = executing
          publishRebaseFailure(repoPath, session.error, REBASE_COPY.busy, 'execute')
        }
      } finally {
        if (generation === session.generation) session.busy = false
      }
    },
    async continuePlan(repoPath: string, tabId: TabId | null = null): Promise<void> {
      const session = this.sessionFor(repoPath)
      const pause = session.execution?.pause
      if (session.busy || !pause || session.recovery?.canContinue === false) return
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
          session.recovery = null
          await this.refreshCompletedRepository(repoPath, result.data, tabId)
        }
        if (session.error !== null) publishRebaseFailure(repoPath, session.error, REBASE_COPY.busy, 'continue')
        else dismissRebaseFailure(repoPath, 'continue')
      } catch (reason: unknown) {
        if (generation === session.generation) {
          session.error = rejectedError(reason)
          publishRebaseFailure(repoPath, session.error, REBASE_COPY.busy, 'continue')
        }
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
