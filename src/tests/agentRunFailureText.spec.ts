import { describe, expect, it } from 'vitest'
import runtimeSource from '../../crates/shared-types/src/agent_runtime.rs?raw'
import runErrorSource from '../../crates/shared-errors/src/agent_run.rs?raw'
import toolingErrorSource from '../../crates/shared-errors/src/agent_tooling.rs?raw'
import {
  AGENT_RUN_COPY, AGENT_RUN_FAILURE_CODES, AGENT_RUN_FAILURE_STAGES,
  AGENT_RUN_OUTPUT_INVALID_COPY, agentRunFailureText, agentStreamRejectionReason,
  agentToolingRejectionReason,
} from '@/constants/agentRuns'
import type { AgentRun } from '@/types/generated/bindings'

type AgentRunOutputInvalidCause = Extract<NonNullable<AgentRun['failure']>, { outputInvalid: unknown }>['outputInvalid']['cause']
type AgentToolingRejection = Extract<AgentRunOutputInvalidCause, { cliRecordRejected: unknown }>['cliRecordRejected']['rejection']
type AgentStreamRejection = Extract<AgentToolingRejection, { streamRejected: unknown }>['streamRejected']['cause']

const EXPECTED_RUN_FAILURES = 54
const EXPECTED_OUTPUT_INVALID_CAUSES = 14
const EXPECTED_TOOLING_REJECTIONS = 13
const EXPECTED_STREAM_REJECTIONS = 11
const CLI_EVENT_DIGEST_BYTES = 32
const CLI_EVENT_DIGEST: Extract<AgentStreamRejection, { unknownEvent: unknown }>['unknownEvent']['sha256'] = [
  0, 0, 0, 0, 0, 0, 0, 0,
  0, 0, 0, 0, 0, 0, 0, 0,
  0, 0, 0, 0, 0, 0, 0, 0,
  0, 0, 0, 0, 0, 0, 0, 0,
]
const OUTPUT_INVALID_SHA256 = 'a'.repeat(64)
const OUTPUT_INVALID_HOST = 'api.example.test'
const OUTPUT_INVALID_DROPPED_BYTES = 17
const STREAM_REJECTION_CASES: Readonly<Record<string, readonly [AgentStreamRejection, string]>> = {
  recordSize: ['recordSize', AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections.recordSize],
  recordNotJson: ['recordNotJson', AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections.recordNotJson],
  streamLimit: ['streamLimit', AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections.streamLimit],
  field: [{ field: { record: 'threadStarted', field: 'type' } }, AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections.field],
  outOfRange: [{ outOfRange: { record: 'threadStarted', field: 'type' } }, AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections.outOfRange],
  transition: [{ transition: { record: 'threadStarted', transition: 'beforeStart' } }, AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections.transition],
  eventCount: [{ eventCount: { record: 'threadStarted' } }, AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections.eventCount],
  ending: [{ ending: { ending: 'notStarted' } }, AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections.ending],
  sessionMissing: ['sessionMissing', AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections.sessionMissing],
  resumeWithoutLimit: ['resumeWithoutLimit', AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections.resumeWithoutLimit],
  unknownEvent: [{ unknownEvent: { sha256: CLI_EVENT_DIGEST } },
    AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections.unknownEvent],
}
const TOOLING_REJECTION_CASES = {
  denied: ['denied', AGENT_RUN_OUTPUT_INVALID_COPY.toolingRejections.denied],
  staleGrant: ['staleGrant', AGENT_RUN_OUTPUT_INVALID_COPY.toolingRejections.staleGrant],
  timedOut: ['timedOut', AGENT_RUN_OUTPUT_INVALID_COPY.toolingRejections.timedOut],
  cancelled: ['cancelled', AGENT_RUN_OUTPUT_INVALID_COPY.toolingRejections.cancelled],
  rejectedResult: ['rejectedResult', AGENT_RUN_OUTPUT_INVALID_COPY.toolingRejections.rejectedResult],
  pathRejected: ['pathRejected', AGENT_RUN_OUTPUT_INVALID_COPY.toolingRejections.pathRejected],
  modelRejected: ['modelRejected', AGENT_RUN_OUTPUT_INVALID_COPY.toolingRejections.modelRejected],
  modelUnavailable: ['modelUnavailable', AGENT_RUN_OUTPUT_INVALID_COPY.toolingRejections.modelUnavailable],
  limitExceeded: ['limitExceeded', AGENT_RUN_OUTPUT_INVALID_COPY.toolingRejections.limitExceeded],
  protocolRejected: ['protocolRejected', AGENT_RUN_OUTPUT_INVALID_COPY.toolingRejections.protocolRejected],
  streamRejected: [{ streamRejected: { cause: 'recordNotJson' } },
    `${AGENT_RUN_OUTPUT_INVALID_COPY.streamRejected}: ${AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections.recordNotJson}`],
  serverActivationRejected: ['serverActivationRejected', AGENT_RUN_OUTPUT_INVALID_COPY.toolingRejections.serverActivationRejected],
  serverLaunchRejected: ['serverLaunchRejected', AGENT_RUN_OUTPUT_INVALID_COPY.toolingRejections.serverLaunchRejected],
} as const satisfies Readonly<Record<string, readonly [AgentToolingRejection, string]>>
const OUTPUT_INVALID_CASES = {
  textBudget: ['textBudget', AGENT_RUN_OUTPUT_INVALID_COPY.textBudget],
  stderrBudget: ['stderrBudget', AGENT_RUN_OUTPUT_INVALID_COPY.stderrBudget],
  cliRecordTooLarge: ['cliRecordTooLarge', AGENT_RUN_OUTPUT_INVALID_COPY.cliRecordTooLarge],
  cliRecordRejected: [{ cliRecordRejected: { rejection: { streamRejected: { cause: 'recordNotJson' } } } },
    `${AGENT_RUN_OUTPUT_INVALID_COPY.cliRecordRejected}: ${TOOLING_REJECTION_CASES.streamRejected[1]}.`],
  cliEventUnknown: [{ cliEventUnknown: { sha256: OUTPUT_INVALID_SHA256 } },
    AGENT_RUN_OUTPUT_INVALID_COPY.cliEventUnknown(OUTPUT_INVALID_SHA256)],
  cliRecordMalformed: ['cliRecordMalformed', AGENT_RUN_OUTPUT_INVALID_COPY.cliRecordMalformed],
  guestOutputTruncated: [{ guestOutputTruncated: { droppedBytes: OUTPUT_INVALID_DROPPED_BYTES } },
    AGENT_RUN_OUTPUT_INVALID_COPY.guestOutputTruncated(OUTPUT_INVALID_DROPPED_BYTES)],
  frameLimitExceeded: ['frameLimitExceeded', AGENT_RUN_OUTPUT_INVALID_COPY.frameLimitExceeded],
  egressDenied: [{ egressDenied: { host: OUTPUT_INVALID_HOST } },
    AGENT_RUN_OUTPUT_INVALID_COPY.egressDenied(OUTPUT_INVALID_HOST)],
  stdoutNotUtf8: ['stdoutNotUtf8', AGENT_RUN_OUTPUT_INVALID_COPY.stdoutNotUtf8],
  stderrNotUtf8: ['stderrNotUtf8', AGENT_RUN_OUTPUT_INVALID_COPY.stderrNotUtf8],
  boundedTextRejected: ['boundedTextRejected', AGENT_RUN_OUTPUT_INVALID_COPY.boundedTextRejected],
  sessionRedactionFailed: ['sessionRedactionFailed', AGENT_RUN_OUTPUT_INVALID_COPY.sessionRedactionFailed],
  guestSerialTailTooLarge: ['guestSerialTailTooLarge', AGENT_RUN_OUTPUT_INVALID_COPY.guestSerialTailTooLarge],
} as const satisfies Readonly<Record<string, readonly [AgentRunOutputInvalidCause, string]>>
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
  agentCliExited: ['running', 'agentCliExited'],
  inboxProtocolRejected: ['running', 'inboxProtocolRejected'],
  runnerLost: ['running', 'runnerLost'],
  parentFlowEnded: ['recovering', 'parentFlowEnded'],
  runnerFailed: ['running', 'runnerFailed'],
  runnerHostRejected: ['running', 'runnerHostRejected'],
  runnerStageFailed: ['running', 'runnerStageFailed'],
  runnerExitCode: ['running', 'runnerFailed'],
  outputInvalid: ['running', 'outputInvalid'],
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

