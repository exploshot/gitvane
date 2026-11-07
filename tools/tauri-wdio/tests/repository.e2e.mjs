import assert from 'node:assert/strict'
import { execFile } from 'node:child_process'
import { promisify } from 'node:util'
import { access, appendFile, readFile, realpath, writeFile } from 'node:fs/promises'
import { dirname, join, resolve } from 'node:path'

const exec = promisify(execFile)
const repo = process.env.GITVANE_E2E_REPOSITORY_PATH
if (!repo) throw new Error('GITVANE_E2E_REPOSITORY_PATH is required')
const clone = process.env.GITVANE_E2E_CLONE_PATH
if (!clone) throw new Error('GITVANE_E2E_CLONE_PATH is required')
const remote = process.env.GITVANE_E2E_REMOTE_PATH
if (!remote) throw new Error('GITVANE_E2E_REMOTE_PATH is required')
const peer = process.env.GITVANE_E2E_PEER_PATH
if (!peer) throw new Error('GITVANE_E2E_PEER_PATH is required')
const MIN_INITIAL_COMMITS = 1
const MIN_DISTINCT_HUNKS = 2
const USER_RECENT_REPOSITORIES_STORAGE_KEY = 'gitvane.recentRepositories.v1'
const RECENT_REPOSITORIES_STORAGE_KEY = 'gitvane.recentRepositories.e2e.v1'
const PURGE_BACKUP_ROOT = 'refs/gitvane/purge'
const RESOLVED_REBASE = 'resolved replay\n'
const RESOLVED_MERGE = 'resolved merge\n'
const RESOLVED_DIRECT_MERGE = 'resolved direct merge\n'
const DIRECT_MERGE_FILE = 'direct-merge.txt'
const DIRECT_MERGE_SIDE = 'direct-merge-side'
const MERGE_COMMIT_OID_COUNT = 3
const WORKTREE_NAME = 'e2e-worktree'
const WORKTREE_BRANCH = 'e2e-worktree-branch'
const WORKTREE_PATH = join(dirname(repo), WORKTREE_NAME)
const NATIVE_CLONE_NAME = 'native-e2e-clone'
const CLONE_CONSENT_TITLE = 'Confirm local clone'
const MAIN_BRANCH = 'main'
const MAIN_REF = `refs/heads/${MAIN_BRANCH}`
const TOP_STASH = 'refs/stash'
const TOPIC_BRANCH = 'e2e-topic'
const STORY = 'story.txt'
const REBASE_PANEL = 'section[aria-label="Interactive rebase"]'
const PREPARE_PLAN = 'Prepare plan'
const BRANCH_MENU = '.repository-switch-menu'
const PUSH_REFUSAL_TEXT = 'non-fast-forward'
const PULL_DIVERGED_TEXT = 'The histories have diverged'
const BRANCH_ALERTS = `${BRANCH_MENU} [role="alert"], .repository-switchers [role="alert"]`
const REPOSITORY_SOURCE_MENU = '[data-ui="menu-button.panel"]'
const BRANCH_ACTION_MENU = '[data-ui="repo.command.branch-menu"]'
const NETWORK_ACTION_MENU = '[data-ui="repo.command.overflow"]'
const HISTORY_SCROLL = '[data-ui="indexed-history-scroll"], [data-ui="history-scroll"]'
const DROPPED_STEP = 'Removed from resulting history'
const CONFLICT_PANEL = 'section[aria-label="Resolve conflicts"]'
const MERGED_TEXT = '[data-merged-editor] [data-merged-text]'
const CONFLICT_EMPTY = '[data-conflict-empty]'
const CONFLICT_READY = '[data-conflict-ready]'
const CONFLICT_STATES = ['data-conflict-idle', 'data-conflict-loading', 'data-conflict-error', 'data-conflict-empty', 'data-conflict-ready', 'data-conflict-unselected']
const RECOVERY_ROW = '[data-rebase-recovery]'
const ABORTED_PHASE = 'aborted'
const SEQUENCER_ROOT = 'ngg-rebase-sequencers'
const INTEGRATION_SESSION_FILE = 'gitvane-branch-integration.json'
const MERGE_HEAD_FILE = 'MERGE_HEAD'
const NATIVE_REBASE_DIRECTORIES = ['rebase-merge', 'rebase-apply']
const CLOSE_RECOVERY = 'button=Prepare another rebase'
const SHELL_OVERSCROLL_DELTA_PX = 1200
const SHELL_OVERSCROLL_DURATION_MS = 100
const SHELL_SCROLL_COMMIT_COUNT = 48
const SHELL_SCROLL_FILE_LINE_COUNT = 400
const SHELL_SCROLL_DETAILS_LINE_COUNT = 100

