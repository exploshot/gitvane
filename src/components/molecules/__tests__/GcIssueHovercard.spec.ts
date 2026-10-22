import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, expect, it, vi } from 'vitest'
import GcIssueHovercard from '@/components/molecules/GcIssueHovercard.vue'
import { ISSUE_HOVER, ISSUE_HOVER_COPY } from '@/constants/issueHover'
import { REPOSITORY_ISSUES_COPY } from '@/constants/repositoryIssues'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import { SAFE_MARKDOWN_MAX_SOURCE_BYTES } from '@/composables/useSafeMarkdown'
import { ref } from 'vue'
import type { ProviderIssue, TrackerIssueOutcome } from '@/types/generated/bindings'
import type { IssueHoverOutcome } from '@/composables/useIssueHovercard'

enableAutoUnmount(afterEach)
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); document.body.innerHTML = '' })
const reference = { connectionId: 'tracker', issueId: 'NGG-21' }
const ACTIVE_CONTENT_SELECTOR = 'img,a'
const UNTRUSTED_REGION_SELECTOR = 'h3,dl,ul'
const MINIMUM_UNTRUSTED_REGIONS = 3
const found: Extract<TrackerIssueOutcome, { kind: 'found' }> = { kind: 'found', issue: {
  ...reference, summary: '<img src=x onerror=alert(1)> Fix graph', project: { key: 'NGG', name: 'GitVane', icon: { assetId: 'opaque-project' } },
  issueType: { name: 'Bug', color: { red: 240, green: 20, blue: 30 } }, state: { name: 'In Progress', color: null }, stateCategory: 'inProgress', priority: { name: 'Major', color: null },
  assignees: [{ login: 'marc', name: 'Marc', avatar: { assetId: 'opaque-avatar' } }, { login: 'reviewer', name: null, avatar: null }],
  labels: [],
  dueDateMillis: 0, resolvedAtMillis: 86_400_000,
  descriptionExcerpt: 'First **bold** <script>alert(1)</script> [bad](javascript:alert(1))',
  reporter: { login: 'alice', name: 'Alice', avatar: null },
  createdAtMillis: 1_800_000_000_000, updatedAtMillis: 1_800_000_123_456,
  linkedIssues: [{ issueId: 'NGG-22', summary: 'Dependency', linkType: 'Depend', state: { name: 'Open', color: null }, resolvedAtMillis: null }],
  subtaskProgress: { resolved: 1, total: 2 }, estimateMinutes: 150, spentMinutes: 90, commentCount: 2,
  latestComment: { author: { login: 'bob', name: 'Bob', avatar: null }, createdAtMillis: 1_800_000_123_456 },
} }
const enter = vi.fn()
function fixture(outcome: IssueHoverOutcome | null = found, loading = false) {
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} })
  const anchor = document.createElement('button'); document.body.append(anchor)
  const activeReference = outcome?.kind === 'pullRequest' ? { connectionId: outcome.connectionId, issueId: outcome.issueId } : reference
  const wrapper = mount(GcIssueHovercard, { props: { id: 'issue-test', target: { reference: activeReference, anchor }, loading, outcome }, attachTo: document.body,
    global: { provide: { [ISSUE_HOVER_CONTEXT as symbol]: { bindings: ref([]), provider: ref(null), id: 'issue-test', active: () => false,
      enter, leave: vi.fn(), dismiss: vi.fn(), focusCard: vi.fn() } } } })
  return { wrapper, anchor }
}
it('renders rich issue text safely with fallback avatars and emits only an identity to open', async () => {
  const { wrapper } = fixture()
  await flushPromises()
  const panel = document.querySelector<HTMLElement>('[data-issue-hovercard]')!
  expect(panel.textContent).toContain('<img src=x onerror=alert(1)> Fix graph')
  for (const text of ['GitVane', 'Bug', 'In Progress', 'Major', 'Marc', 'reviewer', 'Due', 'Resolved']) expect(panel.textContent).toContain(text)
  expect(panel.querySelectorAll(ACTIVE_CONTENT_SELECTOR)).toHaveLength(0)
  const untrusted = Array.from(panel.querySelectorAll(UNTRUSTED_REGION_SELECTOR))
  expect(untrusted.length).toBeGreaterThanOrEqual(MINIMUM_UNTRUSTED_REGIONS)
  for (const region of untrusted) expect(region.querySelectorAll(`${ACTIVE_CONTENT_SELECTOR},svg`)).toHaveLength(0)
  const glyphs = Array.from(panel.querySelectorAll('svg'))
  expect(glyphs.length).toBeGreaterThan(0)
  for (const glyph of glyphs) expect(glyph.getAttribute('aria-hidden')).toBe('true')
  expect(panel.querySelector('[style*="rgb(240, 20, 30)"]')).not.toBeNull()
  const button = Array.from(panel.querySelectorAll('button')).find(item => item.textContent?.includes(ISSUE_HOVER_COPY.open))!
  button.click()
  expect(wrapper.emitted('open')).toEqual([[reference]])
})
it('renders all new groups with safe Markdown and a hoverable linked issue chip', async () => {
  fixture({ kind: 'found', issue: { ...found.issue, labels: ['triage'] } })
  await flushPromises()
  const panel = document.querySelector<HTMLElement>('[data-issue-hovercard]')!
  for (const label of [ISSUE_HOVER_COPY.description, ISSUE_HOVER_COPY.reporter, ISSUE_HOVER_COPY.created,
    ISSUE_HOVER_COPY.updated, ISSUE_HOVER_COPY.tags, ISSUE_HOVER_COPY.linkedIssues, ISSUE_HOVER_COPY.subtasks,
    ISSUE_HOVER_COPY.estimate, ISSUE_HOVER_COPY.spent, ISSUE_HOVER_COPY.comments, ISSUE_HOVER_COPY.latestComment]) {
    expect(panel.textContent).toContain(label)
  }
  expect(panel.querySelector('[data-issue-description] strong')?.textContent).toBe('bold')
  expect(panel.querySelector('script,a,img')).toBeNull()
  expect(panel.textContent).toContain('<script>alert(1)</script>')
  expect(panel.textContent).toContain('1/2 resolved')
  const chip = panel.querySelector<HTMLButtonElement>('.issue-pill')!
  expect(chip.textContent).toBe('NGG-22')
  chip.dispatchEvent(new MouseEvent('mouseenter', { bubbles: true }))
  expect(enter).toHaveBeenCalledWith(expect.objectContaining({ issueId: 'NGG-22', connectionId: 'tracker' }), chip)
})
it('renders full tracker details and comments as untrusted data', async () => {
  fixture({ kind: 'found', issue: { ...found.issue, details: { partial: false,
    description: 'Fourth line <script>alert(1)</script>',
    comments: [{ body: 'Reply **bold** <img src=x>', author: 'reviewer', createdAtMillis: 1_800_000_123_456 }],
    linkedIssues: [{ source: 'youTrack', id: 'NGG-22', title: 'Dependency', relationship: 'blocks', webUrl: null }],
    linkedPullRequests: [{ source: 'gitHub', id: '43', title: 'Tracker pull request', relationship: 'related', webUrl: null }],
  } } })
  await flushPromises()
  const panel = document.querySelector<HTMLElement>('[data-issue-hovercard]')!
  expect(panel.textContent).toContain('Fourth line')
  expect(panel.textContent).toContain('Reply bold')
  expect(panel.querySelector('script,img')).toBeNull()
  const labels = Array.from(panel.querySelectorAll<HTMLElement>('.issue-detail-sections > div > p'))
  expect(labels).toHaveLength(3)
  expect(labels.map(label => label.textContent)).toEqual([
    ISSUE_HOVER_COPY.description,
    ISSUE_HOVER_COPY.comments,
    ISSUE_HOVER_COPY.linkedPullRequests,
  ])
  for (const label of labels) expect(label.classList.contains('text-tx3')).toBe(true)
})
it('keeps provider detail labels and section order in the hovercard', async () => {
  const providerIssue: ProviderIssue = {
    number: 973,
    id: '973',
    title: 'Provider details',
    author: 'author',
    state: 'open',
    assignee: null,
    assignees: [],
    labels: [],
    source: 'gitHub',
    webUrl: 'https://github.com/example/repo/issues/973',
    updatedAtMillis: null,
    description: 'Description content',
    commentCount: 1,
    details: { partial: false,
      description: 'Description content',
      comments: [{ body: 'Comment content', author: 'reviewer', createdAtMillis: 1 }],
      linkedIssues: [{ source: 'gitHub', id: '42', title: 'Related issue', relationship: 'related', webUrl: null }],
      linkedPullRequests: [{ source: 'gitHub', id: '43', title: 'Related pull request', relationship: 'related', webUrl: null }],
    },
  }
  fixture({ kind: 'provider', connectionId: reference.connectionId, issueId: reference.issueId, issue: providerIssue })
  await flushPromises()
  const panel = document.querySelector<HTMLElement>('[data-issue-hovercard]')!
  const labels = Array.from(panel.querySelectorAll<HTMLElement>('.issue-detail-sections > div > p'))
  expect(labels).toHaveLength(4)
  expect(labels.map(label => label.textContent)).toEqual([
    ISSUE_HOVER_COPY.description,
    ISSUE_HOVER_COPY.comments,
    ISSUE_HOVER_COPY.linkedIssues,
    ISSUE_HOVER_COPY.linkedPullRequests,
  ])
  for (const label of labels) expect(label.classList.contains('text-tx3')).toBe(true)
  expect(panel.textContent).toContain(ISSUE_HOVER_COPY.linkedPullRequests)
  expect(panel.textContent).not.toContain(REPOSITORY_ISSUES_COPY.linkedPullRequests)
})
const pullOutcome: IssueHoverOutcome = { kind: 'pullRequest', connectionId: 'github', issueId: '#2',
    request: { id: '2', number: 2, title: '<script>Fix merge</script>', body: '', state: 'merged', draft: true,
      author: 'alice', sourceBranch: 'feat/mcs', targetBranch: 'main', headOid: 'a'.repeat(40), baseOid: null,
      changedFiles: null, fromFork: false, webUrl: 'https://github.com/owner/repo/pull/2', updatedAt: '' },
    checks: { items: [{ id: '1', name: 'build', workflow: null, jobId: null, status: 'completed', conclusion: 'success',
      headOid: 'a'.repeat(40), webUrl: null, startedAt: null, completedAt: null }], nextCursor: null, diagnostics: [] },
    statuses: { items: [], nextCursor: null, diagnostics: [] }, reviewDecision: 'approved', diagnostics: [] }
