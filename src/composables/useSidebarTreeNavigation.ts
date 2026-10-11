import { computed, nextTick, ref, watch, type ComputedRef } from 'vue';
import { explorerSectionKey, explorerStickySection, explorerTreeItemPositions, explorerTreeKeyTarget, EXPLORER_TREE_KEYS, isExpandableRow } from '@/composables/explorerTree';
import type { ExplorerTreeItemAttrs, ExplorerTreeRow } from '@/composables/explorerTree';
import { useFixedRowVirtualizer } from '@/composables/useFixedRowVirtualizer';
import { useScrollOverflowCue } from '@/composables/useScrollOverflowCue';
import { useWorkspaceStore } from '@/stores/workspace';
import { EXPLORER_LIST_OVERSCAN_ROWS, EXPLORER_REF_ROW_HEIGHT_PX, EXPLORER_TREE_INDENT_PX, EXPLORER_TREE_INSET_PX } from '@/constants/explorer';
import type { ExplorerSectionId } from '@/constants/explorer';
import type { WorkspaceSidebarProps } from '@/composables/useWorkspaceSidebar';


interface SidebarTreeContext {
  rows: ComputedRef<ExplorerTreeRow[]>
  workspace: ReturnType<typeof useWorkspaceStore>
  props: Readonly<Required<WorkspaceSidebarProps>>
  setExpanded: (key: string, expanded: boolean) => void
  worktreeLoadState: () => string
  toggleCollapsed: () => void
}

