import { flushPromises } from '@vue/test-utils'
import { nextTick } from 'vue'

// NGG-62: reusable invariant helpers for the three UI-defect classes that
// shipped past a passing spec - clipped-by-ancestor, stuck-transient-status,
// destroyed-on-activation. See src/tests/harness/README.md. Each helper
// walks REAL runtime state; none hardcode a component tree or selector.

const CLIPPING_UTILITY_CLASSES = ['overflow-hidden', 'overflow-x-hidden', 'overflow-y-hidden', 'overflow-clip'] as const
const CLIPPING_STYLE_VALUES = ['hidden', 'clip'] as const

function describeElement(element: Element): string {
  const dataUi = element.getAttribute('data-ui')
  if (dataUi !== null) return `[data-ui="${dataUi}"]`
  const id = element.id
  if (id.length > 0) return `#${id}`
  return element.tagName.toLowerCase()
}

function hasInlineStyle(element: Element): element is HTMLElement {
  return element instanceof HTMLElement
}

function declaresClipping(element: Element): boolean {
  if (CLIPPING_UTILITY_CLASSES.some(name => element.classList.contains(name))) return true
  const inline = hasInlineStyle(element)
    ? [element.style.overflow, element.style.overflowX, element.style.overflowY]
    : []
  if (inline.some(value => (CLIPPING_STYLE_VALUES as readonly string[]).includes(value))) return true
  const computed = window.getComputedStyle(element)
  return [computed.overflow, computed.overflowX, computed.overflowY]
    .some(value => (CLIPPING_STYLE_VALUES as readonly string[]).includes(value))
}

// Walks `element`'s REAL parentElement chain (post-Teleport, as rendered)
// up to `boundary`, returning the first ancestor that declares clipping.
// jsdom boundary: proves no layout, see src/tests/harness/README.md.
export function findClippingAncestor(element: Element, boundary: Element = document.body): Element | null {
  for (let node = element.parentElement; node !== null && node !== boundary; node = node.parentElement) {
    if (declaresClipping(node)) return node
  }
  return null
}

export function expectNoClippingAncestor(element: Element, boundary: Element = document.body): void {
  const offender = findClippingAncestor(element, boundary)
  if (offender !== null) {
    throw new Error(
      `NGG-62: ${describeElement(element)} sits inside a clipping ancestor ` +
      `${describeElement(offender)} (overflow-hidden or equivalent) between ` +
      `it and ${boundary === document.body ? 'document.body' : describeElement(boundary)}`,
    )
  }
}

export interface TransientStatusSettleOptions {
  read: () => string
  transient: string
  trigger: () => void | Promise<void>
  settle: () => void | Promise<void>
  maxFlushes?: number
}

const DEFAULT_MAX_FLUSHES = 10

// `trigger()` must put `read()` into `transient` (self-checked - a
// helper that never observes the transient state must not pass
// vacuously). `settle()` performs the real async work that resolves it.
// Fails, naming the stuck value, if still `transient` after `maxFlushes`
// cycles - the "stuck on Syncing forever" defect class.
export async function expectTransientStatusSettles(options: TransientStatusSettleOptions): Promise<string> {
  const { read, transient, trigger, settle, maxFlushes = DEFAULT_MAX_FLUSHES } = options
  await trigger()
  await flushPromises()
  await nextTick()
  const observed = read()
  if (observed !== transient) {
    throw new Error(
      `NGG-62: expected the transient status "${transient}" right after ` +
      `triggering, got "${observed}" - this invariant cannot prove ` +
      'anything settles if it never observed the transient state',
    )
  }
  await settle()
  let current = read()
  for (let i = 0; i < maxFlushes && current === transient; i += 1) {
    await flushPromises()
    await nextTick()
    current = read()
  }
  if (current === transient) {
    throw new Error(
      `NGG-62: status stuck on "${transient}" after settling and ` +
      `${maxFlushes} additional flush cycles`,
    )
  }
  return current
}

export interface SurfaceActivationOptions {
  activate: () => void | Promise<void>
  locate: () => Element | null
  settle?: () => void | Promise<void>
}

// `activate()` must leave `locate()` mounted and connected, both right
// after activation and after `settle`'s side effects run. Catches a
// surface that is only "open" via a directly-called exposed method but
// is destroyed once real activation runs to completion.
export async function expectSurfaceStaysMountedAfterActivation(options: SurfaceActivationOptions): Promise<Element> {
  const { activate, locate, settle } = options
  await activate()
  await nextTick()
  const immediate = locate()
  if (immediate === null) {
    throw new Error('NGG-62: activating the control did not mount the expected surface')
  }
  if (!immediate.isConnected) {
    throw new Error('NGG-62: the surface mounted by activation is already detached from the document')
  }
  if (settle !== undefined) await settle()
  await flushPromises()
  await nextTick()
  const after = locate()
  if (after === null || !after.isConnected) {
    throw new Error(
      'NGG-62: activating the control opened the surface, but it was ' +
      'destroyed before settling - the exact defect class this helper guards',
    )
  }
  return after
}

// `fixtureKeys` must cover every name in `actualNames` (a runtime-derived
// set, not a copy of it). `populationFloor` must come from outside the
// fixture map under test, so an empty/truncated `actualNames` cannot pass.
export function expectFixtureCoverage(
  actualNames: readonly string[],
  fixtureKeys: readonly string[],
  populationFloor: number,
): void {
  if (actualNames.length < populationFloor) {
    throw new Error(
      `NGG-62: implausibly low registered-command population: expected ` +
      `>= ${populationFloor}, actual ${actualNames.length} - the source ` +
      'set looks empty or truncated, not fully covered',
    )
  }
  const fixtureSet = new Set(fixtureKeys)
  const missing = actualNames.filter(name => !fixtureSet.has(name))
  if (missing.length > 0) {
    throw new Error(`NGG-62: missing fixtures for commands: ${missing.join(', ')}`)
  }
}
