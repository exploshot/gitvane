<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import type { ProgrammeQuestionDraft } from '@/api/programme'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcProgrammeReadMark from '@/components/atoms/GcProgrammeReadMark.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcConfirmationDialog from '@/components/molecules/GcConfirmationDialog.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcProgrammeRepositoryLabel from '@/components/molecules/GcProgrammeRepositoryLabel.vue'
import GcProgrammeRepositoryUnavailable from '@/components/molecules/GcProgrammeRepositoryUnavailable.vue'
import { useProgrammeRepositoryKind } from '@/composables/useProgrammeRepositoryKind'
import GcProgrammeQuestion from '@/components/molecules/GcProgrammeQuestion.vue'
import GcProgrammeQuestionForm from '@/components/molecules/GcProgrammeQuestionForm.vue'
import GcProgrammeVerifyCheck from '@/components/molecules/GcProgrammeVerifyCheck.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import { useFocusTrap } from '@/composables/useFocusTrap'
import {
  PROGRAMME_CI_PRESENTATION, PROGRAMME_EDITABLE_SELECTOR, PROGRAMME_PANEL_WIDTH_PX,
  PROGRAMME_PRESENTATION_COPY as copy, PROGRAMME_STATUS_PRESENTATION, programmeCurrentDecision,
  programmeGroupLabel, programmeOpenQuestionCount, programmeReadState,
} from '@/constants/programmePresentation'
import type { ProgrammePr, ProgrammeSnapshot, ProgrammeSuggestionResolution } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{
  pr: ProgrammePr; snapshot: ProgrammeSnapshot; previousKey: string | null; nextKey: string | null; pending: boolean;
  approvalEligible?: boolean;
  modal?: boolean;
}>(), { approvalEligible: true, modal: false })
const emit = defineEmits<{
  close: []; previous: []; next: []; 'mark-read': []; approve: [];
  answer: [questionId: string, optionId: string, note: string | null];
  ask: [draft: ProgrammeQuestionDraft, complete: (saved: boolean) => void];
  'resolve-suggestion': [questionId: string, resolution: ProgrammeSuggestionResolution];
}>()
const panel = ref<HTMLElement | null>(null)
const active = ref(true)
const confirmingApproval = ref(false)
const approvalSummary = ref<HTMLElement | null>(null)
const { onKeydown: trapKeydown } = useFocusTrap({ container: panel, active, onDismiss: () => emit('close') })
const { kindFor } = useProgrammeRepositoryKind()
const unavailable = computed(() => kindFor(props.pr) !== null)
const questions = computed(() => props.snapshot.questions
  .filter(question => question.prId === props.pr.id && question.state !== 'withdrawn')
  .map(question => ({ question, decision: programmeCurrentDecision(props.snapshot, question) })))
const decisions = computed(() => questions.value.flatMap(({ question, decision }) => {
  if (decision === null) return []
  const option = question.options.find(item => item.id === decision.optionId)
  if (option === undefined) throw new Error(copy.missingOption)
  return [{ questionId: question.id, prompt: question.prompt, option: option.label, note: decision.note }]
}))
const approvalDisabled = computed(() => props.pending || unavailable.value || !props.approvalEligible
  || props.pr.status === 'merged' || props.pr.status === 'in-progress'
  || questions.value.some(({ question, decision }) => question.required
    && (question.state === 'open' || question.state === 'answered') && decision === null))

watch([() => props.pr.id, () => props.pr.contentHash, () => props.snapshot.programme.revision], () => {
  confirmingApproval.value = false
}, { flush: 'sync' })

function onKeydown(event: KeyboardEvent): void {
  if (props.modal || event.key === 'Escape') trapKeydown(event)
  if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey) return
  if (event.target instanceof Element && event.target.closest(PROGRAMME_EDITABLE_SELECTOR) !== null) return
  if (event.key === 'ArrowLeft' && props.previousKey !== null) {
    event.preventDefault()
    emit('previous')
  } else if (event.key === 'ArrowRight' && props.nextKey !== null) {
    event.preventDefault()
    emit('next')
  }
}

