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

  it('keeps the camera and visible rect fixed when the overview map opens', () => {
    const props = reactive({ ...constellationProps(), analysis: oneFileAnalysis() })
    const view = useReviewDensity(() => props.analysis, () => props.density, () => props.expandedNodeKeysByStackId)
    const scene = useReviewConstellationScene(props, view, ref([]), ref(null), ref(null), ref<'tree' | 'source'>('tree'))
    const host = document.createElement('div')
    Object.defineProperty(host, 'getBoundingClientRect', { value: () => ({
      x: 0, y: 0, left: 0, top: 0, width: 800, height: 600, right: 800, bottom: 600,
      toJSON: () => undefined,
    }) })
    scene.viewport.attach(host)
    scene.viewport.fitToView()
    expect(scene.layout.value.nodes.length).toBeGreaterThan(0)
    expect(scene.minimapVisible.value).toBe(true)
    const before = { zoom: scene.viewport.zoom.value, offset: { ...scene.viewport.offset.value },
      rect: { ...scene.viewport.visibleRect.value } }
    scene.toggleMinimap()
    expect(scene.minimapOpen.value).toBe(true)
    expect(scene.viewport.zoom.value).toBe(before.zoom)
    expect(scene.viewport.offset.value).toEqual(before.offset)
    expect(scene.viewport.visibleRect.value).toEqual(before.rect)
    const ratio = window.devicePixelRatio || 1
    const x = Math.round(before.offset.x * ratio) / ratio
    const y = Math.round(before.offset.y * ratio) / ratio
    expect(scene.stageStyle.value).toEqual({
      width: `${scene.layout.value.width}px`, height: `${scene.layout.value.height}px`,
      transform: `translate(${x}px, ${y}px) scale(${before.zoom})`,
      transformOrigin: '0 0',
    })
    scene.viewport.detach()
  })

  it('filters the selected stack in Skim and restores every stack on request', () => {
    const first = oneFileAnalysis()
    const file = first.files[0]
    const stack = first.stacks[0]
    if (file === undefined || stack === undefined) throw new Error('Missing first stack file')
    const analysis = { ...first,
      stacks: [...first.stacks, { ...stack, id: 'second', title: 'Second', explanation: 'Review second', fileIds: ['second-file'] }],
      fileTree: [...first.fileTree, { stackId: 'second', tree: { branches: [] } }],
      files: [...first.files, { ...file, id: 'second-file', path: 'src/second.ts' }],
    }
    const props = reactive({ ...constellationProps(), analysis, density: '0.1x' as const,
      selectedStackId: 'second' as string | null })
    const view = useReviewDensity(() => props.analysis, () => props.density, () => props.expandedNodeKeysByStackId)
    const scene = useReviewConstellationScene(props, view, ref([]), ref(null), ref(null), ref<'tree' | 'source'>('tree'))
    expect(scene.constellation.value.nodes.length).toBeGreaterThan(0)
    expect(scene.layout.value.nodes.length).toBeGreaterThan(0)
    expect(scene.layout.value.nodes.every((node) => node.stackId === 'second')).toBe(true)
    props.selectedStackId = null
    expect(scene.layout.value.nodes.length).toBeGreaterThan(1)
    expect(new Set(scene.layout.value.nodes.map((node) => node.stackId))).toEqual(new Set(['stack', 'second']))
  })
})