function rustEnumVariants(source: string, enumName: string): { code: string; structured: boolean }[] {
  const tokens = rustTokens(source)
  const declarations: number[] = []
  for (let index = 0; index < tokens.length - 2; index += 1) {
    if (tokens[index] === 'pub' && tokens[index + 1] === 'enum' && tokens[index + 2] === enumName) {
      declarations.push(index)
    }
  }
  const declaration = declarations[0]
  if (declaration === undefined || declarations.length !== 1) {
    throw new Error(`Expected one ${enumName} enum, found ${declarations.length}`)
  }
  let cursor = declaration + 3
  if (tokens[cursor] !== '{') throw new Error(`${enumName} body not found`)
  cursor += 1
  const variants: { code: string; structured: boolean }[] = []
  while (tokens[cursor] !== '}') {
    while (tokens[cursor] === '#') {
      cursor += 1
      if (tokens[cursor] !== '[') throw new Error(`Expected a ${enumName} variant attribute`)
      let depth = 0
      do {
        const token = tokens[cursor]
        if (token === undefined) throw new Error(`Unclosed ${enumName} variant attribute`)
        if (token === '[') depth += 1
        if (token === ']') depth -= 1
        cursor += 1
      } while (depth > 0)
    }
    const variant = tokens[cursor]
    if (variant === undefined || !isIdentifierStart(variant.charAt(0))) {
      throw new Error(`Expected a ${enumName} variant`)
    }
    cursor += 1
    const opening = tokens[cursor]
    const structured = opening === '(' || opening === '{'
    if (structured) {
      const closing = opening === '(' ? ')' : '}'
      let depth = 0
      do {
        const token = tokens[cursor]
        if (token === undefined) throw new Error(`${enumName} variant ${variant} is not closed`)
        if (token === opening) depth += 1
        if (token === closing) depth -= 1
        cursor += 1
      } while (depth > 0)
    }
    variants.push({ code: variant.charAt(0).toLowerCase() + variant.slice(1), structured })
    if (tokens[cursor] === '}') break
    if (tokens[cursor] !== ',') throw new Error(`${enumName} variant ${variant} is not separated`)
    cursor += 1
  }
  return variants
}