async function gitAt(path, ...args) {
  const { stdout } = await exec('git', ['-C', path, ...args])
  return stdout
}
async function git(...args) { return gitAt(repo, ...args) }
async function oid(path, ref = 'HEAD') { return (await gitAt(path, 'rev-parse', ref)).trim() }
async function refresh() {
  const workspace = await browser.$('[data-ui="repo.workspace"]')
  const previousRevision = await workspace.getAttribute('data-refresh-revision')
  await browser.$('[data-ui="repo.refresh"]').click()
  await browser.waitUntil(async () => await workspace.getAttribute('data-refresh-state') === 'ready'
    && await workspace.getAttribute('data-refresh-revision') !== previousRevision)
}
async function refreshUntilHead(expected) {
  await refresh()
  await browser.$('[data-ui="repo.history"]').click()
  const history = await browser.$(HISTORY_SCROLL)
  await history.waitForDisplayed()
  await browser.execute(element => { element.scrollTop = 0 }, history)
  await browser.$(`[data-commit-row][data-commit-sha="${expected}"]`).waitForExist()
}
async function openFixtureRepository() {
  const open = await browser.$('[data-ui="repo-source.open"]')
  const previousWorkspace = await browser.$('[data-ui="repo.workspace"]')
  const previousGeneration = await previousWorkspace.isExisting()
    ? await previousWorkspace.getAttribute('data-load-generation') : null
  await open.click()
  await browser.waitUntil(async () => await open.getAttribute('data-open-result') === 'opened')
  const workspace = await browser.$('[data-ui="repo.workspace"]')
  await workspace.waitForDisplayed()
  await browser.waitUntil(async () => await workspace.getAttribute('data-load-generation') !== previousGeneration)
  const graph = await browser.$('[data-repository-surface="graph"]')
  await graph.waitForDisplayed()
  if (await graph.getAttribute('aria-selected') !== 'true') await graph.click()
  await browser.$('[data-ui="repo.changes"]').waitForDisplayed()
}
async function scrollToEndAndWheel(selector) {
  const target = await browser.execute((scrollSelector) => {
    const element = document.querySelector(scrollSelector)
    if (!(element instanceof HTMLElement)) return null
    element.scrollTop = element.scrollHeight
    const bounds = element.getBoundingClientRect()
    return {
      x: Math.round(bounds.left + bounds.width / 2),
      y: Math.round(bounds.top + bounds.height / 2),
      scrollHeight: element.scrollHeight,
      clientHeight: element.clientHeight,
      scrollTop: element.scrollTop,
    }
  }, selector)
  assert.notEqual(target, null, `missing scroll region: ${selector}`)
  assert.ok(target.scrollHeight > target.clientHeight, `scroll region does not overflow: ${selector}`)
  assert.equal(target.scrollTop, target.scrollHeight - target.clientHeight, `scroll region did not reach its end: ${selector}`)
  await browser.performActions([{
    type: 'wheel',
    id: 'repository-shell-regression',
    actions: [{ type: 'scroll', x: target.x, y: target.y, deltaX: 0, deltaY: SHELL_OVERSCROLL_DELTA_PX, duration: SHELL_OVERSCROLL_DURATION_MS }],
  }])
  await browser.releaseActions()
  await browser.execute(() => new Promise((resolveFrame) => requestAnimationFrame(() => requestAnimationFrame(resolveFrame))))
  const shellState = await browser.execute(() => {
    const root = document.scrollingElement
    const shell = document.querySelector('.app-shell')
    if (root === null || !(shell instanceof HTMLElement)) return null
    return {
      scrollTop: root.scrollTop,
      clientHeight: root.clientHeight,
      scrollHeight: root.scrollHeight,
      shellTop: shell.getBoundingClientRect().top,
    }
  })
  assert.notEqual(shellState, null)
  assert.equal(shellState.scrollTop, 0)
  assert.equal(shellState.scrollHeight, shellState.clientHeight)
  assert.equal(shellState.shellTop, 0)
  await browser.execute((scrollSelector) => {
    const element = document.querySelector(scrollSelector)
    if (element instanceof HTMLElement) element.scrollTop = 0
  }, selector)
}
function workingTreeRow(group, path) {
  return `[data-ui="working-tree-scroll"] [data-status-group="${group}"][data-working-tree-row="${path}"] > button`
}
async function waitForStagingIdle() {
  await browser.waitUntil(async () => browser.execute(() =>
    document.querySelector('[data-ui="repo.workspace"]')?.getAttribute('data-staging-state') === 'idle'))
}
async function waitForStagingReady(path, target) {
  await browser.waitUntil(async () => browser.execute((selectedPath, selectedTarget) => {
    const panel = document.querySelector('[data-ui="repo.diff"]')
    return panel?.getAttribute('aria-label') === selectedPath
      && panel.getAttribute('data-staging-ready') === selectedTarget
      && panel.querySelector('.diff-viewport')?.getAttribute('aria-busy') === 'false'
  }, path, target))
}
async function openHistoryPurge() {
  const trigger = await browser.$('[data-ui="repo.history.actions"] [data-ui="menu-button.trigger"]')
  await trigger.waitForDisplayed()
  await trigger.waitForEnabled()
  await trigger.click()
  const action = await browser.$('[data-ui="repo.history.purge"]')
  await action.waitForDisplayed()
  await action.waitForEnabled()
  await action.click()
  const wizard = await browser.$('[data-ui="history-purge.wizard"]')
  await wizard.waitForDisplayed()
  return wizard
}
async function closeOverlays() {
  const modalClose = await browser.$('[data-modal-close]')
  if (await modalClose.isExisting()) {
    await modalClose.click()
    await modalClose.waitForExist({ reverse: true })
  }
  const panelClose = await browser.$('.command-panel header button')
  if (await panelClose.isExisting()) {
    await panelClose.click()
    await browser.$('.command-panel').waitForExist({ reverse: true })
  }
}
async function returnToGraphSurface() {
  const cancelMode = await browser.$('[data-ui="repo.mode.cancel"]')
  if (await cancelMode.isExisting()) {
    await cancelMode.waitForEnabled()
    await cancelMode.click()
  }
  const needsSelection = await browser.execute(() => {
    const graph = document.querySelector('[data-repository-surface="graph"]')
    return graph === null ? null : graph.getAttribute('aria-selected') !== 'true'
  })
  if (needsSelection === null) return
  if (needsSelection) await browser.$('[data-repository-surface="graph"]').click()
  await browser.$('[data-ui="repo.history"]').waitForDisplayed()
}
async function chooseHeaderMenuItem(menuSelector, item) {
  const menu = await browser.$(`${menuSelector} button`)
  await menu.waitForDisplayed()
  await menu.waitForEnabled()
  await menu.click()
  const entry = await browser.$(`[data-ui="menu-button.panel"] [data-ui="${item}"]`)
  await entry.waitForDisplayed()
  await entry.click()
}
async function openRebaseMode() {
  if (!(await browser.$('[data-ui="repo.mode"]').isExisting())) await chooseHeaderMenuItem(BRANCH_ACTION_MENU, 'repo.branch-menu.rebase')
  await browser.$('[data-ui="repo.mode"]').waitForDisplayed()
}
async function waitForCommandEnabled(kind) {
  const inline = await browser.$(`[data-ui="repo.command.${kind}"]`)
  if (await inline.isExisting()) {
    await inline.waitForEnabled()
    return
  }
  await browser.$('[data-ui="repo.commands"]:not([data-busy])').waitForExist()
}
async function command(kind) {
  const trigger = await browser.$(kind === 'branch' ? '[data-ui="repo.command.branch"]' : `[data-ui="repo.options.${kind}"]`)
  if (!(await trigger.isExisting())) await chooseHeaderMenuItem(NETWORK_ACTION_MENU, `repo.overflow.options.${kind}`)
  else if (await trigger.getAttribute('aria-expanded') !== 'true') await trigger.click()
  const panel = await browser.$('.command-panel')
  await panel.waitForDisplayed()
  return panel
}
async function selectOption(select, value) {
  await select.waitForEnabled()
  const refusal = await browser.execute((element, wanted) => {
    const option = Array.from(element.options).find((candidate) => candidate.value === wanted)
    if (option === undefined || option.disabled) {
      return `option ${wanted} unavailable in [${Array.from(element.options).map((candidate) => candidate.value).join(', ')}]`
    }
    element.value = wanted
    element.dispatchEvent(new Event('input', { bubbles: true }))
    element.dispatchEvent(new Event('change', { bubbles: true }))
    return null
  }, select, value)
  if (refusal !== null) throw new Error(refusal)
  await browser.waitUntil(async () => await select.getValue() === value)
}
async function choosePullPolicy(policy) {
  const panel = await command('pull')
  await selectOption(await panel.$('[data-ui="repo.pull.policy"]'), policy)
  const submit = await panel.$('[data-ui="repo.pull.submit"]')
  await submit.waitForEnabled()
  await submit.click()
}
async function elementText(selector) {
  return browser.execute((query) => {
    const element = document.querySelector(query)
    return element === null ? null : element.textContent
  }, selector)
}
async function messageCentreMatches(expected) {
  const matches = await browser.execute((needle) => {
    if (document.querySelector('[data-ui="messages.panel"]') === null) {
      document.querySelector('[data-ui="messages.trigger"]')?.click()
      return null
    }
    return [...document.querySelectorAll('[data-ui="messages.item"]')]
      .map(item => item.textContent ?? '').filter(text => text.includes(needle)).join('\n')
  }, expected)
  if (matches === null) return null
  await browser.keys('Escape')
  await browser.$('[data-ui="messages.panel"]').waitForDisplayed({ reverse: true })
  return matches
}
async function readMessageCentre(expected) {
  let matches = null
  await browser.waitUntil(async () => (matches = await messageCentreMatches(expected)) !== null)
  return matches
}
async function waitForMessageCentre(expected, previous) {
  await browser.waitUntil(async () => {
    const matches = await messageCentreMatches(expected)
    return matches !== null && matches !== '' && matches !== previous
  }, { timeoutMsg: `message centre never reported "${expected}"` })
}
async function commandAlertText() {
  return elementText('.command-panel [role="alert"]')
}
async function waitForCommandOutcome(condition, staleAlert) {
  let feedback = { status: null, alert: null }
  try {
    await browser.waitUntil(async () => {
      feedback = await browser.execute(() => ({
        status: document.querySelector('.command-panel [role="status"]')?.textContent ?? null,
        alert: document.querySelector('.command-panel [role="alert"]')?.textContent ?? null,
      }))
      if (feedback.alert !== null && feedback.alert !== staleAlert) throw new Error(`command refused: ${feedback.alert}`)
      return condition(feedback)
    })
  } catch (error) {
    throw new Error(`${error.message}; last command status=${JSON.stringify(feedback.status)}; alert=${JSON.stringify(feedback.alert)}`, { cause: error })
  }
}
async function describeRegion(selector) {
  return browser.execute((query) => {
    const region = document.querySelector(query)
    return region === null ? `${query} absent` : region.innerText.replace(/\s+/g, ' ').trim()
  }, selector)
}
async function waitForDisplayedWithin(element, regionSelector) {
  try {
    await element.waitForDisplayed()
  } catch (error) {
    throw new Error(`${error.message}; ${regionSelector}: ${await describeRegion(regionSelector)}`)
  }
}
async function describeConflictPanel() {
  return browser.execute((panelQuery, textQuery, states) => {
    const panel = document.querySelector(panelQuery)
    if (panel === null) return `${panelQuery} absent`
    const box = panel.getBoundingClientRect()
    const text = document.querySelector(textQuery)
    const textBox = text === null ? 'absent' : `${text.getBoundingClientRect().width}x${text.getBoundingClientRect().height}`
    const present = states.filter((state) => panel.querySelector(`[${state}]`) !== null)
    return `busy=${panel.getAttribute('aria-busy')} states=[${present.join(',')}] panel=${box.width}x${box.height} mergedText=${textBox} text=${panel.innerText.replace(/\s+/g, ' ').trim()}`
  }, CONFLICT_PANEL, MERGED_TEXT, CONFLICT_STATES)
}
async function waitForMergedEditor() {
  try {
    await browser.$(MERGED_TEXT).waitForDisplayed()
  } catch (error) {
    throw new Error(`${error.message}; conflict panel: ${await describeConflictPanel()}; ${REBASE_PANEL}: ${await describeRegion(REBASE_PANEL)}`)
  }
}
async function exists(path) {
  try {
    await access(path)
    return true
  } catch {
    return false
  }
}
async function gitPath(name) {
  return resolve(repo, (await git('rev-parse', '--git-path', name)).trim())
}
async function abortNativeOperations() {
  for (const directory of NATIVE_REBASE_DIRECTORIES) {
    if (await exists(await gitPath(directory))) await git('rebase', '--abort')
  }
  if (!(await exists(await gitPath(MERGE_HEAD_FILE)))) return false
  if (await exists(await gitPath(INTEGRATION_SESSION_FILE))) {
    const abort = await browser.$('[data-ui="repo.operation"][data-operation-kind="merge"] [data-ui="repo.operation.abort"]')
    await abort.waitForDisplayed()
    await abort.waitForEnabled()
    await abort.click()
    await browser.waitUntil(async () => !(await exists(await gitPath(MERGE_HEAD_FILE))))
    await abort.waitForExist({ reverse: true })
    return false
  }
  await git('merge', '--abort')
  assert.equal(await exists(await gitPath(MERGE_HEAD_FILE)), false)
  return true
}
async function recoveryRow(path) {
  for (const row of await browser.$$(RECOVERY_ROW)) {
    if ((await row.$('p.font-mono').getText()).trim() === path) return row
  }
  throw new Error(`retained rebase ${path} is no longer listed`)
}
async function abortableRecoveryPaths() {
  const paths = []
  for (const row of await browser.$$(RECOVERY_ROW)) {
    if (await row.getAttribute('data-rebase-recovery') !== ABORTED_PHASE) paths.push((await row.$('p.font-mono').getText()).trim())
  }
  return paths
}
async function abortRetainedRebases() {
  if (!(await exists(await gitPath(SEQUENCER_ROOT)))) return
  await openRebaseMode()
  await browser.$('[data-rebase-recoveries-refresh]').waitForEnabled()
  const recoveryError = await browser.$(`${REBASE_PANEL} [role="alert"]`)
  if (await recoveryError.isExisting()) throw new Error(await recoveryError.getText())
  for (const path of await abortableRecoveryPaths()) {
    const inspect = await (await recoveryRow(path)).$('button=Inspect retained rebase')
    await inspect.waitForEnabled()
    await inspect.click()
    const abort = await browser.$('[data-rebase-abort]')
    if (!(await abort.isExisting())) continue
    await abort.waitForEnabled()
    await abort.click()
    await browser.$('[data-rebase-abort-confirm]').click()
    await browser.waitUntil(async () => await (await recoveryRow(path)).getAttribute('data-rebase-recovery') === ABORTED_PHASE)
  }
  const close = await browser.$(CLOSE_RECOVERY)
  if (await close.isExisting()) await close.click()
}
async function branchMenuAlertText() {
  return browser.execute((query) => {
    const texts = Array.from(document.querySelectorAll(query), (alert) => alert.textContent)
    return texts.length === 0 ? null : texts.join(' | ')
  }, BRANCH_ALERTS)
}
async function checkoutThroughSwitcher(branchName) {
  const trigger = await browser.$('[data-ui="branch.switch"]')
  await trigger.waitForEnabled()
  await trigger.click()
  const target = await browser.$(`[data-branch-target="refs/heads/${branchName}"]`)
  await waitForDisplayedWithin(target, BRANCH_MENU)
  const staleAlert = await branchMenuAlertText()
  await target.click()
  await browser.waitUntil(async () => {
    const alert = await branchMenuAlertText()
    if (alert !== null && alert !== staleAlert) throw new Error(`branch checkout refused: ${alert}`)
    return browser.execute((menuQuery, expected) => {
      const trigger = document.querySelector('[data-ui="branch.switch"]')
      return document.querySelector(menuQuery) === null && trigger !== null && trigger.textContent.includes(expected)
    }, BRANCH_MENU, branchName)
  })
  await trigger.waitForEnabled()
}
async function openRepositorySourceMenu() {
  await browser.execute(() => {
    if (window.gitvaneE2eDismissals === undefined) {
      window.gitvaneE2eDismissals = []
      const record = (event) => window.gitvaneE2eDismissals.push(`${event.type}:${event.target instanceof Element
        ? event.target.getAttribute('data-ui') ?? event.target.getAttribute('class') ?? event.target.nodeName : 'document'}`)
      document.addEventListener('scroll', record, true)
      window.addEventListener('resize', record)
    }
    window.gitvaneE2eDismissals.length = 0
  })
  const trigger = await browser.$('[data-ui="repo-source.group"] [data-ui="menu-button.trigger"]')
  await trigger.click()
  const clone = await browser.$(`${REPOSITORY_SOURCE_MENU} [data-ui="repo-source.clone"]`)
  try {
    await clone.waitForDisplayed()
  } catch (error) {
    const expanded = await trigger.getAttribute('aria-expanded')
    const dismissals = await browser.execute(() => window.gitvaneE2eDismissals.join(', '))
    throw new Error(`repository source menu closed (aria-expanded=${expanded}; scroll/resize: ${dismissals || 'none'}): ${error.message}`)
  }
  return clone
}
async function refuseOnStashError() {
  const message = await browser.execute(() => {
    const error = document.querySelector('[data-ui="explorer-stashes.action-error"]')
    return error === null ? null : error.textContent
  })
  if (message !== null) throw new Error(`stash mutation refused: ${message.trim()}`)
}
async function waitForStash(condition) {
  await browser.waitUntil(async () => {
    await refuseOnStashError()
    return condition()
  })
}
async function saveStash(message) {
  await browser.$('[data-ui="explorer-stashes.save"]').click()
  const form = await browser.$('[data-ui="explorer-stashes.save-form"]')
  await form.waitForDisplayed()
  await form.$('[data-ui="explorer-stashes.save-form.message"]').setValue(message)
  const submit = await form.$('[data-ui="explorer-stashes.save-form.submit"]')
  await submit.waitForEnabled()
  await submit.click()
  await form.waitForExist({ reverse: true })
  await waitForStash(async () => (await git('status', '--porcelain')).trim() === '' && (await git('stash', 'list')).includes(message))
}

