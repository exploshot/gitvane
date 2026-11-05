<script setup lang="ts">
import { shortOid } from '@/constants/oid'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { computed, nextTick, onBeforeUnmount, ref, useAttrs, useId, watch } from 'vue'
import { getActivePinia } from 'pinia'

import GcIssueText from '@/components/molecules/GcIssueText.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcContextMenu from '@/components/molecules/GcContextMenu.vue'
import GcRefChip from '@/components/atoms/GcRefChip.vue'
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import GcGraphRefMenu from '@/components/molecules/GcGraphRefMenu.vue'
import { graphGridTemplate } from '@/composables/useGraphColumns'
import { useContextTargetState } from '@/composables/useContextTargetState'
import { graphRefEntries, graphRefIdentity } from '@/composables/useGraphRefMenu'
import type { GraphRefAnchor, GraphRefEntry, GraphRefRequest, GraphRefViewport, GraphRefWorktree } from '@/composables/useGraphRefMenu'
import { refLabel, refTone, shortRefLabel } from '@/composables/useRefTone'
import { relativeShort } from '@/composables/useRelativeTime'
import { useInteractiveRebaseAvailability } from '@/composables/useInteractiveRebaseAvailability'
import { useStartPullRequest } from '@/composables/useStartPullRequest'
import { signatureLabel } from '@/composables/useSignature'
import { COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
import { COMMIT_ACTION_IDS, isEmittedCommitAction } from '@/constants/commitActions'
import type { CommitActionRequest } from '@/constants/commitActions'
import { CHERRY_PICK_COPY, CHERRY_PICK_MAX_PARENT_COUNT } from '@/constants/cherryPick'
import { ROOT_COMMIT_PARENT_COUNT } from '@/constants/historyActions'
import { COMMIT_HOVER_KEYS, commitHovercardId } from '@/constants/commitHover'
import { COMMIT_DETAILS_SHORTCUT, matchesKeyboardShortcut } from '@/constants/keyboardShortcuts'
import { CONTEXT_MENU_COPY, conditionalItem, menuItem, menuSeparator } from '@/constants/contextMenu'
import type { ContextMenuAction } from '@/constants/contextMenu'
import { COMMIT_ROW_COPY, COMMIT_ROW_KEYS } from '@/constants/commitGraphRow'
import { BRANCH_DRAG_MARKER, BRANCH_DRAG_MIME } from '@/constants/branchIntegration'
import { COMMIT_ROW_SELECT_ATTRIBUTE, GRAPH_REF_MENU_ATTRIBUTE, GRAPH_REF_MENU_COPY, GRAPH_REF_MENU_GEOMETRY, GRAPH_REF_MENU_KEYS, GRAPH_REF_MENU_TRIGGER_ATTRIBUTE } from '@/constants/graphRefMenu'
import { GRAPH_COLUMN_DEFAULTS, GRAPH_COLUMN_IDS, GRAPH_REF_PREVIEW_LIMIT, GRAPH_WORKSPACE_COPY } from '@/constants/graphWorkspace'
import type { GraphColumnWidths } from '@/constants/graphWorkspace'
import type { BranchRef, CommitNode } from '@/types/generated/bindings'
import { useBranchIntegrationStore } from '@/stores/branchIntegration'

defineOptions({ inheritAttrs: false })

const props = withDefaults(defineProps<{
  commit: CommitNode; refs: readonly BranchRef[]; selected: boolean; current?: boolean; selectionMember?: boolean; now: number; widths?: GraphColumnWidths
  worktreePaths?: readonly string[]; worktreeBranches?: readonly GraphRefWorktree[]; repositoryKey?: string | null
  contextKey?: string | null; activeRefSha?: string | null; pinnedRef?: string | null
  dimmed?: boolean; highlighted?: boolean; hoverOrigin?: boolean; reorderModifierHeld?: boolean
  refActionPending?: boolean; refActionError?: string | null; commitCardOpen?: boolean
}>(), {
  widths: () => ({ ...GRAPH_COLUMN_DEFAULTS }), worktreePaths: () => [], worktreeBranches: () => [],
  repositoryKey: null, contextKey: null, pinnedRef: null, current: undefined, refActionPending: false, refActionError: null,
})
const emit = defineEmits<{
  hover: [sha: string | null]; select: [sha: string]; refMenuOpen: [sha: string]; switchRef: [request: GraphRefRequest]; openRefWorktree: [request: GraphRefRequest]
  commitAction: [request: CommitActionRequest]; commitHover: [anchor: HTMLElement | null, pointer: boolean]; commitCardFocus: [anchor: HTMLElement]
}>()
const isCurrent = computed(() => props.current ?? props.selected)
const integration = getActivePinia() === undefined ? null : useBranchIntegrationStore()

function startBranchDrag(branch: BranchRef, event: DragEvent): void {
  if (branch.kind !== 'localBranch' || integration === null) { event.preventDefault(); return }
  event.stopPropagation()
  event.dataTransfer?.setData(BRANCH_DRAG_MIME, BRANCH_DRAG_MARKER)
  if (event.dataTransfer) event.dataTransfer.effectAllowed = 'move'
  void integration.start(branch)
}

function overBranch(branch: BranchRef, event: DragEvent): void {
  if (integration === null || integration.candidate(branch.fullName) === null) return
  event.preventDefault()
  event.stopPropagation()
}

function dropBranch(branch: BranchRef, event: DragEvent): void {
  if (integration === null || integration.candidate(branch.fullName) === null) return
  event.preventDefault()
  event.stopPropagation()
  void integration?.drop(branch.fullName)
}

const issueText = ref<InstanceType<typeof GcIssueText> | null>(null)
const attrs = useAttrs()
const rootAttrs = () => ({ class: attrs.class, style: attrs.style, 'aria-rowindex': attrs['aria-rowindex'] })
const selectionAttrs = () => Object.fromEntries(
  Object.entries(attrs).filter(([key]) => key !== 'class' && key !== 'style' && key !== 'title' && key !== 'aria-rowindex'),
)
const selectButton = ref<InstanceType<typeof GcButton> | null>(null)
const selectionTemplate = computed(() => GRAPH_COLUMN_IDS.slice(1).map((column) => `${props.widths[column]}px`).join(' '))

const author = computed(() => signatureLabel(props.commit.author))
const when = computed(() => relativeShort(props.commit.author.timestamp, props.now))
const shortSha = computed(() => shortOid(props.commit.sha, 'compact'))
const labels = computed(() => props.refs.map(refLabel).join(', '))
const accessibleName = computed(() => COMMIT_ROW_COPY.name([
  props.commit.summary,
  ...(props.refs.length > 0 ? [COMMIT_ROW_COPY.refs(labels.value)] : []),
  COMMIT_ROW_COPY.author(author.value), when.value, COMMIT_ROW_COPY.commit(shortSha.value),
]))
const previewRefs = computed(() => {
  const names = new Set(props.worktreeBranches.filter(tree => props.worktreePaths.includes(tree.path)).map(tree => tree.branchName))
  const linked = props.refs.find(branch => branch.kind === 'localBranch' && names.has(branch.name))
  return linked === undefined ? props.refs : [linked, ...props.refs.filter(branch => branch !== linked)]
})
const visibleRefs = computed(() => previewRefs.value.slice(0, GRAPH_REF_PREVIEW_LIMIT))
const hiddenRefs = computed(() => previewRefs.value.slice(GRAPH_REF_PREVIEW_LIMIT))
const worktreePathsByBranch = computed(() => new Map<string, string[]>(props.refs.map(branch => [branch.fullName,
  props.worktreeBranches.filter(tree => props.worktreePaths.includes(tree.path) && branch.kind === 'localBranch' && tree.branchName === branch.name).map(tree => tree.path),
] as const)))
const unlinkedWorktreePaths = computed(() => {
  const linked = new Set(visibleRefs.value.flatMap(branch => worktreePathsByBranch.value.get(branch.fullName) ?? []))
  return props.worktreePaths.filter(path => !linked.has(path))
})
const entries = computed(() => graphRefEntries(props.refs, props.commit.sha, props.worktreeBranches, props.repositoryKey))
const identity = computed(() => JSON.stringify([props.contextKey, graphRefIdentity(props.repositoryKey, props.commit.sha, props.refs), props.worktreeBranches.map(tree => [tree.path, tree.branchName])]))

const menuId = `graph-ref-menu-${useId()}`
const menuRef = ref<InstanceType<typeof GcGraphRefMenu> | null>(null)
const triggerRef = ref<InstanceType<typeof GcButton> | null>(null)
const menuOpen = ref(false)
const pinned = ref(false)
const hoverBlocked = ref(false)
const anchor = ref<GraphRefAnchor>({ left: 0, top: 0, bottom: 0, width: 0 })
const viewport = ref<GraphRefViewport>({ width: 0, height: 0 })
let openTimer: ReturnType<typeof setTimeout> | null = null
let closeTimer: ReturnType<typeof setTimeout> | null = null

function clearOpenTimer(): void {
  if (openTimer === null) return
  clearTimeout(openTimer)
  openTimer = null
}

function clearCloseTimer(): void {
  if (closeTimer === null) return
  clearTimeout(closeTimer)
  closeTimer = null
}

function menuContains(target: EventTarget | null): boolean {
  const element = target instanceof Element ? target : null
  return element?.closest(`[${GRAPH_REF_MENU_ATTRIBUTE}]`)?.id === menuId
}

function onOutsidePointer(event: Event): void {
  if (menuContains(event.target)) return
  const target = event.target
  if (target instanceof Node && triggerRef.value?.element?.contains(target) === true) return
  closeMenu()
}

function onDocumentKeydown(event: KeyboardEvent): void {
  if (event.key !== GRAPH_REF_MENU_KEYS.dismiss) return
  event.preventDefault()
  closeMenu(true)
}

function onDocumentScroll(event: Event): void {
  if (menuContains(event.target)) return
  closeMenu()
}

function removeListeners(): void {
  document.removeEventListener('pointerdown', onOutsidePointer)
  document.removeEventListener('focusin', onOutsidePointer)
  document.removeEventListener('keydown', onDocumentKeydown)
  document.removeEventListener('scroll', onDocumentScroll, true)
  window.removeEventListener('resize', dismiss)
}

function closeMenu(restore = false): void {
  clearOpenTimer()
  clearCloseTimer()
  const wasOpen = menuOpen.value
  menuOpen.value = false
  pinned.value = false
  removeListeners()
  if (!restore || !wasOpen) return
  const trigger = triggerRef.value?.element
  if (trigger === null || trigger === undefined || !trigger.isConnected) return
  hoverBlocked.value = true
  trigger.focus()
}

function dismiss(): void { closeMenu() }

function openMenu(pin: boolean): void {
  clearOpenTimer()
  clearCloseTimer()
  const trigger = triggerRef.value?.element
  if (trigger === null || trigger === undefined || entries.value.length === 0) return
  const bounds = trigger.getBoundingClientRect()
  anchor.value = { left: bounds.left, top: bounds.top, bottom: bounds.bottom, width: bounds.width }
  viewport.value = { width: window.innerWidth, height: window.innerHeight }
  if (pin) pinned.value = true
  if (menuOpen.value) return
  emit('refMenuOpen', props.commit.sha)
  menuOpen.value = true
  document.addEventListener('pointerdown', onOutsidePointer)
  document.addEventListener('focusin', onOutsidePointer)
  document.addEventListener('keydown', onDocumentKeydown)
  document.addEventListener('scroll', onDocumentScroll, true)
  window.addEventListener('resize', dismiss)
}

function scheduleClose(): void {
  if (!menuOpen.value || pinned.value || menuContains(document.activeElement)) return
  clearCloseTimer()
  closeTimer = setTimeout(() => { closeTimer = null; closeMenu() }, GRAPH_REF_MENU_GEOMETRY.closeDelayMs)
}

function onTriggerEnter(): void {
  clearCloseTimer()
  if (hoverBlocked.value || menuOpen.value || openTimer !== null) return
  openTimer = setTimeout(() => { openTimer = null; openMenu(false) }, GRAPH_REF_MENU_GEOMETRY.openDelayMs)
}

function onTriggerLeave(): void {
  hoverBlocked.value = false
  clearOpenTimer()
  scheduleClose()
}

function onTriggerFocus(): void {
  if (!hoverBlocked.value) openMenu(false)
}

function onRowClick(event: MouseEvent): void {
  if (event.target instanceof Element && event.target.closest('button') !== null) return
  emit('select', props.commit.sha)
}

function onCommitEnter(event: Event): void {
  if (event.currentTarget instanceof HTMLElement) emit('commitHover', event.currentTarget, event.type === 'mouseenter')
}
function onCommitCardKeydown(event: KeyboardEvent): void {
  const next = triggerRef.value ?? issueText.value?.firstPill()
  if (event.key === COMMIT_ROW_KEYS.focusRefs && next != null && !event.altKey) {
    event.preventDefault()
    event.stopPropagation()
    next.focus()
    return
  }
  if (!matchesKeyboardShortcut(event, COMMIT_DETAILS_SHORTCUT) || !(event.currentTarget instanceof HTMLElement)) return
  event.preventDefault()
  event.stopPropagation()
  emit('commitCardFocus', event.currentTarget)
}

const { labels: menuLabels, unavailable } = CONTEXT_MENU_COPY
const primaryRef = computed(() => props.refs[0] ?? null)
const startPullRequest = useStartPullRequest(computed<BranchRef | null>(() =>
  props.refs.find(branch => branch.kind === 'remoteBranch') ?? primaryRef.value))
const rebaseAvailability = useInteractiveRebaseAvailability(computed(() => props.commit.sha))
const pinnedHere = computed(() => primaryRef.value !== null && primaryRef.value.fullName === props.pinnedRef)
const targetState = useContextTargetState(
  computed(() => props.commit.sha), computed(() => null), computed(() => props.repositoryKey),
)

function commitActions(): ContextMenuAction[] {
  const revertable = props.commit.parents.length > ROOT_COMMIT_PARENT_COUNT
  return [
    menuItem(COMMIT_ACTION_IDS.select, menuLabels.selectCommit),
    menuItem(COMMIT_ACTION_IDS.copySha, menuLabels.copyCommitSha),
    menuSeparator('separator-branch'),
    menuItem(COMMIT_ACTION_IDS.createBranch, menuLabels.createBranchHere),
    menuItem(COMMIT_ACTION_IDS.checkoutCommit, menuLabels.checkoutCommit),
    menuItem(COMMIT_ACTION_IDS.createWorktree, menuLabels.createWorktreeFromCommit),
    menuItem(COMMIT_ACTION_IDS.resetSoft, menuLabels.resetCurrentBranchSoft),
    menuItem(COMMIT_ACTION_IDS.resetMixed, menuLabels.resetCurrentBranchMixed),
    menuItem(COMMIT_ACTION_IDS.resetHard, menuLabels.resetCurrentBranchHard, true),
    menuSeparator('separator-history'),
    conditionalItem(targetState.rewriteReason.value === null, COMMIT_ACTION_IDS.editMessage,
      menuLabels.editCommitMessage, targetState.rewriteReason.value ?? unavailable.targetUnavailable),
    conditionalItem(props.commit.parents.length <= CHERRY_PICK_MAX_PARENT_COUNT, COMMIT_ACTION_IDS.cherryPick,
      menuLabels.cherryPick, CHERRY_PICK_COPY.mergeUnsupported),
    conditionalItem(revertable, COMMIT_ACTION_IDS.revert, menuLabels.revertCommit, unavailable.revertRootCommit, true),
    conditionalItem(targetState.rewriteReason.value === null, COMMIT_ACTION_IDS.drop,
      menuLabels.dropCommit, targetState.rewriteReason.value ?? unavailable.targetUnavailable, true),
    conditionalItem(targetState.moveDownReason.value === null, COMMIT_ACTION_IDS.moveDown,
      menuLabels.moveCommitDown, targetState.moveDownReason.value ?? unavailable.targetUnavailable),
    conditionalItem(rebaseAvailability.reason.value === null, COMMIT_ACTION_IDS.rebaseInteractive,
      menuLabels.rebaseInteractiveFromHere, rebaseAvailability.reason.value ?? unavailable.rebaseChecking),
    menuItem(COMMIT_ACTION_IDS.applyPatch, menuLabels.applyPatch),
    menuItem(COMMIT_ACTION_IDS.createPatch, menuLabels.createPatchFromCommit),
    menuSeparator('separator-review'),
    conditionalItem(startPullRequest.reason.value === null, 'pull-request', menuLabels.startPullRequest,
      startPullRequest.reason.value ?? unavailable.remoteNotLinked),
    menuSeparator('separator-view'),
    menuItem(COMMIT_ACTION_IDS.compare, menuLabels.compareWithWorkingDirectory),
    conditionalItem(primaryRef.value !== null, COMMIT_ACTION_IDS.pin,
      pinnedHere.value ? menuLabels.unpinFromLeft : menuLabels.pinToLeft, unavailable.pinRequiresRef),
    menuItem(COMMIT_ACTION_IDS.tag, menuLabels.createTag),
    menuItem(COMMIT_ACTION_IDS.annotatedTag, menuLabels.createAnnotatedTag),
  ]
}

async function chooseCommitAction(action: string): Promise<void> {
  if (action === 'pull-request') { await startPullRequest.open(); return }
  if (action === COMMIT_ACTION_IDS.select) { emit('select', props.commit.sha); return }
  if (action === COMMIT_ACTION_IDS.copySha) { await navigator.clipboard.writeText(props.commit.sha); return }
  if ((action === COMMIT_ACTION_IDS.editMessage || action === COMMIT_ACTION_IDS.drop)
    && targetState.rewriteReason.value !== null) return
  if (action === COMMIT_ACTION_IDS.rebaseInteractive && rebaseAvailability.reason.value !== null) return
  if (action === COMMIT_ACTION_IDS.moveDown && targetState.moveDownReason.value !== null) return
  if (action === COMMIT_ACTION_IDS.cherryPick && props.commit.parents.length > CHERRY_PICK_MAX_PARENT_COUNT) return
  if (!isEmittedCommitAction(action)) return
  emit('commitAction', {
    repositoryKey: props.repositoryKey, contextKey: props.contextKey, sha: props.commit.sha,
    fullName: primaryRef.value?.fullName ?? null, action,
  })
}

function onTriggerClick(): void {
  if (menuOpen.value && pinned.value) { closeMenu(true); return }
  openMenu(true)
}

async function onTriggerKeydown(event: KeyboardEvent): Promise<void> {
  if (event.key === COMMIT_ROW_KEYS.focusCommit) {
    event.preventDefault()
    event.stopPropagation()
    selectButton.value?.focus()
    return
  }
  const pill = issueText.value?.firstPill()
  if (event.key === COMMIT_ROW_KEYS.focusRefs && pill != null) {
    event.preventDefault()
    event.stopPropagation()
    pill.focus()
    return
  }
  if (event.key !== GRAPH_REF_MENU_KEYS.open) return
  event.preventDefault()
  event.stopPropagation()
  openMenu(true)
  await nextTick()
  await menuRef.value?.focusFirst()
}

function onIssueKeydown(event: KeyboardEvent): void {
  if (event.key !== COMMIT_ROW_KEYS.focusCommit && event.key !== COMMIT_ROW_KEYS.focusRefs) return
  if (!(event.currentTarget instanceof HTMLElement) || !(event.target instanceof HTMLButtonElement)) return
  const pills = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('.issue-pill')]
  const index = pills.indexOf(event.target)
  if (index < 0) return
  const target = event.key === COMMIT_ROW_KEYS.focusRefs
    ? pills[index + 1]
    : index > 0 ? pills[index - 1] : triggerRef.value ?? selectButton.value
  if (target === undefined || target === null) return
  event.preventDefault()
  event.stopPropagation()
  target.focus()
}

