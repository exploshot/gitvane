import { describe, expect, it } from 'vitest'
import { ref } from 'vue'
import { useStackPanelPresentation } from '@/composables/useStackPanelPresentation'
import { STACK_VIEW_COPY } from '@/constants/stackView'
import { diamondStackFixture } from '@/tests/support/stackFixtures'

describe('useStackPanelPresentation', () => {
  it('changes mode and derives labels from a nonempty stack', () => {
    const mode = ref<'native' | 'tree' | 'overview'>('tree')
    const panel = useStackPanelPresentation({ presentationMode: mode } as unknown as Parameters<typeof useStackPanelPresentation>[0])
    const stack = diamondStackFixture()
    expect(stack.nodes.length).toBeGreaterThan(0)
    expect(panel.stackTitle(stack)).toBe(stack.displayName ?? STACK_VIEW_COPY.unnamedStack)
    panel.chooseMode('overview')
    expect(mode.value).toBe('overview')
    expect(panel.shapeLabel(stack)).toBeTruthy()
  })
})
