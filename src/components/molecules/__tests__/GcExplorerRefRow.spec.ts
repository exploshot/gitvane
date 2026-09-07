import { enableAutoUnmount, mount } from '@vue/test-utils'
import type { DOMWrapper } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcTooltip from '@/components/atoms/GcTooltip.vue'
import GcExplorerRefRow from '@/components/molecules/GcExplorerRefRow.vue'
import { CONTEXT_MENU_COPY } from '@/constants/contextMenu'
import type { BranchRef } from '@/types/generated/bindings'

const { labels, unavailable } = CONTEXT_MENU_COPY
const writeText = vi.fn()

const remoteBranch: BranchRef = {
  name: 'origin/topic', fullName: 'refs/remotes/origin/topic', kind: 'remoteBranch',
  targetSha: 'a1b2c3', isHead: false, upstream: null, ahead: 0, behind: 0,
}
const remoteHead: BranchRef = { ...remoteBranch, name: 'origin/HEAD', fullName: 'refs/remotes/origin/HEAD' }
const localBranch: BranchRef = {
  name: 'topic', fullName: 'refs/heads/topic', kind: 'localBranch',
  targetSha: 'a1b2c3', isHead: false, upstream: 'origin/topic', ahead: 1, behind: 2,
}

enableAutoUnmount(afterEach)

beforeEach(() => {
  writeText.mockReset().mockResolvedValue(undefined)
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } })
})

function mountRow(branch: BranchRef) {
  return mount(GcExplorerRefRow, { props: { branch }, global: { stubs: { teleport: true } } })
}

async function openMenu(branch: BranchRef) {
  const wrapper = mountRow(branch)
  await wrapper.get('[data-ui="explorer-ref"]').trigger('contextmenu', { clientX: 20, clientY: 20 })
  await nextTick()
  const items = wrapper.findAll('[role="menuitem"]')
  expect(items.length).toBeGreaterThan(0)
  return { wrapper, items }
}

function itemFor(items: DOMWrapper<Element>[], label: string): DOMWrapper<Element> {
  const match = items.find((item) => item.text() === label)
  if (match === undefined) throw new Error(`Missing context-menu item: ${label}`)
  return match
}

describe('GcExplorerRefRow', () => {
  it('checks out a remote-tracking ref by its full name', async () => {
    const { wrapper, items } = await openMenu(remoteBranch)
    const checkout = itemFor(items, labels.checkout(remoteBranch.fullName))
    expect(checkout.attributes('disabled')).toBeUndefined()
    await checkout.trigger('click')
    expect(wrapper.emitted('checkoutBranch')).toEqual([[remoteBranch.fullName]])
  })

  it('refuses to check out a remote HEAD pointer', async () => {
    const { wrapper, items } = await openMenu(remoteHead)
    const checkout = itemFor(items, labels.checkout(remoteHead.fullName))
    expect(checkout.attributes('disabled')).toBeDefined()
    await checkout.trigger('click')
    expect(wrapper.emitted('checkoutBranch')).toBeUndefined()
  })

  it('never copies a fabricated branch link and still copies the branch name', async () => {
    const { wrapper, items } = await openMenu(localBranch)
    const link = itemFor(items, labels.copyBranchLink)
    expect(link.attributes('disabled')).toBeDefined()
    const reasons = wrapper.findAllComponents(GcTooltip).map((tooltip) => tooltip.props('text'))
    expect(reasons.length).toBeGreaterThan(0)
    expect(reasons).toContain(unavailable.providerLinks)
    await link.trigger('click')
    expect(writeText).not.toHaveBeenCalled()
    const copy = itemFor(items, labels.copyBranchName)
    await copy.trigger('click')
    expect(writeText).toHaveBeenCalledTimes(1)
    expect(writeText).toHaveBeenCalledWith(localBranch.fullName)
  })

  it('emits the target sha when the commit is selected from the menu', async () => {
    const { wrapper, items } = await openMenu(localBranch)
    await itemFor(items, labels.selectCommit).trigger('click')
    expect(wrapper.emitted('select')).toEqual([[localBranch.targetSha]])
  })
})
