<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import type { MultiplanQuestionDraft } from '@/api/multiplan'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSelect from '@/components/molecules/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcMultiplanGuide from '@/components/molecules/GcMultiplanGuide.vue'
import GcMultiplanWindow from '@/components/molecules/GcMultiplanWindow.vue'
import GcMultiplanNearbyPrs from '@/components/molecules/GcMultiplanNearbyPrs.vue'
import GcTabs from '@/components/molecules/GcTabs.vue'
import GcMultiplanApprovalControl from '@/components/organisms/GcMultiplanApprovalControl.vue'
import GcMultiplanOverview from '@/components/organisms/GcMultiplanOverview.vue'
import GcMultiplanGraph from '@/components/organisms/GcMultiplanGraph.vue'
import GcMultiplanPrPanel from '@/components/organisms/GcMultiplanPrPanel.vue'
import { MULTIPLAN_COPY as copy, MULTIPLAN_GUIDE, MULTIPLAN_SECTIONS } from '@/constants/multiplan'
import { useMultiplanStore } from '@/stores/multiplan'
import { useRepositoryStore } from '@/stores/repository'
import { useStacksStore } from '@/stores/stacks'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import type { MultiplanSuggestionResolution } from '@/types/generated/bindings'

const store = useMultiplanStore()
const repository = useRepositoryStore()
const stacks = useStacksStore()
const stackCreation = ref(false)
const stackId = ref('')
const stackState = computed(() => stacks.stateFor(repository.repoPath))
useBackgroundStatusTask({ kind: 'component-progress', subject: () => copy.stack,
  active: () => stackCreation.value && stackState.value.loadState === 'loading' })
const section = ref<typeof MULTIPLAN_SECTIONS[number]>('multiplan')
const title = ref('')
const guideOverride = ref<boolean | null>(null)
const tabs = [{ id: 'multiplan', label: copy.title }, { id: 'dependencies', label: copy.dependencies }] as const
const totals = computed(() => {
  const snapshot = store.analysis?.snapshot
  if (snapshot === undefined) return ''
  const approved = snapshot.approvals.filter(approval => snapshot.prs.some(pr => pr.id === approval.prId && pr.contentHash === approval.approvedContentHash)).length
  return copy.totals(snapshot.prs.length, snapshot.multiplan.repositoryIds.length, approved)
})
const approvalEligible = computed(() => store.analysis !== null && store.analysis.graph.blockingCycle === null
  && store.analysis.board.some(group => (group.bucket === 'needsApproval' || group.bucket === 'readyToBuild')
    && group.prIds.includes(store.selectedPrId ?? '')))
const guideAutomatic = computed(() => !store.guideDismissed && ((store.loaded && store.multiplans.length === 0)
  || (store.analysis !== null && store.analysis.snapshot.prs.length === 0)))
const guideVisible = computed(() => guideOverride.value ?? guideAutomatic.value)
const hasPrs = computed(() => store.analysis !== null && store.analysis.snapshot.prs.length > 0)
const createDisabledReason = computed(() => title.value.trim().length === 0 ? copy.createNameRequired : undefined)
onMounted(() => { void store.initialize() })

function toggleGuide(): void {
  const next = !guideVisible.value
  guideOverride.value = next
  store.setGuideDismissed(!next)
}
async function create(): Promise<void> {
  if (await store.create(title.value)) title.value = ''
}
async function chooseStack(): Promise<void> {
  stackCreation.value = true
  if (repository.repoPath !== null) await stacks.load(repository.repoPath)
}
async function createFromStack(): Promise<void> {
  const path = repository.repoPath
  if (path === null || !stackState.value.stacks.some(stack => stack.id === stackId.value)) return
  if (await store.create(title.value, { repositoryPath: path, stackId: stackId.value })) {
    title.value = ''
    stackCreation.value = false
    stackId.value = ''
  }
}
function answer(questionId: string, optionId: string, note: string | null): void {
  if (store.selectedPrId !== null) void store.answer(store.selectedPrId, questionId, optionId, note)
}
async function ask(draft: MultiplanQuestionDraft, complete: (saved: boolean) => void): Promise<void> {
  complete(store.selectedPrId !== null && await store.ask(store.selectedPrId, draft))
}
function resolveSuggestion(questionId: string, resolution: MultiplanSuggestionResolution): void {
  if (store.selectedPrId !== null) void store.resolveSuggestion(store.selectedPrId, questionId, resolution)
}
function markRead(): void {
  if (store.selectedPrId !== null) void store.markRead(store.selectedPrId)
}
function approve(): void {
  if (store.selectedPrId !== null) void store.approve(store.selectedPrId)
}
</script>

