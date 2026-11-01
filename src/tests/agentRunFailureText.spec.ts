import { describe, expect, it } from 'vitest'
import runtimeSource from '../../crates/shared-types/src/agent_runtime.rs?raw'
import {
  AGENT_RUN_COPY, AGENT_RUN_FAILURE_CODES, AGENT_RUN_FAILURE_STAGES, agentRunFailureText,
} from '@/constants/agentRuns'
import type { AgentRun } from '@/types/generated/bindings'

const EXPECTED_RUN_FAILURES = 48
const STAGED_MISMATCH_PATH = '/worktree/.gitvane-conflict-bundle.json'
const STAGED_MISMATCH_EXPECTED_SHA256 = '1'.repeat(64)
const STAGED_MISMATCH_ACTUAL_SHA256 = '2'.repeat(64)
const STAGED_MISMATCH_EXPECTED_BYTES = 17
const STAGED_MISMATCH_ACTUAL_BYTES = 19
const STAGED_MISMATCH_FAILURE: NonNullable<AgentRun['failure']> = { stagedBundleMismatch: {
  path: STAGED_MISMATCH_PATH,
  expectedSha256: STAGED_MISMATCH_EXPECTED_SHA256,
  actualSha256: STAGED_MISMATCH_ACTUAL_SHA256,
  expectedBytes: STAGED_MISMATCH_EXPECTED_BYTES,
  actualBytes: STAGED_MISMATCH_ACTUAL_BYTES,
} }
const STAGED_MISMATCH_TEXT = `${AGENT_RUN_COPY.stagedBundleMismatch}: ${STAGED_MISMATCH_PATH}; `
  + `expected SHA-256 ${STAGED_MISMATCH_EXPECTED_SHA256} (${STAGED_MISMATCH_EXPECTED_BYTES} bytes), `
  + `actual SHA-256 ${STAGED_MISMATCH_ACTUAL_SHA256} (${STAGED_MISMATCH_ACTUAL_BYTES} bytes).`
const EXPECTED_FAILURE_TEXT = {
  admission: ['admission', 'admission'],
  isolationUnavailable: ['preflight', 'isolationUnavailable'],
  modelRequired: ['preflight', 'modelRequired'],
  subscriptionRefreshFailed: ['preflight', 'subscriptionRefreshFailed'],
  modelUnavailable: ['preflight', 'modelUnavailable'],
  invalidRequest: ['preflight', 'invalidRequest'],
  invalidRequestAt: ['preflight', 'invalidRequestAt'],
  validation: ['preflight', 'validation'],
  outputUnread: ['preflight', 'outputUnread'],
  environmentConfigurationInvalid: ['preflight', 'environmentConfigurationInvalid'],
  environmentConfigurationVersion: ['preflight', 'environmentConfigurationVersion'],
  environmentRepositoryUnavailable: ['preflight', 'environmentRepositoryUnavailable'],
  environmentSetupUnsupported: ['preflight', 'environmentSetupUnsupported'],
  environmentSetupFailed: ['preflight', 'environmentSetupFailed'],
  environmentSetupTimedOut: ['preflight', 'environmentSetupTimedOut'],
  environmentNetworkUnavailable: ['preflight', 'environmentNetworkUnavailable'],
  environmentLayerUnavailable: ['preflight', 'environmentLayerUnavailable'],
  environmentRestoreUnavailable: ['preflight', 'environmentRestoreUnavailable'],
  environmentOverlayUnavailable: ['preflight', 'environmentOverlayUnavailable'],
  leaseOccupied: ['preflight', 'leaseOccupied'],
  leaseFenced: ['preflight', 'leaseFenced'],
  worktreeChanged: ['worktree', 'worktreeChanged'],
  sourceUnavailable: ['preflight', 'runSourceUnavailable'],
  userLayerBaseIncompatible: ['preflight', 'userLayerBaseIncompatible'],
  stagedBundleMismatch: ['preflight', 'stagedBundleMismatch'],
  modelRejected: ['running', 'modelRejected'],
  toolDenied: ['running', 'toolDenied'],
  toolStaleGrant: ['running', 'toolStaleGrant'],
  toolTimedOut: ['running', 'toolTimedOut'],
  toolCancelled: ['running', 'toolCancelled'],
  toolResultRejected: ['running', 'toolResultRejected'],
  toolPathRejected: ['running', 'toolPathRejected'],
  toolLimitExceeded: ['running', 'toolLimitExceeded'],
  toolProtocolRejected: ['running', 'toolProtocolRejected'],
  toolStreamRejected: ['running', 'toolStreamRejected'],
  toolServerActivationRejected: ['running', 'toolServerActivationRejected'],
  toolServerLaunchRejected: ['running', 'toolServerLaunchRejected'],
  sessionUnavailable: ['session', 'sessionUnavailable'],
  inboxDeliveryFailed: ['running', 'inboxDeliveryFailed'],
  inboxRelayUnavailable: ['running', 'inboxRelayUnavailable'],
  inboxRelayExited: ['running', 'inboxRelayExited'],
  inboxProtocolRejected: ['running', 'inboxProtocolRejected'],
  runnerLost: ['running', 'runnerLost'],
  runnerFailed: ['running', 'runnerFailed'],
  egressSocketStalled: ['running', 'egressSocketStalled'],
  limitAttemptsExhausted: ['running', 'limitAttemptsExhausted'],
  stopUnconfirmed: ['stopping', 'stopUnconfirmed'],
  persistence: ['saving', 'persistence'],
} as const

