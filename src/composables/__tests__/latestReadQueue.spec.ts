import { describe, expect, it, vi } from 'vitest'

import { createLatestReadQueue } from '@/composables/latestReadQueue'

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason: Error) => void
  const promise = new Promise<T>((accept, refuse) => { resolve = accept; reject = refuse })
  return { promise, resolve, reject }
}

describe('latest read admission', () => {
  it('admits one active read and only the newest of forty queued selections', async () => {
    const queue = createLatestReadQueue<string>()
    const first = deferred<string>()
    const invoked: string[] = []
    const active = queue.run('tab:working', () => true, () => { invoked.push('first'); return first.promise })
    const selections = Array.from({ length: 40 }, (_, index) => `file-${index % 3}-${index}`)
    expect(new Set(selections).size).toBe(40)
    const queued = selections.map(path => queue.run('tab:working', () => true, async () => { invoked.push(path); return path }))
    expect(invoked).toEqual(['first'])
    const superseded = await Promise.all(queued.slice(0, -1))
    expect(superseded).toHaveLength(39)
    expect(superseded.every(result => result.status === 'superseded')).toBe(true)
    first.resolve('first')
    await active
    expect(await queued[39]).toEqual({ status: 'completed', value: selections[39] })
    expect(invoked).toEqual(['first', selections[39]])
  })

  it('coalesces refresh bursts behind foreground work without invoking refresh early', async () => {
    const queue = createLatestReadQueue<string>()
    const first = deferred<void>()
    const order: string[] = []
    const active = queue.run('working', () => true, async () => { await first.promise; order.push('published') })
    const refreshes = Array.from({ length: 12 }, (_, index) => queue.run('working', () => true, async () => { order.push(`refresh-${index}`) }, 'refresh'))
    const selected = queue.run('working', () => true, async () => { order.push('selected') })
    expect(order).toEqual([])
    first.resolve()
    await Promise.all([active, selected, ...refreshes])
    expect(refreshes).toHaveLength(12)
    expect(order).toEqual(['published', 'selected', 'refresh-11'])
  })

  it('preserves A to B to A intent without treating the last A as an active-read cache hit', async () => {
    const queue = createLatestReadQueue<string>()
    const first = deferred<string>()
    const read = vi.fn(async (path: string) => path)
    const active = queue.run('working', () => true, () => first.promise)
    const middle = queue.run('working', () => true, () => read('B'))
    const last = queue.run('working', () => true, () => read('A'))
    expect(await middle).toEqual({ status: 'superseded' })
    first.resolve('A')
    await active
    expect(await last).toEqual({ status: 'completed', value: 'A' })
    expect(read).toHaveBeenCalledTimes(1)
    expect(read).toHaveBeenCalledWith('A')
  })

  it('checks queued ownership immediately before dispatch after reset or disposal', async () => {
    const queue = createLatestReadQueue<string>()
    const first = deferred<void>()
    let current = true
    const read = vi.fn(async () => 'stale')
    const active = queue.run('working', () => true, () => first.promise)
    const queued = queue.run('working', () => current, read)
    current = false
    first.resolve()
    await active
    expect(await queued).toEqual({ status: 'superseded' })
    expect(read).not.toHaveBeenCalled()
  })

  it('releases a rejected active read and keeps the next read usable', async () => {
    const queue = createLatestReadQueue<string>()
    const first = deferred<void>()
    const active = queue.run('working', () => true, () => first.promise)
    const rejection = expect(active).rejects.toThrow('transport failed')
    const queued = queue.run('working', () => true, async () => 'next')
    first.reject(new Error('transport failed'))
    await rejection
    expect(await queued).toEqual({ status: 'completed', value: 'next' })
    expect(await queue.run('working', () => true, async () => 'later')).toEqual({ status: 'completed', value: 'later' })
  })

  it('isolates tabs and working/history lanes while a list followed by hydration remains one operation', async () => {
    const queue = createLatestReadQueue<string>()
    const first = deferred<string>()
    const order: string[] = []
    const active = queue.run('tab-a:history', () => true, async () => { order.push(await first.promise); order.push(await Promise.resolve('file')); return 'hydrated' })
    const independent = await Promise.all(['tab-a:working', 'tab-b:history'].map(key => queue.run(key, () => true, async () => key)))
    expect(independent).toHaveLength(2)
    expect(independent.map(result => result.status)).toEqual(['completed', 'completed'])
    expect(order).toEqual([])
    first.resolve('list')
    expect(await active).toEqual({ status: 'completed', value: 'hydrated' })
    expect(order).toEqual(['list', 'file'])
  })
})
