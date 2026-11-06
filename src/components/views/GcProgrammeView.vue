<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import type { ProgrammeQuestionDraft } from '@/api/programme'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSelect from '@/components/molecules/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcProgrammeGuide from '@/components/molecules/GcProgrammeGuide.vue'
import GcProgrammeWindow from '@/components/molecules/GcProgrammeWindow.vue'
import GcProgrammeNearbyPrs from '@/components/molecules/GcProgrammeNearbyPrs.vue'
import GcTabs from '@/components/molecules/GcTabs.vue'
import GcProgrammeApprovalControl from '@/components/organisms/GcProgrammeApprovalControl.vue'
import GcProgrammeOverview from '@/components/organisms/GcProgrammeOverview.vue'
import GcProgrammeGraph from '@/components/organisms/GcProgrammeGraph.vue'
import GcProgrammePrPanel from '@/components/organisms/GcProgrammePrPanel.vue'
import { PROGRAMME_COPY as copy, PROGRAMME_GUIDE, PROGRAMME_SECTIONS } from '@/constants/programme'
import { useProgrammeStore } from '@/stores/programme'
import { useRepositoryStore } from '@/stores/repository'
import { useStacksStore } from '@/stores/stacks'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import type { ProgrammeSuggestionResolution } from '@/types/generated/bindings'

const store = useProgrammeStore()
const repository = useRepositoryStore()
const stacks = useStacksStore()
const stackCreation = ref(false)
const stackId = ref('')
const stackState = computed(() => stacks.stateFor(repository.repoPath))
useBackgroundStatusTask({ kind: 'component-progress', subject: () => copy.stack,
  active: () => stackCreation.value && stackState.value.loadState === 'loading' })
const section = ref<typeof PROGRAMME_SECTIONS[number]>('programme')
const title = ref('')
const guideRequested = ref(false)
const tabs = [{ id: 'programme', label: copy.title }, { id: 'dependencies', label: copy.dependencies }] as const
const totals = computed(() => {
  const snapshot = store.analysis?.snapshot
  if (snapshot === undefined) return ''
  const approved = snapshot.approvals.filter(approval => snapshot.prs.some(pr => pr.id === approval.prId && pr.contentHash === approval.approvedContentHash)).length
  return copy.totals(snapshot.prs.length, snapshot.programme.repositoryIds.length, approved)
})
const approvalEligible = computed(() => store.analysis !== null && store.analysis.graph.blockingCycle === null
  && store.analysis.board.some(group => (group.bucket === 'needsApproval' || group.bucket === 'readyToBuild')
    && group.prIds.includes(store.selectedPrId ?? '')))
const guideVisible = computed(() => guideRequested.value
  || (store.loaded && store.programmes.length === 0)
  || (store.analysis !== null && store.analysis.snapshot.prs.length === 0))
onMounted(() => { void store.initialize() })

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
async function ask(draft: ProgrammeQuestionDraft, complete: (saved: boolean) => void): Promise<void> {
  complete(store.selectedPrId !== null && await store.ask(store.selectedPrId, draft))
}
function resolveSuggestion(questionId: string, resolution: ProgrammeSuggestionResolution): void {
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
  <section class="programme-view" data-ui="programme.view">
    <header class="programme-header">
      <GcSelect v-if="store.programmes.length > 0" data-ui="programme.switcher" surface="raised" size="compact" :label="copy.select" :model-value="store.selectedId" :disabled="store.pending"
        :options="store.programmes.map(item => ({ value: item.id, label: item.title }))" @update:model-value="store.select" />
      <span>{{ totals }}</span>
      <GcProgrammeWindow v-if="store.analysis !== null" :programme-id="store.analysis.snapshot.programme.id"
        :window="store.analysis.snapshot.buildWindow" :pending="store.pending" @save="store.saveWindow" />
      <GcButton size="sm" class="programme-help" data-ui="programme.help" :aria-pressed="guideRequested" @click="guideRequested = !guideRequested">{{ guideRequested ? PROGRAMME_GUIDE.hide : PROGRAMME_GUIDE.help }}</GcButton>
    </header>
    <GcEmptyState v-if="store.loaded && store.programmes.length === 0" icon="pullRequests" :line="copy.empty">
      <form class="programme-create" @submit.prevent="create">
        <GcFormField :label="copy.name"><GcTextInput v-model="title" required :disabled="store.pending" /></GcFormField>
        <GcButton type="submit" :disabled="store.pending || title.trim().length === 0">{{ copy.create }}</GcButton>
        <GcButton type="button" :disabled="store.pending || repository.repoPath === null" @click="chooseStack">{{ copy.createFromStack }}</GcButton>
        <template v-if="stackCreation">
          <GcFormField :label="copy.stack"><GcSelect v-model="stackId" :disabled="store.pending"
            :options="stackState.stacks.map(stack => ({ value: stack.id, label: stack.displayName ?? stack.trunkBranch }))" /></GcFormField>
          <GcButton type="button" :disabled="store.pending || title.trim().length === 0 || !stackState.stacks.some(stack => stack.id === stackId)" @click="createFromStack">{{ copy.createFromStack }}</GcButton>
          <span v-if="stackState.loadState === 'ready' && stackState.stacks.length === 0">{{ copy.noStacks }}</span>
        </template>
      </form>
    </GcEmptyState>
    <GcProgrammeGuide v-if="guideVisible" />
    <template v-if="store.analysis !== null">
      <GcTabs v-model="section" :tabs="tabs" :label="copy.title" variant="underline" />
      <div class="programme-content">
        <div class="programme-main">
          <template v-if="section === 'programme'">
            <GcProgrammeOverview :analysis="store.analysis" @open-pr="store.openPr" @open-graph="section = 'dependencies'" />
            <GcProgrammeNearbyPrs :prs="store.nearby" :pending="store.pending || store.nearbyLoading" :loaded="store.nearbyLoaded" @add="store.addProvider" />
            <GcProgrammeApprovalControl :repository-path="repository.repoPath" />
          </template>
          <GcProgrammeGraph v-else :graph="store.analysis.graph" :selected-key="store.selectedPrId" :questions="store.analysis.snapshot.questions"
            @select-pr="store.openPr" @invalid-graph="store.report" />
        </div>
        <GcProgrammePrPanel v-if="store.selectedPr !== null" :pr="store.selectedPr" :snapshot="store.analysis.snapshot"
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
.programme-view { display: flex; flex-direction: column; flex: 1; gap: var(--gc-size-12); padding: var(--gc-size-16); min-height: 0; min-width: 0; overflow: hidden; }
.programme-header { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-12); font-size: var(--gc-size-12); color: var(--gc-tx2); }
.programme-header [role="combobox"] { max-width: 100%; }
.programme-help { margin-left: auto; }
.programme-create { display: flex; gap: var(--gc-size-12); align-items: end; flex-wrap: wrap; }
.programme-content { display: flex; flex: 1; min-height: 0; min-width: 0; position: relative; gap: var(--gc-size-16); }
.programme-main { flex: 1; min-width: 0; overflow: auto; }
</style>
