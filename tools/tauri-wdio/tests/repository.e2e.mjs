import assert from 'node:assert/strict'
import { execFile } from 'node:child_process'
import { promisify } from 'node:util'
import { readFile, writeFile } from 'node:fs/promises'
import { join } from 'node:path'

const exec = promisify(execFile)
const repo = process.env.GITVANE_E2E_REPOSITORY_PATH
if (!repo) throw new Error('GITVANE_E2E_REPOSITORY_PATH is required')
const MIN_INITIAL_COMMITS = 1
const MIN_DISTINCT_HUNKS = 2
const PURGE_BACKUP_ROOT = 'refs/gitvane/purge'
const RESOLVED_REBASE = 'resolved replay\n'
const RESOLVED_MERGE = 'resolved merge\n'
const RESOLVED_DIRECT_MERGE = 'resolved direct merge\n'
const DIRECT_MERGE_FILE = 'direct-merge.txt'
const DIRECT_MERGE_SIDE = 'direct-merge-side'
const MERGE_COMMIT_OID_COUNT = 3

async function git(...args) {
  const { stdout } = await exec('git', ['-C', repo, ...args])
  return stdout
}

async function commitFile(path, content, message) {
  await writeFile(join(repo, path), content)
  await git('add', '--', path)
  await git('commit', '-m', message)
  return (await git('rev-parse', 'HEAD')).trim()
}

async function cleanIndexAndWorktree() {
  assert.equal((await git('status', '--porcelain')).trim(), '')
  assert.equal((await git('diff', '--cached', '--name-only')).trim(), '')
}

async function openSurface(name) {
  await browser.$(`[data-repository-surface="${name}"]`).click()
}

async function dragBranchOnto(sourceRef, targetRef) {
  const source = await browser.$(`[data-ui="explorer-ref"][data-ref="${sourceRef}"]`)
  const target = await browser.$(`[data-ui="explorer-ref"][data-ref="${targetRef}"]`)
  await source.waitForDisplayed()
  await target.waitForDisplayed()
  await browser.execute((ref) => {
    const element = document.querySelector(`[data-ui="explorer-ref"][data-ref="${ref}"]`)
    if (element === null) throw new Error(`Branch ${ref} is not visible`)
    element.dispatchEvent(new DragEvent('dragstart', { bubbles: true, cancelable: true, dataTransfer: new DataTransfer() }))
  }, sourceRef)
  await browser.waitUntil(async () => (await target.getAttribute('data-valid-drop')) === 'true')
  await browser.execute((ref) => {
    const element = document.querySelector(`[data-ui="explorer-ref"][data-ref="${ref}"]`)
    if (element === null) throw new Error(`Branch ${ref} is not visible`)
    element.dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: new DataTransfer() }))
  }, targetRef)
}

async function resolveBuffer(content) {
  const editor = await browser.$('[data-merged-editor] [data-merged-text]')
  await editor.waitForDisplayed()
  await editor.setValue(content)
  await browser.$('[data-merged-editor] [data-choose="merged"]').click()
  const submit = await browser.$('[data-submit]')
  await submit.waitForEnabled()
  await submit.click()
  await browser.$('[data-conflict-empty]').waitForDisplayed()
}

