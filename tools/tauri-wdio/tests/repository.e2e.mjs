import assert from 'node:assert/strict'
import { execFile } from 'node:child_process'
import { promisify } from 'node:util'

const exec = promisify(execFile)
const repo = process.env.GITVANE_E2E_REPOSITORY_PATH
if (!repo) throw new Error('GITVANE_E2E_REPOSITORY_PATH is required')
const MIN_INITIAL_COMMITS = 1
const MIN_DISTINCT_HUNKS = 2

async function git(...args) {
  const { stdout } = await exec('git', ['-C', repo, ...args])
  return stdout
}

describe('real binary repository workflow', () => {
  it('opens a repository, stages one hunk, and commits through real IPC', async () => {
    const commits = Number((await git('rev-list', '--count', 'HEAD')).trim())
    assert.ok(commits >= MIN_INITIAL_COMMITS, 'fixture repository must contain a commit')
    const patch = await git('diff', '--unified=0', '--', 'story.txt')
    const hunks = patch.match(/^@@/gm) ?? []
    assert.ok(hunks.length >= MIN_DISTINCT_HUNKS, 'fixture must contain distinct unstaged hunks')
    const originalHead = (await git('rev-parse', 'HEAD')).trim()

    await browser.$('[data-ui="dashboard.openRepository"]').click()
    await browser.$('[data-ui="repo.changes"]').waitForDisplayed()
    await browser.$('[data-ui="repo.changes"]').click()
    const file = await browser.$('[data-comparison="workdirToIndex"] [data-commit-file-path="story.txt"]')
    await file.waitForDisplayed()
    await file.click()
    const stage = await browser.$('[data-ui="repo.diff"] [data-staging-verb="stage"]')
    await stage.waitForDisplayed()
    await stage.click()
    await browser.waitUntil(async () => (await git('diff', '--cached', '--unified=0')).includes('first hunk'))
    assert.ok(!(await git('diff', '--cached', '--unified=0')).includes('second hunk'))

    const summary = await browser.$('[data-ui="commit.summary"]')
    await summary.waitForDisplayed()
    await summary.setValue('Stage first hunk')
    const submit = await browser.$('[data-ui="commit.submit"]')
    await submit.waitForEnabled()
    await submit.click()
    await browser.waitUntil(async () => (await git('rev-parse', 'HEAD')).trim() !== originalHead)
    assert.equal((await git('show', '-s', '--format=%s', 'HEAD')).trim(), 'Stage first hunk')
    const committed = await git('show', '--format=', '--unified=0', 'HEAD', '--', 'story.txt')
    assert.ok(committed.includes('first hunk'))
    assert.ok(!committed.includes('second hunk'))
    assert.ok((await git('diff', '--', 'story.txt')).includes('second hunk'))
  })
})
