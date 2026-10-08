<script setup lang="ts">
import { computed } from 'vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import GcDependencyPopover from '@/components/molecules/GcDependencyPopover.vue'
import GcDependencyDetailPane from '@/components/organisms/GcDependencyDetailPane.vue'
import GcReviewDetailPane from '@/components/organisms/GcReviewDetailPane.vue'
import { useDependencyDiffInsights } from '@/composables/useDependencyDiffInsights'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import type { DependencyDiffContext } from '@/composables/useDependencyDiffInsights'
import type { ReviewCanvasRect } from '@/composables/useReviewCanvasViewport'
import {
  DEPENDENCY_DETAIL_ICONS, DEPENDENCY_HEADER_CLASSES, DEPENDENCY_INTEGRATION_COPY as COPY,
  DEPENDENCY_SETTINGS_SECTION, DEPENDENCY_STATUS_CLASSES, DEPENDENCY_STATUS_COPY, DEPENDENCY_SUMMARY_COPY,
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
const summaryText = computed<string | null>(() => {
  if (insights.report.value === null) return null
  const { dependencies, advisories } = insights.summary.value
  const parts = [DEPENDENCY_SUMMARY_COPY.dependencies(dependencies)]
  if (advisories > 0) parts.push(DEPENDENCY_SUMMARY_COPY.advisories(advisories))
  else if (insights.status.value === 'clear') parts.push(DEPENDENCY_SUMMARY_COPY.noAdvisories)
  return parts.join(DEPENDENCY_SUMMARY_COPY.separator)
})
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
    :class="DEPENDENCY_HEADER_CLASSES.row"
    data-dependency-analysis
  >
    <GcTooltip
      v-if="insights.status.value !== 'loading'"
      v-slot="{ describedBy }"
      :text="DEPENDENCY_STATUS_COPY[insights.status.value]"
    >
      <span
        role="status"
        tabindex="0"
        class="inline-flex items-center gap-gc-6"
        :class="DEPENDENCY_STATUS_CLASSES[insights.status.value]"
        :data-state="insights.status.value"
        :aria-label="DEPENDENCY_STATUS_COPY[insights.status.value]"
        :aria-describedby="describedBy"
      >
        <GcIcon
          :name="DEPENDENCY_DETAIL_ICONS[insights.status.value]"
          size="status"
          aria-hidden="true"
        />
      </span>
    </GcTooltip>
    <span
      v-if="summaryText !== null"
      class="min-w-0 truncate"
      data-dependency-summary
    >
      {{ summaryText }}
    </span>
    <GcTooltip
      v-if="context.surface === 'history'"
      v-slot="{ describedBy }"
      :text="COPY.history"
    >
      <span
        tabindex="0"
        :class="DEPENDENCY_HEADER_CLASSES.tag"
        :aria-describedby="describedBy"
        data-dependency-history
      >
        {{ COPY.historyTag }}
      </span>
    </GcTooltip>
    <GcTooltip
      v-if="insights.mapped.value.incomplete"
      v-slot="{ describedBy }"
      :text="COPY.spanUnavailable"
    >
      <span
        tabindex="0"
        class="inline-flex text-amber"
        :aria-label="COPY.spanUnavailable"
        :aria-describedby="describedBy"
        data-dependency-incomplete
      >
        <GcIcon
          name="warning"
          size="status"
          aria-hidden="true"
        />
      </span>
    </GcTooltip>
    <GcTooltip
      v-if="insights.message.value !== null"
      v-slot="{ describedBy }"
      :text="insights.message.value"
      trigger-class="min-w-0"
    >
      <span
        tabindex="0"
        class="min-w-0 truncate"
        :aria-describedby="describedBy"
        data-dependency-message
      >
        {{ insights.message.value }}
      </span>
    </GcTooltip>
    <span class="ml-auto inline-flex items-center gap-gc-4">
      <GcTooltip
        v-slot="{ describedBy }"
        :text="insights.onlineEnabled.value ? COPY.onlineEnabled : COPY.onlineDisabled"
      >
        <GcStatusPill
          tabindex="0"
          :tone="insights.onlineEnabled.value ? 'passed' : 'neutral'"
          :label="insights.onlineEnabled.value ? COPY.onlineOn : COPY.onlineOff"
          :aria-describedby="describedBy"
          :data-online="String(insights.onlineEnabled.value)"
          data-dependency-online-status
        />
      </GcTooltip>
      <GcTooltip
        v-if="insights.onlineEnabled.value"
        v-slot="{ describedBy }"
        :text="COPY.onlineScan"
      >
        <button
          type="button"
          :class="DEPENDENCY_HEADER_CLASSES.button"
          :disabled="insights.status.value === 'loading'"
          :aria-label="COPY.onlineScan"
          :aria-describedby="describedBy"
          data-dependency-scan
          @click="insights.analyze(true)"
        >
          <GcIcon
            name="scanSearch"
            size="branch"
            aria-hidden="true"
          />
        </button>
      </GcTooltip>
      <GcTooltip
        v-slot="{ describedBy }"
        :text="COPY.openDependencySettings"
      >
        <button
          type="button"
          :class="DEPENDENCY_HEADER_CLASSES.button"
          :aria-label="COPY.openDependencySettings"
          :aria-describedby="describedBy"
          data-dependency-settings-link
          @click="shell.openSettings(DEPENDENCY_SETTINGS_SECTION)"
        >
          <GcIcon
            name="settings"
            size="branch"
            aria-hidden="true"
          />
        </button>
      </GcTooltip>
    </span>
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