async function prepareConflictingRebase() {
  const base = await commitFile('rebase.txt', 'base\n', 'Rebase base')
  await commitFile('rebase.txt', 'one\n', 'First replay')
  const original = await commitFile('rebase.txt', 'two\n', 'Second replay')
  await browser.$('[data-ui="repo.refresh"]').click()
  await openSurface('rebase')
  const panel = await browser.$('section[aria-label="Interactive rebase"]')
  const inputs = await panel.$$('fieldset input')
  assert.equal(inputs.length, 2)
  await inputs[0].setValue(base)
  await inputs[1].setValue(original)
  await panel.$('button=Prepare plan').click()
  const first = await panel.$(`[data-rebase-commit="${(await git('rev-parse', 'HEAD~1')).trim()}"]`)
  await first.waitForDisplayed()
  await first.$('select').selectByAttribute('value', 'drop')
  await panel.$('button=Validate and execute rebase').click()
  const recovery = await panel.$('[data-rebase-recovery="conflict"]')
  await recovery.waitForDisplayed()
  const sequencer = (await recovery.$('p.font-mono').getText()).trim()
  await recovery.$('button=Inspect retained rebase').click()
  await browser.$('[data-rebase-abort]').waitForDisplayed()
  assert.ok(sequencer.length > 0)
  assert.equal((await git('rev-parse', 'HEAD')).trim(), original)
  assert.ok((await git('-C', sequencer, 'ls-files', '-u')).includes('rebase.txt'))
  return { base, original, sequencer }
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

  it('rewrites history, undoes the rewrite, then rewrites and finalizes it', async () => {
    await git('reset', '--hard', 'HEAD')
    const original = await commitFile('private.txt', 'secret fixture\n', 'Add private file')
    const branch = (await git('symbolic-ref', 'HEAD')).trim()
    await browser.$('[data-ui="repo.refresh"]').click()
    await openSurface('graph')
    await browser.$('[data-ui="repo.history"]').click()
    await browser.$('[data-ui="repo.history.purge"]').waitForDisplayed()
    await browser.$('[data-ui="repo.history.purge"]').click()
    const wizard = await browser.$('[data-ui="history-purge.wizard"]')
    await wizard.$('[data-ui="history-purge.paths"]').setValue('private.txt')
    await wizard.$('[data-ui="history-purge.preview"]').click()
    await browser.$('[data-ui="history-purge.wizard"][data-step="preview"]').waitForDisplayed()
    assert.equal((await git('rev-parse', branch)).trim(), original)
    await wizard.$('[data-ui="history-purge.continue"]').click()
    await wizard.$('[data-ui="history-purge.confirm-name"]').setValue('repo')
    await wizard.$('[data-ui="history-purge.run"]').click()
    await browser.$('[data-ui="history-purge.wizard"][data-step="result"]').waitForDisplayed()
    const rewritten = (await git('rev-parse', branch)).trim()
    const firstPurgeId = (await wizard.$('[data-ui="history-purge.id"] span').getText()).trim()
    assert.notEqual(rewritten, original)
    assert.equal((await git('for-each-ref', '--format=%(refname)', `${PURGE_BACKUP_ROOT}/${firstPurgeId}`)).trim(), `${PURGE_BACKUP_ROOT}/${firstPurgeId}/${branch}`)
    assert.equal((await git('ls-files', '--', 'private.txt')).trim(), '')
    assert.equal((await git('status', '--porcelain')).trim(), '?? private.txt')
    await wizard.$('[data-ui="history-purge.undo"]').click()
    await wizard.waitForExist({ reverse: true })
    assert.equal((await git('rev-parse', branch)).trim(), original)
    assert.equal((await git('for-each-ref', '--format=%(refname)', `${PURGE_BACKUP_ROOT}/${firstPurgeId}`)).trim(), '')
    assert.equal((await git('show', 'HEAD:private.txt')).trim(), 'secret fixture')
    await cleanIndexAndWorktree()

    await browser.$('[data-ui="repo.history.purge"]').click()
    const again = await browser.$('[data-ui="history-purge.wizard"]')
    await again.$('[data-ui="history-purge.paths"]').setValue('private.txt')
    await again.$('[data-ui="history-purge.preview"]').click()
    await browser.$('[data-ui="history-purge.wizard"][data-step="preview"]').waitForDisplayed()
    await again.$('[data-ui="history-purge.continue"]').click()
    await again.$('[data-ui="history-purge.confirm-name"]').setValue('repo')
    await again.$('[data-ui="history-purge.run"]').click()
    await browser.$('[data-ui="history-purge.wizard"][data-step="result"]').waitForDisplayed()
    const finalHead = (await git('rev-parse', branch)).trim()
    const finalPurgeId = (await again.$('[data-ui="history-purge.id"] span').getText()).trim()
    assert.notEqual(finalHead, original)
    assert.equal((await git('for-each-ref', '--format=%(refname)', `${PURGE_BACKUP_ROOT}/${finalPurgeId}`)).trim(), `${PURGE_BACKUP_ROOT}/${finalPurgeId}/${branch}`)
    assert.equal((await git('ls-files', '--', 'private.txt')).trim(), '')
    await again.$('[data-ui="history-purge.finalize-confirm"]').click()
    await again.$('[data-ui="history-purge.finalize"]').click()
    await again.waitForExist({ reverse: true })
    assert.equal((await git('rev-parse', branch)).trim(), finalHead)
    assert.equal((await git('for-each-ref', '--format=%(refname)', `${PURGE_BACKUP_ROOT}/${finalPurgeId}`)).trim(), '')
    assert.equal((await git('status', '--porcelain')).trim(), '?? private.txt')
    await git('clean', '-f', '--', 'private.txt')
    await cleanIndexAndWorktree()
  })

  it('pauses a conflicting rebase, aborts it, then resolves and continues a new plan', async () => {
    const first = await prepareConflictingRebase()
    await browser.$('[data-rebase-abort]').click()
    await browser.$('[data-rebase-abort-confirm]').click()
    await browser.$('[data-rebase-recovery="aborted"]').waitForDisplayed()
    assert.equal((await git('rev-parse', 'HEAD')).trim(), first.original)
    assert.equal((await git('show', 'HEAD:rebase.txt')).trim(), 'two')
    await cleanIndexAndWorktree()
    assert.ok((await git('-C', first.sequencer, 'rev-parse', '--is-inside-work-tree')).trim() === 'true')
    await browser.$('button=Prepare another rebase').click()

    const panel = await browser.$('section[aria-label="Interactive rebase"]')
    await panel.$('button=Prepare plan').click()
    const firstCommit = (await git('rev-parse', 'HEAD~1')).trim()
    await panel.$(`[data-rebase-commit="${firstCommit}"]`).waitForDisplayed()
    await panel.$(`[data-rebase-commit="${firstCommit}"] select`).selectByAttribute('value', 'drop')
    await panel.$('button=Validate and execute rebase').click()
    const recovery = await panel.$('[data-rebase-recovery="conflict"]')
    await recovery.waitForDisplayed()
    const sequencer = (await recovery.$('p.font-mono').getText()).trim()
    await recovery.$('button=Inspect retained rebase').click()
    await browser.$('[data-merged-editor] [data-merged-text]').waitForDisplayed()
    assert.ok((await git('-C', sequencer, 'ls-files', '-u')).includes('rebase.txt'))
    await resolveBuffer(RESOLVED_REBASE)
    assert.equal((await git('-C', sequencer, 'ls-files', '-u')).trim(), '')
    assert.equal(await readFile(join(sequencer, 'rebase.txt'), 'utf8'), RESOLVED_REBASE)
    await panel.$('button=Continue rebase').waitForEnabled()
    await panel.$('button=Continue rebase').click()
    await browser.waitUntil(async () => (await git('rev-parse', 'HEAD')).trim() !== first.original)
    assert.equal((await git('show', 'HEAD:rebase.txt')).trim(), RESOLVED_REBASE.trim())
    assert.equal((await git('rev-list', '--count', `${first.base}..HEAD`)).trim(), '1')
    assert.equal((await git('show', '-s', '--format=%s', 'HEAD')).trim(), 'Second replay')
    await cleanIndexAndWorktree()
  })

  it('resolves a merge buffer through the UI and completes the merge', async () => {
    const base = await commitFile('merge.txt', 'base\n', 'Merge base')
    const branch = (await git('symbolic-ref', '--short', 'HEAD')).trim()
    await git('branch', 'merge-side', base)
    const ours = await commitFile('merge.txt', 'ours\n', 'Merge ours')
    await git('checkout', 'merge-side')
    const theirs = await commitFile('merge.txt', 'theirs\n', 'Merge theirs')
    await git('checkout', branch)
    await browser.$('[data-ui="repo.refresh"]').click()
    await openSurface('graph')
    await dragBranchOnto('refs/heads/merge-side', `refs/heads/${branch}`)
    const mergeOption = await browser.$('[data-integration-option="merge"] input')
    await mergeOption.waitForDisplayed()
    await mergeOption.click()
    await browser.$('[data-integration-confirm]').click()
    await browser.$('[data-integration-conflict]').waitForDisplayed()
    assert.equal((await git('rev-parse', 'HEAD')).trim(), ours)
    assert.ok((await git('ls-files', '-u')).includes('merge.txt'))
    assert.equal((await git('rev-parse', 'MERGE_HEAD')).trim(), theirs)
    await browser.$('[data-integration-inspect-conflicts]').click()
    await browser.$('[data-integration-continue-merge]').waitForDisplayed()
    await resolveBuffer(RESOLVED_MERGE)
    assert.equal((await git('ls-files', '-u')).trim(), '')
    assert.equal((await git('show', ':merge.txt')).trim(), RESOLVED_MERGE.trim())
    assert.equal(await readFile(join(repo, 'merge.txt'), 'utf8'), RESOLVED_MERGE)
    assert.equal((await git('rev-parse', 'HEAD')).trim(), ours)
    const complete = await browser.$('[data-integration-continue-merge]')
    await complete.waitForEnabled()
    await complete.click()
    await browser.waitUntil(async () => (await git('rev-parse', 'HEAD')).trim() !== ours)
    assert.equal((await git('rev-list', '--parents', '-n', '1', 'HEAD')).trim().split(' ').length, MERGE_COMMIT_OID_COUNT)
    assert.equal((await git('rev-parse', 'HEAD^1')).trim(), ours)
    assert.equal((await git('rev-parse', 'HEAD^2')).trim(), theirs)
    assert.equal((await git('rev-parse', `refs/heads/${branch}`)).trim(), (await git('rev-parse', 'HEAD')).trim())
    assert.equal((await git('show', 'HEAD:merge.txt')).trim(), RESOLVED_MERGE.trim())
    await assert.rejects(git('rev-parse', '-q', '--verify', 'MERGE_HEAD'))
    await cleanIndexAndWorktree()
  })

  it('resolves an active repository merge without branch integration admission', async () => {
    const base = await commitFile(DIRECT_MERGE_FILE, 'base\n', 'Direct merge base')
    const branch = (await git('symbolic-ref', '--short', 'HEAD')).trim()
    await git('branch', DIRECT_MERGE_SIDE, base)
    const ours = await commitFile(DIRECT_MERGE_FILE, 'ours\n', 'Direct merge ours')
    await git('checkout', DIRECT_MERGE_SIDE)
    const theirs = await commitFile(DIRECT_MERGE_FILE, 'theirs\n', 'Direct merge theirs')
    await git('checkout', branch)
    await assert.rejects(git('merge', '--no-ff', DIRECT_MERGE_SIDE))
    assert.equal((await git('rev-parse', 'HEAD')).trim(), ours)
    assert.equal((await git('rev-parse', 'MERGE_HEAD')).trim(), theirs)
    assert.ok((await git('ls-files', '-u')).includes(DIRECT_MERGE_FILE))

    await browser.$('[data-ui="repo.refresh"]').click()
    await openSurface('conflicts')
    assert.equal(await browser.$('[data-integration-continue-merge]').isExisting(), false)
    await resolveBuffer(RESOLVED_DIRECT_MERGE)
    assert.equal((await git('ls-files', '-u')).trim(), '')
    assert.equal((await git('show', `:${DIRECT_MERGE_FILE}`)).trim(), RESOLVED_DIRECT_MERGE.trim())
    assert.equal(await readFile(join(repo, DIRECT_MERGE_FILE), 'utf8'), RESOLVED_DIRECT_MERGE)
    assert.equal((await git('rev-parse', 'HEAD')).trim(), ours)
    assert.equal((await git('rev-parse', 'MERGE_HEAD')).trim(), theirs)

    await git('commit', '--no-edit')
    assert.equal((await git('rev-list', '--parents', '-n', '1', 'HEAD')).trim().split(' ').length, MERGE_COMMIT_OID_COUNT)
    assert.equal((await git('rev-parse', 'HEAD^1')).trim(), ours)
    assert.equal((await git('rev-parse', 'HEAD^2')).trim(), theirs)
    assert.equal((await git('rev-parse', `refs/heads/${branch}`)).trim(), (await git('rev-parse', 'HEAD')).trim())
    assert.equal((await git('show', `HEAD:${DIRECT_MERGE_FILE}`)).trim(), RESOLVED_DIRECT_MERGE.trim())
    await assert.rejects(git('rev-parse', '-q', '--verify', 'MERGE_HEAD'))
    await cleanIndexAndWorktree()
  })
})
