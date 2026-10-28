import { defineStore } from 'pinia'
import { commands } from '@/api/ipcCommands'
import { GUEST_LAYER_COPY, GUEST_LAYER_JOB_KEYS, GUEST_LAYER_ROWS } from '@/constants/settings'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { issueJobId } from '@/utils/jobId'
import { isJobSuperseded, retryTransientRead } from '@/utils/ipcError'
import type { GuestLayerStatus } from '@/types/generated/bindings'

export type GuestLayerName = typeof GUEST_LAYER_ROWS[number]['name']
export type GuestLayerViewState = 'absent' | 'fetching' | 'installed' | 'digestMismatch' | 'unavailable'

function deferredReplay(retry: () => void): { request: () => void; finish: () => void; cancel: () => void } {
  let running = true
  let requested = false
  let cancelled = false
  return {
    request: () => { if (cancelled) return; if (running) requested = true; else retry() },
    finish: () => { running = false; if (requested) retry() },
    cancel: () => { cancelled = true; requested = false },
  }
}

export const useGuestLayersStore = defineStore('guestLayers', {
  state: () => ({
    statuses: [] as GuestLayerStatus[],
    phase: 'loading' as 'loading' | 'ready' | 'unavailable',
    pending: null as string | null,
    pendingFetch: null as GuestLayerName | null,
  }),
  getters: {
    layer: state => (name: GuestLayerName): GuestLayerStatus | undefined => state.statuses.find(item => item.name === name),
    stateFor(): (name: GuestLayerName) => GuestLayerViewState {
      return name => {
        if (this.pendingFetch === name) return 'fetching'
        if (this.phase === 'unavailable') return 'unavailable'
        const layer = this.layer(name)
        if (layer === undefined) return 'unavailable'
        if (layer.fetching) return 'fetching'
        if (layer.installed) return 'installed'
        return layer.corrupt ? 'digestMismatch' : 'absent'
      }
    },
  },
  actions: {
    async load(): Promise<void> {
      this.phase = 'loading'
      const replay = deferredReplay(() => { void this.load() })
      try {
        const result = await useBackgroundTasksStore().track(
          { kind: 'guest-layer', phase: 'running', subject: GUEST_LAYER_COPY.loading },
          async submitJob => {
            const job = await issueJobId(GUEST_LAYER_JOB_KEYS.status)
            submitJob(job, replay.request)
            const response = await commands.getGuestLayerStatus(job)
            if (response.status === 'error') throw response.error
            return response.data
          },
          { pollDuringRun: true, retry: { available: () => true, run: () => { void this.load() } } },
        )
        this.statuses = result
        this.phase = 'ready'
      } catch (reason: unknown) {
        if (!isJobSuperseded(reason)) {
          this.statuses = []
          this.phase = 'unavailable'
        }
      } finally {
        replay.finish()
      }
    },
    async fetch(name: GuestLayerName): Promise<void> {
      if (this.pending !== null) return
      this.pending = name
      this.pendingFetch = name
      const replay = deferredReplay(() => { void this.fetch(name) })
      try {
        await useBackgroundTasksStore().track(
          { kind: 'guest-layer', phase: 'running', subject: GUEST_LAYER_COPY.fetchJob(name) },
          async submitJob => {
            const job = await issueJobId(`${GUEST_LAYER_JOB_KEYS.fetch}:${name}`)
            submitJob(job, replay.request)
            const result = await commands.fetchGuestLayer(name, job)
            if (result.status === 'error') throw result.error
            return result.data
          },
          { pollDuringRun: true, retry: {
            available: () => this.pending === null,
            run: () => { void this.fetch(name) },
          } },
        )
        await this.load()
      } catch (reason: unknown) {
        if (!isJobSuperseded(reason)) await this.load()
      } finally {
        this.pending = null
        this.pendingFetch = null
        replay.finish()
      }
    },
    async remove(name: GuestLayerName): Promise<void> {
      await this.removeSelected(name, GUEST_LAYER_COPY.removeJob(name))
    },
    async removeAll(): Promise<void> {
      await this.removeSelected(null, GUEST_LAYER_COPY.removeAllJob)
    },
    async removeSelected(name: GuestLayerName | null, subject: string): Promise<void> {
      if (this.pending !== null) return
      this.pending = name ?? GUEST_LAYER_COPY.removeAllJob
      const replay = deferredReplay(() => { void this.removeSelected(name, subject) })
      try {
        await useBackgroundTasksStore().track(
          { kind: 'guest-layer', phase: 'running', subject },
          async submitJob => {
            const key = name === null ? GUEST_LAYER_JOB_KEYS.removeAll : `${GUEST_LAYER_JOB_KEYS.remove}:${name}`
            const result = await retryTransientRead(async () => {
              const job = await issueJobId(key)
              submitJob(job, replay.request)
              return commands.removeGuestLayer(name, job)
            }, { wait: () => this.pending !== null })
            if (result.status === 'error') throw result.error
            return result.data
          },
          { pollDuringRun: true, retry: {
            available: () => this.pending === null,
            run: () => { void this.removeSelected(name, subject) },
          } },
        )
        await this.load()
      } catch (reason: unknown) {
        if (!isJobSuperseded(reason)) await this.load()
      } finally {
        this.pending = null
        replay.cancel()
      }
    },
    async prune(): Promise<void> {
      if (this.pending !== null) return
      this.pending = GUEST_LAYER_COPY.pruneJob
      const replay = deferredReplay(() => { void this.prune() })
      try {
        await useBackgroundTasksStore().track(
          { kind: 'guest-layer', phase: 'running', subject: GUEST_LAYER_COPY.pruneJob },
          async submitJob => {
            const job = await issueJobId(GUEST_LAYER_JOB_KEYS.prune)
            submitJob(job, replay.request)
            const result = await commands.pruneGuestLayers(job)
            if (result.status === 'error') throw result.error
            return result.data
          },
          { pollDuringRun: true, retry: {
            available: () => this.pending === null,
            run: () => { void this.prune() },
          } },
        )
        await this.load()
      } catch (reason: unknown) {
        if (!isJobSuperseded(reason)) await this.load()
      } finally {
        this.pending = null
        replay.finish()
      }
    },
  },
})