function isIdentifierStart(character: string): boolean {
  const code = character.charCodeAt(0)
  return code >= 65 && code <= 90 || code >= 97 && code <= 122
    || character === '_'
}

function isIdentifierContinue(character: string): boolean {
  const code = character.charCodeAt(0)
  return isIdentifierStart(character) || code >= 48 && code <= 57
}

function rustTokens(source: string): string[] {
  const tokens: string[] = []
  let offset = 0
  while (offset < source.length) {
    const character = source.charAt(offset)
    const next = source.charAt(offset + 1)
    if (character === ' ' || character === '\n' || character === '\r' || character === '\t') {
      offset += 1
    } else if (character === '/' && next === '/') {
      offset = source.indexOf('\n', offset + 2)
      if (offset < 0) break
    } else if (character === '/' && next === '*') {
      let depth = 1
      offset += 2
      while (depth > 0 && offset < source.length) {
        const pair = source.slice(offset, offset + 2)
        if (pair === '/*') depth += 1
        if (pair === '*/') depth -= 1
        offset += pair === '/*' || pair === '*/' ? 2 : 1
      }
      if (depth !== 0) throw new Error('Unterminated Rust block comment')
    } else if (character === '"') {
      offset += 1
      while (offset < source.length && source.charAt(offset) !== '"') {
        offset += source.charAt(offset) === '\\' ? 2 : 1
      }
      if (offset >= source.length) throw new Error('Unterminated Rust string')
      offset += 1
    } else if (character === 'r' && (next === '#' || next === '"')) {
      let quote = offset + 1
      while (source.charAt(quote) === '#') quote += 1
      if (source.charAt(quote) !== '"') {
        tokens.push(character)
        offset += 1
        continue
      }
      const closing = `"${'#'.repeat(quote - offset - 1)}`
      const end = source.indexOf(closing, quote + 1)
      if (end < 0) throw new Error('Unterminated Rust raw string')
      offset = end + closing.length
    } else if (isIdentifierStart(character)) {
      const start = offset
      while (isIdentifierContinue(source.charAt(offset))) offset += 1
      tokens.push(source.slice(start, offset))
    } else {
      tokens.push(character)
      offset += 1
    }
  }
  return tokens
}

function rustRunFailureVariants(source: string): { code: string; structured: boolean }[] {
  const tokens = rustTokens(source)
  const declarations: number[] = []
  for (let index = 0; index < tokens.length - 2; index += 1) {
    if (tokens[index] === 'pub' && tokens[index + 1] === 'enum' && tokens[index + 2] === 'RunFailure') {
      declarations.push(index)
    }
  }
  const declaration = declarations[0]
  if (declaration === undefined || declarations.length !== 1) {
    throw new Error(`Expected one RunFailure enum, found ${declarations.length}`)
  }
  let cursor = declaration + 3
  if (tokens[cursor] !== '{') throw new Error('RunFailure body not found')
  cursor += 1
  const variants: { code: string; structured: boolean }[] = []
  while (tokens[cursor] !== '}') {
    const variant = tokens[cursor]
    if (variant === undefined || !isIdentifierStart(variant.charAt(0))) {
      throw new Error('Expected a RunFailure variant')
    }
    cursor += 1
    const opening = tokens[cursor]
    const structured = opening === '(' || opening === '{'
    if (structured) {
      const closing = opening === '(' ? ')' : '}'
      let depth = 1
      cursor += 1
      while (depth > 0 && cursor < tokens.length) {
        if (tokens[cursor] === opening) depth += 1
        if (tokens[cursor] === closing) depth -= 1
        cursor += 1
      }
      if (depth !== 0) throw new Error(`RunFailure variant ${variant} is not closed`)
    }
    variants.push({ code: variant.charAt(0).toLowerCase() + variant.slice(1), structured })
    if (tokens[cursor] === '}') break
    if (tokens[cursor] !== ',') throw new Error(`RunFailure variant ${variant} is not separated`)
    cursor += 1
  }
  if (tokens[cursor] !== '}') throw new Error('RunFailure body is not closed')
  return variants
}

