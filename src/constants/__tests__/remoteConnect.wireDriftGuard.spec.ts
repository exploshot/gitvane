import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'

import {
  REMOTE_CONNECT_LIMITS, REMOTE_CONNECT_PORT, REMOTE_CONNECT_SCHEMA_VERSION, remoteConnectFailureMessage,
} from '@/constants/remoteConnect'

// see NGG-244: no IPC exposes these Rust consts as DATA (specta emits
// field TYPES only), so this reads the two source files as the only
// ground truth. Any renamed/removed const fails loudly, never silently.
const ROOT = process.cwd()
const REMOTE_CONNECT_RS = 'crates/shared-types/src/remote_connect.rs'
const REMOTE_PROTOCOL_RS = 'crates/shared-types/src/remote_protocol.rs'
const read = (path: string): string => readFileSync(resolve(ROOT, path), 'utf8')

function rustIntegerConst(source: string, name: string): number {
  const pattern = new RegExp(`\\bconst ${name}\\s*:\\s*(?:u8|u16|u32|u64|usize)\\s*=\\s*(\\d+)\\s*;`, 'g')
  const matches = [...source.matchAll(pattern)]
  expect(matches, `expected exactly one integer const named ${name}`).toHaveLength(1)
  const value = matches[0]?.[1]
  if (value === undefined) throw new Error(`unreachable: ${name} matched without a captured digit group`)
  return Number(value)
}

function rustEnumVariants(source: string, enumName: string): string[] {
  const pattern = new RegExp(`pub enum ${enumName} \\{([\\s\\S]*?)\\n\\}`)
  const match = source.match(pattern)
  expect(match, `expected exactly one enum named ${enumName}`).not.toBeNull()
  const body = match?.[1]
  if (body === undefined) throw new Error(`unreachable: ${enumName} matched without a captured body`)
  return [...body.matchAll(/^\s*([A-Z][A-Za-z0-9]*),?\s*$/gm)].map(entry => entry[1] as string)
}

function pascalToCamel(name: string): string {
  return name.charAt(0).toLowerCase() + name.slice(1)
}

describe('NGG-244 remote-connect wire contract drift guard', () => {
  it('matches every hand-mirrored byte/character limit and the schema version', () => {
    const connect = read(REMOTE_CONNECT_RS)
    const protocol = read(REMOTE_PROTOCOL_RS)
    expect(rustIntegerConst(connect, 'REMOTE_CONNECT_SCHEMA_VERSION')).toBe(REMOTE_CONNECT_SCHEMA_VERSION)
    expect(rustIntegerConst(connect, 'HOST_BYTES')).toBe(REMOTE_CONNECT_LIMITS.hostBytes)
    expect(rustIntegerConst(connect, 'USER_BYTES')).toBe(REMOTE_CONNECT_LIMITS.userBytes)
    expect(rustIntegerConst(connect, 'PATH_BYTES')).toBe(REMOTE_CONNECT_LIMITS.pathBytes)
    expect(rustIntegerConst(connect, 'MAX_REMOTE_CONNECT_BYTES')).toBe(REMOTE_CONNECT_LIMITS.payloadBytes)
    expect(rustIntegerConst(protocol, 'MAX_DETAIL_CHARACTERS')).toBe(REMOTE_CONNECT_LIMITS.labelCharacters)
  })

  // see NGG-244/NGG-273: port.max=65535 is structural, not covered here.
  // min=1 backs a zero-port rejection duplicated per port-bearing wire
  // struct (WireConnectIntent, WireDirectoryRequest) - both must reject it.
  it('matches the zero-port rejection backing REMOTE_CONNECT_PORT.min', () => {
    const connect = read(REMOTE_CONNECT_RS)
    const matches = [...connect.matchAll(/if wire\.port == 0 \{/g)]
    expect(matches, 'expected a zero-port rejection per port-bearing wire struct').toHaveLength(2)
    expect(REMOTE_CONNECT_PORT.min).toBe(1)
  })

  // see NGG-62: a backend failure code the generated bindings predate
  // must not render blank - read the Rust enum directly so a NEW variant
  // is covered before a types regen ever runs, not only after.
  it('never lets a real backend RemoteConnectFailureCode variant render blank', () => {
    const connect = read(REMOTE_CONNECT_RS)
    const variants = rustEnumVariants(connect, 'RemoteConnectFailureCode')
    expect(variants.length).toBeGreaterThanOrEqual(15)
    for (const variant of variants) {
      const code = pascalToCamel(variant)
      const message = remoteConnectFailureMessage(code)
      expect(message.length, `expected a non-empty message for ${code}`).toBeGreaterThan(0)
    }
  })
})
