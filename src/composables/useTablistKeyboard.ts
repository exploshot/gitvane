export function onTablistKeydown(event: KeyboardEvent): void {
  const list = event.currentTarget
  const target = event.target
  if (!(list instanceof HTMLElement) || !(target instanceof Element)) return

  const tabs = Array.from(list.querySelectorAll<HTMLButtonElement>('[role="tab"]:not(:disabled)'))
  const current = target.closest<HTMLButtonElement>('[role="tab"]')
  const index = current === null ? -1 : tabs.indexOf(current)
  if (index < 0) return

  let nextIndex: number
  switch (event.key) {
    case 'ArrowRight': nextIndex = (index + 1) % tabs.length; break
    case 'ArrowLeft': nextIndex = (index - 1 + tabs.length) % tabs.length; break
    case 'Home': nextIndex = 0; break
    case 'End': nextIndex = tabs.length - 1; break
    default: return
  }

  event.preventDefault()
  const next = tabs[nextIndex]
  if (next === undefined) throw new Error('Tablist navigation target missing')
  next.focus()
  next.click()
}
