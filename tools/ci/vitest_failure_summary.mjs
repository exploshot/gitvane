import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

function validateReport(report) {
  if (!report || typeof report !== 'object'
      || !Number.isSafeInteger(report.numFailedTests) || report.numFailedTests < 0
      || !Number.isSafeInteger(report.numTotalTests) || report.numTotalTests < 0
      || !Array.isArray(report.testResults)) {
    throw new Error('invalid Vitest report structure')
  }
  for (const file of report.testResults) {
    if (!file || typeof file.name !== 'string' || typeof file.status !== 'string'
        || !Array.isArray(file.assertionResults)) {
      throw new Error('invalid Vitest test result')
    }
    for (const assertion of file.assertionResults) {
      if (!assertion || typeof assertion.status !== 'string'
          || typeof assertion.fullName !== 'string') {
        throw new Error('invalid Vitest assertion result')
      }
    }
  }
}

export function formatVitestFailureSummary(report) {
  validateReport(report)
  const lines = []
  const seen = new Set()
  for (const file of report.testResults) {
    for (const assertion of file.assertionResults) {
      if (['passed', 'skipped', 'pending', 'todo'].includes(assertion.status)) continue
      const name = `${file.name.replace('/src/', '')} > ${assertion.fullName}`
      if (seen.has(name)) continue
      seen.add(name)
      lines.push(`FAILED ${name}`)
    }
    if (file.status === 'failed' && file.assertionResults.length === 0) {
      lines.push(`FILEFAIL ${file.name}: ${(file.message || '').split(/\r?\n/, 1)[0]}`)
    }
  }
  lines.push(`TOTAL ${report.numFailedTests} ${report.numTotalTests}`)
  return lines.join('\n')
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try {
    const report = JSON.parse(readFileSync(process.argv[2], 'utf8'))
    process.stdout.write(`${formatVitestFailureSummary(report)}\n`)
  } catch (error) {
    process.stdout.write(`SUMMARYFAIL ${error.message}\n`)
    process.exitCode = 1
  }
}