function onAct(entry: GraphRefEntry): void {
  const request: GraphRefRequest = {
    repositoryKey: props.repositoryKey, contextKey: props.contextKey, sha: props.commit.sha, fullName: entry.fullName, worktreePath: entry.worktreePath,
  }
  if (entry.action === 'switch') emit('switchRef', request)
  else if (entry.action === 'openWorktree') emit('openRefWorktree', request)
}

watch(menuOpen, open => { if (open) { issueText.value?.dismiss(); emit('commitHover', null, false) } })
watch(identity, () => closeMenu())
watch(() => props.activeRefSha, sha => { if (sha !== undefined && sha !== props.commit.sha) closeMenu() })
onBeforeUnmount(() => { clearOpenTimer(); clearCloseTimer(); removeListeners() })
</script>

<template>
  <GcContextMenu v-bind="rootAttrs()" role="row" :aria-label="accessibleName" :aria-selected="selected" :data-hover-dimmed="dimmed" :data-hover-origin="hoverOrigin === true" data-commit-row :data-commit-sha="commit.sha" :data-selected="selected" :data-selection-member="selectionMember || undefined" :draggable="reorderModifierHeld"
    :actions="commitActions()" :label="commit.summary" :class="[selected ? 'bg-acbg' : highlighted ? 'bg-elev' : 'hover:bg-elev']"
    @open="startPullRequest.check(); targetState.inspect(); rebaseAvailability.check()" @close="startPullRequest.close(); targetState.clear(); rebaseAvailability.close()"
    class="commit-row graph-hover-row grid items-center border-b text-gc-12"
    :style="{ gridTemplateColumns: graphGridTemplate(widths), height: `${COMMIT_ROW_HEIGHT_PX}px` }"
    @mouseenter="emit('hover', commit.sha)" @mouseleave="emit('hover', null); issueText?.leave($event)" @click="onRowClick" @contextmenu="issueText?.dismiss()" @select="chooseCommitAction">
    <span role="gridcell" aria-colindex="1" data-ref-column @mouseenter="issueText?.dismiss()" @focusin="issueText?.dismiss()" :title="labels" class="flex min-w-0 items-center gap-gc-4 overflow-hidden whitespace-nowrap px-gc-8">
      <span v-if="unlinkedWorktreePaths.length > 0" :title="unlinkedWorktreePaths.join(', ')" data-worktree-marker class="shrink-0 text-teal"><GcIcon name="worktree" size="tiny" /></span>
      <GcButton unstyled v-if="entries.length > 0" ref="triggerRef" type="button" :[GRAPH_REF_MENU_TRIGGER_ATTRIBUTE]="commit.sha"
        tabindex="-1" aria-haspopup="dialog" :aria-expanded="menuOpen" :aria-controls="menuOpen ? menuId : undefined"
        :aria-label="GRAPH_REF_MENU_COPY.trigger(entries.length)"
        class="flex w-full min-w-0 items-center gap-gc-4 overflow-hidden rounded-gc-4 focus-visible:outline focus-visible:outline-ac"
        @click="onTriggerClick" @keydown="onTriggerKeydown" @focus="onTriggerFocus" @blur="hoverBlocked = false" @mouseenter="onTriggerEnter" @mouseleave="onTriggerLeave">
        <span v-for="branch in visibleRefs" :key="branch.fullName" class="min-w-0 flex-1 overflow-hidden"><GcRefChip :label="shortRefLabel(refLabel(branch))" :tone="refTone(branch)" :branch="branch" :valid-drop="integration?.validTarget(branch.fullName) === true" :worktree-title="worktreePathsByBranch.get(branch.fullName)?.join(', ') || undefined" @drag-start="startBranchDrag(branch, $event)" @drag-end="integration?.end()" @drag-over="overBranch(branch, $event)" @drop="dropBranch(branch, $event)" /></span>
        <GcStatusPill v-if="hiddenRefs.length > 0" data-ref-overflow :title="hiddenRefs.map(branch => branch.fullName).join('\n')" tone="neutral" :label="GRAPH_WORKSPACE_COPY.additionalRefs(hiddenRefs.length)" />
      </GcButton>
    </span>
    <span role="gridcell" aria-colindex="2" :aria-colspan="GRAPH_COLUMN_IDS.length - 1" class="row-start-1 col-start-2 -col-end-1 grid h-full min-w-0 items-center" :style="{ gridTemplateColumns: selectionTemplate }">
      <GcButton unstyled v-bind="selectionAttrs()" type="button" :[COMMIT_ROW_SELECT_ATTRIBUTE]="commit.sha"
        ref="selectButton" :aria-label="accessibleName" :aria-pressed="selected" :aria-current="isCurrent ? 'true' : undefined" aria-haspopup="dialog" :aria-expanded="commitCardOpen === true" :aria-controls="commitCardOpen ? commitHovercardId(commit.sha) : undefined" :aria-keyshortcuts="COMMIT_HOVER_KEYS.shortcut"
        @mouseenter="onCommitEnter" @focus="onCommitEnter" @mouseleave="emit('commitHover', null, true)" @blur="emit('commitHover', null, false)" @keydown="onCommitCardKeydown"
        class="row-start-1 col-start-1 -col-end-1 grid h-full w-full items-center text-left focus-visible:outline focus-visible:outline-ac"
        :style="{ gridTemplateColumns: selectionTemplate }" @click="emit('select', commit.sha)">
        <span aria-hidden="true" />
        <span aria-hidden="true" class="invisible min-w-0 truncate px-gc-8">{{ commit.summary }}</span>
        <span data-graph-column="author" :class="widths.author === 0 ? 'invisible overflow-hidden' : 'px-gc-8'" class="min-w-0 truncate text-gc-11 text-tx2">{{ author }}</span>
        <span data-graph-column="when" :class="widths.when === 0 ? 'invisible overflow-hidden' : 'px-gc-8'" class="min-w-0 truncate text-gc-11 text-tx3">{{ when }}</span>
        <span data-graph-column="sha" :class="[selected ? 'text-ac2' : 'text-tx3', widths.sha === 0 ? 'invisible overflow-hidden' : 'px-gc-8']" class="min-w-0 truncate font-mono text-gc-10_5"><GcOidToken :oid="commit.sha" mode="compact" /></span>
      </GcButton>
      <GcIssueText ref="issueText" :text="commit.summary" :pill-tabindex="-1" :class="selected ? 'font-semibold' : 'font-medium'" @keydown="onIssueKeydown"
        class="pointer-events-none relative z-10 col-start-2 row-start-1 min-w-0 truncate px-gc-8 text-gc-13 text-tx" />
    </span>
    <GcGraphRefMenu v-if="menuOpen" ref="menuRef" :entries="entries" :anchor="anchor" :viewport="viewport"
      :pending="refActionPending" :error="refActionError" :menu-id="menuId"
      @act="onAct" @hover-enter="clearCloseTimer(); emit('hover', commit.sha)" @hover-leave="scheduleClose(); emit('hover', null)" />
  </GcContextMenu>
</template>

<style scoped>
.commit-row { border-color: color-mix(in srgb, var(--gc-bd2) 45%, transparent); }
.commit-row[data-selected="true"] { box-shadow: inset var(--gc-size-2) 0 0 var(--gc-ac); }
.commit-row[data-selection-member="true"] { background-color: var(--gc-elev); }
</style>