it('renders a pull request body from provider facts and opens its identity', async () => {
  const { wrapper } = fixture(pullOutcome)
  await flushPromises()
  const panel = document.querySelector<HTMLElement>('[data-ui="issue-hover.pull-request"]')!
  expect(panel.textContent).toContain('<script>Fix merge</script>')
  expect(panel.querySelector('script')).toBeNull()
  const labels = ['Merged', 'Draft', 'Approved', 'alice', 'feat/mcs', 'main', '1 passed, 0 failed, 0 pending']
  expect(labels.length).toBeGreaterThan(0)
  for (const label of labels) {
    expect(panel.textContent).toContain(label)
  }
  panel.querySelector<HTMLButtonElement>('[data-ui="issue-hover.open"]')!.click()
  expect(wrapper.emitted('open')).toEqual([[{ connectionId: 'github', issueId: '#2' }]])
})
it('shows a neutral review summary when no review decision was submitted', async () => {
  if (pullOutcome.kind !== 'pullRequest') throw new Error('pull fixture missing')
  fixture({ ...pullOutcome, reviewDecision: null })
  await flushPromises()
  const panel = document.querySelector<HTMLElement>('[data-ui="issue-hover.pull-request"]')
  expect(panel?.textContent).toContain('No review decision')
})
it('does not count completed neutral and skipped checks as pending or miss compact failure states', async () => {
  if (pullOutcome.kind !== 'pullRequest' || pullOutcome.checks === null) throw new Error('pull fixture missing')
  const check = pullOutcome.checks.items[0]!
  fixture({ ...pullOutcome, checks: { ...pullOutcome.checks, items: [
    check,
    { ...check, id: '2', conclusion: 'neutral' },
    { ...check, id: '3', conclusion: 'skipped' },
    { ...check, id: '4', conclusion: 'timedout' },
    { ...check, id: '5', conclusion: 'actionrequired' },
    { ...check, id: '6', conclusion: 'stale' },
  ] } })
  await flushPromises()
  const summary = document.querySelector<HTMLElement>('[data-ui="issue-hover.checks"]')
  expect(summary?.textContent).toBe('1 passed, 3 failed, 2 neutral or skipped, 0 pending')
})
it('shows full long tracker description and comment bodies safely', async () => {
  const description = `${'a'.repeat(SAFE_MARKDOWN_MAX_SOURCE_BYTES)} <script>alert(1)</script> Description end`
  const comment = `${'b'.repeat(SAFE_MARKDOWN_MAX_SOURCE_BYTES)} <img src=x> Comment end`
  fixture({ kind: 'found', issue: { ...found.issue, details: { partial: false,
    description, comments: [{ body: comment, author: 'reviewer', createdAtMillis: Date.now() }],
    linkedIssues: null, linkedPullRequests: null,
  } } })
  await flushPromises()
  const panel = document.querySelector<HTMLElement>('[data-issue-hovercard]')!
  expect(panel.querySelector('[data-issue-description]')?.textContent).toContain(description)
  expect(panel.textContent).toContain(comment)
  expect(panel.querySelector('script,img')).toBeNull()
})
it('omits absent hovercard fields without placeholders', async () => {
  fixture({ kind: 'found', issue: { ...found.issue, descriptionExcerpt: null, reporter: null, createdAtMillis: null,
    updatedAtMillis: null, linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null,
    commentCount: null, latestComment: null } })
  await flushPromises()
  const text = document.querySelector<HTMLElement>('[data-issue-hovercard]')!.textContent!
  for (const label of [ISSUE_HOVER_COPY.description, ISSUE_HOVER_COPY.reporter, ISSUE_HOVER_COPY.created,
    ISSUE_HOVER_COPY.updated, ISSUE_HOVER_COPY.tags, ISSUE_HOVER_COPY.linkedIssues, ISSUE_HOVER_COPY.subtasks,
    ISSUE_HOVER_COPY.estimate, ISSUE_HOVER_COPY.spent, ISSUE_HOVER_COPY.comments, ISSUE_HOVER_COPY.latestComment]) {
    expect(text).not.toContain(label)
  }
})
it('shows latest comment age without an absent author', async () => {
  fixture({ kind: 'found', issue: { ...found.issue, latestComment: { author: null, createdAtMillis: 1_800_000_123_456 } } })
  await flushPromises()
  const panel = document.querySelector<HTMLElement>('[data-issue-hovercard]')!
  const latest = Array.from(panel.querySelectorAll('dt')).find(item => item.textContent === ISSUE_HOVER_COPY.latestComment)?.nextElementSibling
  expect(latest?.textContent).not.toContain('Bob')
  expect(latest?.textContent).not.toContain('·')
  expect(latest?.textContent).toBeTruthy()
})
it.each([
  { kind: 'notFound', ...reference },
  { kind: 'signInRequired', ...reference },
  { kind: 'unavailable', ...reference, reason: 'network' },
] as const)('shows no card for a failed outcome: %j', async outcome => {
  fixture(outcome)
  await flushPromises()
  expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
})
it('keeps lookup progress out of the hovercard', async () => {
  fixture(null, true)
  await flushPromises()
  expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
})
it('clamps the floating panel to viewport edges and flips above its anchor', async () => {
  vi.stubGlobal('innerWidth', 420); vi.stubGlobal('innerHeight', 320)
  const rect = (left: number, top: number, width: number, height: number) => ({ left, top, right: left + width, bottom: top + height, width, height, x: left, y: top, toJSON() {} })
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) { return this.hasAttribute('data-issue-hovercard') ? rect(0, 0, 380, 200) : rect(400, 280, 20, 20) })
  fixture()
  await flushPromises()
  const panel = document.querySelector<HTMLElement>('[data-issue-hovercard]')!
  expect(Number.parseFloat(panel.style.left) + 380).toBeLessThanOrEqual(420 - ISSUE_HOVER.margin)
  expect(Number.parseFloat(panel.style.top) + 200).toBeLessThanOrEqual(280 - ISSUE_HOVER.gap)
  expect(Number.parseFloat(panel.style.maxHeight)).toBe(320 - ISSUE_HOVER.margin * 2)
  expect(panel.style.overflow).toBe('auto')
  expect(panel.style.visibility).toBe('visible')
})

it('separates an explicit Close action from automatic invalidation', async () => {
  const { wrapper } = fixture()
  await flushPromises()
  const close = document.querySelector<HTMLButtonElement>(`button[aria-label="${ISSUE_HOVER_COPY.close}"]`)!
  close.focus(); close.click()
  expect(wrapper.emitted('close')).toHaveLength(1)
  expect(wrapper.emitted('dismiss')).toBeUndefined()
})
