import { defineStore } from 'pinia'
import { reactive } from 'vue'
import { commands } from '@/types/generated/bindings'
import { COUPLING_COPY } from '@/constants/repositoryCoupling'
import { useMessagesStore } from '@/stores/messages'
import { errorMessage } from '@/utils/ipcError'

type CouplingStatus = 'idle' | 'loading' | 'ready' | 'unavailable' | 'error'
interface CouplingState {
  status: CouplingStatus
  failure: string | null
  selectionLimit: { selected: number; limit: number } | null
  generation: number
}

export const useRepositoryCouplingStore = defineStore('repositoryCoupling', () => {
  const records = reactive<Record<string, CouplingState>>({})

  function record(key: string): CouplingState {
    const existing = records[key]
    if (existing !== undefined) return existing
    const created = reactive<CouplingState>({ status: 'idle', failure: null, selectionLimit: null, generation: 0 })
    records[key] = created
    return created
  }

  async function load(key: string, repoPath: string, paths: string[], context: 'review' | 'commit'): Promise<void> {
    const state = record(key)
    const messageKey = JSON.stringify(['coupling', repoPath, [...paths].sort(), context])
    const notice = (subject: string) => {
      const key = JSON.stringify([messageKey, subject])
      return { key, identity: { kind: 'message' as const, subject: key } }
    }
    const generation = ++state.generation
    state.status = 'loading'
    state.failure = null
    state.selectionLimit = null
    const messages = useMessagesStore()
    try {
      const result = await commands.getRepositoryCoupling(repoPath, paths)
      if (generation !== state.generation) return
      if (result.status === 'error') {
        state.failure = result.error.message
        state.status = 'error'
        messages.add({ ...notice('failure'), severity: 'error',
          source: COUPLING_COPY.working, text: state.failure }, { renewExisting: true })
        return
      }
      const report = result.data
      if (report.status === 'unavailable' && typeof report.reason === 'object'
        && report.reason !== null && 'selectionLimit' in report.reason) {
        state.selectionLimit = report.reason.selectionLimit
        state.status = 'unavailable'
        return
      }
      if (report.status === 'unavailable'
        || !paths.every(path => report.observedPaths.includes(path) || report.unobservedPaths.includes(path))) {
        state.status = 'unavailable'
        messages.add({ ...notice('unavailable'), severity: 'warning', source: COUPLING_COPY.working,
          text: COUPLING_COPY.unavailable }, { renewExisting: true })
        return
      }
      for (const warning of report.missing) {
        messages.add({ ...notice(JSON.stringify([warning.path, warning.companion])),
          severity: 'warning', source: COUPLING_COPY.working,
          text: context === 'review' ? COUPLING_COPY.reviewWarning(warning.path, warning.companion)
            : COUPLING_COPY.commitWarning(warning.path, warning.companion) }, { renewExisting: true })
      }
      if (report.unobservedPaths.length > 0) messages.add({ ...notice('unobserved'),
        severity: 'warning', source: COUPLING_COPY.working,
        text: COUPLING_COPY.unobservedPaths(report.unobservedPaths.length), detail: report.unobservedPaths.join('\n') },
        { renewExisting: true })
      state.status = 'ready'
    } catch (reason: unknown) {
      if (generation !== state.generation) return
      state.failure = errorMessage(reason, COUPLING_COPY.unavailable)
      state.status = 'error'
      messages.add({ ...notice('failure'), severity: 'error',
        source: COUPLING_COPY.working, text: state.failure }, { renewExisting: true })
    }
  }

  function cancel(key: string): void {
    const state = records[key]
    if (state !== undefined) {
      state.generation += 1
      delete records[key]
    }
  }

  return { records, load, cancel }
})
