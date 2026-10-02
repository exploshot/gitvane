import type { TabId } from '@/stores/workspace'

export function retainOpenWorktreeTabs(
  loadedGeneration: Map<TabId, number>,
  openTabIds: readonly TabId[],
): void {
  const openTabs = new Set(openTabIds)
  for (const tabId of loadedGeneration.keys()) {
    if (!openTabs.has(tabId)) loadedGeneration.delete(tabId)
  }
}
