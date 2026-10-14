import { onMounted } from 'vue'
import { useGuestLayersStore } from '@/stores/guestLayers'

export function useGuestLayers() {
  const layers = useGuestLayersStore()
  onMounted(() => { void layers.load() })
  return layers
}
