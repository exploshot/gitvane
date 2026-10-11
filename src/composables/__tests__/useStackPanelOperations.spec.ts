import { describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import { useStackPanelOperations } from '@/composables/useStackPanelOperations'

describe('useStackPanelOperations', () => {
  it('requires a repository before changing stack selection', async () => {
    const props = { repoPath: null as string | null }
    const importReview = ref(true)
    const selectStack = vi.fn()
    const panel = useStackPanelOperations({ props, importReview, stacks: { selectStack } } as unknown as Parameters<typeof useStackPanelOperations>[0])
    await panel.selectStack('stack')
    expect(selectStack).not.toHaveBeenCalled()
    props.repoPath = '/repo'
    await panel.selectStack('stack')
    expect(selectStack).toHaveBeenCalledTimes(1)
    expect(selectStack).toHaveBeenCalledWith('/repo', 'stack')
    expect(importReview.value).toBe(false)
  })
})