async function worktreePaths() {
  const listing = await git('worktree', 'list', '--porcelain')
  return listing.split('\n').filter(line => line.startsWith('worktree ')).map(line => line.slice('worktree '.length))
}

async function refuseOnCloneStartError() {
  const refusal = await elementText('[data-ui="clone-modal.local-start-error"]')
  if (refusal !== null) throw new Error(`local clone start refused: ${refusal}`)
}

async function acceptCloneConsent() {
  if (process.platform === 'darwin') {
    await browser.waitUntil(async () => {
      await refuseOnCloneStartError()
      try {
        await exec('osascript', ['-e',
          'tell application "System Events" to tell process "ngg" to click button "Yes" of sheet 1 of window 1'])
        return true
      } catch (error) {
        if (error.code !== 1) throw error
        return false
      }
    })
    return
  }

  if (process.platform !== 'linux') throw new Error(`Unsupported native dialog platform: ${process.platform}`)
  let dialogWindow
  await browser.waitUntil(async () => {
    await refuseOnCloneStartError()
    try {
      const { stdout } = await exec('xdotool', ['search', '--onlyvisible', '--name', `^${CLONE_CONSENT_TITLE}$`])
      const windows = stdout.trim().split('\n')
      assert.equal(windows.length, 1, 'expected one local clone consent dialog')
      dialogWindow = windows[0]
      return true
    } catch (error) {
      if (error.code !== 1) throw error
      return false
    }
  })
  await exec('xdotool', ['windowfocus', '--sync', dialogWindow, 'key', '--clearmodifiers', 'alt+y'])
}