function approve(): void {
  if (!confirmingApproval.value || approvalDisabled.value) return
  confirmingApproval.value = false
  emit('approve')
}

async function requestApproval(): Promise<void> {
  if (approvalDisabled.value) return
  confirmingApproval.value = true
  await nextTick()
  approvalSummary.value?.focus()
  approvalSummary.value?.scrollIntoView?.({ block: 'nearest' })
}
</script>

<template>
  <aside ref="panel" role="dialog" :aria-modal="modal || undefined" :aria-label="`${pr.key} ${pr.title}`" tabindex="-1" class="programme-pr-panel" :style="{ '--programme-panel-width': `${PROGRAMME_PANEL_WIDTH_PX}px` }" data-ui="programme.pr-panel" @keydown="onKeydown">
    <header class="programme-panel-header">
      <div class="flex min-w-0 items-center gap-gc-8">
        <strong class="text-gc-13 text-ac2">{{ pr.key }}</strong>
        <GcProgrammeReadMark :state="programmeReadState(snapshot, pr)" :question-count="programmeOpenQuestionCount(snapshot, pr.id)" />
        <GcIconButton icon="close" :label="copy.close" class="ml-auto" data-ui="programme.panel-close" @click="emit('close')" />
      </div>
      <h2 class="text-gc-16 font-semibold text-tx">{{ pr.title }}</h2>
      <div class="flex flex-wrap items-center gap-gc-6 text-gc-11 text-tx3">
        <GcProgrammeRepositoryLabel :pr="pr" /><span>{{ programmeGroupLabel(snapshot, pr.groupId) }}</span>
        <GcStatusPill v-bind="PROGRAMME_STATUS_PRESENTATION[pr.status]" />
        <GcStatusPill v-bind="PROGRAMME_CI_PRESENTATION[pr.ci]" />
        <GcProgrammeRepositoryUnavailable v-if="unavailable" :pr="pr" />
      </div>
    </header>
    <div class="programme-panel-content">
      <section class="programme-panel-section">
        <GcSectionHeader :title="copy.subPlan" variant="eyebrow" :count="pr.steps.length" />
        <GcEmptyState v-if="pr.steps.length === 0" icon="listOrdered" :line="copy.noSteps" />
        <ol v-else class="programme-steps">
          <li v-for="step in pr.steps" :key="step.id" class="flex flex-col gap-gc-6 py-gc-8" data-ui="programme.step">
            <div class="flex items-center gap-gc-8"><span class="min-w-0 flex-1 text-gc-12 text-tx">{{ step.label }}</span><GcStatusPill :tone="step.done ? 'success' : 'neutral'" :label="step.done ? copy.done : copy.planned" /></div>
            <span v-if="step.evidence !== null" class="break-words text-gc-11 text-tx3">{{ step.evidence }}</span>
          </li>
        </ol>
      </section>
      <section class="programme-panel-section">
        <GcSectionHeader :title="copy.verify" variant="eyebrow" :count="pr.verifyChecks.length" />
        <GcEmptyState v-if="pr.verifyChecks.length === 0" icon="check" :line="copy.noChecks" />
        <ul v-else><GcProgrammeVerifyCheck v-for="check in pr.verifyChecks" :key="check.id" :check="check" /></ul>
      </section>
      <section class="programme-panel-section">
        <GcSectionHeader :title="copy.questions" variant="eyebrow" :count="programmeOpenQuestionCount(snapshot, pr.id)" />
        <GcEmptyState v-if="questions.length === 0" icon="messageSquare" :line="copy.noQuestions" />
        <GcProgrammeQuestion v-for="item in questions" :key="item.question.id" :question="item.question" :decision="item.decision" :disabled="pending || unavailable"
          @answer="(questionId, optionId, note) => emit('answer', questionId, optionId, note)"
          @resolve-suggestion="(questionId, resolution) => emit('resolve-suggestion', questionId, resolution)" />
        <GcProgrammeQuestionForm :key="pr.id" :disabled="pending || unavailable" @ask="(draft, complete) => emit('ask', draft, complete)" />
      </section>
      <section v-if="confirmingApproval" ref="approvalSummary" tabindex="-1" class="programme-panel-section programme-approval" data-ui="programme.approval-summary">
        <GcSectionHeader :title="copy.confirmApproval" variant="panel" />
        <span class="text-gc-11 text-tx3">{{ copy.contentHash }}</span>
        <code class="break-all text-gc-11 text-tx" data-ui="programme.approval-hash">{{ pr.contentHash }}</code>
        <GcSectionHeader :title="copy.decisions" variant="eyebrow" :count="decisions.length" />
        <span v-if="decisions.length === 0" class="text-gc-12 text-tx3">{{ copy.noDecisions }}</span>
        <dl v-for="decision in decisions" :key="decision.questionId" class="flex flex-col gap-gc-4 text-gc-12" data-ui="programme.approval-decision">
          <dt class="text-tx3">{{ decision.prompt }}</dt><dd class="text-tx">{{ decision.option }}</dd><dd v-if="decision.note !== null" class="break-words text-tx3">{{ decision.note }}</dd>
        </dl>
        <GcConfirmationDialog :busy="pending" :cancel-label="copy.cancel" :confirm-label="copy.confirmApproval" :confirm-disabled="approvalDisabled" ui="programme.approval" button-size="sm" @cancel="confirmingApproval = false" @confirm="approve" />
      </section>
    </div>
    <footer class="programme-panel-footer">
      <GcButton size="sm" :disabled="previousKey === null" data-ui="programme.previous" @click="emit('previous')">{{ copy.previous }}</GcButton>
      <GcButton size="sm" :disabled="nextKey === null" data-ui="programme.next-pr" @click="emit('next')">{{ copy.nextPr }}</GcButton>
      <GcButton size="sm" :disabled="pending || programmeReadState(snapshot, pr) === 'read'" class="ml-auto" data-ui="programme.mark-read" @click="emit('mark-read')">{{ copy.markRead }}</GcButton>
      <GcButton size="sm" variant="primary" :disabled="approvalDisabled" data-ui="programme.approve" @click="requestApproval">{{ copy.approve }}</GcButton>
    </footer>
  </aside>
