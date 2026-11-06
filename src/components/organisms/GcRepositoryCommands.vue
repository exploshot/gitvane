<script setup lang="ts">
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcCheckbox from '@/components/atoms/GcCheckbox.vue'
import GcSelect from '@/components/molecules/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { computed, nextTick, onBeforeUnmount, onMounted, ref, useId, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcMenuItem from '@/components/atoms/GcMenuItem.vue'
import GcSplitButton from '@/components/molecules/GcSplitButton.vue'
import GcPopover from '@/components/molecules/GcPopover.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import GcCommitComposer from '@/components/organisms/GcCommitComposer.vue'
import { useRepositoryCommands } from '@/composables/useRepositoryCommands'
import { registerRepositoryCommandAvailability, repositoryActionUnavailability, subscribeRepositoryPalette } from '@/composables/repositoryPaletteEvents'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { matchesKeyboardShortcut } from '@/constants/keyboardShortcuts'
import { REPOSITORY_HEADER_COPY as headerCopy } from '@/constants/repositoryHeader'
import { REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { REMEMBERED_RUN, REPOSITORY_COMMAND_COPY as copy, REPOSITORY_COMMAND_COMPACT_GROUPS, REPOSITORY_COMMAND_GROUPS, REPOSITORY_COMMAND_NETWORK_MENU_KINDS, REPOSITORY_COMMAND_PANEL, REPOSITORY_COMMAND_SHORTCUTS, REPOSITORY_REMEMBERED_COMMAND_KINDS, REPOSITORY_SPLIT_COMMAND_ICONS as icons } from '@/constants/repositoryCommands'
import type { RememberedCommandKind, RepositoryCommandKind } from '@/constants/repositoryCommands'
import type { PullPolicy } from '@/types/generated/bindings'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { defaultRemoteName } from '@/utils/defaultRemoteName'

const props = withDefaults(defineProps<{ inlineCommit?: boolean; compact?: boolean; locked?: boolean }>(), { inlineCommit: false, compact: false, locked: false })
const emit = defineEmits<{ focusCommit: []; rebaseInteractive: []; compareWithCurrent: [] }>()

const repository = useRepositoryStore()
const shell = useShellStore()
const actions = useRepositoryCommands()
const { pending, busy, error, remotes, remotesLoading, remotesLoaded, deletableBranches, pullOutcome, pullJob } = actions
const branchUnavailable = computed(() => repository.loadState === 'error' || repository.branchLoadError !== null)
const branchLabel = computed(() => branchUnavailable.value ? '' : repository.currentBranch?.name ?? copy.detached)
const remotesUnavailable = computed(() => repository.loadState === 'error' || repository.remoteEntriesError !== null || repository.branchLoadError !== null)
const active = ref<RepositoryCommandKind | null>(null)
const pendingAction = ref<typeof active.value>(null)
useBackgroundStatusTask({ kind: 'component-progress', active: () => remotesLoading.value,
  repoPath: () => repository.repoPath, subject: () => copy.loadingRemotes })
useBackgroundStatusTask({ kind: 'component-progress', active: () => pending.value && pendingAction.value === 'branch',
  repoPath: () => repository.repoPath, subject: () => copy.working })
const root = ref<HTMLElement | null>(null)
const panel = ref<HTMLElement | null>(null)
const trigger = ref<HTMLButtonElement | null>(null)
const panelId = `repository-command-${useId()}`
const panelLeft = ref(0)
const panelTop = ref(0)
const panelWidth = ref<number>(REPOSITORY_COMMAND_PANEL.width)
const panelHeight = ref(0)
const positioned = ref(false)
const panelStyle = computed(() => ({
  position: 'fixed' as const,
  left: `${panelLeft.value}px`, top: `${panelTop.value}px`, width: `${panelWidth.value}px`,
  maxHeight: `${panelHeight.value}px`, visibility: positioned.value ? 'visible' as const : 'hidden' as const,
}))
const branchName = ref('')
const startPoint = ref('')
const deleteTarget = ref('')
const deleteConfirmed = ref(false)
const remote = ref('')
const prune = ref(false)
const tags = ref(true)
const pullPolicy = ref<PullPolicy | ''>('')

defineExpose({ openBranch })

function close(restoreFocus = true): void {
  active.value = null
  if (restoreFocus && trigger.value?.isConnected) trigger.value.focus()
}
function positionPanel(): void {
  if (active.value === null) return
  const anchor = trigger.value?.getBoundingClientRect() ?? root.value?.getBoundingClientRect()
  if (anchor === undefined) return
  const { viewportMargin, gap, width, minimumHeight } = REPOSITORY_COMMAND_PANEL
  panelWidth.value = Math.max(0, Math.min(width, window.innerWidth - viewportMargin * 2))
  panelLeft.value = Math.max(viewportMargin, Math.min(anchor.left, window.innerWidth - panelWidth.value - viewportMargin))
  panelTop.value = Math.max(viewportMargin, Math.min(anchor.bottom + gap, window.innerHeight - minimumHeight - viewportMargin))
  panelHeight.value = Math.max(0, window.innerHeight - panelTop.value - viewportMargin)
  positioned.value = true
}
function onScroll(event: Event): void {
  if (event.target instanceof Node && panel.value?.contains(event.target)) return
  positionPanel()
}
function removeListeners(): void {
  document.removeEventListener('scroll', onScroll, true)
  window.removeEventListener('resize', positionPanel)
}
async function focusPanel(): Promise<void> {
  const kind = active.value
  await nextTick()
  if (active.value !== kind) return
  positionPanel()
  await nextTick()
  if (active.value !== kind) return
  const field = panel.value?.querySelector<HTMLElement>('input:not(:disabled), textarea:not(:disabled), select:not(:disabled)')
  const target = field ?? panel.value?.querySelector<HTMLElement>('button:not(:disabled)')
  target?.focus()
}
function anchorButton(kind: RepositoryCommandKind): HTMLButtonElement | null {
  const selector = kind === 'commit' || kind === 'branch' ? `[data-ui="repo.command.${kind}"]`
    : props.compact ? '[data-ui="repo.command.overflow"] button' : `[data-ui="repo.options.${kind}"]`
  return root.value?.querySelector<HTMLButtonElement>(selector) ?? null
}
async function openBranch(start: string): Promise<void> {
  if (props.locked || busy.value) return
  actions.clearFeedback()
  trigger.value = anchorButton('branch')
  active.value = 'branch'
  startPoint.value = start
  await focusPanel()
}
async function runCommand(kind: RememberedCommandKind): Promise<void> {
  if (props.locked || busy.value) return
  close(false)
  actions.clearFeedback()
  if (await actions.runRemembered(kind) === REMEMBERED_RUN.needsOptions) await toggle(kind, anchorButton(kind))
}
function onCommandClick(kind: RepositoryCommandKind, event: MouseEvent): void {
  void toggle(kind, event.currentTarget instanceof HTMLButtonElement ? event.currentTarget : null)
}
function openFromMenu(kind: RepositoryCommandKind): Promise<void> {
  if (active.value === kind) return focusPanel()
  return toggle(kind, anchorButton(kind))
}
function onCommandShortcut(event: KeyboardEvent): void {
  const entry = REPOSITORY_COMMAND_SHORTCUTS.find(candidate => matchesKeyboardShortcut(event, candidate.shortcut))
  if (entry === undefined) return
  event.preventDefault()
  if (commandDisabled(entry.kind)) return
  void openFromMenu(entry.kind)
}
async function openBranchSection(section: 'create' | 'delete'): Promise<void> {
  await openFromMenu('branch')
  if (section === 'delete' && active.value === 'branch') panel.value?.querySelector<HTMLElement>('.delete-branch select:not(:disabled)')?.focus()
}
function commandDisabled(kind: RepositoryCommandKind): boolean {
  return props.locked || repositoryActionUnavailability(shell, kind) !== null
}
async function toggle(kind: RepositoryCommandKind, anchor: HTMLButtonElement | null): Promise<void> {
  if (pending.value) {
    if (pendingAction.value !== kind) return
    if (active.value === kind) { close(); return }
    trigger.value = anchor
    active.value = kind
    await focusPanel()
    return
  }
  if (busy.value) return
  if (kind === 'commit' && props.inlineCommit) { actions.clearFeedback(); active.value = null; emit('focusCommit'); return }
  if (active.value === kind) { close(); return }
  actions.clearFeedback()
  trigger.value = anchor
  active.value = kind
  if (kind === 'pull') pullPolicy.value = ''
  if (kind === 'branch') startPoint.value = repository.selectedSha ?? repository.currentBranch?.targetSha ?? ''
  await focusPanel()
  if (active.value !== kind) return
  if (kind === 'fetch' || kind === 'pull' || kind === 'push') await prefillOptions(kind)
}
async function prefillOptions(kind: RememberedCommandKind): Promise<void> {
  const saved = await actions.loadOptions()
  if (active.value !== kind) return
  if (kind === 'pull') { pullPolicy.value = saved?.pullPolicy ?? ''; return }
  await actions.loadRemotes()
  if (active.value !== kind) return
  remote.value = defaultRemoteName(remotes.value, (kind === 'fetch' ? saved?.fetchRemote : saved?.pushRemote) ?? null) ?? ''
  if (kind === 'fetch') { prune.value = saved?.fetchPrune ?? false; tags.value = saved?.fetchTags ?? true }
}
async function submitPull(): Promise<void> {
  if (pullPolicy.value === '') return
  await actions.rememberOptions({ pullPolicy: pullPolicy.value })
  await actions.pull(pullPolicy.value)
}
async function submitRemote(): Promise<void> {
  if (active.value === 'fetch') {
    await actions.rememberOptions({ fetchRemote: remote.value, fetchPrune: prune.value, fetchTags: tags.value })
    await actions.fetch(remote.value, prune.value, tags.value)
    return
  }
  await actions.rememberOptions({ pushRemote: remote.value })
  await actions.push(remote.value)
}
async function createBranch(): Promise<void> { if (await actions.createBranch(branchName.value, startPoint.value)) branchName.value = '' }
async function deleteBranch(): Promise<void> {
  if (!deleteConfirmed.value) return
  if (await actions.deleteBranch(deleteTarget.value)) { deleteTarget.value = ''; deleteConfirmed.value = false }
}
watch(deleteTarget, () => { deleteConfirmed.value = false })
watch(pending, value => { pendingAction.value = value ? active.value : null }, { flush: 'sync' })
watch(() => props.locked, locked => { if (locked) close(false) }, { flush: 'sync' })
watch(active, value => {
  positioned.value = false
  removeListeners()
  if (value === null) return
  document.addEventListener('scroll', onScroll, true)
  window.addEventListener('resize', positionPanel)
}, { flush: 'sync' })
onMounted(() => window.addEventListener('keydown', onCommandShortcut))
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onCommandShortcut)
  removeListeners()
})
watch(() => [repository.repoPath, repository.activeTabId, repository.loadGeneration], () => {
  active.value = null
  branchName.value = ''; startPoint.value = ''; deleteTarget.value = ''; deleteConfirmed.value = false; remote.value = ''; pullPolicy.value = ''
}, { flush: 'sync' })
watch(() => repository.loadState !== 'ready'
  || repository.error !== null && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repository.error.code)
  || repository.refreshState === 'error' && repository.refreshError !== null
    && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repository.refreshError.code), unavailable => {
  if (unavailable) close(false)
}, { flush: 'sync' })
watch(() => shell.activeView, view => {
  if (view !== 'repository') close(false)
}, { flush: 'sync' })
let stopPalette: (() => void) | null = null
let stopAvailability: (() => void) | null = null
onMounted(() => {
  stopAvailability = registerRepositoryCommandAvailability(shell, kind => {
    if (props.locked) return 'unavailable'
    if (busy.value && !(pending.value && pendingAction.value === kind)) return 'busy'
    return null
  })
  stopPalette = subscribeRepositoryPalette((owner, kind) => {
    if (owner !== shell || kind === 'stash' || shell.activeView !== 'repository'
      || repository.repoPath === null || repository.loadState !== 'ready' || commandDisabled(kind)) return
    void openFromMenu(kind)
  })
})
onBeforeUnmount(() => {
  stopAvailability?.()
  stopAvailability = null
  stopPalette?.()
  stopPalette = null
})
</script>