async function commitFile(path, content, message) {
  await writeFile(join(repo, path), content)
  await git('add', '--', path)
  await git('commit', '-m', message)
  return (await git('rev-parse', 'HEAD')).trim()
}

async function createShellScrollHistory() {
  let contents = Array.from({ length: SHELL_SCROLL_FILE_LINE_COUNT }, (_, index) => `base line ${index + 1}`).join('\n') + '\n'
  await commitFile('shell-scroll.txt', contents, 'Shell scroll fixture base')
  for (let commit = 0; commit < SHELL_SCROLL_COMMIT_COUNT; commit += 1) {
    contents = Array.from({ length: SHELL_SCROLL_FILE_LINE_COUNT }, (_, index) => `revision ${commit + 1} line ${index + 1}`).join('\n') + '\n'
    await writeFile(join(repo, 'shell-scroll.txt'), contents)
    await git('add', '--', 'shell-scroll.txt')
    const detail = commit === SHELL_SCROLL_COMMIT_COUNT - 1
      ? Array.from({ length: SHELL_SCROLL_DETAILS_LINE_COUNT }, (_, index) => `Commit detail line ${index + 1}`).join('\n')
      : ''
    if (detail.length > 0) await git('commit', '-m', `Shell scroll revision ${commit + 1}`, '-m', detail)
    else await git('commit', '-m', `Shell scroll revision ${commit + 1}`)
  }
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

async function resolveBuffer(content, expectedState) {
  const editor = await browser.$('[data-merged-editor] [data-merged-text]')
  await editor.waitForDisplayed()
  await editor.setValue(content)
  await browser.$('[data-merged-editor] [data-choose="merged"]').click()
  const submit = await browser.$('[data-submit]')
  await submit.waitForEnabled()
  await submit.click()
  await browser.$(`${CONFLICT_PANEL} ${expectedState}`).waitForDisplayed()
}

async function prepareRebasePlan(upstream, head) {
  const inputs = await browser.$$(`${REBASE_PANEL} fieldset input`)
  assert.equal(inputs.length, 2)
  await inputs[0].waitForEnabled()
  await inputs[0].setValue(upstream)
  await inputs[1].setValue(head)
  const prepare = await browser.$(`${REBASE_PANEL} fieldset`).$(`button=${PREPARE_PLAN}`)
  await prepare.waitForClickable()
  await prepare.click()
}

async function prepareConflictingRebase() {
  const base = await commitFile('rebase.txt', 'base\n', 'Rebase base')
  await commitFile('rebase.txt', 'one\n', 'First replay')
  const original = await commitFile('rebase.txt', 'two\n', 'Second replay')
  await refreshUntilHead(original)
  await openRebaseMode()
  const panel = await browser.$('section[aria-label="Interactive rebase"]')
  await prepareRebasePlan(base, original)
  const first = await panel.$(`[data-rebase-commit="${(await git('rev-parse', 'HEAD~1')).trim()}"]`)
  await waitForDisplayedWithin(first, REBASE_PANEL)
  await selectOption(await first.$('select'), 'drop')
  await browser.waitUntil(async () => (await first.getText()).includes(DROPPED_STEP))
  await panel.$('button=Validate and execute rebase').waitForEnabled()
  await panel.$('button=Validate and execute rebase').click()
  const recovery = await panel.$('[data-rebase-recovery="conflict"]')
  await waitForDisplayedWithin(recovery, REBASE_PANEL)
  const sequencer = (await recovery.$('p.font-mono').getText()).trim()
  await recovery.$('button=Inspect retained rebase').click()
  await browser.$('[data-rebase-abort]').waitForDisplayed()
  assert.ok(sequencer.length > 0)
  assert.equal((await git('rev-parse', 'HEAD')).trim(), original)
  assert.ok((await git('-C', sequencer, 'ls-files', '-u')).includes('rebase.txt'))
  return { base, original, sequencer }
}

async function guardRecentRepositories() {
  return browser.execute((key) => {
    if (typeof window.__gitvaneOriginalStorageSetItem !== 'function') {
      const originalSetItem = Storage.prototype.setItem
      window.__gitvaneOriginalStorageSetItem = originalSetItem
      Storage.prototype.setItem = function (candidate, value) {
        if (candidate !== key) originalSetItem.call(this, candidate, value)
      }
    }
    return localStorage.getItem(key)
  }, RECENT_REPOSITORIES_STORAGE_KEY)
}

describe('real binary repository workflow', () => {
  let savedRecentRepositories
  let savedUserRecentRepositories

  before(async () => {
    await browser.switchToWindow(await browser.getWindowHandle())
    assert.equal(await browser.execute(() => window.__GITVANE_E2E_PROFILE__ === true), true)
    savedUserRecentRepositories = await browser.execute((key) => localStorage.getItem(key), USER_RECENT_REPOSITORIES_STORAGE_KEY)
    savedRecentRepositories = await guardRecentRepositories()
  })

  after(async () => {
    await browser.execute(({ key, value }) => {
      const originalSetItem = window.__gitvaneOriginalStorageSetItem
      if (typeof originalSetItem === 'function') Storage.prototype.setItem = originalSetItem
      delete window.__gitvaneOriginalStorageSetItem
      if (value === null) localStorage.removeItem(key)
      else originalSetItem.call(localStorage, key, value)
    }, { key: RECENT_REPOSITORIES_STORAGE_KEY, value: savedRecentRepositories })
    assert.equal(await browser.execute((key) => localStorage.getItem(key), USER_RECENT_REPOSITORIES_STORAGE_KEY), savedUserRecentRepositories)
  })

  afterEach(async function () {
    if (this.currentTest?.state !== 'failed') return
    await browser.reloadSession()
    await browser.switchToWindow(await browser.getWindowHandle())
    assert.equal(await browser.execute(() => window.__GITVANE_E2E_PROFILE__ === true), true)
    await guardRecentRepositories()
  })

  beforeEach(async () => {
    await closeOverlays()
    const nativeMergeAborted = await abortNativeOperations()
    await abortRetainedRebases()
    await git('reset', '--mixed', 'HEAD')
    await returnToGraphSurface()
    if (nativeMergeAborted) await refresh()
  })

  it('passes canonical fixture paths to the app', async () => {
    assert.equal(repo, await realpath(repo))
    assert.equal(remote, await realpath(remote))
    assert.equal(peer, await realpath(peer))
  })

  it('keeps the document fixed after commit list and details reach their ends', async () => {
    const expectedSha = await createShellScrollHistory()
    await openFixtureRepository()
    await browser.$('[data-ui="repo.history"]').click()
    const commitRowSelector = `[data-commit-row][data-commit-sha="${expectedSha}"] [data-commit-row-select]`
    await browser.waitUntil(async () => await browser.execute((selector) => {
      const row = document.querySelector(selector)
      if (!(row instanceof HTMLElement) || !row.isConnected) return false
      row.click()
      return true
    }, commitRowSelector))
    await browser.$('.repo-inspector [data-commit-sha]').waitForDisplayed()
    await browser.waitUntil(async () => await browser.execute(() => {
      const viewport = document.querySelector('.repo-diff-slot .diff-viewport')
      return viewport instanceof HTMLElement
        && viewport.getAttribute('aria-busy') === 'false'
        && viewport.querySelector('[data-row-index]') !== null
        && viewport.querySelector('.diff-preparing') === null
        && document.querySelector('[data-ui="repo.diff.loading"]') === null
    }))

    await scrollToEndAndWheel('[data-ui="indexed-history-scroll"], [data-ui="history-scroll"]')
    await scrollToEndAndWheel('.repo-inspector .inspector-content')
    await scrollToEndAndWheel('.repo-diff-slot .diff-viewport')
  })

  it('opens a repository, stages and unstages one hunk through real IPC', async () => {
    const commits = Number((await git('rev-list', '--count', 'HEAD')).trim())
    assert.ok(commits >= MIN_INITIAL_COMMITS, 'fixture repository must contain a commit')
    const patch = await git('diff', '--unified=0', '--', 'story.txt')
    const hunks = patch.match(/^@@/gm) ?? []
    assert.ok(hunks.length >= MIN_DISTINCT_HUNKS, 'fixture must contain distinct unstaged hunks')
    assert.equal(await git('diff', '--cached', '--', 'story.txt'), '')

    await openFixtureRepository()
    await browser.$('[data-ui="repo.history"]').click()
    const commitRow = await browser.$('[data-commit-row-select]')
    await commitRow.waitForDisplayed()
    await commitRow.click()
    await browser.$('.repo-inspector [data-commit-sha]').waitForDisplayed()
    await browser.$('[data-ui="repo.changes"]').click()
    const file = await browser.$(workingTreeRow('unstaged', 'story.txt'))
    await file.waitForDisplayed()
    await file.click()
    await waitForStagingReady(STORY, 'workdirToIndex')
    const stage = await browser.$('[data-ui="repo.diff"] [data-staging-verb="stage"]')
    await stage.waitForDisplayed()
    await stage.click()
    await browser.waitUntil(async () => (await git('diff', '--cached', '--unified=0')).includes('first hunk'))
    await waitForStagingIdle()
    assert.ok(!(await git('diff', '--cached', '--unified=0')).includes('second hunk'))

    const stagedFile = await browser.$(workingTreeRow('staged', 'story.txt'))
    await stagedFile.waitForDisplayed()
    await stagedFile.click()
    await waitForStagingReady(STORY, 'indexToHead')
    const unstage = await browser.$('[data-ui="repo.diff"] [data-staging-verb="unstage"]')
    await unstage.waitForDisplayed()
    await unstage.click()
    await browser.waitUntil(async () => await git('diff', '--cached', '--', 'story.txt') === '')
    await waitForStagingIdle()
    const unstaged = await git('diff', '--', 'story.txt')
    assert.ok(unstaged.includes('first hunk'))
    assert.ok(unstaged.includes('second hunk'))
  })

  it('stages one hunk and commits through real IPC', async () => {
    assert.equal(await git('diff', '--cached', '--', 'story.txt'), '')
    const originalHead = (await git('rev-parse', 'HEAD')).trim()
    await browser.$('[data-ui="repo.changes"]').click()
    const file = await browser.$(workingTreeRow('unstaged', 'story.txt'))
    await file.waitForDisplayed()
    await file.click()
    await waitForStagingReady(STORY, 'workdirToIndex')
    const stage = await browser.$('[data-ui="repo.diff"] [data-staging-verb="stage"]')
    await stage.waitForDisplayed()
    await stage.click()
    await browser.waitUntil(async () => (await git('diff', '--cached', '--unified=0')).includes('first hunk'))
    await waitForStagingIdle()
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
    await saveStash('E2E saved changes')
    const savedOid = await oid(repo, TOP_STASH)
    assert.equal(await oid(repo), baseline)
    assert.equal(await git('diff', '--cached'), '')
    assert.equal(await git('diff'), '')

    const stashesToggle = await browser.$('[data-ui="explorer-stashes.toggle"]')
    if (await stashesToggle.getAttribute('aria-expanded') !== 'true') await stashesToggle.click()
    const row = await browser.$('[data-ui="explorer-stashes.row"]')
    await row.waitForDisplayed()
    await row.moveTo()
    await row.$('[data-ui="explorer-stashes.row.apply"]').click()
    await waitForStash(async () => (await git('diff', '--', STORY)).includes('stash worktree'))
    await row.$('[data-ui="explorer-stashes.row.apply"]').waitForEnabled()
    assert.ok((await git('diff', '--', STORY)).includes('second hunk'))
    assert.equal(await git('diff', '--cached'), '')
    assert.equal(await oid(repo, TOP_STASH), savedOid)

    await git('reset', '--hard', 'HEAD')
    await refresh()
    await row.moveTo()
    await row.$('[data-ui="explorer-stashes.row.pop"]').click()
    await waitForStash(async () => (await git('stash', 'list')).trim() === '')
    await browser.waitUntil(async () => await browser.$('[data-ui="repo.workspace"]').getAttribute('data-refresh-state') === 'ready')
    assert.ok((await git('diff', '--', STORY)).includes('second hunk'))
    assert.ok((await git('diff', '--', STORY)).includes('stash worktree'))
    assert.equal(await git('diff', '--cached'), '')

    await refresh()
    await saveStash('E2E drop target')
    await row.moveTo()
    await row.$('[data-ui="explorer-stashes.row.drop"]').click()
    await row.$('[data-ui="explorer-stashes.row.drop-confirm-yes"]').click()
    await waitForStash(async () => (await git('stash', 'list')).trim() === '')
    assert.equal(await git('status', '--porcelain'), '')
    assert.equal(await oid(repo), baseline)
  })

  it('rewrites history, undoes the rewrite, then rewrites and finalizes it', async () => {
    await git('reset', '--hard', 'HEAD')
    const original = await commitFile('private.txt', 'secret fixture\n', 'Add private file')
    const branch = (await git('symbolic-ref', 'HEAD')).trim()
    await refreshUntilHead(original)
    const wizard = await openHistoryPurge()
    await wizard.$('[data-ui="history-purge.paths"]').setValue('private.txt')
    await browser.$('[data-ui="history-purge.preview"]').click()
    await browser.$('[data-ui="history-purge.wizard"][data-step="preview"]').waitForDisplayed()
    assert.equal((await git('rev-parse', branch)).trim(), original)
    await browser.$('[data-ui="history-purge.continue"]').click()
    await wizard.$('[data-ui="history-purge.confirm-name"]').setValue('repo')
    await browser.$('[data-ui="history-purge.run"]').click()
    await browser.$('[data-ui="history-purge.wizard"][data-step="result"]').waitForDisplayed()
    const rewritten = (await git('rev-parse', branch)).trim()
    const firstPurgeId = (await wizard.$('[data-ui="history-purge.id"] span').getText()).trim()
    assert.notEqual(rewritten, original)
    assert.equal((await git('for-each-ref', '--format=%(refname)', `${PURGE_BACKUP_ROOT}/${firstPurgeId}`)).trim(), `${PURGE_BACKUP_ROOT}/${firstPurgeId}/${branch}`)
    assert.equal((await git('ls-files', '--', 'private.txt')).trim(), '')
    assert.equal((await git('status', '--porcelain')).trim(), '?? private.txt')
    await browser.$('[data-ui="history-purge.undo"]').click()
    await wizard.waitForExist({ reverse: true })
    assert.equal((await git('rev-parse', branch)).trim(), original)
    assert.equal((await git('for-each-ref', '--format=%(refname)', `${PURGE_BACKUP_ROOT}/${firstPurgeId}`)).trim(), '')
    assert.equal((await git('show', 'HEAD:private.txt')).trim(), 'secret fixture')
    await cleanIndexAndWorktree()

    const again = await openHistoryPurge()
    await again.$('[data-ui="history-purge.paths"]').setValue('private.txt')
    await browser.$('[data-ui="history-purge.preview"]').click()
    await browser.$('[data-ui="history-purge.wizard"][data-step="preview"]').waitForDisplayed()
    await browser.$('[data-ui="history-purge.continue"]').click()
    await again.$('[data-ui="history-purge.confirm-name"]').setValue('repo')
    await browser.$('[data-ui="history-purge.run"]').click()
    await browser.$('[data-ui="history-purge.wizard"][data-step="result"]').waitForDisplayed()
    const finalHead = (await git('rev-parse', branch)).trim()
    const finalPurgeId = (await again.$('[data-ui="history-purge.id"] span').getText()).trim()
    assert.notEqual(finalHead, original)
    assert.equal((await git('for-each-ref', '--format=%(refname)', `${PURGE_BACKUP_ROOT}/${finalPurgeId}`)).trim(), `${PURGE_BACKUP_ROOT}/${finalPurgeId}/${branch}`)
    assert.equal((await git('ls-files', '--', 'private.txt')).trim(), '')
    await again.$('[data-ui="history-purge.finalize-confirm"]').click()
    await browser.$('[data-ui="history-purge.finalize"]').click()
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
    const close = await browser.$(CLOSE_RECOVERY)
    await close.waitForEnabled()
    await close.click()

    const panel = await browser.$('section[aria-label="Interactive rebase"]')
    await prepareRebasePlan(first.base, first.original)
    const firstCommit = (await git('rev-parse', 'HEAD~1')).trim()
    await waitForDisplayedWithin(await panel.$(`[data-rebase-commit="${firstCommit}"]`), REBASE_PANEL)
    const dropped = await panel.$(`[data-rebase-commit="${firstCommit}"]`)
    await selectOption(await dropped.$('select'), 'drop')
    await browser.waitUntil(async () => (await dropped.getText()).includes(DROPPED_STEP))
    await panel.$('button=Validate and execute rebase').waitForEnabled()
    await panel.$('button=Validate and execute rebase').click()
    const recovery = await panel.$('[data-rebase-recovery="conflict"]')
    await waitForDisplayedWithin(recovery, REBASE_PANEL)
    const sequencer = (await recovery.$('p.font-mono').getText()).trim()
    await recovery.$('button=Inspect retained rebase').click()
    await waitForMergedEditor()
    assert.ok((await git('-C', sequencer, 'ls-files', '-u')).includes('rebase.txt'))
    await resolveBuffer(RESOLVED_REBASE, CONFLICT_EMPTY)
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
    await refreshUntilHead(ours)
    await dragBranchOnto('refs/heads/merge-side', `refs/heads/${branch}`)
    const mergeOption = await browser.$('[data-integration-option="merge"] input')
    await mergeOption.waitForDisplayed()
    await mergeOption.click()
    await browser.$('[data-integration-confirm]').click()
    await browser.$('[data-integration-inspect-conflicts]').waitForDisplayed()
    assert.equal((await git('rev-parse', 'HEAD')).trim(), ours)
    assert.ok((await git('ls-files', '-u')).includes('merge.txt'))
    assert.equal((await git('rev-parse', 'MERGE_HEAD')).trim(), theirs)
    await browser.$('[data-integration-inspect-conflicts]').click()
    await browser.$('[data-integration-continue-merge]').waitForDisplayed()
    await resolveBuffer(RESOLVED_MERGE, CONFLICT_READY)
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

    await refreshUntilHead(ours)
    await openSurface('conflicts')
    assert.equal(await browser.$('[data-integration-continue-merge]').isExisting(), false)
    await resolveBuffer(RESOLVED_DIRECT_MERGE, CONFLICT_EMPTY)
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

  it('creates, checks out and deletes a branch through the UI', async () => {
    const baseline = await oid(repo)
    await refreshUntilHead(baseline)
    const panel = await command('branch')
    const fields = await panel.$$('form:not(.delete-branch) input')
    assert.equal(fields.length, 2)
    assert.equal(await fields[1].getValue(), baseline)
    await fields[0].setValue(TOPIC_BRANCH)
    await panel.$('form:not(.delete-branch) button[type="submit"]').click()
    await browser.waitUntil(async () => (await git('branch', '--list', TOPIC_BRANCH)).trim() !== '')
    await waitForCommandEnabled('branch')
    assert.equal(await oid(repo, `refs/heads/${TOPIC_BRANCH}`), baseline)
    assert.equal((await git('symbolic-ref', 'HEAD')).trim(), MAIN_REF)

    await checkoutThroughSwitcher(TOPIC_BRANCH)
    await browser.waitUntil(async () => (await git('symbolic-ref', 'HEAD')).trim() === `refs/heads/${TOPIC_BRANCH}`)
    assert.equal(await oid(repo), baseline)

    await checkoutThroughSwitcher(MAIN_BRANCH)
    await browser.waitUntil(async () => (await git('symbolic-ref', 'HEAD')).trim() === MAIN_REF)
    const deletePanel = await command('branch')
    await selectOption(await deletePanel.$('.delete-branch select'), TOPIC_BRANCH)
    const confirmDelete = await deletePanel.$('.delete-branch input[type="checkbox"]')
    await confirmDelete.waitForEnabled()
    await confirmDelete.click()
    const staleBeforeDelete = await commandAlertText()
    const deleteSubmit = await deletePanel.$('.delete-branch button[type="submit"]')
    await deleteSubmit.waitForEnabled()
    await deleteSubmit.click()
    await waitForCommandOutcome(async () => (await git('branch', '--list', TOPIC_BRANCH)).trim() === '', staleBeforeDelete)
    assert.equal(await oid(repo), baseline)
    assert.equal((await git('symbolic-ref', 'HEAD')).trim(), MAIN_REF)
  })

  it('pushes and pulls against a bare remote, refusing non-fast-forward and divergent updates', async () => {
    assert.equal((await git('symbolic-ref', 'HEAD')).trim(), MAIN_REF)
    await refresh()
    const localBeforePush = await oid(repo)
    const remoteBeforePush = await oid(remote, MAIN_REF)
    assert.notEqual(localBeforePush, remoteBeforePush)
    let panel = await command('push')
    await panel.$('select option[value="origin"]').waitForExist()
    await selectOption(await panel.$('select'), 'origin')
    const staleBeforePush = await commandAlertText()
    await panel.$('form button[type="submit"]').waitForEnabled()
    await panel.$('form button[type="submit"]').click()
    await waitForCommandOutcome(async () => await oid(remote, MAIN_REF) === localBeforePush, staleBeforePush)
    await waitForCommandEnabled('push')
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
    const priorPushRefusal = await readMessageCentre(PUSH_REFUSAL_TEXT)
    panel = await command('push')
    await selectOption(await panel.$('select'), 'origin')
    await panel.$('form button[type="submit"]').click()
    await waitForMessageCentre(PUSH_REFUSAL_TEXT, priorPushRefusal)
    assert.equal(await oid(remote, MAIN_REF), remoteAdvance)
    assert.equal(await oid(repo), localDivergence)

    const priorPullRefusal = await readMessageCentre(PULL_DIVERGED_TEXT)
    await choosePullPolicy('fastForwardOnly')
    await waitForMessageCentre(PULL_DIVERGED_TEXT, priorPullRefusal)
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
    const staleBeforePull = await commandAlertText()
    await choosePullPolicy('fastForwardOnly')
    await waitForCommandOutcome(async () => await oid(repo) === remotePull, staleBeforePull)
    assert.equal(await oid(repo, MAIN_REF), remotePull)
    assert.equal(await git('status', '--porcelain'), '')
    assert.ok((await readFile(join(repo, 'peer.txt'), 'utf8')).includes('remote pull'))
  })

  it('adds and removes a registered worktree through real IPC', async () => {
    assert.deepEqual(await worktreePaths(), [repo])
    const head = await oid(repo)
    await refreshUntilHead(head)
    const worktreesToggle = await browser.$('[data-ui="explorer-worktrees.toggle"]')
    if (await worktreesToggle.getAttribute('aria-expanded') !== 'true') await worktreesToggle.click()
    await browser.$('[data-ui="explorer-manage-worktrees"]').click()
    const manager = await browser.$('[data-ui="worktree-manager"]')
    await manager.waitForDisplayed()
    await browser.waitUntil(async () => await browser.execute(() => {
      const manager = document.querySelector('[data-ui="worktree-manager"]')
      const form = manager?.querySelector('form')
      const fields = ['worktreeName', 'worktreePath', 'worktreeBranch']
        .map(name => form?.querySelector(`input[name="${name}"]`))
      const submit = form?.querySelector('button[type="submit"]')
      return manager?.getAttribute('aria-busy') === 'false'
        && fields.every(field => field instanceof HTMLInputElement && field.isConnected && !field.disabled)
        && submit instanceof HTMLButtonElement && submit.isConnected && !submit.disabled
    }), { timeoutMsg: 'worktree manager did not enable the create form' })
    await browser.$('[data-ui="worktree-manager"] input[name="worktreeName"]').setValue(WORKTREE_NAME)
    await browser.$('[data-ui="worktree-manager"] input[name="worktreePath"]').setValue(WORKTREE_NAME)
    await browser.$('[data-ui="worktree-manager"] input[name="worktreeBranch"]').setValue(WORKTREE_BRANCH)
    await browser.$('[data-ui="worktree-manager"] button[type="submit"]').click()
    await browser.waitUntil(async () => (await worktreePaths()).includes(WORKTREE_PATH))
    assert.deepEqual(await worktreePaths(), [repo, WORKTREE_PATH])
    assert.equal(await oid(WORKTREE_PATH), head)
    assert.equal((await gitAt(WORKTREE_PATH, 'symbolic-ref', '--short', 'HEAD')).trim(), WORKTREE_BRANCH)
    assert.equal(await oid(repo, `refs/heads/${WORKTREE_BRANCH}`), head)
    const removeSelector = `[data-worktree-path="${WORKTREE_PATH}"] [data-worktree-remove]`
    await browser.waitUntil(async () => await browser.execute((selector) => {
      const manager = document.querySelector('[data-ui="worktree-manager"]')
      const remove = manager?.querySelector(selector)
      if (manager?.getAttribute('aria-busy') !== 'false'
        || !(remove instanceof HTMLButtonElement) || !remove.isConnected || remove.disabled) return false
      remove.click()
      return true
    }, removeSelector), { timeoutMsg: `worktree manager did not enable Remove for ${WORKTREE_PATH}` })
    const confirmation = await browser.$('[role="alertdialog"]')
    await confirmation.waitForDisplayed()
    assert.ok((await confirmation.getText()).includes(WORKTREE_PATH))
    await confirmation.$('button*=Confirm').click()
    await browser.waitUntil(async () => !(await worktreePaths()).includes(WORKTREE_PATH))
    assert.deepEqual(await worktreePaths(), [repo])
    assert.ok((await git('branch', '--list', WORKTREE_BRANCH)).includes(WORKTREE_BRANCH))
    assert.equal(await oid(repo), head)
  })

  it('clones a local bare remote through the native clone flow', async () => {
    const destination = join(dirname(repo), NATIVE_CLONE_NAME)
    const expected = await oid(remote, MAIN_REF)
    await (await openRepositorySourceMenu()).click()
    const modal = await browser.$('[data-ui="clone-modal.body"]')
    await modal.waitForDisplayed()
    await modal.$('[data-ui="clone-modal.local-url"]').setValue(remote)
    await modal.$('[data-ui="clone-modal.local-destination"]').setValue(destination)
    await browser.$('[data-ui="clone-modal.local-start"]').click()
    await acceptCloneConsent()
    const open = await browser.$('[data-ui="clone-modal.local-open"]')
    await open.waitForDisplayed()
    assert.equal(await oid(destination), expected)
    assert.equal((await gitAt(destination, 'symbolic-ref', 'HEAD')).trim(), MAIN_REF)
    assert.equal((await gitAt(destination, 'remote', 'get-url', 'origin')).trim(), remote)
    await open.click()
    await browser.waitUntil(async () => await browser.$('[data-ui="clone-modal.body"]').isExisting() === false)
    await browser.waitUntil(async () => await browser.$('[data-ui="repo.workspace"]').getAttribute('data-refresh-state') === 'ready')
  })

  it('clones a local source and opens the result as a repository', async () => {
    const sourceHead = (await git('rev-parse', 'HEAD')).trim()
    await (await openRepositorySourceMenu()).click()
    const modal = await browser.$('[data-ui="clone-modal.body"]')
    await modal.waitForDisplayed()
    await modal.$('[data-ui="clone-modal.local-url"]').setValue(repo)
    await modal.$('[data-ui="clone-modal.local-destination"]').setValue(clone)
    await browser.$('[data-ui="clone-modal.local-start"]').click()
    await acceptCloneConsent()
    const open = await browser.$('[data-ui="clone-modal.local-open"]')
    await open.waitForDisplayed()
    assert.equal((await gitAt(clone, 'rev-parse', 'HEAD')).trim(), sourceHead)
    assert.equal((await gitAt(clone, 'rev-parse', '--show-toplevel')).trim(), clone)
    assert.equal((await gitAt(clone, 'status', '--porcelain')).trim(), '')
    await open.click()
    await browser.waitUntil(async () => await browser.$('[data-ui="clone-modal.body"]').isExisting() === false)
    const activeRepository = await browser.$('[data-ui="repo.switch"]')
    await activeRepository.waitForDisplayed()
    assert.ok((await activeRepository.getText()).includes('clone'))
    await activeRepository.click()
    const currentClone = await browser.$(`[data-repository-path="${clone}"]`)
    await currentClone.waitForDisplayed()
    assert.ok((await currentClone.getText()).includes('Current'))
    assert.equal((await gitAt(clone, 'rev-parse', 'HEAD')).trim(), sourceHead)
  })
})
