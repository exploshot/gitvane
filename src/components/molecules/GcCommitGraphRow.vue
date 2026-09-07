<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, useAttrs, useId, watch } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcContextMenu from '@/components/atoms/GcContextMenu.vue'
import GcRefChip from '@/components/atoms/GcRefChip.vue'
import GcGraphRefMenu from '@/components/organisms/GcGraphRefMenu.vue'
import { graphGridTemplate } from '@/composables/useGraphColumns'
import { graphRefEntries, graphRefIdentity } from '@/composables/useGraphRefMenu'
import type { GraphRefAnchor, GraphRefEntry, GraphRefRequest, GraphRefViewport, GraphRefWorktree } from '@/composables/useGraphRefMenu'
import { refLabel, refTone } from '@/composables/useRefTone'
import { relativeShort } from '@/composables/useRelativeTime'
import { signatureLabel } from '@/composables/useSignature'
import { COMMIT_GRAPH_SHORT_SHA_LENGTH, COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
import { COMMIT_ROW_SELECT_ATTRIBUTE, GRAPH_REF_MENU_ATTRIBUTE, GRAPH_REF_MENU_COPY, GRAPH_REF_MENU_GEOMETRY, GRAPH_REF_MENU_KEYS, GRAPH_REF_MENU_TRIGGER_ATTRIBUTE } from '@/constants/graphRefMenu'
import { GRAPH_COLUMN_DEFAULTS, GRAPH_COLUMN_IDS, GRAPH_REF_PREVIEW_LIMIT, GRAPH_WORKSPACE_COPY } from '@/constants/graphWorkspace'
import type { GraphColumnWidths } from '@/constants/graphWorkspace'
import type { BranchRef, CommitNode } from '@/types/generated/bindings'

defineOptions({ inheritAttrs: false })

const props = withDefaults(defineProps<{
  commit: CommitNode; refs: readonly BranchRef[]; selected: boolean; now: number; widths?: GraphColumnWidths
  worktreePaths?: readonly string[]; worktreeBranches?: readonly GraphRefWorktree[]; repositoryKey?: string | null
  contextKey?: string | null; activeRefSha?: string | null
  refActionPending?: boolean; refActionError?: string | null
}>(), {
  widths: () => ({ ...GRAPH_COLUMN_DEFAULTS }), worktreePaths: () => [], worktreeBranches: () => [],
  repositoryKey: null, contextKey: null, refActionPending: false, refActionError: null,
})
const emit = defineEmits<{
  select: [sha: string]; refMenuOpen: [sha: string]; switchRef: [request: GraphRefRequest]; openRefWorktree: [request: GraphRefRequest]
}>()

const attrs = useAttrs()
const rootAttrs = () => ({ class: attrs.class, style: attrs.style })
const selectionAttrs = () => Object.fromEntries(
  Object.entries(attrs).filter(([key]) => key !== 'class' && key !== 'style'),
)
const triggerTabindex = () => typeof attrs.tabindex === 'string' || typeof attrs.tabindex === 'number' ? attrs.tabindex : -1
const selectionTemplate = computed(() => GRAPH_COLUMN_IDS.slice(1).map((column) => `${props.widths[column]}px`).join(' '))

const author = computed(() => signatureLabel(props.commit.author))
const when = computed(() => relativeShort(props.commit.author.timestamp, props.now))
const shortSha = computed(() => props.commit.sha.slice(0, COMMIT_GRAPH_SHORT_SHA_LENGTH))
const labels = computed(() => props.refs.map(refLabel).join(', '))
const entries = computed(() => graphRefEntries(props.refs, props.commit.sha, props.worktreeBranches, props.repositoryKey))
const identity = computed(() => JSON.stringify([props.contextKey, graphRefIdentity(props.repositoryKey, props.commit.sha, props.refs), props.worktreeBranches.map(tree => [tree.path, tree.branchName])]))

const menuId = `graph-ref-menu-${useId()}`
const menuRef = ref<InstanceType<typeof GcGraphRefMenu> | null>(null)
const triggerRef = ref<HTMLButtonElement | null>(null)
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
  if (target instanceof Node && triggerRef.value?.contains(target) === true) return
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
  const trigger = triggerRef.value
  if (trigger === null || !trigger.isConnected) return
  hoverBlocked.value = true
  trigger.focus()
}

function dismiss(): void { closeMenu() }

