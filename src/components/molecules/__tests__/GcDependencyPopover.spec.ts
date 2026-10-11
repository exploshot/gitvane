import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, expect, it, vi } from 'vitest'
import GcDependencyPopover from '@/components/molecules/GcDependencyPopover.vue'
import { DEPENDENCY_POPOVER, DEPENDENCY_POPOVER_COPY } from '@/constants/dependencyPopover'
import { DEPENDENCY_STATUS_COPY } from '@/constants/dependencyInsights'
import type { DependencyInsight, DependencyInsightStatus } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); document.body.innerHTML = '' })
const insight: DependencyInsight = {
  identity: { ecosystem: 'npm', name: '<img src=x onerror=alert(1)>', aliasOf: null, source: 'registry', manifestPath: 'package.json', workspaceRoot: '' },
  declared: { raw: '^1.0.0', span: null, kind: 'caret' }, resolved: { version: '1.0.0', span: null, lockfilePath: 'pnpm-lock.yaml' },
  resolutionState: 'resolved', unsupportedReason: null, failureReason: null, findings: [], status: 'clear',
  releases: { state: 'offline', latestWithinConstraint: null, latestStableOverall: null, majorUpgrade: false },
  provenance: { source: 'osvBulkExport', bundleRevisionSha256: 'a'.repeat(64), fetchedAtMillis: 1000, freshness: 'fresh' },
}
function fixture() {
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} })
  const anchor = document.createElement('button')
  anchor.textContent = insight.identity.name
  document.body.append(anchor)
  const wrapper = mount(GcDependencyPopover, {
    props: {
      id: 'dependency-test', target: { version: '1.0.0', identity: { ...insight.identity }, anchor, anchorText: anchor.textContent, anchorRect: anchor.getBoundingClientRect() },
      loading: false, pinned: false, insight,
    }, attachTo: document.body,
  })
  return { wrapper, anchor }
}
function panel(): HTMLElement {
  const value = document.querySelector<HTMLElement>('[data-dependency-popover]')
  if (value === null) throw new Error('Missing dependency popover')
  return value
}

it('edge_positioning_clamps_within_the_viewport', async () => {
  vi.stubGlobal('innerWidth', 420)
  vi.stubGlobal('innerHeight', 320)
  let anchorLeft = 400
  let anchorTop = 280
  const rect = (left: number, top: number, width: number, height: number) => ({ left, top, right: left + width, bottom: top + height, width, height, x: left, y: top, toJSON() {} })
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    return this.hasAttribute('data-dependency-popover') ? rect(0, 0, 380, 200) : rect(anchorLeft, anchorTop, 20, 20)
  })
  const { wrapper, anchor } = fixture()
  await flushPromises()
  expect(Number.parseFloat(panel().style.left) + 380).toBeLessThanOrEqual(420 - DEPENDENCY_POPOVER.margin)
  expect(Number.parseFloat(panel().style.top) + 200).toBeLessThanOrEqual(anchorTop - DEPENDENCY_POPOVER.gap)
  expect(panel().getAttribute('role')).toBe('dialog')
  expect(panel().style.visibility).toBe('visible')
  anchorLeft = -100
  anchorTop = -100
  await wrapper.setProps({ visibleRect: { left: 100, top: 100, width: 420, height: 320 } })
  await flushPromises()
  expect(Number.parseFloat(panel().style.left)).toBe(DEPENDENCY_POPOVER.margin)
  expect(Number.parseFloat(panel().style.top)).toBe(DEPENDENCY_POPOVER.margin)
  anchorLeft = 100
  anchorTop = 100
  window.dispatchEvent(new Event('resize'))
  await flushPromises()
  expect(Number.parseFloat(panel().style.left)).toBe(420 - 380 - DEPENDENCY_POPOVER.margin)
  await wrapper.setProps({ pinned: true })
  anchor.remove()
  window.dispatchEvent(new Event('scroll'))
  await flushPromises()
  expect(wrapper.emitted('dismiss')).toBeUndefined()
  expect(panel().style.visibility).toBe('visible')
})