export function useSidebarTreeNavigation(context: SidebarTreeContext) {
  const { rows, workspace, props, setExpanded, toggleCollapsed } = context
  const scrollBody = ref<HTMLElement | null>(null)
  const treeScrollTop = ref(0)
  const pendingSectionReveal = ref<string | null>(null)
  let pendingScroll: { owner: string; offset: number } | null = null
  const headerIndices = computed(() => rows.value.flatMap((row, index) => row.kind === 'section' ? [index] : []))
  const virtualizer = useFixedRowVirtualizer(rows, EXPLORER_REF_ROW_HEIGHT_PX, EXPLORER_LIST_OVERSCAN_ROWS, { clampScroll: false })
  const { containerRef: scrollElement, visibleItems: visibleRows, range, totalHeightPx } = virtualizer
  const overflowCue = useScrollOverflowCue(scrollElement, scrollBody)
  const sticky = computed(() => explorerStickySection(rows.value, headerIndices.value, treeScrollTop.value, EXPLORER_REF_ROW_HEIGHT_PX))
  const positions = computed(() => explorerTreeItemPositions(rows.value))
  const activeTreeKey = ref<string | null>(null)
  const tabStopKey = computed(() => {
    const focusable = visibleRows.value.filter(row => row.kind !== 'note')
    return focusable.some(row => row.key === activeTreeKey.value) ? activeTreeKey.value : focusable[0]?.key ?? null
  })
  function treeItem(row: ExplorerTreeRow): ExplorerTreeItemAttrs | null {
    const position = positions.value.get(row.key)
    if (position === undefined) return null
    return {
      role: 'treeitem', 'aria-level': position.level, 'aria-setsize': position.setSize, 'aria-posinset': position.posInSet,
      tabindex: row.key === tabStopKey.value ? 0 : -1, ...(isExpandableRow(row) ? { 'aria-expanded': row.expanded } : {}),
    }
  }
  function trackTreeFocus(event: FocusEvent): void {
    const origin = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-tree-key]') : null
    if (origin?.dataset.treeKey !== undefined) activeTreeKey.value = origin.dataset.treeKey
  }

  function rowIndent(row: ExplorerTreeRow): string | undefined {
    return row.kind === 'section' ? undefined : `${EXPLORER_TREE_INSET_PX + row.depth * EXPLORER_TREE_INDENT_PX}px`
  }
  function onTreeScroll(event: Event): void {
    virtualizer.onScroll(event)
    if (event.target instanceof HTMLElement) treeScrollTop.value = event.target.scrollTop
    rememberScroll()
    overflowCue.update()
  }
  function scrollTreeTo(topPx: number): void {
    const element = scrollElement.value
    if (element === null) return
    element.scrollTop = Math.max(0, topPx)
    element.dispatchEvent(new Event('scroll'))
  }
  function rowIndex(key: string): number {
    return rows.value.findIndex(row => row.key === key)
  }
  function revealRow(key: string): void {
    const element = scrollElement.value
    const index = rowIndex(key)
    if (element === null || index < 0) return
    const top = index * EXPLORER_REF_ROW_HEIGHT_PX
    const covered = rows.value[index]?.kind === 'section' ? 0 : EXPLORER_REF_ROW_HEIGHT_PX
    if (top - covered < element.scrollTop) scrollTreeTo(top - covered)
    else if (top + EXPLORER_REF_ROW_HEIGHT_PX > element.scrollTop + element.clientHeight) {
      scrollTreeTo(top + EXPLORER_REF_ROW_HEIGHT_PX - element.clientHeight)
    }
  }
  function focusRow(key: string): void {
    const mounted = [...(scrollElement.value?.querySelectorAll<HTMLElement>('[data-tree-key]') ?? [])].find(row => row.dataset.treeKey === key)
    if (mounted === undefined) return
    const target = mounted.querySelector<HTMLElement>('[data-tree-focus]:not(:disabled)') ?? mounted
    target.focus()
  }
  function toggleRow(key: string): void {
    const row = rows.value[rowIndex(key)]
    if (row !== undefined && isExpandableRow(row)) setExpanded(key, !row.expanded)
  }
  async function toggleStickySection(key: string): Promise<void> {
    toggleRow(key)
    await nextTick()
    scrollTreeTo(rowIndex(key) * EXPLORER_REF_ROW_HEIGHT_PX)
  }
  async function navigateTree(event: KeyboardEvent): Promise<void> {
    if (!(EXPLORER_TREE_KEYS as readonly string[]).includes(event.key)) return
    const origin = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-tree-key]') : null
    const originKey = origin?.dataset.treeKey
    if (originKey === undefined) return
    const target = explorerTreeKeyTarget(rows.value, originKey, event.key)
    if (target === null) return
    event.preventDefault()
    if (target.kind === 'toggle') toggleRow(target.key)
    else revealRow(target.key)
    await nextTick()
    focusRow(target.key)
  }
  function filterInput(): void {
    scrollTreeTo(0)
  }

  function rememberScroll(): void {
    if (pendingScroll !== null || workspace.activeTabId === null || scrollElement.value === null) return
    workspace.rememberExplorerScroll(workspace.activeTabId, scrollElement.value.scrollTop)
  }
  function cancelScrollRestore(): void {
    pendingScroll = null
    rememberScroll()
  }
  async function restoreExplorerScroll(): Promise<void> {
    const pending = pendingScroll
    if (pending === null) return
    await nextTick()
    if (pendingScroll !== pending || workspace.activeTabId !== pending.owner || props.collapsed) return
    if (!['ready', 'error'].includes(props.submoduleState) || !['ready', 'error'].includes(context.worktreeLoadState())) return
    if (scrollElement.value === null) return
    scrollElement.value.scrollTop = pending.offset
    treeScrollTop.value = scrollElement.value.scrollTop
    pendingScroll = null
  }
  watch(() => workspace.activeTabId, owner => {
    pendingScroll = owner === null ? null : { owner, offset: workspace.explorerScrollFor(owner) }
    void restoreExplorerScroll()
  }, { immediate: true, flush: 'sync' })
  watch(() => [props.submoduleState, context.worktreeLoadState(), props.collapsed], () => {
    void restoreExplorerScroll()
  }, { flush: 'post' })

  function openSection(id: ExplorerSectionId): void {
    const key = explorerSectionKey(id)
    setExpanded(key, true)
    pendingScroll = null
    pendingSectionReveal.value = key
    if (props.collapsed) toggleCollapsed()
  }
  watch(() => [props.collapsed, pendingSectionReveal.value] as const, async ([collapsed, key]) => {
    if (collapsed || key === null) return
    pendingSectionReveal.value = null
    await nextTick()
    scrollTreeTo(rowIndex(key) * EXPLORER_REF_ROW_HEIGHT_PX)
  }, { flush: 'post' })

  return { scrollBody, scrollElement, visibleRows, range, totalHeightPx, overflowCue, sticky,
    treeItem, trackTreeFocus, rowIndent, onTreeScroll, toggleRow, toggleStickySection,
    navigateTree, filterInput, cancelScrollRestore, openSection }
}