<template>
  <div ref="root" data-ui="repo.commands" :data-busy="busy ? 'true' : undefined" class="repository-commands">
    <div v-for="group in compact ? REPOSITORY_COMMAND_COMPACT_GROUPS : REPOSITORY_COMMAND_GROUPS" :key="group.label" role="group" :aria-label="copy[group.label]" class="command-group">
      <template v-for="kind in group.commands" :key="kind">
        <GcTooltip v-slot="{ describedBy }" :text="copy[kind]">
          <GcButton v-if="kind === 'commit'" size="control" variant="quiet" type="button" data-ui="repo.command.commit" :aria-describedby="describedBy" :aria-expanded="active === kind"
            :aria-controls="active === kind ? panelId : undefined"
            :disabled="commandDisabled(kind)" @click="onCommandClick(kind, $event)">{{ copy[kind] }}</GcButton>
          <GcSplitButton v-else-if="kind === 'branch'" :label="copy.branch" :icon="icons.branch" :chevron-label="headerCopy.branchMenu"
            primary-ui="repo.command.branch" chevron-ui="repo.command.branch-menu" :described-by="describedBy"
            :disabled="commandDisabled('branch')" :chevron-disabled="locked" :primary-expanded="active === 'branch'" :controls="panelId"
            @primary="onCommandClick('branch', $event)">
            <template #menu>
              <GcMenuItem data-ui="repo.branch-menu.new" :disabled="commandDisabled('branch')" @click="openBranchSection('create')">{{ headerCopy.newBranch }}</GcMenuItem>
              <GcMenuItem data-ui="repo.branch-menu.rebase" @click="emit('rebaseInteractive')">{{ headerCopy.rebaseInteractive }}</GcMenuItem>
              <GcMenuItem data-ui="repo.branch-menu.compare" @click="emit('compareWithCurrent')">{{ headerCopy.compareWithCurrent }}</GcMenuItem>
              <div role="separator" />
              <GcMenuItem data-ui="repo.branch-menu.delete" data-destructive :disabled="commandDisabled('branch')" @click="openBranchSection('delete')">{{ headerCopy.deleteBranch }}</GcMenuItem>
            </template>
          </GcSplitButton>
          <GcSplitButton v-else :label="copy[kind]" :icon="icons[kind]" :chevron-label="copy.optionsOf(copy[kind])"
            :primary-ui="`repo.command.${kind}`" :chevron-ui="`repo.options.${kind}`" :described-by="describedBy"
            :disabled="commandDisabled(kind)" :chevron-disabled="commandDisabled(kind)" :chevron-expanded="active === kind" :controls="panelId"
            @primary="runCommand(kind)" @chevron="onCommandClick(kind, $event)" />
        </GcTooltip>
      </template>
    </div>
    <div v-if="compact" class="command-group" role="group" :aria-label="copy.networkCommands">
      <GcSplitButton :label="copy.fetch" :icon="icons.fetch" :chevron-label="copy.networkCommands" primary-ui="repo.command.fetch"
        chevron-ui="repo.command.overflow" :disabled="commandDisabled('fetch')" :chevron-disabled="locked" @primary="runCommand('fetch')">
        <template #menu>
          <GcMenuItem v-for="kind in REPOSITORY_COMMAND_NETWORK_MENU_KINDS" :key="kind" :data-ui="`repo.overflow.${kind}`" :disabled="commandDisabled(kind)" @click="runCommand(kind)">{{ copy[kind] }}</GcMenuItem>
          <div role="separator" />
          <GcMenuItem v-for="kind in REPOSITORY_REMEMBERED_COMMAND_KINDS" :key="kind" :data-ui="`repo.overflow.options.${kind}`" :disabled="commandDisabled(kind)" @click="openFromMenu(kind)">{{ copy.optionsOf(copy[kind]) }}</GcMenuItem>
        </template>
      </GcSplitButton>
    </div>
    <GcPopover v-if="active" inline :id="panelId" :anchor="trigger" :label="copy[active]" :aria-label="copy[active]" class="command-panel" :style="panelStyle" @element="panel = $event" @close="close(false)">
      <header><GcSectionHeader variant="panel" :title="copy[active]"><template #actions><GcButton size="control" variant="quiet" type="button" @click="close()">{{ copy.close }}</GcButton></template></GcSectionHeader></header>

      <GcCommitComposer v-if="active === 'commit'" />
      <template v-else-if="active === 'branch'">
        <form @submit.prevent="createBranch">
          <GcFormField required :label="copy.branchName"><GcTextInput v-model="branchName" required :disabled="pending" /></GcFormField>
          <GcFormField required :label="copy.startPoint"><GcTextInput v-model="startPoint" required :disabled="pending" /></GcFormField>
          <p>{{ copy.createHint }}</p>
          <GcButton size="sm" class="self-end" type="submit" :disabled="busy || !branchName.trim() || !startPoint.trim()">{{ copy.createBranch }}</GcButton>
        </form>
        <form class="delete-branch" @submit.prevent="deleteBranch">
          <GcFormField :label="copy.deleteBranch" :hint="copy.deleteWarning"><GcSelect v-model="deleteTarget" :disabled="pending"><option value="" disabled>{{ copy.chooseBranch }}</option><option v-for="branch in deletableBranches" :key="branch.fullName" :value="branch.name">{{ branch.name }}</option></GcSelect></GcFormField>
          <GcFormField class="checkbox" :label="copy.confirmDelete" inline><GcCheckbox v-model="deleteConfirmed" :label="copy.confirmDelete" :disabled="pending || !deleteTarget" /></GcFormField>
          <GcButton size="sm" class="self-end" type="submit" :disabled="busy || !deleteTarget || !deleteConfirmed">{{ copy.deleteBranch }}</GcButton>
        </form>
      </template>
      <form v-else-if="active === 'pull'" @submit.prevent="submitPull">
        <p>{{ copy.pullHint }}</p>
        <p>{{ copy.pullCurrent }}: {{ branchUnavailable ? '' : !repository.branchesLoaded ? '' : repository.currentBranch?.name ?? copy.pullDetached }}</p>
        <GcFormField required :label="copy.pullPolicy"><GcSelect v-model="pullPolicy" required :disabled="pending" data-ui="repo.pull.policy">
          <option value="" disabled>{{ copy.choosePullPolicy }}</option>
          <option value="fastForwardOnly">{{ copy.fastForwardOnly }}</option>
          <option value="merge">{{ copy.merge }}</option>
          <option value="rebase">{{ copy.rebase }}</option>
        </GcSelect></GcFormField>
        <p v-if="pullPolicy === 'rebase'">{{ copy.rebaseHint }}</p>
        <template v-if="pullOutcome">
          <p v-if="pullOutcome.upstreamRef">{{ copy.pullUpstream }}: {{ pullOutcome.upstreamRef }}</p>
          <p v-if="pullOutcome.previousOid">{{ copy.pullPrevious }}: <GcOidToken :oid="pullOutcome.previousOid" mode="full" /></p>
          <p v-if="pullOutcome.targetOid">{{ copy.pullTarget }}: <GcOidToken :oid="pullOutcome.targetOid" mode="full" /></p>
        </template>
        <GcButton v-if="pullJob" data-ui="repo.pull.cancel" @click="actions.cancelPull">{{ copy.cancelPull }}</GcButton>
        <GcButton size="sm" class="self-end" type="submit" :disabled="busy || !pullPolicy || !repository.currentBranch" data-ui="repo.pull.submit">{{ copy.pull }}</GcButton>
      </form>
      <form v-else @submit.prevent="submitRemote">
        <GcFormField required :label="copy.remote"><GcSelect v-model="remote" required :disabled="pending || remotesLoading"><option value="" disabled>{{ copy.remote }}</option><option v-for="entry in remotes" :key="entry.name" :value="entry.name">{{ entry.name }} · {{ entry.sanitizedUrl }}</option></GcSelect></GcFormField>
        <GcEmptyState v-if="!remotesUnavailable && remotesLoaded && !remotesLoading && !error && !remotes.length" icon="remote" :line="copy.noRemotes"><GcButton :disabled="busy" @click="actions.loadRemotes">{{ copy.retry }}</GcButton></GcEmptyState>
        <template v-if="active === 'fetch'">
          <GcFormField class="checkbox" :label="copy.prune" inline><GcCheckbox v-model="prune" :label="copy.prune" :disabled="pending" /></GcFormField>
          <GcFormField class="checkbox" :label="copy.tags" inline><GcCheckbox v-model="tags" :label="copy.tags" :disabled="pending" /></GcFormField>
        </template>
        <template v-else><p v-if="branchUnavailable || repository.branchesLoaded">{{ branchLabel }}</p><p>{{ copy.pushHint }}</p></template>
        <GcButton size="sm" class="self-end" type="submit" :disabled="busy || remotesLoading || !remote || active === 'push' && !repository.currentBranch">{{ copy[active] }}</GcButton>
      </form>
    </GcPopover>
  </div>
