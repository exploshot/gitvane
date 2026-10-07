<script setup lang="ts">
import { computed } from 'vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcDependencyPopover from '@/components/molecules/GcDependencyPopover.vue'
import GcDependencyDetailPane from '@/components/organisms/GcDependencyDetailPane.vue'
import GcReviewDetailPane from '@/components/organisms/GcReviewDetailPane.vue'
import { useDependencyDiffInsights } from '@/composables/useDependencyDiffInsights'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import type { DependencyDiffContext } from '@/composables/useDependencyDiffInsights'
import type { ReviewCanvasRect } from '@/composables/useReviewCanvasViewport'
import {
  DEPENDENCY_DETAIL_ICONS, DEPENDENCY_INTEGRATION_COPY as COPY, DEPENDENCY_SETTINGS_SECTION,
  DEPENDENCY_STATUS_COPY,
} from '@/constants/dependencyInsights'
import { useShellStore } from '@/stores/shell'
import type { DependencyIdentity } from '@/types/generated/bindings'

const props = defineProps<{
  context: DependencyDiffContext
  visibleRect?: ReviewCanvasRect
  embeddedPane?: boolean
}>()
const emit = defineEmits<{ details: [anchor: HTMLElement | null] }>()
const insights = useDependencyDiffInsights(computed(() => props.context), () => props.embeddedPane === true)
useBackgroundStatusTask({ kind: 'component-progress', active: () => insights.status.value === 'loading',
  repoPath: () => props.context.repoPath, subject: () => DEPENDENCY_STATUS_COPY.loading,
  identityKey: () => JSON.stringify([props.context.headRevision, props.context.path]),
  failure: () => insights.message.value })
const shell = useShellStore()
const { popover } = insights
useBackgroundStatusTask({ kind: 'component-progress', active: () => popover.loading.value,
  repoPath: () => props.context.repoPath, subject: () => DEPENDENCY_STATUS_COPY.loading,
  identityKey: () => JSON.stringify([props.context.headRevision, props.context.path,
    popover.target.value?.identity, popover.target.value?.version]),
  failure: () => {
    const failure = popover.failure.value
    return failure === null ? null : DEPENDENCY_STATUS_COPY[failure]
  } })
async function details(identity: DependencyIdentity): Promise<void> {
  if (await insights.openDetails(identity)) emit('details', insights.returnFocusTo.value)
}
</script>

<template>
  <div
    v-if="insights.eligible.value"
    class="space-y-gc-4 p-gc-8 text-gc-11 text-tx3"
    data-dependency-analysis
  >
    <p
      v-if="context.surface === 'history'"
      data-dependency-history
    >
      {{ COPY.history }}
    </p>
    <p
      v-if="insights.status.value !== 'loading'"
      role="status"
      :data-state="insights.status.value"
    >
      <GcIcon :name="DEPENDENCY_DETAIL_ICONS[insights.status.value]" />
      {{ DEPENDENCY_STATUS_COPY[insights.status.value] }}
    </p>
    <p v-if="insights.message.value !== null">
      {{ insights.message.value }}
    </p>
    <p v-if="insights.mapped.value.incomplete">
      {{ COPY.spanUnavailable }}
    </p>
    <p data-dependency-online-status>
      {{ insights.onlineEnabled.value ? COPY.onlineEnabled : COPY.onlineDisabled }}
    </p>
    <button
      v-if="!insights.onlineEnabled.value"
      type="button"
      data-dependency-settings-link
      @click="shell.openSettings(DEPENDENCY_SETTINGS_SECTION)"
    >
      {{ COPY.openDependencySettings }}
    </button>
    <button
      v-if="insights.onlineEnabled.value"
      type="button"
      :disabled="insights.status.value === 'loading'"
      @click="insights.analyze(true)"
    >
      {{ COPY.onlineScan }}
    </button>
  </div>
  <slot
    :decorations="insights.mapped.value.decorations"
    :interact="popover.interact"
  />
  <GcDependencyPopover
    v-if="popover.visible.value && popover.target.value !== null"
    :id="popover.id"
    :target="popover.target.value"
    :insight="popover.insight.value"
    :loading="popover.loading.value"
    :failure="popover.failure.value"
    :pinned="popover.pinned.value"
    :visible-rect="visibleRect"
    @element="popover.card.value = $event"
    @enter="popover.cardEnter"
    @leave="popover.leave"
    @dismiss="popover.dismiss"
    @close="popover.close"
    @details="details"
  />
  <GcReviewDetailPane
    v-if="insights.detailsOpen.value && !embeddedPane"
    class="absolute inset-y-0 right-0 z-20"
    :diff="null"
    :anchor="null"
    :loading="false"
    :error="null"
    :viewer-key="insights.contextKey.value"
    :return-focus-to="insights.returnFocusTo.value"
    :content-title="COPY.title"
    @close="insights.closeDetails"
  >
    <template #content>
      <GcDependencyDetailPane
        :return-focus-to="insights.returnFocusTo.value"
        @close="insights.closeDetails"
      />
    </template>
  </GcReviewDetailPane>
</template>
