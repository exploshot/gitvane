export type ReadAdmission<T> = { status: 'completed'; value: T } | { status: 'superseded' }
export type ReadPriority = 'foreground' | 'refresh'

interface PendingRead {
  execute: () => Promise<void>
  supersede: () => void
}

interface ReadLane {
  foreground: PendingRead | null
  refresh: PendingRead | null
}

export function createLatestReadQueue<Key>() {
  const lanes = new Map<Key, ReadLane>()

  async function drain(key: Key, lane: ReadLane, first: PendingRead): Promise<void> {
    let pending: PendingRead | null = first
    while (pending !== null) {
      await pending.execute()
      if (lane.foreground !== null) {
        pending = lane.foreground
        lane.foreground = null
      } else {
        pending = lane.refresh
        lane.refresh = null
      }
    }
    lanes.delete(key)
  }

  function run<T>(key: Key, current: () => boolean, read: () => Promise<T>, priority: ReadPriority = 'foreground'): Promise<ReadAdmission<T>> {
    return new Promise((resolve, reject) => {
      const pending: PendingRead = {
        supersede: () => resolve({ status: 'superseded' }),
        execute: async () => {
          try {
            if (!current()) { resolve({ status: 'superseded' }); return }
            resolve({ status: 'completed', value: await read() })
          } catch (reason: unknown) {
            reject(reason)
          }
        },
      }
      const lane = lanes.get(key)
      if (lane !== undefined) {
        lane[priority]?.supersede()
        lane[priority] = pending
        return
      }
      const created: ReadLane = { foreground: null, refresh: null }
      lanes.set(key, created)
      void drain(key, created, pending)
    })
  }

  return { run }
}
