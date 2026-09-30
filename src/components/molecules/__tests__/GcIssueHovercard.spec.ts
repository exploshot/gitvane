import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, expect, it, vi } from 'vitest'
import GcIssueHovercard from '@/components/molecules/GcIssueHovercard.vue'
import { ISSUE_HOVER, ISSUE_HOVER_COPY } from '@/constants/issueHover'
import type { TrackerIssueOutcome } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); document.body.innerHTML = '' })
const reference = { connectionId: 'tracker', issueId: 'NGG-21' }
const ACTIVE_CONTENT_SELECTOR = 'img,a'
const UNTRUSTED_REGION_SELECTOR = 'h3,dl,ul'
const MINIMUM_UNTRUSTED_REGIONS = 3
const found: TrackerIssueOutcome = { kind: 'found', issue: {
  ...reference, summary: '<img src=x onerror=alert(1)> Fix graph', project: { key: 'NGG', name: 'GitVane', icon: { assetId: 'opaque-project' } },
  issueType: { name: 'Bug', color: { red: 240, green: 20, blue: 30 } }, state: { name: 'In Progress', color: null }, priority: { name: 'Major', color: null },
  assignees: [{ login: 'marc', name: 'Marc', avatar: { assetId: 'opaque-avatar' } }, { login: 'reviewer', name: null, avatar: null }],
  labels: [],
  dueDateMillis: 0, resolvedAtMillis: 86_400_000,
} }
function fixture(outcome: TrackerIssueOutcome | null = found, loading = false) {
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} })
  const anchor = document.createElement('button'); document.body.append(anchor)
  const wrapper = mount(GcIssueHovercard, { props: { id: 'issue-test', target: { reference, anchor }, loading, outcome }, attachTo: document.body })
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
it.each([
  [null, true, ISSUE_HOVER_COPY.loading],
  [{ kind: 'notFound', ...reference }, false, ISSUE_HOVER_COPY.notFound],
  [{ kind: 'signInRequired', ...reference }, false, ISSUE_HOVER_COPY.signInRequired],
  [{ kind: 'unavailable', ...reference, reason: 'network' }, false, ISSUE_HOVER_COPY.unavailable],
] as const)('shows an honest outcome without stale issue fields: %j', async (outcome, loading, text) => {
  fixture(outcome, loading)
  await flushPromises()
  const panel = document.querySelector('[data-issue-hovercard]')!
  expect(panel.textContent).toContain(text)
  expect(panel.querySelector('h3')).toBeNull()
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
