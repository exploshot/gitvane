import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import GcIssueTrackerAvatar from '@/components/atoms/GcIssueTrackerAvatar.vue'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import type { IssueHoverContext } from '@/composables/issueHoverContext'
import { ref } from 'vue'
const NativeURL = URL
const create = vi.fn()
const revoke = vi.fn()
enableAutoUnmount(afterEach)
beforeEach(() => {
  vi.clearAllMocks()
  vi.stubGlobal('URL', class extends NativeURL { static createObjectURL = create; static revokeObjectURL = revoke })
  create.mockReturnValueOnce('blob:avatar-one').mockReturnValueOnce('blob:avatar-two')
})
afterEach(() => vi.unstubAllGlobals())
function render(loadAsset: NonNullable<IssueHoverContext['loadAsset']>) {
  const context: IssueHoverContext = { id: 'hover', bindings: ref([]), provider: ref(null), active: () => false, enter: () => {}, leave: () => {}, dismiss: () => {}, focusCard: () => {}, loadAsset }
  return mount(GcIssueTrackerAvatar, { props: { reference: { connectionId: 'work', issueId: 'NGG-1' }, asset: { assetId: 'avatar' }, label: 'Ada' }, global: { provide: { [ISSUE_HOVER_CONTEXT as symbol]: context } } })
}
it('revokes object URLs on asset replacement, decode failure and unmount', async () => {
  const load = vi.fn().mockResolvedValue(new Uint8Array([1]))
  const wrapper = render(load); await flushPromises()
  expect(wrapper.get('img').attributes('src')).toBe('blob:avatar-one')
  await wrapper.setProps({ asset: { assetId: 'replacement' } }); await flushPromises()
  expect(revoke).toHaveBeenCalledWith('blob:avatar-one')
  await wrapper.get('img').trigger('error')
  expect(revoke).toHaveBeenCalledWith('blob:avatar-two'); expect(wrapper.text()).toBe('AD')
  create.mockReturnValueOnce('blob:avatar-three')
  await wrapper.setProps({ asset: { assetId: 'third' } }); await flushPromises()
  wrapper.unmount(); expect(revoke).toHaveBeenCalledWith('blob:avatar-three')
})
it('does not allocate a URL for a late reply belonging to a recycled issue', async () => {
  let finish!: (value: Uint8Array | null) => void
  const load = vi.fn().mockImplementationOnce(() => new Promise(resolve => { finish = resolve })).mockResolvedValueOnce(null)
  const wrapper = render(load)
  await wrapper.setProps({ reference: { connectionId: 'work', issueId: 'NGG-2' }, label: 'Grace' })
  finish(new Uint8Array([1])); await flushPromises()
  expect(create).not.toHaveBeenCalled(); expect(wrapper.text()).toBe('GR')
  expect(load).toHaveBeenLastCalledWith({ connectionId: 'work', issueId: 'NGG-2' }, 'avatar')
})
it('retains initials if optional asset loading fails or completes after unmount', async () => {
  const failed = render(vi.fn().mockRejectedValue(new Error('offline'))); await flushPromises()
  expect(failed.text()).toBe('AD'); expect(failed.find('img').exists()).toBe(false)
  let finish!: (value: Uint8Array | null) => void
  const pending = render(() => new Promise(resolve => { finish = resolve }))
  pending.unmount(); finish(new Uint8Array([1])); await flushPromises()
  expect(create).not.toHaveBeenCalled()
})
