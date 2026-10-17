import { beforeEach, vi } from 'vitest'
import { setTestHostPlatform } from '@/tests/support/hostPlatform'

const counter = vi.hoisted(() => ({ value: 0 }))

vi.mock('@/utils/jobId', () => ({
  issueJobId: async (queryKey: string) => ({ queryKey, sequence: ++counter.value }),
  ephemeralJobId: async (command: string, args: unknown[]) => ({ queryKey: JSON.stringify([command, args]), sequence: ++counter.value }),
}))

beforeEach(() => {
  counter.value = 0
  setTestHostPlatform('linux')
})
