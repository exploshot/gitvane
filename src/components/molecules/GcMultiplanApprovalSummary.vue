<script setup lang="ts">
import { computed } from 'vue'

import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { MULTIPLAN_COPY as copy } from '@/constants/multiplan'
import type { MultiplanApprovalState, MultiplanPr, MultiplanSnapshot } from '@/types/generated/bindings'

const props = defineProps<{ snapshot: MultiplanSnapshot; pr: MultiplanPr; state: MultiplanApprovalState }>()
const decisions = computed(() => props.snapshot.questions
  .filter(question => question.prId === props.pr.id
    && question.state !== 'suggested' && question.state !== 'withdrawn')
  .map(question => {
    const decision = props.snapshot.decisions.find(item => item.questionId === question.id
      && item.questionContentHash === question.contentHash)
    const option = question.options.find(item => item.id === decision?.optionId)
    return { id: question.id, prompt: question.prompt, answer: option?.label ?? copy.unanswered,
      note: decision?.note ?? null }
  }))
</script>

<template>
  <section class="multiplan-summary" data-ui="multiplan.summary" :aria-label="copy.decisionSummary">
    <div class="multiplan-summary__heading">
      <strong>{{ pr.key }} · {{ pr.title }}</strong>
      <GcStatusPill :tone="state === 'approved' ? 'success' : state === 'changed' ? 'warning' : 'neutral'"
        :label="copy.approvalStates[state]" />
    </div>
    <dl>
      <dt>{{ copy.revision }}</dt><dd>{{ snapshot.multiplan.revision }}</dd>
      <dt>{{ copy.contentHash }}</dt><dd class="multiplan-summary__hash">{{ pr.contentHash }}</dd>
    </dl>
    <h3>{{ copy.decisionSummary }}</h3>
    <p v-if="decisions.length === 0">{{ copy.noDecisions }}</p>
    <dl v-else>
      <template v-for="decision in decisions" :key="decision.id">
        <dt>{{ decision.prompt }}</dt>
        <dd>{{ decision.answer }}<p v-if="decision.note !== null">{{ decision.note }}</p></dd>
      </template>
    </dl>
    <template v-if="pr.steps.length > 0">
      <h3>{{ copy.steps }}</h3>
      <ol><li v-for="step in pr.steps" :key="step.id">{{ step.label }}</li></ol>
    </template>
    <template v-if="pr.verifyChecks.length > 0">
      <h3>{{ copy.verification }}</h3>
      <ul><li v-for="check in pr.verifyChecks" :key="check.id">{{ check.label }} · {{ check.where }}</li></ul>
    </template>
  </section>
</template>

<style scoped>
.multiplan-summary { display: grid; gap: var(--gc-size-8); padding-block: var(--gc-size-8); font-size: var(--gc-size-12); }
.multiplan-summary__heading { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-8); }
.multiplan-summary dt { color: var(--gc-tx2); }
.multiplan-summary dd { margin: 0 0 var(--gc-size-8); }
.multiplan-summary__hash { overflow-wrap: anywhere; }
.multiplan-summary h3 { font-size: inherit; }
.multiplan-summary ol, .multiplan-summary ul { padding-left: var(--gc-size-16); }
</style>