<template>
  <section class="multiplan-view" data-ui="multiplan.view">
    <header class="multiplan-header">
      <GcSelect v-if="store.multiplans.length > 0" data-ui="multiplan.switcher" surface="raised" size="compact" :label="copy.select" :model-value="store.selectedId" :disabled="store.pending"
        :options="store.multiplans.map(item => ({ value: item.id, label: item.title }))" @update:model-value="store.select" />
      <span>{{ totals }}</span>
      <GcMultiplanWindow v-if="store.analysis !== null" :multiplan-id="store.analysis.snapshot.multiplan.id"
        :window="store.analysis.snapshot.buildWindow" :pending="store.pending" @save="store.saveWindow" />
      <GcButton size="sm" class="multiplan-help" data-ui="multiplan.help" :aria-pressed="guideVisible" @click="toggleGuide">{{ guideVisible ? MULTIPLAN_GUIDE.hide : MULTIPLAN_GUIDE.help }}</GcButton>
    </header>
    <GcEmptyState v-if="store.loaded && store.multiplans.length === 0" icon="pullRequests" :line="copy.empty">
      <form class="multiplan-create" @submit.prevent="create">
        <GcFormField :label="copy.name"><GcTextInput v-model="title" required :disabled="store.pending" /></GcFormField>
        <GcButton type="submit" :disabled="store.pending || createDisabledReason !== undefined" :title="createDisabledReason" data-ui="multiplan.create">{{ copy.create }}</GcButton>
        <small v-if="createDisabledReason !== undefined" data-ui="multiplan.create-hint">{{ createDisabledReason }}</small>
        <GcButton type="button" :disabled="store.pending || repository.repoPath === null" @click="chooseStack">{{ copy.createFromStack }}</GcButton>
        <template v-if="stackCreation">
          <GcFormField :label="copy.stack"><GcSelect v-model="stackId" :disabled="store.pending"
            :options="stackState.stacks.map(stack => ({ value: stack.id, label: stack.displayName ?? stack.trunkBranch }))" /></GcFormField>
          <GcButton type="button" :disabled="store.pending || title.trim().length === 0 || !stackState.stacks.some(stack => stack.id === stackId)" @click="createFromStack">{{ copy.createFromStack }}</GcButton>
          <span v-if="stackState.loadState === 'ready' && stackState.stacks.length === 0">{{ copy.noStacks }}</span>
        </template>
      </form>
    </GcEmptyState>
    <GcMultiplanGuide v-if="guideVisible" />
    <template v-if="store.analysis !== null">
      <GcTabs v-model="section" :tabs="tabs" :label="copy.title" variant="underline" />
      <div class="multiplan-content">
        <div class="multiplan-main">
          <template v-if="section === 'multiplan'">
            <GcMultiplanOverview v-model:query="store.searchQuery" :analysis="store.analysis" @open-pr="store.openPr" @open-graph="section = 'dependencies'" />
            <GcMultiplanNearbyPrs v-model:query="store.searchQuery" :prs="store.nearby" :pending="store.pending || store.nearbyLoading" :loaded="store.nearbyLoaded" @add="store.addProvider" @add-many="store.addProviders" />
            <GcMultiplanApprovalControl v-if="hasPrs" :repository-path="repository.repoPath" />
          </template>
          <GcMultiplanGraph v-else :graph="store.analysis.graph" :selected-key="store.selectedPrId" :questions="store.analysis.snapshot.questions"
            @select-pr="store.openPr" @invalid-graph="store.report" />
        </div>
        <GcMultiplanPrPanel v-if="store.selectedPr !== null" :pr="store.selectedPr" :snapshot="store.analysis.snapshot"
          :previous-key="store.previousKey" :next-key="store.nextKey" :pending="store.pending" :approval-eligible="approvalEligible"
          @close="store.closePr" @previous="store.previousKey !== null && store.openPr(store.previousKey)"
          @next="store.nextKey !== null && store.openPr(store.nextKey)" @answer="answer"
          @ask="ask" @resolve-suggestion="resolveSuggestion"
          @mark-read="markRead" @approve="approve" />
      </div>
    </template>
  </section>
</template>

<style scoped>
.multiplan-view { display: flex; flex-direction: column; flex: 1; gap: var(--gc-size-12); padding: var(--gc-size-16); min-height: 0; min-width: 0; overflow: hidden; }
.multiplan-header { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-12); font-size: var(--gc-size-12); color: var(--gc-tx2); }
.multiplan-header [role="combobox"] { max-width: 100%; }
.multiplan-help { margin-left: auto; }
.multiplan-create { display: flex; gap: var(--gc-size-12); align-items: end; flex-wrap: wrap; }
.multiplan-content { display: flex; flex: 1; min-height: 0; min-width: 0; position: relative; gap: var(--gc-size-16); }
.multiplan-main { flex: 1; min-width: 0; overflow: auto; }
</style>