</template>

<style scoped>
.repository-commands { position: relative; display: flex; flex-wrap: nowrap; min-width: 0; align-items: center; gap: var(--gc-size-4); white-space: nowrap; }
.repository-commands > span { overflow: hidden; text-overflow: ellipsis; min-width: 0; }
.command-group { display: flex; align-items: center; gap: var(--gc-size-4); }
.command-group + .command-group { border-left: var(--gc-size-1) solid var(--gc-bd); padding-left: var(--gc-size-8); margin-left: var(--gc-size-4); }
.command-pending { display: inline-flex; align-items: center; gap: var(--gc-size-6); }
.command-pending::before { content: ''; width: var(--gc-size-6); height: var(--gc-size-6); border-radius: var(--gc-round); background: var(--gc-amber); }
.repository-commands > span { color: var(--gc-tx2); font-size: var(--gc-size-11); }
input:focus-visible, textarea:focus-visible { outline: 2px solid var(--gc-ac); outline-offset: 1px; }
.command-panel { z-index: 40; box-sizing: border-box; overflow: auto; white-space: normal; padding: var(--gc-size-12); }
form { display: flex; flex-direction: column; gap: var(--gc-size-8); margin-top: var(--gc-size-8); }
label { display: flex; flex-direction: column; gap: var(--gc-size-4); min-width: 0; }
input, textarea { width: 100%; min-width: 0; padding: var(--gc-size-6); border: 1px solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-bg); color: var(--gc-tx); }
[role="combobox"] { width: 100%; min-width: 0; border-color: var(--gc-bd); background: var(--gc-bg); }
textarea { resize: vertical; }
.checkbox { flex-direction: row; align-items: center; }
.checkbox input { width: auto; }
p { color: var(--gc-tx2); overflow-wrap: anywhere; font-size: var(--gc-size-11); }
.command-error { color: var(--gc-red); }
.delete-branch { border-top: 1px solid var(--gc-bd); padding-top: var(--gc-size-12); margin-top: var(--gc-size-12); }
</style>
