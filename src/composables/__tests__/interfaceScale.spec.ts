import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { interfaceScalePercent, interfaceCoordinateScale, applyInterfaceScale } from '@/composables/interfaceScale'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'

const { isTauri, setZoom } = vi.hoisted(() => ({ isTauri: vi.fn(), setZoom: vi.fn() }))

vi.mock('@tauri-apps/api/core', () => ({ isTauri }))
vi.mock('@tauri-apps/api/webview', () => ({ getCurrentWebview: () => ({ setZoom }) }))

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  isTauri.mockReturnValue(true)
  setZoom.mockResolvedValue(undefined)
  document.documentElement.style.zoom = ''
})

describe('interface scale', () => {
  it('resets native zoom before applying CSS fallback without reporting an applied scale as failed', async () => {
    setZoom.mockResolvedValueOnce(undefined)
      .mockRejectedValueOnce(new Error('native zoom unavailable'))
      .mockResolvedValueOnce(undefined)

    applyInterfaceScale(150)
    applyInterfaceScale(160)

    await vi.waitFor(() => {
      expect(setZoom).toHaveBeenCalledTimes(3)
      expect(document.documentElement.style.zoom).toBe('160%')
    })

    expect(setZoom).toHaveBeenCalledTimes(3)
    expect(setZoom.mock.calls.map(([scale]) => scale)).toEqual([1.5, 1.6, 1])
    expect(interfaceScalePercent()).toBe(160)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })

  it('keeps effective zoom with CSS when native zoom and reset both reject', async () => {
    setZoom.mockResolvedValueOnce(undefined)
      .mockRejectedValueOnce(new Error('native zoom unavailable'))
      .mockRejectedValueOnce(new Error('native reset unavailable'))

    applyInterfaceScale(150)
    await vi.waitFor(() => expect(setZoom).toHaveBeenCalledTimes(1))
    applyInterfaceScale(160)
    await vi.waitFor(() => {
      expect(setZoom).toHaveBeenCalledTimes(3)
      expect(interfaceCoordinateScale()).toBeCloseTo(160 / 150)
    })

    expect(setZoom).toHaveBeenCalledTimes(3)
    expect(setZoom.mock.calls.map(([scale]) => scale)).toEqual([1.5, 1.6, 1])
    expect(interfaceScalePercent()).toBe(160)
    expect(interfaceCoordinateScale()).toBeCloseTo(160 / 150)
    expect(document.documentElement.style.zoom).toBe(`${160 / 150 * 100}%`)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })
})