it('every_state_renders_a_non_green_label_when_not_clear', async () => {
  const { wrapper } = fixture()
  const states: DependencyInsightStatus[] = ['clear', 'vulnerable', 'unknown', 'unsupported', 'stale', 'offline', 'failed']
  const observed = new Set<string>()
  async function check(expected: keyof typeof DEPENDENCY_STATUS_COPY): Promise<void> {
    await flushPromises()
    const status = panel().querySelector('[data-security-status]')!
    observed.add(status.getAttribute('data-state')!)
    if (expected === 'clear') expect(status.textContent).toContain(DEPENDENCY_STATUS_COPY.clear)
    else expect(status.textContent).not.toContain(DEPENDENCY_STATUS_COPY[expected])
    expect(status.querySelector('svg')).not.toBeNull()
    expect(status.classList.contains('text-green')).toBe(expected === 'clear')
    expect(panel().querySelector('[data-release-status]')?.textContent).not.toContain(DEPENDENCY_POPOVER_COPY.offline)
    expect(panel().querySelector('[data-release-status] .text-green')).toBeNull()
  }
  for (const status of states) {
    await wrapper.setProps({ insight: { ...insight, status } })
    await check(status)
  }
  await wrapper.setProps({ insight: { ...insight, provenance: { ...insight.provenance, freshness: 'invalid' } } })
  await check('invalid')
  await wrapper.setProps({ insight: { ...insight, provenance: { ...insight.provenance, freshness: 'absent' } } })
  await check('absent')
  await wrapper.setProps({ insight: { ...insight, provenance: { ...insight.provenance, freshness: 'stale' } } })
  await check('stale')
  await wrapper.setProps({ insight, loading: true })
  await flushPromises()
  expect(panel().querySelector('[data-security-status]')).toBeNull()
  expect(panel().querySelector('.text-green')).toBeNull()
  observed.add('loading')
  await wrapper.setProps({ loading: false, insight: null })
  await flushPromises()
  expect(panel().querySelector('[data-security-status]')?.textContent).not.toContain(DEPENDENCY_STATUS_COPY.absent)
  expect(panel().querySelector('.text-green')).toBeNull()
  await wrapper.setProps({ insight, failure: 'failed' })
  await flushPromises()
  expect(panel().querySelector('[data-security-status]')?.textContent).not.toContain(DEPENDENCY_STATUS_COPY.failed)
  expect(panel().querySelector('.text-green')).toBeNull()
  expect(observed.size).toBeGreaterThanOrEqual(10)
  expect(observed.size).toBe(Object.keys(DEPENDENCY_STATUS_COPY).length)
  expect(panel().querySelectorAll('img,script')).toHaveLength(0)
  expect(panel().textContent).toContain(insight.identity.name)
  expect(panel().getAttribute('aria-label')).toContain(insight.identity.name)
  await wrapper.setProps({ failure: null, insight: { ...insight, resolutionState: 'unresolved', resolved: null } })
  await check('unknown')
  await wrapper.setProps({ insight: { ...insight, identity: { ...insight.identity, source: 'privateRegistry' } } })
  await check('unsupported')
  await wrapper.setProps({ insight: { ...insight, findings: [{
    identifier: { primary: 'GHSA-example', aliases: ['CVE-example'] }, affectedRanges: [], affectedVersions: [], fixedVersions: [],
    severity: { kind: 'unavailable' }, summary: '<script>untrusted</script>', sourceLicence: 'CC-BY-4.0', withdrawn: false,
    links: ['javascript:alert(1)', 'https://osv.dev/vulnerability/GHSA-example'],
  }] } })
  await check('vulnerable')
  expect(panel().querySelectorAll('li').length).toBeGreaterThanOrEqual(1)
  expect(panel().querySelector('button[aria-label^="Open advisory"]')).toBeNull()
  const advisoryLinks = panel().querySelectorAll('a[href]')
  expect(advisoryLinks).toHaveLength(1)
  expect(advisoryLinks[0]?.getAttribute('href')).toBe('https://osv.dev/vulnerability/GHSA-example')
  expect(advisoryLinks[0]?.getAttribute('rel')).toBe('noopener noreferrer')
  expect(wrapper.emitted('openAdvisory')).toBeUndefined()
  expect(panel().querySelector('script')).toBeNull()
  const details = Array.from(panel().querySelectorAll('button')).find(button => button.textContent?.trim() === DEPENDENCY_POPOVER_COPY.details)!
  details.click()
  expect(wrapper.emitted('details')).toEqual([[insight.identity]])
})


it('shows the pinned selector and its bundle without treating stale evidence as clear', async () => {
  const { wrapper } = fixture()
  const selected = { ...insight, identity: { ...insight.identity, manifestPath: 'packages/app/package.json',
    workspaceRoot: 'packages/app', aliasOf: 'real-package' }, status: 'stale' as const,
    provenance: { ...insight.provenance, freshness: 'stale' as const, bundleRevisionSha256: 'b'.repeat(64) } }
  await wrapper.setProps({ insight: selected, target: { ...wrapper.props('target'), identity: selected.identity }, pinned: true })
  await flushPromises()
  const identity = panel().querySelector('[data-definition-section="manifest"]')
  expect(identity?.textContent).toContain('packages/app/package.json')
  expect(identity?.textContent).toContain('real-package')
  expect(panel().querySelector('[data-definition-value="revision"]')?.textContent).toContain('b'.repeat(64))
  expect(panel().querySelector('[data-definition-value="freshness"]')?.textContent).not.toContain('Stale')
  expect(panel().querySelector('[data-security-status]')?.getAttribute('data-state')).toBe('stale')
  expect(panel().querySelector('[data-security-status]')?.classList.contains('text-green')).toBe(false)
})

it('renders constraint and major results and hides them when release state is unknown', async () => {
  const { wrapper } = fixture()
  const releases = { state: 'known' as const, latestWithinConstraint: '1.9.0', latestStableOverall: '2.0.0', majorUpgrade: true }
  await wrapper.setProps({ insight: { ...insight, status: 'unknown', releases } })
  await flushPromises()
  const release = () => panel().querySelector('[data-release-status]')!
  expect(release().textContent).toContain('1.9.0')
  expect(release().textContent).toContain('2.0.0')
  expect(release().textContent).toContain(DEPENDENCY_POPOVER_COPY.major)
  expect(panel().querySelector('[data-security-status]')?.classList.contains('text-green')).toBe(false)
  await wrapper.setProps({ insight: { ...insight, releases: { ...releases, majorUpgrade: false } } })
  await flushPromises()
  expect(release().textContent).not.toContain(DEPENDENCY_POPOVER_COPY.major)
  await wrapper.setProps({ insight: { ...insight, releases: { ...releases, state: 'unknown' } } })
  await flushPromises()
  expect(release().textContent).not.toContain('1.9.0')
  expect(release().textContent).not.toContain('2.0.0')
  expect(release().textContent).not.toContain(DEPENDENCY_POPOVER_COPY.major)
  expect(release().textContent).toContain(DEPENDENCY_POPOVER_COPY.releaseUnknown)
})
