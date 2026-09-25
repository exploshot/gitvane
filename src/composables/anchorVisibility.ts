export function isAnchorAvailable(anchor: HTMLElement): boolean {
  if (!anchor.isConnected) return false
  for (let element: HTMLElement | null = anchor; element !== null; element = element.parentElement) {
    if (element.hidden || element.hasAttribute('inert') || element.getAttribute('aria-hidden') === 'true') return false
    const style = getComputedStyle(element)
    if (style.display === 'none' || style.visibility === 'hidden' || style.visibility === 'collapse') return false
  }
  return true
}