describe('agent run failure text', () => {
  const variants = rustRunFailureVariants(runtimeSource)
  const codes = variants.map(variant => variant.code)

  it('covers every Rust RunFailure variant with a stage', () => {
    expect(codes).toHaveLength(EXPECTED_RUN_FAILURES)
    expect([...codes].sort()).toEqual([...AGENT_RUN_FAILURE_CODES].sort())
  })

  it('names the exact stage and typed cause for every variant', () => {
    expect(codes).toHaveLength(EXPECTED_RUN_FAILURES)
    expect(Object.keys(EXPECTED_FAILURE_TEXT)).toHaveLength(EXPECTED_RUN_FAILURES)
    expect([...codes].sort()).toEqual(Object.keys(EXPECTED_FAILURE_TEXT).sort())
    for (const { code, structured } of variants) {
      if (structured) continue
      const [stage, cause] = EXPECTED_FAILURE_TEXT[code as keyof typeof EXPECTED_FAILURE_TEXT]
      if (code === 'stagedBundleMismatch') {
        expect(agentRunFailureText(STAGED_MISMATCH_FAILURE, 'failed'), code)
          .toBe(`${AGENT_RUN_FAILURE_STAGES[stage]}: ${STAGED_MISMATCH_TEXT}`)
        continue
      }
      if (structured) continue
      const copy = AGENT_RUN_COPY[cause]
      if (typeof copy !== 'string') throw new Error(`Expected fixed copy for ${code}`)
      expect(agentRunFailureText(code as AgentRun['failure'], 'failed'), code)
        .toBe(`${AGENT_RUN_FAILURE_STAGES[stage]}: ${copy}`)
    }
  })

  it('names the site and validation reason in structured failures', () => {
    const site = { invalidRequestAt: 'workerProfileInvalid' } as AgentRun['failure']
    const validation = { validation: { reason: 'worker profile is not bound' } } as AgentRun['failure']
    expect(agentRunFailureText(site, 'failed'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.preflight}: ${AGENT_RUN_COPY.invalidRequestAt('workerProfileInvalid')}`)
    expect(agentRunFailureText(validation, 'failed'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.preflight}: ${AGENT_RUN_COPY.validation('worker profile is not bound')}`)
  })

  it('names the typed cause and stage for admission and runner loss', () => {
    expect(agentRunFailureText('admission' as AgentRun['failure'], 'failed'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.admission}: ${AGENT_RUN_COPY.admission}`)
    expect(agentRunFailureText('runnerLost' as AgentRun['failure'], 'failed'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.running}: ${AGENT_RUN_COPY.runnerLost}`)
  })

  it('describes isolation refusal without attributing it to a microVM', () => {
    expect(agentRunFailureText('isolationUnavailable' as AgentRun['failure'], 'failed'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.preflight}: ${AGENT_RUN_COPY.isolationUnavailable}`)
  })

  it('names worktree changes during recovery and after failure', () => {
    expect(agentRunFailureText('worktreeChanged' as AgentRun['failure'], 'recoveryBlocked'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.recovering}: ${AGENT_RUN_COPY.worktreeChanged}`)
    expect(agentRunFailureText('worktreeChanged' as AgentRun['failure'], 'failed'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.worktree}: ${AGENT_RUN_COPY.worktreeChanged}`)
    expect(agentRunFailureText('sourceUnavailable' as AgentRun['failure'], 'failed'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.preflight}: ${AGENT_RUN_COPY.runSourceUnavailable}`)
  })

  it('does not label a CLI session failure as a running failure', () => {
    expect(agentRunFailureText('sessionUnavailable' as AgentRun['failure'], 'failed'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.session}: ${AGENT_RUN_COPY.sessionUnavailable}`)
  })

  it('labels unconfirmed stopping by its recovery state', () => {
    expect(agentRunFailureText('stopUnconfirmed' as AgentRun['failure'], 'recoveryBlocked'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.recovering}: ${AGENT_RUN_COPY.stopUnconfirmed}`)
    expect(agentRunFailureText('stopUnconfirmed' as AgentRun['failure'], 'failed'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.stopping}: ${AGENT_RUN_COPY.stopUnconfirmed}`)
  })

  it('has no text for a run without a failure', () => {
    expect(agentRunFailureText(null, 'completed')).toBeNull()
  })
})
