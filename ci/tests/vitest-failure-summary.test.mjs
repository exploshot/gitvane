import assert from 'node:assert/strict'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { spawnSync } from 'node:child_process'
import { test } from 'node:test'
import { formatVitestFailureSummary } from '../../tools/ci/vitest_failure_summary.mjs'

const SUMMARY_SCRIPT = new URL('../../tools/ci/vitest_failure_summary.mjs', import.meta.url)

function runSummary(reportPath) {
  return spawnSync(process.execPath, [SUMMARY_SCRIPT.pathname, reportPath], { encoding: 'utf8' })
}

function withReport(contents, run) {
  const directory = mkdtempSync(join(tmpdir(), 'vitest-summary-'))
  const reportPath = join(directory, 'report.json')
  try {
    writeFileSync(reportPath, contents)
    return run(reportPath)
  } finally {
    rmSync(directory, { recursive: true, force: true })
  }
}

test('Vitest summaries deduplicate failed tests and include failed files and totals', () => {
  const report = {
    numFailedTests: 2,
    numTotalTests: 4,
    testResults: [
      {
        name: '/src/src/example.test.ts',
        status: 'failed',
        message: '',
        assertionResults: [
          { status: 'failed', fullName: 'suite first test', failureMessages: ['\n\u001b[31mAssertionError: expected 1 to be 2\u001b[39m\n    at stack'] },
          { status: 'failed', fullName: 'suite first test' },
          { status: 'passed', fullName: 'suite passing test' },
          { status: 'skipped', fullName: 'suite skipped test' },
        ],
      },
      {
        name: '/src/src/broken.test.ts',
        status: 'failed',
        message: 'SyntaxError: unexpected token\nmore detail',
        assertionResults: [],
      },
    ],
  }
  const summary = formatVitestFailureSummary(report)
  assert.ok(summary.length > 0)
  assert.equal(summary, [
    'FAILED src/example.test.ts > suite first test',
    'REASON AssertionError: expected 1 to be 2',
    'FILEFAIL /src/src/broken.test.ts: SyntaxError: unexpected token',
    'TOTAL 2 4',
  ].join('\n'))
})

test('missing Vitest report fails without printing totals', () => {
  const directory = mkdtempSync(join(tmpdir(), 'vitest-summary-'))
  const reportPath = join(directory, 'missing.json')
  try {
    const result = runSummary(reportPath)
    assert.notEqual(result.status, 0)
    assert.match(result.stdout, /^SUMMARYFAIL /)
    assert.doesNotMatch(result.stdout, /^TOTAL /m)
  } finally {
    rmSync(directory, { recursive: true, force: true })
  }
})

test('invalid JSON Vitest report fails without printing totals', () => {
  const result = withReport('{', runSummary)
  assert.notEqual(result.status, 0)
  assert.match(result.stdout, /^SUMMARYFAIL /)
  assert.doesNotMatch(result.stdout, /^TOTAL /m)
})

test('structurally invalid Vitest report fails without printing totals', () => {
  const result = withReport('{}', runSummary)
  assert.notEqual(result.status, 0)
  assert.match(result.stdout, /^SUMMARYFAIL /)
  assert.doesNotMatch(result.stdout, /^TOTAL /m)
})
