import { beforeEach, vi } from 'vitest'

const counter = vi.hoisted(() => ({ value: 0 }))

vi.mock('@/utils/jobId', () => ({
  issueJobId: async (queryKey: string) => ({ queryKey, sequence: ++counter.value }),
  ephemeralJobId: async (command: string, args: unknown[]) => ({ queryKey: JSON.stringify([command, args]), sequence: ++counter.value }),
}))

beforeEach(() => { counter.value = 0 })