describe('Rust failure variant coverage', () => {
  it('preserves variants after attributes and tuple or struct payloads', () => {
    const variants = rustEnumVariants(`
      pub enum Failure {
        #[error("legacy failure")]
        Unit,
        #[error("site: {0}")]
        Tuple(InvalidRequestSite),
        Struct {
          #[serde(rename = "failureReason")]
          reason: Option<(String, String)>,
        },
        Last,
      }
    `, 'Failure')
    expect(variants).toHaveLength(4)
    expect(variants).toEqual([
      { code: 'unit', structured: false },
      { code: 'tuple', structured: true },
      { code: 'struct', structured: true },
      { code: 'last', structured: false },
    ])
  })

  it.each([
    'pub enum Other { Unit }',
    'pub enum Failure { Unit } pub enum Failure { Other }',
    'pub enum Failure { #[error("missing close") Unit }',
    'pub enum Failure { Tuple(String }',
    'pub enum Failure { Unit',
  ])('rejects incomplete or ambiguous failure declarations: %s', source => {
    expect(() => rustEnumVariants(source, 'Failure')).toThrow()
  })
})

describe('agent run failure text', () => {
  const variants = rustEnumVariants(runtimeSource, 'RunFailure')
  const codes = variants.map(variant => variant.code)
  const outputInvalidCodes = rustEnumVariants(runErrorSource, 'AgentRunOutputInvalidCause').map(variant => variant.code)
  const toolingRejectionCodes = rustEnumVariants(toolingErrorSource, 'AgentToolingRejection').map(variant => variant.code)
  const streamRejectionCodes = rustEnumVariants(toolingErrorSource, 'AgentStreamRejection').map(variant => variant.code)

  it('covers every Rust RunFailure variant with a stage', () => {
    expect(codes).toHaveLength(EXPECTED_RUN_FAILURES)
    expect([...codes].sort()).toEqual([...AGENT_RUN_FAILURE_CODES].sort())
  })

  it('names the exact stage and typed cause for every variant', () => {
    expect(codes).toHaveLength(EXPECTED_RUN_FAILURES)
    expect(Object.keys(EXPECTED_FAILURE_TEXT)).toHaveLength(EXPECTED_RUN_FAILURES)
    expect([...codes].sort()).toEqual(Object.keys(EXPECTED_FAILURE_TEXT).sort())
    for (const { code, structured } of variants) {
      const [stage, cause] = EXPECTED_FAILURE_TEXT[code as keyof typeof EXPECTED_FAILURE_TEXT]
      if (code === 'invalidRequestAt') {
        expect(agentRunFailureText({ invalidRequestAt: 'workerProfileInvalid' }, 'failed'), code)
          .toBe(`${AGENT_RUN_FAILURE_STAGES[stage]}: ${AGENT_RUN_COPY.invalidRequestAt('workerProfileInvalid')}`)
        continue
      }
      if (code === 'validation') {
        expect(agentRunFailureText({ validation: { reason: 'worker profile is not bound' } }, 'failed'), code)
          .toBe(`${AGENT_RUN_FAILURE_STAGES[stage]}: ${AGENT_RUN_COPY.validation('worker profile is not bound')}`)
        continue
      }
      if (code === 'agentCliExited') {
        const failure: AgentRun['failure'] = { agentCliExited: { code: 1, diagnostic: 'CLI failed', stderrTail: null, relayReason: 'eof' } }
        expect(agentRunFailureText(failure, 'failed'))
          .toBe(`${AGENT_RUN_FAILURE_STAGES[stage]}: ${AGENT_RUN_COPY.agentCliExited} 1: CLI failed`)
        continue
      }
      if (code === 'stagedBundleMismatch') {
        expect(agentRunFailureText(STAGED_MISMATCH_FAILURE, 'failed'), code)
          .toBe(`${AGENT_RUN_FAILURE_STAGES[stage]}: ${STAGED_MISMATCH_TEXT}`)
        continue
      }
      if (code === 'inboxRelayExited') {
        expect(agentRunFailureText({ inboxRelayExited: { reason: 'eof' } }, 'failed'), code)
          .toBe(`${AGENT_RUN_FAILURE_STAGES[stage]}: ${AGENT_RUN_COPY.inboxRelayExited}`)
        continue
      }
      if (code === 'runnerStageFailed') {
        expect(agentRunFailureText({ runnerStageFailed: { stage: 'shareRevalidation' } }, 'failed'), code)
          .toBe(`${AGENT_RUN_FAILURE_STAGES[stage]}: ${AGENT_RUN_COPY.runnerStageFailed('shareRevalidation')}`)
        continue
      }
      if (code === 'runnerHostRejected') {
        const failure: AgentRun['failure'] = {
          runnerHostRejected: {
            cause: {
              operation: 'scan', phase: 'shareRevalidation', predicate: 'singleLink',
              relativePath: [], pathTruncated: false, source: { refused: 'unsafeWorktree' },
              osError: null, observed: null, expected: null, expectedTypes: [],
            },
          },
        }
        expect(agentRunFailureText(failure, 'failed'), code)
          .toBe(`${AGENT_RUN_FAILURE_STAGES[stage]}: ${AGENT_RUN_COPY.runnerHostRejected('shareRevalidation', 'scan', 'singleLink')}`)
        continue
      }
      if (code === 'runnerExitCode') {
        expect(agentRunFailureText({ runnerExitCode: { code: 1 } }, 'failed'), code)
          .toBe(`${AGENT_RUN_FAILURE_STAGES[stage]}: ${AGENT_RUN_COPY.runnerExitCode(1)}`)
        continue
      }
      if (code === 'outputInvalid') {
        const cause = OUTPUT_INVALID_CASES.textBudget[0]
        expect(agentRunFailureText({ outputInvalid: { cause } }, 'failed'), code)
          .toBe(`${AGENT_RUN_FAILURE_STAGES[stage]}: ${AGENT_RUN_OUTPUT_INVALID_COPY.textBudget}`)
        continue
      }
      if (structured) throw new Error(`Missing structured failure fixture for ${code}`)
      const copy = AGENT_RUN_COPY[cause]
      if (typeof copy !== 'string') throw new Error(`Expected fixed copy for ${code}`)
      expect(agentRunFailureText(code as AgentRun['failure'], 'failed'), code)
        .toBe(`${AGENT_RUN_FAILURE_STAGES[stage]}: ${copy}`)
    }
  })

  it('names the site and validation reason in structured failures', () => {
    const site: AgentRun['failure'] = { invalidRequestAt: 'workerProfileInvalid' }
    const validation: AgentRun['failure'] = { validation: { reason: 'worker profile is not bound' } }
    expect(agentRunFailureText(site, 'failed'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.preflight}: ${AGENT_RUN_COPY.invalidRequestAt('workerProfileInvalid')}`)
    expect(agentRunFailureText(validation, 'failed'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.preflight}: ${AGENT_RUN_COPY.validation('worker profile is not bound')}`)
  })

  it('names every typed output invalid cause', () => {
    expect(outputInvalidCodes).toHaveLength(EXPECTED_OUTPUT_INVALID_CAUSES)
    expect(Object.keys(OUTPUT_INVALID_CASES)).toHaveLength(EXPECTED_OUTPUT_INVALID_CAUSES)
    expect([...outputInvalidCodes].sort()).toEqual(Object.keys(OUTPUT_INVALID_CASES).sort())
    for (const code of outputInvalidCodes) {
      const [cause, text] = OUTPUT_INVALID_CASES[code as keyof typeof OUTPUT_INVALID_CASES]
      expect(agentRunFailureText({ outputInvalid: { cause } }, 'failed'), code)
        .toBe(`${AGENT_RUN_FAILURE_STAGES.running}: ${text}`)
    }
  })

  it('names a missing session in a rejected CLI record', () => {
    const cause = { cliRecordRejected: { rejection: { streamRejected: { cause: 'sessionMissing' } } } } as const
    expect(agentRunFailureText({ outputInvalid: { cause } }, 'failed'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.running}: ${AGENT_RUN_OUTPUT_INVALID_COPY.cliRecordRejected}: ${AGENT_RUN_OUTPUT_INVALID_COPY.streamRejected}: ${AGENT_RUN_OUTPUT_INVALID_COPY.streamRejections.sessionMissing}.`)
  })

  it('names every tooling rejection and its stream cause', () => {
    expect(CLI_EVENT_DIGEST).toHaveLength(CLI_EVENT_DIGEST_BYTES)
    expect(toolingRejectionCodes).toHaveLength(EXPECTED_TOOLING_REJECTIONS)
    expect(Object.keys(TOOLING_REJECTION_CASES)).toHaveLength(EXPECTED_TOOLING_REJECTIONS)
    expect([...toolingRejectionCodes].sort()).toEqual(Object.keys(TOOLING_REJECTION_CASES).sort())
    for (const code of toolingRejectionCodes) {
      const [rejection, text] = TOOLING_REJECTION_CASES[code as keyof typeof TOOLING_REJECTION_CASES]
      expect(agentToolingRejectionReason(rejection), code).toBe(text)
    }

    expect(streamRejectionCodes).toHaveLength(EXPECTED_STREAM_REJECTIONS)
    expect(Object.keys(STREAM_REJECTION_CASES)).toHaveLength(EXPECTED_STREAM_REJECTIONS)
    expect([...streamRejectionCodes].sort()).toEqual(Object.keys(STREAM_REJECTION_CASES).sort())
    for (const code of streamRejectionCodes) {
      const [cause, text] = STREAM_REJECTION_CASES[code as keyof typeof STREAM_REJECTION_CASES]
      expect(agentStreamRejectionReason(cause), code).toBe(text)
    }
  })

  it('names the typed cause and stage for admission and runner loss', () => {
    expect(agentRunFailureText('admission' as AgentRun['failure'], 'failed'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.admission}: ${AGENT_RUN_COPY.admission}`)
    expect(agentRunFailureText('runnerLost' as AgentRun['failure'], 'failed'))
      .toBe(`${AGENT_RUN_FAILURE_STAGES.running}: ${AGENT_RUN_COPY.runnerLost}`)
  })

  it('uses generic text for an unknown run failure', () => {
    expect(agentRunFailureText('notAFailureCode' as AgentRun['failure'], 'failed'))
      .toBe(AGENT_RUN_COPY.runFailed)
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
