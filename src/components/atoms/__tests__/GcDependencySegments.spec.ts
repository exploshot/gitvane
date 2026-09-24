import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcDependencySegments from '@/components/atoms/GcDependencySegments.vue'
import { mixedHunk } from '@/components/molecules/__tests__/diffFixtures'
import { dependencyLineKey } from '@/constants/dependencyInsights'
import type { DecorationSpan } from '@/constants/dependencyInsights'

const line = mixedHunk.lines[1]!
const decoration: DecorationSpan = {
  span: { byteStart: 100, byteEnd: 107, line: 9, column: 1 },
  lineByteStart: 100,
  version: '1.0.0',
  content: line.content,
  identity: { ecosystem: 'npm', name: 'removed', aliasOf: null, source: 'registry', manifestPath: 'package.json', workspaceRoot: '' },
  status: 'unknown',
  freshness: 'absent',
}

describe('GcDependencySegments', () => {
  it('renders plain content without token controls', () => {
    const wrapper = mount(GcDependencySegments, { props: { line } })
    expect(wrapper.get('[data-content]').element.textContent).toBe(line.content)
    expect(wrapper.findAll('[data-dependency-token]')).toHaveLength(0)
  })

  it('renders a dependency token and forwards its interaction', async () => {
    const decorations = new Map([[dependencyLineKey(line), [decoration]]])
    const wrapper = mount(GcDependencySegments, { props: { line, decorations } })
    const tokens = wrapper.findAll('[data-dependency-token]')
    expect(tokens.length).toBeGreaterThan(0)
    expect(tokens).toHaveLength(1)
    expect(wrapper.get('[data-content]').element.textContent).toBe(line.content)
    await tokens[0]!.trigger('click')
    expect(wrapper.emitted('dependencyInteraction')?.[0]?.[0]).toMatchObject({ decoration, anchor: tokens[0]!.element })
  })
})
