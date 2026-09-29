export type TablistActivation = 'automatic' | 'manual'

const MANUAL_ACTIVATION_KEY = 'Enter'

function handleTablistKeydown(event: KeyboardEvent, activation: TablistActivation): void {
  const list = event.currentTarget
  const target = event.target
  if (!(list instanceof HTMLElement) || !(target instanceof Element)) return

  const tabs = Array.from(list.querySelectorAll<HTMLButtonElement>('[role="tab"]:not(:disabled)'))
  const current = target.closest<HTMLButtonElement>('[role="tab"]')
  const index = current === null ? -1 : tabs.indexOf(current)
  if (index < 0 || current === null) return

  if (activation === 'manual' && event.key === MANUAL_ACTIVATION_KEY) {
    event.preventDefault()
    current.click()
    return
  }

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
  if (activation === 'automatic') next.click()
}

export function onTablistKeydown(event: KeyboardEvent): void {
  handleTablistKeydown(event, 'automatic')
}

export function onManualTablistKeydown(event: KeyboardEvent): void {
  handleTablistKeydown(event, 'manual')
}
