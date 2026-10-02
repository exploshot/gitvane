// @vitest-environment node
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'

import { STACK_REFUSAL_COPY, STACK_RESTACK_MAX_REPLAY_COMMITS } from '@/constants/stacks'
import { camelCasedRustEnumVariants } from '@/tests/support/rustSource'

const ROOT = process.cwd()
const REFUSAL_PATH = 'crates/shared-types/src/ipc_refusal.rs'
const REPLAY_PATH = 'crates/git-engine/src/stack_restack/replay.rs'
const COMMANDS_PATH = 'crates/gitvane-core/src/stack_commands.rs'
const REFUSAL_ENUM = 'IpcStackRefusal'
const REPLAY_BOUND_CONST = 'STACK_RESTACK_MAX_REPLAY_COMMITS'
const ANCHOR_BOUND_REFUSAL = 'restackSyntheticAnchorBoundExceeded'
const WIRED_BOUND_SITES = 4
const REPARENT_PREFIX = 'reparent'
const EXPECTED_REPARENT_REFUSAL_COUNT = 9

const read = (path: string): string => readFileSync(resolve(ROOT, path), 'utf8')

function rustUsizeConst(source: string, name: string): number {
  const pattern = new RegExp(`\\bconst ${name}\\s*:\\s*usize\\s*=\\s*([\\d_]+)\\s*;`, 'g')
  const matches = [...source.matchAll(pattern)]
  expect(matches, `expected exactly one usize const named ${name}`).toHaveLength(1)
  const value = matches[0]?.[1]
  if (value === undefined) throw new Error(`NGG-409: ${name} matched without a captured digit group`)
  return Number(value.replaceAll('_', ''))
}

describe('STACK_REFUSAL_COPY', () => {
  it('maps every refusal the Rust enum declares', () => {
    const declared = camelCasedRustEnumVariants(read(REFUSAL_PATH), REFUSAL_ENUM)
    expect(declared.length).toBeGreaterThan(0)

    const covered = Object.keys(STACK_REFUSAL_COPY)
    expect(covered.sort()).toEqual([...declared].sort())
    for (const message of Object.values(STACK_REFUSAL_COPY)) {
      expect(message.trim().length).toBeGreaterThan(0)
    }
    expect(declared).toContain(ANCHOR_BOUND_REFUSAL)
    expect(covered).toContain(ANCHOR_BOUND_REFUSAL)
    expect(STACK_REFUSAL_COPY.stackCheckoutRefreshMainWorktree).toContain('main worktree')
    expect(STACK_REFUSAL_COPY.stackCheckoutRefreshMainWorktree).toContain('checkout you are using')
    expect(STACK_REFUSAL_COPY.stackCheckoutRefreshUntrackedCollision).toContain('untracked file')
  })

  // see NGG-458: retain distinct explanations for reparent-specific failures.
  it('gives every reparent refusal the Rust enum declares its own distinct copy', () => {
    const declared = camelCasedRustEnumVariants(read(REFUSAL_PATH), REFUSAL_ENUM)
    expect(declared.length).toBeGreaterThan(0)
    const declaredReparent = declared.filter((variant) => variant.startsWith(REPARENT_PREFIX))
    expect(declaredReparent).toHaveLength(EXPECTED_REPARENT_REFUSAL_COUNT)

    const covered = Object.entries(STACK_REFUSAL_COPY).filter(([refusal]) => refusal.startsWith(REPARENT_PREFIX))
    expect(covered.map(([refusal]) => refusal).sort()).toEqual([...declaredReparent].sort())
    expect(new Set(covered.map(([, message]) => message)).size).toBe(EXPECTED_REPARENT_REFUSAL_COUNT)
  })

  // see NGG-409: stackRefusalMessage discards the Rust message, so the bound
  // only reaches the user if this copy names it. Guard the mirror, not the copy.
  it('states the replay bound the Rust engine actually enforces', () => {
    expect(rustUsizeConst(read(REPLAY_PATH), REPLAY_BOUND_CONST)).toBe(STACK_RESTACK_MAX_REPLAY_COMMITS)

    const wired = [...read(COMMANDS_PATH).matchAll(new RegExp(`git_engine::${REPLAY_BOUND_CONST}\\b`, 'g'))]
    expect(wired.length).toBeGreaterThanOrEqual(WIRED_BOUND_SITES)

    const copy = STACK_REFUSAL_COPY[ANCHOR_BOUND_REFUSAL]
    expect(copy).toBeDefined()
    expect(copy).toContain(String(STACK_RESTACK_MAX_REPLAY_COMMITS))
  })
})
