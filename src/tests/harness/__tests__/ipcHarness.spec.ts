import { describe, expect, it } from 'vitest'

import { buildIpcCommands, KNOWN_COMMAND_COUNT_FLOOR, noFixtureMessage } from '@/tests/harness/ipcHarness'
import { expectFixtureCoverage } from '@/tests/harness/invariants'
import { commands } from '@/types/generated/bindings'

describe('ipcHarness fixture coverage', () => {
  it('covers every registered command name, over a runtime population floor', () => {
    const registered = Object.keys(commands)
    expect(registered.length).toBeGreaterThanOrEqual(KNOWN_COMMAND_COUNT_FLOOR)

    const fixtureKeys = Object.keys(buildIpcCommands())
    expect(() => expectFixtureCoverage(registered, fixtureKeys, KNOWN_COMMAND_COUNT_FLOOR)).not.toThrow()
    expect(fixtureKeys.length).toBe(registered.length)
    expect(new Set(fixtureKeys)).toEqual(new Set(registered))
  })

  it('names a deliberately omitted command instead of silently passing', () => {
    const registered = Object.keys(commands)
    const omitted = registered[0]
    if (omitted === undefined) throw new Error('NGG-62: no registered commands found - test is meaningless on an empty set')

    const withoutOne = registered.filter(name => name !== omitted)
    expect(() => expectFixtureCoverage(registered, withoutOne, KNOWN_COMMAND_COUNT_FLOOR)).toThrow(omitted)
  })

  it('rejects a population that looks empty or truncated even if it happens to match itself', () => {
    expect(() => expectFixtureCoverage([], [], KNOWN_COMMAND_COUNT_FLOOR)).toThrow(/implausibly low/)
  })

  it('resolves an un-fixtured command to a typed error naming it, not a silent default', async () => {
    const built = buildIpcCommands()
    const result = await built.getFeedbackKinds()
    expect(result).toEqual({
      status: 'error',
      error: { code: 'ipc', message: noFixtureMessage('getFeedbackKinds') },
    })
  })

  it('returns a typed cancellation result for clone destination selection', async () => {
    await expect(buildIpcCommands().pickCloneDestination()).resolves.toEqual({
      status: 'ok',
      data: null,
    })
  })

  it('lets an explicit override replace exactly one command and leaves the rest un-fixtured', async () => {
    const built = buildIpcCommands({
      getFeedbackKinds: async () => ({ status: 'ok', data: [] }),
    })
    await expect(built.getFeedbackKinds()).resolves.toEqual({ status: 'ok', data: [] })
    const stillMissing = await built.submitFeedback({ reporter: { kind: 'anonymous' }, summary: '', description: '', kindId: '' })
    expect(stillMissing.status).toBe('error')
  })
})