</template>

<style scoped>
.programme-pr-panel { position: absolute; z-index: var(--gc-programme-panel-layer); inset-block: 0; right: 0; display: flex; width: min(100%, var(--programme-panel-width)); min-width: 0; min-height: 0; flex-direction: column; border-left: var(--gc-size-1) solid var(--gc-bd); background: var(--gc-panel); box-shadow: calc(-1 * var(--gc-size-8)) 0 var(--gc-size-24) var(--gc-bd2); }
.programme-panel-header, .programme-panel-footer { flex: none; padding: var(--gc-size-12) var(--gc-size-16); }
.programme-panel-header { display: flex; flex-direction: column; gap: var(--gc-size-10); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.programme-panel-content { display: flex; flex: 1; min-height: 0; flex-direction: column; gap: var(--gc-size-24); overflow: auto; overscroll-behavior: contain; padding: var(--gc-size-16); }
.programme-panel-section { display: flex; flex-direction: column; gap: var(--gc-size-10); }
.programme-steps { padding-left: var(--gc-size-20); list-style: decimal; color: var(--gc-tx3); }
.programme-steps li { display: list-item; }
.programme-approval { padding: var(--gc-size-12); border: var(--gc-size-1) solid var(--gc-ac); border-radius: var(--gc-size-6); }
.programme-panel-footer { display: flex; flex-wrap: wrap; gap: var(--gc-size-8); border-top: var(--gc-size-1) solid var(--gc-bd); }
</style>
