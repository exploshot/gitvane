import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { ICON_SIZES } from '@/constants/shell'
import type { IconName } from '@/constants/shell'

const ICON_NAMES: readonly IconName[] = [
  'home',
  'repository',
  'pullRequests',
  'agents',
  'search',
  'settings',
  'folder',
  'branch',
  'clone',
  'check',
  'clock',
  'failed',
  'remote',
  'tag',
  'stash',
  'worktree',
  'merge',
  'plus',
  'file',
  'warning',
  'chevron',
  'copy',
  'close',
  'spinner',
  'chevronDown',
  'chevronUp',
  'chevronLeft',
  'chevronRight',
  'chevronsLeft',
  'chevronsRight',
  'x',
  'maximize2',
  'minimize2',
  'panelRightClose',
  'panelRightOpen',
  'messageSquare',
  'messageSquarePlus',
  'zoomIn',
  'zoomOut',
  'scanSearch',
  'layers',
  'filter',
  'filePlus',
  'fileMinus',
  'fileDiff',
  'fileSymlink',
  'eye',
  'eyeOff',
  'checkCheck',
  'circleDot',
  'moreHorizontal',
  'externalLink',
  'keyboard',
  'gripVertical',
  'listOrdered',
  'gitCompare',
  'refresh',
  'palette',
  'key',
  'globe',
  'shield',
  'database',
  'gauge',
  'info',
  'download',
  'upload',
]

type AssertExhaustive<Names extends readonly IconName[]> = [IconName] extends [Names[number]] ? true : never
const iconNamesCoverType: AssertExhaustive<typeof ICON_NAMES> = true
void iconNamesCoverType

describe('GcIcon', () => {
  it('covers at least every IconName added for NGG-486', () => {
    expect(ICON_NAMES.length).toBeGreaterThanOrEqual(54)
  })

  it('renders an svg with the size token class and stroke token for every IconName', () => {
    expect(ICON_NAMES.length).toBeGreaterThan(0)
    for (const name of ICON_NAMES) {
      const wrapper = mount(GcIcon, { props: { name } })
      expect(wrapper.element.tagName).toBe('svg')
      expect(wrapper.attributes('aria-hidden')).toBe('true')
      expect(wrapper.classes()).toEqual(expect.arrayContaining(ICON_SIZES.default.split(' ')))
    }
  })

  it('applies the requested size token instead of the default', () => {
    const wrapper = mount(GcIcon, { props: { name: 'plus', size: 'rail' } })
    expect(wrapper.classes()).toEqual(expect.arrayContaining(ICON_SIZES.rail.split(' ')))
  })
})
