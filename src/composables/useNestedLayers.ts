import { inject, onBeforeUnmount, provide } from 'vue'
import type { InjectionKey } from 'vue'

type LayerMembership = (node: Node) => boolean

type NestedLayerHost = { adopt: (membership: LayerMembership) => () => void }

const NESTED_LAYER_HOST: InjectionKey<NestedLayerHost> = Symbol('nested-layer-host')

export function useNestedLayers(ownElement: () => HTMLElement | null): { contains: LayerMembership } {
  const adopted = new Set<LayerMembership>()
  const contains: LayerMembership = node => ownElement()?.contains(node) === true || [...adopted].some(membership => membership(node))
  const release = inject(NESTED_LAYER_HOST, null)?.adopt(contains)
  provide(NESTED_LAYER_HOST, {
    adopt: membership => {
      adopted.add(membership)
      return () => { adopted.delete(membership) }
    },
  })
  onBeforeUnmount(() => release?.())
  return { contains }
}
