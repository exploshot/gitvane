import assert from 'node:assert/strict'
import { execFile } from 'node:child_process'
import { promisify } from 'node:util'
import { appendFile, readFile, realpath, writeFile } from 'node:fs/promises'
import { dirname, join } from 'node:path'

const exec = promisify(execFile)
const repo = process.env.GITVANE_E2E_REPOSITORY_PATH
if (!repo) throw new Error('GITVANE_E2E_REPOSITORY_PATH is required')
const remote = process.env.GITVANE_E2E_REMOTE_PATH
if (!remote) throw new Error('GITVANE_E2E_REMOTE_PATH is required')
const peer = process.env.GITVANE_E2E_PEER_PATH
if (!peer) throw new Error('GITVANE_E2E_PEER_PATH is required')
const MIN_INITIAL_COMMITS = 1
const MIN_DISTINCT_HUNKS = 2
const MAIN_REF = 'refs/heads/main'
const TOP_STASH = 'refs/stash'
const TOPIC_BRANCH = 'e2e-topic'
const STORY = 'story.txt'
const WORKTREE_NAME = 'native-e2e-worktree'
const WORKTREE_BRANCH = 'native-e2e-branch'

async function gitAt(path, ...args) {
  const { stdout } = await exec('git', ['-C', path, ...args])
  return stdout
}
async function git(...args) { return gitAt(repo, ...args) }
async function oid(path, ref = 'HEAD') { return (await gitAt(path, 'rev-parse', ref)).trim() }
async function refresh() {
  await browser.$('[data-ui="repo.refresh"]').click()
  await browser.waitUntil(async () => await browser.$('[data-ui="repo.workspace"]').getAttribute('data-refresh-state') === 'ready')
}
async function command(kind) {
  const trigger = await browser.$(`[data-ui="repo.command.${kind}"]`)
  if (await trigger.getAttribute('aria-expanded') !== 'true') await trigger.click()
  const panel = await browser.$('.command-panel')
  await panel.waitForDisplayed()
  return panel
}
async function choosePullPolicy(policy) {
  const panel = await command('pull')
  await panel.$('[data-ui="repo.pull.policy"]').selectByAttribute('value', policy)
  await panel.$('[data-ui="repo.pull.submit"]').click()
}
async function confirmNativeClone() {
  if (process.platform === 'linux') {
    let dialog = ''
    await browser.waitUntil(async () => {
      try {
        const { stdout } = await exec('xdotool', ['search', '--name', 'Confirm local clone'])
        dialog = stdout.trim().split('\n')[0]
        return dialog.length > 0
      } catch { return false }
    })
    await exec('xdotool', ['key', '--window', dialog, 'Return'])
    return
  }
  if (process.platform === 'darwin') {
    await exec('osascript', ['-e', 'tell application "System Events" to keystroke return'])
    return
  }
  throw new Error(`Unsupported native clone dialog platform: ${process.platform}`)
}

