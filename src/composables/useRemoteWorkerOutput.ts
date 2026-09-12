import { Channel, isTauri } from '@tauri-apps/api/core'
import { onBeforeUnmount, onMounted, watch } from 'vue'
import { isWorkerOutput } from '@/composables/remoteWorkerEvents'
import { WORKER_COPY } from '@/constants/remoteWorkers'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useRemoteWorkersStore } from '@/stores/remoteWorkers'
import { commands } from '@/types/generated/bindings'
import type { RemoteWorkerOutputEvent, RemoteWorkerSubscription } from '@/types/generated/bindings'

const MAX_UNACKNOWLEDGED = 64
export function useRemoteWorkerOutput(): void {
  const connections = useRemoteConnectionsStore()
  const workers = useRemoteWorkersStore()
  let alive = true
  let mounted = false
  let active = false
  let generation = 0
  let previousSubscription: number | null = null
  let release: () => void = () => undefined

  function start(): void {
    if (!alive || !mounted || active || !connections.windowRegistered) return
    active = true
    const ownGeneration = ++generation
    const current = () => alive && ownGeneration === generation && connections.windowRegistered
    let failed = false
    let subscription: RemoteWorkerSubscription | null = null
    let delivered = 0
    let acknowledged = 0
    let acknowledging = false
    const early: RemoteWorkerOutputEvent[] = []
    release = () => { early.length = 0 }

    function fail(message: string): void {
      if (!current() || failed) return
      failed = true
      early.length = 0
      workers.retire(message)
      void connections.closeWindow()
    }
    async function acknowledge(): Promise<void> {
      if (acknowledging || subscription === null) return
      acknowledging = true
      try {
        while (current() && !failed && acknowledged < delivered) {
          const count = delivered
          const result = await commands.acknowledgeRemoteWorkerOutput(subscription.id, count)
          if (!current() || failed) return
          if (result.status === 'error') { fail(result.error.message); return }
          acknowledged = count
        }
      } catch { fail(WORKER_COPY.unavailable) }
      finally { acknowledging = false }
    }
    function consume(frame: RemoteWorkerOutputEvent): void {
      if (!Number.isSafeInteger(delivered + 1)) { fail(WORKER_COPY.capacity); return }
      workers.receive(frame)
      delivered += 1
      void acknowledge()
    }
    void (async () => {
      try {
        const output = new Channel<RemoteWorkerOutputEvent>()
        output.onmessage = payload => {
          if (!current() || failed) return
          if (!isWorkerOutput(payload)) { fail(WORKER_COPY.invalid); return }
          if (subscription === null) {
            if (early.length >= MAX_UNACKNOWLEDGED) { fail(WORKER_COPY.capacity); return }
            early.push(payload)
          } else consume(payload)
        }
        const result = await commands.subscribeRemoteWorkerOutput(output)
        if (!current() || failed) return
        if (result.status === 'error') { fail(result.error.message); return }
        if (!Number.isSafeInteger(result.data.id) || result.data.id <= 0 || result.data.id === previousSubscription
          || !Number.isSafeInteger(result.data.unacknowledgedLimit) || result.data.unacknowledgedLimit < 1
          || result.data.unacknowledgedLimit > MAX_UNACKNOWLEDGED || early.length > result.data.unacknowledgedLimit) {
          fail(WORKER_COPY.invalid)
          return
        }
        subscription = result.data
        previousSubscription = subscription.id
        workers.subscriptionReady()
        for (const frame of early) consume(frame)
        early.length = 0
      } catch { fail(WORKER_COPY.unavailable) }
    })()
  }
  watch(() => connections.windowRegistered, registered => {
    if (!registered) {
      generation += 1
      release()
      active = false
      workers.retire(workers.connectionError ?? WORKER_COPY.interrupted)
    } else start()
  }, { flush: 'sync' })
  onMounted(() => {
    if (!isTauri()) return
    mounted = true
    if (connections.windowRegistered) start()
    else void connections.ensureWindowRegistered().then(registered => {
      if (alive && !registered) workers.retire(WORKER_COPY.unavailable)
    })
  })
  watch(() => Object.values(connections.connections).map(connection => [connection.endpoint, connection.sessionId, connection.incarnation, connection.health.status]), () => {
    const endpoints = new Set([...Object.keys(workers.profiles), ...Object.keys(workers.runs), ...Object.keys(workers.pending)])
    for (const endpoint of endpoints) {
      const connection = connections.recordFor(endpoint)
      const state = workers.runs[endpoint]?.origin ?? workers.pending[endpoint] ?? workers.profiles[endpoint]
      if (connection === null || connection.health.status === 'disconnected'
        || state?.sessionId !== connection.sessionId || state?.incarnation !== connection.incarnation) workers.retireEndpoint(endpoint)
    }
  })
  onBeforeUnmount(() => {
    alive = false
    release()
    generation += 1
    workers.retire()
  })
}
