import { onScopeDispose } from 'vue'

export function useDebouncedFn<Args extends unknown[]>(fn: (...args: Args) => void, ms: number): {
  run: (...args: Args) => void
  cancel: () => void
} {
  let timer: ReturnType<typeof setTimeout> | null = null

  function cancel(): void {
    if (timer === null) return
    clearTimeout(timer)
    timer = null
  }

  function run(...args: Args): void {
    cancel()
    timer = setTimeout(() => {
      timer = null
      fn(...args)
    }, ms)
  }

  onScopeDispose(cancel)
  return { run, cancel }
}