describe('real binary repository workflow', () => {
  it('passes canonical fixture paths to the app', async () => {
    assert.equal(repo, await realpath(repo))
    assert.equal(remote, await realpath(remote))
    assert.equal(peer, await realpath(peer))
  })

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

  it('saves, applies, pops and drops a stash with Git index and worktree checks', async () => {
    const baseline = await oid(repo)
    const initialPatch = await git('diff', '--', STORY)
    assert.ok(initialPatch.includes('second hunk'))
    await git('add', STORY)
    await appendFile(join(repo, STORY), 'stash worktree\n')
    assert.ok((await git('diff', '--cached', '--', STORY)).includes('second hunk'))
    assert.ok((await git('diff', '--', STORY)).includes('stash worktree'))

    await refresh()
    await browser.$('[data-ui="explorer-stashes.save"]').click()
    await browser.$('[data-ui="explorer-stashes.save-form.message"]').setValue('E2E saved changes')
    await browser.$('[data-ui="explorer-stashes.save-form.submit"]').click()
    await browser.waitUntil(async () => (await git('status', '--porcelain')).trim() === '' && (await git('stash', 'list')).includes('E2E saved changes'))
    const savedOid = await oid(repo, TOP_STASH)
    assert.equal(await oid(repo), baseline)
    assert.equal(await git('diff', '--cached'), '')
    assert.equal(await git('diff'), '')

    await browser.$('[data-ui="explorer-stashes.toggle"]').click()
    const row = await browser.$('[data-ui="explorer-stashes.row"]')
    await row.waitForDisplayed()
    await row.$('[data-ui="explorer-stashes.row.apply"]').click()
    await browser.waitUntil(async () => (await git('diff', '--', STORY)).includes('stash worktree'))
    await row.$('[data-ui="explorer-stashes.row.apply"]').waitForEnabled()
    assert.ok((await git('diff', '--', STORY)).includes('second hunk'))
    assert.equal(await git('diff', '--cached'), '')
    assert.equal(await oid(repo, TOP_STASH), savedOid)

    await git('reset', '--hard', 'HEAD')
    await refresh()
    await row.$('[data-ui="explorer-stashes.row.pop"]').click()
    await browser.waitUntil(async () => (await git('stash', 'list')).trim() === '')
    await browser.waitUntil(async () => await browser.$('[data-ui="repo.workspace"]').getAttribute('data-refresh-state') === 'ready')
    assert.ok((await git('diff', '--', STORY)).includes('second hunk'))
    assert.ok((await git('diff', '--', STORY)).includes('stash worktree'))
    assert.equal(await git('diff', '--cached'), '')

    await refresh()
    await browser.$('[data-ui="explorer-stashes.save"]').click()
    await browser.$('[data-ui="explorer-stashes.save-form.message"]').setValue('E2E drop target')
    await browser.$('[data-ui="explorer-stashes.save-form.submit"]').click()
    await browser.waitUntil(async () => (await git('status', '--porcelain')).trim() === '' && (await git('stash', 'list')).includes('E2E drop target'))
    await row.$('[data-ui="explorer-stashes.row.drop"]').click()
    await row.$('[data-ui="explorer-stashes.row.drop-confirm-yes"]').click()
    await browser.waitUntil(async () => (await git('stash', 'list')).trim() === '')
    assert.equal(await git('status', '--porcelain'), '')
    assert.equal(await oid(repo), baseline)
  })

  it('creates, checks out and deletes a branch through the UI', async () => {
    const baseline = await oid(repo)
    const panel = await command('branch')
    await panel.$('form:not(.delete-branch) input').setValue(TOPIC_BRANCH)
    await panel.$('form:not(.delete-branch) .command-submit').click()
    await browser.waitUntil(async () => (await git('branch', '--list', TOPIC_BRANCH)).trim() !== '')
    await browser.$('[data-ui="repo.command.branch"]').waitForEnabled()
    assert.equal(await oid(repo, `refs/heads/${TOPIC_BRANCH}`), baseline)
    assert.equal((await git('symbolic-ref', 'HEAD')).trim(), MAIN_REF)

    await browser.$('[data-ui="branch.switch"]').click()
    const topic = await browser.$(`[data-branch-target="refs/heads/${TOPIC_BRANCH}"]`)
    await topic.waitForDisplayed()
    await topic.click()
    await browser.waitUntil(async () => (await git('symbolic-ref', 'HEAD')).trim() === `refs/heads/${TOPIC_BRANCH}`)
    assert.equal(await oid(repo), baseline)

    await browser.$('[data-ui="branch.switch"]').click()
    await browser.$(`[data-branch-target="${MAIN_REF}"]`).click()
    await browser.waitUntil(async () => (await git('symbolic-ref', 'HEAD')).trim() === MAIN_REF)
    const deletePanel = await command('branch')
    await deletePanel.$('.delete-branch select').selectByAttribute('value', TOPIC_BRANCH)
    await deletePanel.$('.delete-branch input[type="checkbox"]').click()
    await deletePanel.$('.delete-branch .command-submit').click()
    await browser.waitUntil(async () => (await git('branch', '--list', TOPIC_BRANCH)).trim() === '')
    assert.equal(await oid(repo), baseline)
    assert.equal((await git('symbolic-ref', 'HEAD')).trim(), MAIN_REF)
  })

  it('creates and removes a native worktree through the UI', async () => {
    const path = join(repo, WORKTREE_NAME)
    const head = await oid(repo)
    await browser.$('[data-ui="repo.history"]').click()
    const worktreesToggle = await browser.$('[data-ui="explorer-worktrees-toggle"]')
    if (await worktreesToggle.getAttribute('aria-expanded') !== 'true') await worktreesToggle.click()
    await browser.$('[data-ui="explorer-manage-worktrees"]').click()
    const manager = await browser.$('section[aria-label="Worktrees"]')
    await manager.$('input[name="worktreeName"]').setValue(WORKTREE_NAME)
    await manager.$('input[name="worktreePath"]').setValue(WORKTREE_NAME)
    await manager.$('input[name="worktreeBranch"]').setValue(WORKTREE_BRANCH)
    await manager.$('button[type="submit"]').click()
    await browser.waitUntil(async () => (await git('worktree', 'list', '--porcelain')).includes(`worktree ${path}`))
    assert.equal(await oid(path), head)
    assert.equal((await gitAt(path, 'symbolic-ref', 'HEAD')).trim(), `refs/heads/${WORKTREE_BRANCH}`)
    assert.equal(await oid(repo, `refs/heads/${WORKTREE_BRANCH}`), head)

    const row = await manager.$(`[data-worktree-path="${path}"]`)
    await row.$('[data-worktree-remove]').click()
    const confirmation = await browser.$('[role="alertdialog"]')
    await confirmation.waitForDisplayed()
    assert.ok((await confirmation.getText()).includes(path))
    const confirmRemove = await confirmation.$('.gc-modal-body button:last-child')
    assert.equal(await confirmRemove.getText(), 'Confirm')
    await confirmRemove.click()
    await browser.waitUntil(async () => !(await git('worktree', 'list', '--porcelain')).includes(`worktree ${path}`))
    assert.equal((await git('branch', '--list', WORKTREE_BRANCH)).trim(), WORKTREE_BRANCH)
    assert.equal(await oid(repo), head)
  })

  it('pushes and pulls against a bare remote, refusing non-fast-forward and divergent updates', async () => {
    const localBeforePush = await oid(repo)
    const remoteBeforePush = await oid(remote, MAIN_REF)
    assert.notEqual(localBeforePush, remoteBeforePush)
    let panel = await command('push')
    await panel.$('select option[value="origin"]').waitForExist()
    await panel.$('select').selectByAttribute('value', 'origin')
    await panel.$('.command-submit').click()
    await browser.waitUntil(async () => await oid(remote, MAIN_REF) === localBeforePush)
    await browser.$('[data-ui="repo.command.push"]').waitForEnabled()
    assert.equal(await oid(repo), localBeforePush)

    await gitAt(peer, 'pull', '--ff-only', 'origin', 'main')
    await writeFile(join(peer, 'peer.txt'), 'remote advance\n')
    await gitAt(peer, 'add', 'peer.txt')
    await gitAt(peer, 'commit', '-m', 'Remote advance')
    await gitAt(peer, 'push', 'origin', 'main')
    const remoteAdvance = await oid(remote, MAIN_REF)
    await writeFile(join(repo, 'local.txt'), 'local divergence\n')
    await git('add', 'local.txt')
    await git('commit', '-m', 'Local divergence')
    const localDivergence = await oid(repo)
    await refresh()
    panel = await command('push')
    await panel.$('select').selectByAttribute('value', 'origin')
    await panel.$('.command-submit').click()
    await panel.$('[role="alert"]').waitForDisplayed()
    assert.equal(await oid(remote, MAIN_REF), remoteAdvance)
    assert.equal(await oid(repo), localDivergence)

    await choosePullPolicy('fastForwardOnly')
    await browser.waitUntil(async () => (await browser.$('.command-panel [role="status"]').getText()).includes('diverg'))
    assert.equal(await oid(remote, MAIN_REF), remoteAdvance)
    assert.equal(await oid(repo), localDivergence)
    assert.equal((await readFile(join(repo, 'local.txt'), 'utf8')).trim(), 'local divergence')

    await git('fetch', 'origin')
    await git('reset', '--hard', 'origin/main')
    await gitAt(peer, 'pull', '--ff-only', 'origin', 'main')
    await appendFile(join(peer, 'peer.txt'), 'remote pull\n')
    await gitAt(peer, 'commit', '-am', 'Remote pull')
    await gitAt(peer, 'push', 'origin', 'main')
    const remotePull = await oid(remote, MAIN_REF)
    await refresh()
    await choosePullPolicy('fastForwardOnly')
    await browser.waitUntil(async () => await oid(repo) === remotePull)
    assert.equal(await oid(repo, MAIN_REF), remotePull)
    assert.equal(await git('status', '--porcelain'), '')
    assert.ok((await readFile(join(repo, 'peer.txt'), 'utf8')).includes('remote pull'))
  })

  it('clones a local bare remote through the native clone flow', async () => {
    const destination = join(dirname(repo), 'native-e2e-clone')
    const expected = await oid(remote, MAIN_REF)
    await browser.$('[data-ui="repo-source.group"] [data-ui="menu-button.trigger"]').click()
    await browser.$('[data-ui="repo-source.clone"]').click()
    const modal = await browser.$('[data-ui="clone-modal.body"]')
    await modal.$('[data-ui="clone-modal.local-url"]').setValue(remote)
    await modal.$('[data-ui="clone-modal.local-destination"]').setValue(destination)
    await modal.$('[data-ui="clone-modal.local-start"]').click()
    await confirmNativeClone()
    await modal.$('[data-ui="clone-modal.local-open"]').waitForDisplayed()
    assert.equal(await oid(destination), expected)
    assert.equal((await gitAt(destination, 'symbolic-ref', 'HEAD')).trim(), MAIN_REF)
    assert.equal((await gitAt(destination, 'remote', 'get-url', 'origin')).trim(), remote)
    await modal.$('[data-ui="clone-modal.local-open"]').click()
    await browser.waitUntil(async () => await browser.$('[data-ui="repo.workspace"]').getAttribute('data-refresh-state') === 'ready')
  })
})
