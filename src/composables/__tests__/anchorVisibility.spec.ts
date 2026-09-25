import { describe, expect, it } from 'vitest'

import { isAnchorAvailable } from '@/composables/anchorVisibility'

describe('isAnchorAvailable', () => {
  it('rejects disconnected and hidden ancestors', () => {
    const ancestor = document.createElement('div')
    const anchor = document.createElement('button')
    ancestor.append(anchor)
    expect(isAnchorAvailable(anchor)).toBe(false)
    document.body.append(ancestor)
    expect(isAnchorAvailable(anchor)).toBe(true)
    ancestor.hidden = true
    expect(isAnchorAvailable(anchor)).toBe(false)
    ancestor.remove()
  })

  it('rejects an ancestor hidden by computed style', () => {
    const ancestor = document.createElement('div')
    const anchor = document.createElement('button')
    ancestor.append(anchor)
    document.body.append(ancestor)
    ancestor.style.display = 'none'
    expect(isAnchorAvailable(anchor)).toBe(false)
    ancestor.remove()
  })
})
