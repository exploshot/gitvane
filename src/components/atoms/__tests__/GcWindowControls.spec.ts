import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { setTestHostPlatform } from '@/tests/support/hostPlatform'
import GcWindowControls from '@/components/atoms/GcWindowControls.vue'
import GcWindowResizeHandles from '@/components/atoms/GcWindowResizeHandles.vue'
import { WINDOW_CHROME_COPY as copy, WINDOW_CHROME_REASON_MAX_LENGTH, WINDOW_RESIZE_EDGES } from '@/constants/windowChrome'

const native = vi.hoisted(() => ({
  minimize: vi.fn(), close: vi.fn(), toggleMaximize: vi.fn(), isMaximized: vi.fn(),
  onResized: vi.fn(), startResizeDragging: vi.fn(),
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => native }))
enableAutoUnmount(afterEach)
beforeEach(() => {
  vi.resetAllMocks()
  setTestHostPlatform('linux')
  native.isMaximized.mockResolvedValue(false)
  native.onResized.mockResolvedValue(vi.fn())
})

const button = (label: string) => `button[aria-label="${label}"]`
describe('Linux window chrome', () => {
  it('hides controls and resize edges on macOS without touching the native window', async () => {
    setTestHostPlatform('macos')
    const controls = mount(GcWindowControls)
    const resize = mount(GcWindowResizeHandles)
    await flushPromises()
    expect(controls.find('button').exists()).toBe(false)
    expect(resize.find('.window-resize').exists()).toBe(false)
    expect(native.onResized).not.toHaveBeenCalled()
    expect(native.isMaximized).not.toHaveBeenCalled()
  })
  it('routes controls and reflects maximize and restore state', async () => {
    const wrapper = mount(GcWindowControls)
    await flushPromises()
    await wrapper.get(button(copy.minimize)).trigger('click')
    expect(native.minimize).toHaveBeenCalledTimes(1)
    native.isMaximized.mockResolvedValue(true)
    await wrapper.get(button(copy.maximize)).trigger('click')
    await flushPromises()
    expect(wrapper.find(button(copy.restore)).exists()).toBe(true)
    native.isMaximized.mockResolvedValue(false)
    await wrapper.get(button(copy.restore)).trigger('click')
    await flushPromises()
    expect(wrapper.find(button(copy.maximize)).exists()).toBe(true)
    await wrapper.get(button(copy.close)).trigger('click')
    expect(native.close).toHaveBeenCalledTimes(1)
    expect(native.toggleMaximize).toHaveBeenCalledTimes(2)
  })
  it('surfaces a native refusal as text and releases a late resize listener on unmount', async () => {
    let resolve!: (stop: () => void) => void
    native.onResized.mockReturnValue(new Promise(done => { resolve = done }))
    const wrapper = mount(GcWindowControls)
    native.minimize.mockRejectedValue(new Error('<blocked>'))
    await wrapper.get(button(copy.minimize)).trigger('click')
    await flushPromises()
    const failure = wrapper.emitted('failure')?.at(-1)?.[0] as { operation: string; message: string; retry: () => Promise<void> }
    expect(failure).toMatchObject({ operation: 'minimize', message: '<blocked>', retry: expect.any(Function) })
    native.minimize.mockResolvedValue(undefined)
    await failure.retry()
    expect(native.minimize).toHaveBeenCalledTimes(2)
    expect(wrapper.emitted('success')?.at(-1)?.[0]).toBe('minimize')
    expect(wrapper.find('blocked').exists()).toBe(false)
    wrapper.unmount()
    const stop = vi.fn()
    resolve(stop)
    await flushPromises()
    expect(stop).toHaveBeenCalledTimes(1)
  })
  it('preserves a plain-string IPC rejection instead of the generic fallback', async () => {
    native.onResized.mockReturnValue(new Promise(() => {}))
    const wrapper = mount(GcWindowControls)
    native.minimize.mockRejectedValue(
      'window.toggle_maximize not allowed. Permissions associated with this command: core:window:allow-toggle-maximize',
    )
    await wrapper.get(button(copy.minimize)).trigger('click')
    await flushPromises()
    expect(wrapper.emitted('failure')?.at(-1)?.[0]).toMatchObject({ operation: 'minimize',
      message: 'window.toggle_maximize not allowed. Permissions associated with this command: core:window:allow-toggle-maximize',
      retry: expect.any(Function) })
  })
  it('extracts the message from an object rejection instead of stringifying the whole object', async () => {
    native.onResized.mockReturnValue(new Promise(() => {}))
    const wrapper = mount(GcWindowControls)
    native.minimize.mockRejectedValue({ code: 'ipc', message: 'window.minimize not allowed' })
    await wrapper.get(button(copy.minimize)).trigger('click')
    await flushPromises()
    expect(wrapper.emitted('failure')?.at(-1)?.[0]).toMatchObject({ operation: 'minimize',
      message: 'window.minimize not allowed', retry: expect.any(Function) })
  })
  it('falls back to the generic copy only for a genuinely empty rejection', async () => {
    native.onResized.mockReturnValue(new Promise(() => {}))
    const wrapper = mount(GcWindowControls)
    native.minimize.mockRejectedValue('   ')
    await wrapper.get(button(copy.minimize)).trigger('click')
    await flushPromises()
    expect(wrapper.emitted('failure')?.at(-1)?.[0]).toMatchObject({ operation: 'minimize',
      message: copy.failed, retry: expect.any(Function) })
  })
  it('bounds an over-long rejection instead of rendering it unbounded', async () => {
    native.onResized.mockReturnValue(new Promise(() => {}))
    const wrapper = mount(GcWindowControls)
    native.minimize.mockRejectedValue('x'.repeat(WINDOW_CHROME_REASON_MAX_LENGTH + 50))
    await wrapper.get(button(copy.minimize)).trigger('click')
    await flushPromises()
    const text = (wrapper.emitted('failure')?.at(-1)?.[0] as { message: string } | undefined)?.message
    expect(typeof text).toBe('string')
    if (typeof text !== 'string') throw new Error('Expected a failure message')
    expect(text.length).toBe(WINDOW_CHROME_REASON_MAX_LENGTH + 1)
    expect(text.endsWith('…')).toBe(true)
  })
  it('leaves drag-region double-click handling to Tauri without a second maximize toggle', async () => {
    const wrapper = mount(GcWindowControls)
    const drag = document.createElement('div')
    drag.setAttribute('data-tauri-drag-region', '')
    const control = document.createElement('button')
    drag.append(control)
    document.body.append(drag)
    try {
      control.dispatchEvent(new MouseEvent('dblclick', { bubbles: true }))
      expect(native.toggleMaximize).not.toHaveBeenCalled()
      drag.dispatchEvent(new MouseEvent('dblclick', { bubbles: true }))
      await flushPromises()
      expect(native.toggleMaximize).not.toHaveBeenCalled()
      wrapper.unmount()
      drag.dispatchEvent(new MouseEvent('dblclick', { bubbles: true }))
      expect(native.toggleMaximize).not.toHaveBeenCalled()
    } finally { drag.remove() }
  })
  it('routes every rendered edge and corner to native resize', async () => {
    const wrapper = mount(GcWindowResizeHandles)
    const handles = wrapper.findAll('.window-resize')
    expect(handles.length).toBeGreaterThan(0)
    expect(handles.length).toBe(WINDOW_RESIZE_EDGES.length)
    for (const edge of WINDOW_RESIZE_EDGES) {
      wrapper.get(`.${edge}`).element.dispatchEvent(new MouseEvent('pointerdown', { button: 0, bubbles: true }))
      expect(native.startResizeDragging).toHaveBeenLastCalledWith(edge)
    }
    expect(native.startResizeDragging).toHaveBeenCalledTimes(handles.length)
    handles[0]!.element.dispatchEvent(new MouseEvent('pointerdown', { button: 2, bubbles: true }))
    expect(native.startResizeDragging).toHaveBeenCalledTimes(handles.length)
  })
  it('retries a refused resize edge and emits success', async () => {
    native.startResizeDragging.mockRejectedValueOnce(new Error('Resize blocked'))
      .mockResolvedValue(undefined)
    const wrapper = mount(GcWindowResizeHandles)
    wrapper.get('.North').element.dispatchEvent(new MouseEvent('pointerdown', { button: 0, bubbles: true }))
    await flushPromises()
    const failure = wrapper.emitted('failure')?.at(-1)?.[0] as { edge: string; message: string; retry: () => Promise<void> }
    expect(failure).toMatchObject({ edge: 'North', message: 'Resize blocked', retry: expect.any(Function) })
    await failure.retry()
    expect(native.startResizeDragging).toHaveBeenCalledTimes(2)
    expect(wrapper.emitted('success')?.at(-1)?.[0]).toBe('North')
  })
})
