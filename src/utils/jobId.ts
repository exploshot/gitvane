import { commands } from '@/api/ipcCommands'
import type { JobId } from '@/types/generated/bindings'

const HASH_OFFSET = 0xcbf29ce484222325n
const HASH_PRIME = 0x100000001b3n
const HASH_MASK = 0xffffffffffffffffn
const HASH_WIDTH = 16
const WINDOW_SESSION = crypto.randomUUID()

function canonical(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(canonical)
  if (value !== null && typeof value === 'object') {
    return Object.fromEntries(Object.entries(value).filter(([, entry]) => entry !== undefined)
      .sort(([left], [right]) => left < right ? -1 : left > right ? 1 : 0)
      .map(([key, entry]) => [key, canonical(entry)]))
  }
  return value
}

export async function ephemeralJobId(command: string, args: unknown[]): Promise<JobId> {
  const payload = JSON.stringify(canonical([command, args]))
  if (payload === undefined) throw new Error('invalid job query arguments')
  let hash = HASH_OFFSET
  for (let index = 0; index < payload.length; index += 1) {
    hash = (hash ^ BigInt(payload.charCodeAt(index))) * HASH_PRIME & HASH_MASK
  }
  return issueJobId(`${command}${hash.toString(16).padStart(HASH_WIDTH, '0')}:${WINDOW_SESSION}`)
}

export async function issueJobId(queryKey: string): Promise<JobId> {
  const result = await commands.issueJobSequence()
  if (result.status === 'error') throw new Error(result.error.message)
  return { queryKey, sequence: result.data }
}