function openMenu(pin: boolean): void {
  clearOpenTimer()
  clearCloseTimer()
  const trigger = triggerRef.value
  if (trigger === null || entries.value.length === 0) return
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

function commitActions() {
  const unavailableMutation = 'Commit history mutation is not available from this menu yet.'
  const unavailableIntegration = 'Provider integration is not connected yet.'
  return [
    { id: 'select', label: 'Select commit' },
    { id: 'copy-sha', label: 'Copy commit SHA' },
    { id: 'separator-branch', label: '', separator: true },
    { id: 'pull', label: 'Pull (fast-forward if possible)', disabled: true, disabledReason: 'Pull is available from the repository command bar.' },
    { id: 'push', label: 'Push', disabled: true, disabledReason: 'Push is available from the repository command bar.' },
    { id: 'create-branch', label: 'Create branch here', disabled: true, disabledReason: unavailableMutation },
    { id: 'reset', label: 'Reset current branch to this commit', disabled: true, disabledReason: unavailableMutation },
    { id: 'separator-history', label: '', separator: true },
    { id: 'edit-message', label: 'Edit commit message', disabled: true, disabledReason: unavailableMutation },
    { id: 'revert', label: 'Revert commit', disabled: true, disabledReason: unavailableMutation, destructive: true },
    { id: 'drop', label: 'Drop commit', disabled: true, disabledReason: unavailableMutation, destructive: true },
    { id: 'move-down', label: 'Move commit down', disabled: true, disabledReason: unavailableMutation },
    { id: 'separator-review', label: '', separator: true },
    { id: 'pull-request', label: 'Start a pull request', disabled: true, disabledReason: unavailableIntegration },
    { id: 'explain', label: 'Explain Branch Changes (Preview)', disabled: true, disabledReason: 'AI review actions are not connected yet.' },
    { id: 'separator-view', label: '', separator: true },
    { id: 'compare', label: 'Compare commit against working directory', disabled: true, disabledReason: 'Commit comparison is not available from this menu yet.' },
    { id: 'tag', label: 'Create tag here', disabled: true, disabledReason: unavailableMutation },
    { id: 'annotated-tag', label: 'Create annotated tag here', disabled: true, disabledReason: unavailableMutation },
  ]
}

async function chooseCommitAction(action: string): Promise<void> {
  if (action === 'select') emit('select', props.commit.sha)
  else if (action === 'copy-sha') await navigator.clipboard.writeText(props.commit.sha)
}

function onTriggerClick(): void {
  if (menuOpen.value && pinned.value) { closeMenu(true); return }
  openMenu(true)
}

async function onTriggerKeydown(event: KeyboardEvent): Promise<void> {
  if (event.key !== GRAPH_REF_MENU_KEYS.open) return
  event.preventDefault()
  event.stopPropagation()
  openMenu(true)
  await nextTick()
  await menuRef.value?.focusFirst()
}

function onAct(entry: GraphRefEntry): void {
  const request: GraphRefRequest = {
    repositoryKey: props.repositoryKey, contextKey: props.contextKey, sha: props.commit.sha, fullName: entry.fullName, worktreePath: entry.worktreePath,
  }
  if (entry.action === 'switch') emit('switchRef', request)
  else if (entry.action === 'openWorktree') emit('openRefWorktree', request)
}

watch(identity, () => closeMenu())
watch(() => props.activeRefSha, sha => { if (sha !== undefined && sha !== props.commit.sha) closeMenu() })
onBeforeUnmount(() => { clearOpenTimer(); clearCloseTimer(); removeListeners() })
</script>

<template>
  <GcContextMenu :actions="commitActions()" @select="chooseCommitAction">
  <div v-bind="rootAttrs()" data-commit-row :data-commit-sha="commit.sha" :data-selected="selected" @click="onRowClick" :class="selected ? 'bg-acbg' : 'hover:bg-elev'"
    class="grid items-center border-b border-bd2 text-gc-12"
    :style="{ gridTemplateColumns: graphGridTemplate(widths), height: `${COMMIT_ROW_HEIGHT_PX}px` }">
    <span data-ref-column :title="labels" class="flex min-w-0 items-center gap-gc-4 overflow-hidden whitespace-nowrap px-gc-8">
      <span v-if="worktreePaths.length > 0" :title="worktreePaths.join(', ')" data-worktree-marker class="shrink-0 text-teal"><GcIcon name="worktree" size="tiny" /></span>
      <button v-if="entries.length > 0" ref="triggerRef" type="button" :[GRAPH_REF_MENU_TRIGGER_ATTRIBUTE]="commit.sha"
        :tabindex="triggerTabindex()" aria-haspopup="dialog" :aria-expanded="menuOpen" :aria-controls="menuOpen ? menuId : undefined"
        :aria-label="GRAPH_REF_MENU_COPY.trigger(entries.length)"
        class="flex min-w-0 items-center gap-gc-4 overflow-hidden rounded-gc-4 focus-visible:outline focus-visible:outline-ac"
        @click="onTriggerClick" @keydown="onTriggerKeydown" @focus="onTriggerFocus" @blur="hoverBlocked = false" @mouseenter="onTriggerEnter" @mouseleave="onTriggerLeave">
        <span v-for="branch in refs.slice(0, GRAPH_REF_PREVIEW_LIMIT)" :key="branch.fullName" class="min-w-0 overflow-hidden"><GcRefChip :label="refLabel(branch)" :tone="refTone(branch)" /></span>
        <span v-if="refs.length > GRAPH_REF_PREVIEW_LIMIT" class="shrink-0 text-gc-10 text-tx2">{{ GRAPH_WORKSPACE_COPY.additionalRefs(refs.length - GRAPH_REF_PREVIEW_LIMIT) }}</span>
      </button>
    </span>
    <button v-bind="selectionAttrs()" type="button" :[COMMIT_ROW_SELECT_ATTRIBUTE]="commit.sha"
      class="col-start-2 -col-end-1 grid h-full items-center text-left focus-visible:outline focus-visible:outline-ac"
      :style="{ gridTemplateColumns: selectionTemplate }" @click="emit('select', commit.sha)">
      <span aria-hidden="true" />
      <span :title="commit.summary" :class="selected ? 'font-semibold' : ''" class="min-w-0 truncate px-gc-8 text-tx">{{ commit.summary }}</span>
      <span :title="author" class="min-w-0 truncate px-gc-8 text-gc-11 text-tx2">{{ author }}</span>
      <span class="min-w-0 truncate px-gc-8 text-gc-11 text-tx3">{{ when }}</span>
      <span :title="commit.sha" :class="selected ? 'text-ac2' : 'text-tx3'" class="min-w-0 truncate px-gc-8 font-mono text-gc-10_5">{{ shortSha }}</span>
    </button>
    <GcGraphRefMenu v-if="menuOpen" ref="menuRef" :entries="entries" :anchor="anchor" :viewport="viewport"
      :pending="refActionPending" :error="refActionError" :menu-id="menuId"
      @act="onAct" @hover-enter="clearCloseTimer" @hover-leave="scheduleClose" />
  </div>
  </GcContextMenu>
</template>
