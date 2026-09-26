// @vitest-environment node
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'

import { STACK_RESTORE_REFUSAL_COPY } from '@/constants/stacks'
import { camelCasedRustEnumVariants } from '@/tests/support/rustSource'

const ROOT = process.cwd()
const REFUSAL_PATH = 'crates/shared-types/src/ipc_refusal.rs'
const SHARED_REFUSAL_PATH = 'crates/shared-errors/src/stack.rs'
const REFUSAL_ENUM = 'IpcStackRefusal'
const SHARED_REFUSAL_ENUM = 'StackRejection'
const RESTORE_PREFIX = 'restackRestore'
const EXPECTED_RESTORE_REFUSAL_COUNT = 7

describe('STACK_RESTORE_REFUSAL_COPY', () => {
  it('covers every restack-restore refusal the Rust refusal enum declares, with distinct copy', () => {
    const declared = camelCasedRustEnumVariants(readFileSync(resolve(ROOT, REFUSAL_PATH), 'utf8'), REFUSAL_ENUM)
    const shared = camelCasedRustEnumVariants(readFileSync(resolve(ROOT, SHARED_REFUSAL_PATH), 'utf8'), SHARED_REFUSAL_ENUM)
    expect(declared.length).toBeGreaterThan(EXPECTED_RESTORE_REFUSAL_COUNT)
    expect(shared.length).toBeGreaterThan(EXPECTED_RESTORE_REFUSAL_COUNT)
    expect([...declared].sort()).toEqual([...shared].sort())

    const restoreRefusals = declared.filter((variant) => variant.startsWith(RESTORE_PREFIX))
    const sharedRestoreRefusals = shared.filter((variant) => variant.startsWith(RESTORE_PREFIX))
    expect(restoreRefusals).toHaveLength(EXPECTED_RESTORE_REFUSAL_COUNT)
    expect(sharedRestoreRefusals).toHaveLength(EXPECTED_RESTORE_REFUSAL_COUNT)
    expect(Object.keys(STACK_RESTORE_REFUSAL_COPY).sort()).toEqual([...restoreRefusals].sort())
    expect(Object.keys(STACK_RESTORE_REFUSAL_COPY).sort()).toEqual([...sharedRestoreRefusals].sort())

    const messages = Object.values(STACK_RESTORE_REFUSAL_COPY)
    expect(messages).toHaveLength(EXPECTED_RESTORE_REFUSAL_COUNT)
    expect(new Set(messages).size).toBe(EXPECTED_RESTORE_REFUSAL_COUNT)
  })
})
