import { describe, expect, it } from 'vitest'
import { reactive, ref } from 'vue'

import { useReviewConstellationScene } from '@/composables/useReviewConstellationScene'
import { useReviewDensity } from '@/composables/useReviewDensity'
import { constellationProps, oneFileAnalysis } from '@/composables/__tests__/reviewConstellationFixture'

describe('useReviewConstellationScene', () => {
  it('reacts to analysis and bounds the visible scene before measurement', () => {
    const props = reactive(constellationProps())
    const view = useReviewDensity(() => props.analysis, () => props.density, () => props.expandedNodeKeysByStackId)
    const scene = useReviewConstellationScene(props, view, ref([]), ref(null), ref(null), ref<'tree' | 'source'>('tree'))
    expect(scene.layout.value.nodes).toHaveLength(0)
    props.analysis = oneFileAnalysis()
    expect(scene.constellation.value.nodes.length).toBeGreaterThan(0)
    expect(scene.layout.value.nodes.length).toBeGreaterThan(0)
    expect(scene.visibleNodes.value.length).toBeGreaterThan(0)
    expect(scene.minimapNodes.value.length).toBe(scene.layout.value.nodes.length)
  })

  it('switches layout order without losing node identities', () => {
    const props = reactive({ ...constellationProps(), analysis: oneFileAnalysis() })
    const layoutMode = ref<'tree' | 'source'>('tree')
    const view = useReviewDensity(() => props.analysis, () => props.density, () => props.expandedNodeKeysByStackId)
    const scene = useReviewConstellationScene(props, view, ref([]), ref(null), ref(null), layoutMode)
    const before = scene.layout.value.nodes.map((node) => node.id)
    expect(before.length).toBeGreaterThan(0)
    layoutMode.value = 'source'
    expect(scene.layout.value.nodes.map((node) => node.id)).toEqual(before)
    expect(scene.layout.value.edges).toEqual([])
  })
})
