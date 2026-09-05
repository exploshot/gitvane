import { onBeforeUnmount, onMounted, ref } from 'vue'
import type { Ref } from 'vue'

import { CLOCK_REFRESH_MS } from '@/constants/shell'

export function useClock(): Ref<number> {
  const now = ref(Date.now())
  let timer: ReturnType<typeof setInterval> | undefined

  onMounted(() => {
    timer = setInterval(() => { now.value = Date.now() }, CLOCK_REFRESH_MS)
  })

  onBeforeUnmount(() => {
    if (timer !== undefined) clearInterval(timer)
  })

  return now
}
