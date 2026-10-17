import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import GcIssueTrackerAvatar from '@/components/atoms/GcIssueTrackerAvatar.vue'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import type { IssueHoverContext } from '@/composables/issueHoverContext'
import { ISSUE_ASSET_COPY } from '@/constants/issueAssets'
import { ref } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import { useMessagesStore } from '@/stores/messages'
const NativeURL = URL
const create = vi.fn()
const revoke = vi.fn()
enableAutoUnmount(afterEach)
beforeEach(() => {
  setActivePinia(createPinia())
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
  const load = vi.fn().mockResolvedValue({ kind: 'loaded', bytes: new Uint8Array([1]) })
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
  let finish!: (value: { kind: 'loaded'; bytes: Uint8Array }) => void
  const load = vi.fn().mockImplementationOnce(() => new Promise<{ kind: 'loaded'; bytes: Uint8Array }>(resolve => { finish = resolve })).mockResolvedValueOnce({ kind: 'missing' })
  const wrapper = render(load)
  await wrapper.setProps({ reference: { connectionId: 'work', issueId: 'NGG-2' }, label: 'Grace' })
  finish({ kind: 'loaded', bytes: new Uint8Array([1]) }); await flushPromises()
  expect(create).not.toHaveBeenCalled(); expect(wrapper.text()).toBe('GR')
  expect(load).toHaveBeenLastCalledWith({ connectionId: 'work', issueId: 'NGG-2' }, 'avatar')
})
it('publishes asset failure recovery in the message centre', async () => {
  const load = vi.fn().mockResolvedValueOnce({ kind: 'error' }).mockResolvedValueOnce({ kind: 'loaded', bytes: new Uint8Array([1]) })
  const failed = render(load); await flushPromises()
  expect(failed.find('button').exists()).toBe(false)
  const message = useMessagesStore().items[0]
  expect(message?.action?.label).toBe(ISSUE_ASSET_COPY.retry)
  await useMessagesStore().act(message!.id); await flushPromises()
  expect(load).toHaveBeenCalledTimes(2)
  expect(failed.find('img').exists()).toBe(true)
  failed.unmount()
})
it('retains initials when the asset is missing or completes after unmount', async () => {
  const failed = render(vi.fn().mockResolvedValue({ kind: 'missing' })); await flushPromises()
  expect(failed.text()).toBe('AD'); expect(failed.find('img').exists()).toBe(false)
  let finish!: (value: { kind: 'loaded'; bytes: Uint8Array }) => void
  const pending = render(() => new Promise<{ kind: 'loaded'; bytes: Uint8Array }>(resolve => { finish = resolve }))
  pending.unmount(); finish({ kind: 'loaded', bytes: new Uint8Array([1]) }); await flushPromises()
  expect(create).not.toHaveBeenCalled()
})
