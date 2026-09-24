import { onBeforeUnmount, onMounted, ref } from 'vue'

export function useHistoryReorderModifier() {
  const held = ref(false)

  function onKey(event: KeyboardEvent): void {
    held.value = event.ctrlKey
  }

  function onBlur(): void {
    held.value = false
  }

  onMounted(() => {
    window.addEventListener('keydown', onKey, true)
    window.addEventListener('keyup', onKey, true)
    window.addEventListener('blur', onBlur)
  })
  onBeforeUnmount(() => {
    window.removeEventListener('keydown', onKey, true)
    window.removeEventListener('keyup', onKey, true)
    window.removeEventListener('blur', onBlur)
  })

  return held
}
