import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'

import {
  REMOTE_CONNECT_FAILURE_SCHEMA_VERSION, REMOTE_CONNECT_LIMITS, REMOTE_CONNECT_PORT, REMOTE_CONNECT_SCHEMA_VERSION, SSH_CONFIG_PORT, remoteConnectFailureMessage,
} from '@/constants/remoteConnect'
import { rustEnumVariants } from '@/tests/support/rustSource'

// see NGG-244: no IPC exposes these Rust consts as DATA (specta emits
// field TYPES only), so this reads the two source files as the only
// ground truth. Any renamed/removed const fails loudly, never silently.
const ROOT = process.cwd()
const REMOTE_CONNECT_RS = 'crates/shared-types/src/remote_connect.rs'
const REMOTE_PROTOCOL_RS = 'crates/shared-types/src/remote_protocol.rs'
const REMOTE_PATH_RS = 'crates/shared-types/src/remote_path.rs'
const read = (path: string): string => readFileSync(resolve(ROOT, path), 'utf8')

function rustIntegerConst(source: string, name: string): number {
  const pattern = new RegExp(`\\bconst ${name}\\s*:\\s*(?:u8|u16|u32|u64|usize)\\s*=\\s*(\\d+)\\s*;`, 'g')
  const matches = [...source.matchAll(pattern)]
  expect(matches, `expected exactly one integer const named ${name}`).toHaveLength(1)
  const value = matches[0]?.[1]
  if (value === undefined) throw new Error(`unreachable: ${name} matched without a captured digit group`)
  return Number(value)
}

function pascalToCamel(name: string): string {
  return name.charAt(0).toLowerCase() + name.slice(1)
}

describe('NGG-244 remote-connect wire contract drift guard', () => {
  it('matches every hand-mirrored byte/character limit and the schema version', () => {
    const connect = read(REMOTE_CONNECT_RS)
    const protocol = read(REMOTE_PROTOCOL_RS)
    expect(rustIntegerConst(connect, 'REMOTE_CONNECT_SCHEMA_VERSION')).toBe(REMOTE_CONNECT_SCHEMA_VERSION)
    expect(rustIntegerConst(connect, 'REMOTE_CONNECT_FAILURE_SCHEMA_VERSION')).toBe(REMOTE_CONNECT_FAILURE_SCHEMA_VERSION)
    expect(rustIntegerConst(connect, 'HOST_BYTES')).toBe(REMOTE_CONNECT_LIMITS.hostBytes)
    expect(rustIntegerConst(connect, 'USER_BYTES')).toBe(REMOTE_CONNECT_LIMITS.userBytes)
    expect(connect).toMatch(/const PATH_BYTES: usize = MAX_SSH_ABSOLUTE_PATH_BYTES;/)
    expect(rustIntegerConst(read(REMOTE_PATH_RS), 'MAX_SSH_ABSOLUTE_PATH_BYTES')).toBe(REMOTE_CONNECT_LIMITS.pathBytes)
    expect(rustIntegerConst(connect, 'MAX_REMOTE_CONNECT_BYTES')).toBe(REMOTE_CONNECT_LIMITS.payloadBytes)
    expect(rustIntegerConst(protocol, 'MAX_DETAIL_CHARACTERS')).toBe(REMOTE_CONNECT_LIMITS.labelCharacters)
  })

  it('keeps the configured-port marker separate from manually entered ports', () => {
    const connect = read(REMOTE_CONNECT_RS)
    expect(rustIntegerConst(connect, 'SSH_CONFIG_PORT')).toBe(SSH_CONFIG_PORT)
    expect(SSH_CONFIG_PORT).toBeLessThan(REMOTE_CONNECT_PORT.min)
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

  it('explains why a missing guest resource bundle blocks remote contained tasks', () => {
    expect(remoteConnectFailureMessage('resourceBundleUnavailable')).toContain('guest resource bundle')
  })
})
