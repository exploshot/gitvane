import { defineStore } from 'pinia'
import { reactive } from 'vue'
import { CiInsightsApiError, getCiInsights } from '@/api/ciInsights'
import { CI_INSIGHTS_COPY } from '@/constants/ciInsights'
import { REMOTE_SESSION_ERROR_CODES, REPOSITORY_GONE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { useMessagesStore } from '@/stores/messages'
import type { CiInsights, ProviderRepository } from '@/types/generated/bindings'

interface CiInsightsState {
  result: CiInsights
  loading: boolean
  failure: { code: string; message: string } | null
  generation: number
}

function emptyResult(): CiInsights {
  return { kind: 'unavailable', data: { reason: 'repositoryUnavailable' } }
}

export const useCiInsightsStore = defineStore('ciInsights', () => {
  const records = reactive<Record<string, CiInsightsState>>({})

  function record(key: string): CiInsightsState {
    const existing = records[key]
    if (existing !== undefined) return existing
    const created = reactive<CiInsightsState>({ result: emptyResult(), loading: false, failure: null, generation: 0 })
    records[key] = created
    return created
  }

  async function refresh(key: string, repository: ProviderRepository, number: number): Promise<void> {
    const state = record(key)
    const messageKey = JSON.stringify(['ci-insights', repository.connectionId, repository.remoteId,
      repository.fullPath, number])
    const identity = { kind: 'message' as const, subject: messageKey }
    const generation = ++state.generation
    state.result = emptyResult()
    state.failure = null
    state.loading = true
    try {
      const report = await getCiInsights(repository, number)
      if (state.generation !== generation) return
      state.result = report
      if (report.kind === 'unavailable') useMessagesStore().add({ key: messageKey, identity,
        severity: 'warning', source: CI_INSIGHTS_COPY.title, text: CI_INSIGHTS_COPY.unavailable[report.data.reason] },
        { renewExisting: true })
    } catch (error) {
      if (state.generation !== generation) return
      if (error instanceof CiInsightsApiError && REPOSITORY_GONE_ERROR_CODES.has(error.ipcError.code)) {
        state.result = emptyResult()
      } else if (error instanceof CiInsightsApiError && REMOTE_SESSION_ERROR_CODES.has(error.ipcError.code)) {
        state.result = { kind: 'unavailable', data: { reason: 'remoteSession' } }
      } else {
        state.failure = error instanceof CiInsightsApiError ? error.ipcError : { code: 'ipc', message: CI_INSIGHTS_COPY.failed }
        useMessagesStore().add({ key: messageKey, identity, severity: 'error', source: CI_INSIGHTS_COPY.title,
          text: state.failure.message }, { renewExisting: true })
      }
      if (state.failure === null && state.result.kind === 'unavailable') useMessagesStore().add({ key: messageKey, identity,
        severity: 'warning', source: CI_INSIGHTS_COPY.title, text: CI_INSIGHTS_COPY.unavailable[state.result.data.reason] },
        { renewExisting: true })
    } finally {
      if (state.generation === generation) state.loading = false
    }
  }

  function cancel(key: string): void {
    const state = records[key]
    if (state !== undefined) {
      state.generation += 1
      delete records[key]
    }
  }

  return { records, refresh, cancel }
})
