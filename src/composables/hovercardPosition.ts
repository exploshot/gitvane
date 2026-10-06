import { ISSUE_HOVER } from '@/constants/issueHover'

export function hovercardPosition(anchor: DOMRect, box: DOMRect, viewportWidth: number, viewportHeight: number): { left: number; top: number } {
  const left = Math.max(ISSUE_HOVER.margin, Math.min(anchor.left, viewportWidth - box.width - ISSUE_HOVER.margin))
  const below = anchor.bottom + ISSUE_HOVER.gap
  const desired = below + box.height <= viewportHeight - ISSUE_HOVER.margin ? below : anchor.top - box.height - ISSUE_HOVER.gap
  const top = Math.max(ISSUE_HOVER.margin, Math.min(desired, viewportHeight - box.height - ISSUE_HOVER.margin))
  return { left, top }
}
