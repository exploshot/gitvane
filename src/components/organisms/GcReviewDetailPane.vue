<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcPaneSplitter from '@/components/atoms/GcPaneSplitter.vue'
import GcSkeleton from '@/components/atoms/GcSkeleton.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcDiffFileHeader from '@/components/molecules/GcDiffFileHeader.vue'
import { useDependencyInsightsStore } from '@/stores/dependencyInsights'
import GcDependencyDetailPane from '@/components/organisms/GcDependencyDetailPane.vue'
import GcReviewSectionContext from '@/components/molecules/GcReviewSectionContext.vue'
import GcReviewCommentableDiff from '@/components/molecules/GcReviewCommentableDiff.vue'
import { useReviewPaneLayout } from '@/composables/useReviewPaneLayout'
import { DEPENDENCY_DETAIL_COPY } from '@/constants/dependencyInsights'
import { DIFF_COPY } from '@/constants/diff'
import {
  REVIEW_ANALYSIS_COPY,
  REVIEW_ANALYSIS_ICONS,
  REVIEW_RECOVERY_COPY,
  REVIEW_SKELETON_LINES,
} from '@/constants/reviewAnalysis'
import {
  REVIEW_DETAIL_PANE_COPY,
  REVIEW_DETAIL_PANE_DEFAULT_WIDTH_PX,
  REVIEW_DETAIL_PANE_ICONS,
  REVIEW_DETAIL_PANE_MAX_WIDTH_PX,
  REVIEW_DETAIL_PANE_MIN_WIDTH_PX,
} from '@/constants/reviewDetailPane'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import type { ReviewAnalysisRecovery } from '@/stores/reviewAnalysis'
import type { DiffFile, ProviderReviewComment, ReviewAnalysis, ReviewAnchor, ReviewNodeId } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{
  analysis?: ReviewAnalysis | null
  contentTitle?: string
  diff: DiffFile | null
  reviewNodeId?: ReviewNodeId | null
  anchor: ReviewAnchor | null
  loading: boolean
  error: string | null
  viewerKey: string
  recovery?: ReviewAnalysisRecovery | null
  recovering?: boolean
  returnFocusTo?: HTMLElement | null
  reviewTabId?: string | null
  baseOid?: string | null
  headOid?: string | null
  comments?: readonly ProviderReviewComment[]
  prAuthor?: string
  localAnalysisMode?: boolean
  animationOrigin?: { left: number; top: number; width: number; height: number } | null
  maximizeOnMount?: boolean
}>(), {
  analysis: null,
  reviewNodeId: null,
  recovery: null,
  recovering: false,
  returnFocusTo: null,
  reviewTabId: null,
  baseOid: null,
  headOid: null,
  comments: () => [],
  prAuthor: '',
  localAnalysisMode: false,
  animationOrigin: null,
  maximizeOnMount: false,
})
const emit = defineEmits<{ close: []; retry: []; recover: []; selectNode: [node: ReviewNodeId] }>()

const marks = useReviewMarksStore()
const reviewMarkStatus = computed(() => props.reviewNodeId === null ? 'unreviewed' : marks.status(props.reviewNodeId))
const reviewMarkLabel = computed(() => reviewMarkStatus.value === 'reviewed' ? REVIEW_DETAIL_PANE_COPY.unmarkReviewed : REVIEW_DETAIL_PANE_COPY.markReviewed)
const dependencyContent = ref(false)
const dependencyReturnFocus = ref<HTMLElement | null>(null)
function openDependencyContent(anchor: HTMLElement | null): void {
  dependencyReturnFocus.value = anchor
  dependencyContent.value = true
}
const dependencyInsights = useDependencyInsightsStore()
watch(() => [props.viewerKey, props.baseOid, props.headOid, props.diff?.context?.id], () => {
  if (dependencyContent.value) dependencyInsights.clearSelection()
  dependencyContent.value = false
  dependencyReturnFocus.value = null
})
const paneId = 'gc-review-detail-pane'
const headerRef = ref<HTMLElement | null>(null)
const containerRef = ref<HTMLElement | null>(null)
const bodyRef = ref<HTMLElement | null>(null)
const fileHeaderRef = ref<InstanceType<typeof GcDiffFileHeader> | null>(null)
const fileHeaderElement = computed<HTMLElement | null>(() => fileHeaderRef.value?.$el ?? null)
watch(() => props.viewerKey, () => { bodyRef.value?.scrollTo({ top: 0 }) })
const opening = ref(false)
const closing = ref(false)
const motionVars = ref<Record<string, string>>({})
const motionStyle = computed(() => props.animationOrigin === null ? undefined : {
  '--review-origin-left': `${props.animationOrigin.left}px`,
  '--review-origin-top': `${props.animationOrigin.top}px`,
  '--review-origin-width': `${props.animationOrigin.width}px`,
  '--review-origin-height': `${props.animationOrigin.height}px`,
})
const paneStyle = computed(() => {
  const style: Record<string, string> = motionStyle.value === undefined ? {} : { ...motionStyle.value }
  Object.assign(style, motionVars.value)
  if (!layout.collapsed.value) style.width = `${layout.width.value}px`
  return style
})

const layout = useReviewPaneLayout(() => props.viewerKey)

const filePath = computed(() => props.contentTitle ?? (dependencyContent.value ? DEPENDENCY_DETAIL_COPY.title : undefined) ?? props.diff?.newPath ?? props.diff?.oldPath ?? REVIEW_ANALYSIS_COPY.exactDiffLabel)
const hasHunks = computed(() => (props.diff?.hunks.length ?? 0) > 0)
const renamedFrom = computed(() => {
  const diff = props.diff
  if (diff === null || diff.status !== 'renamed') return null
  if (diff.oldPath === null || diff.newPath === null) return null
  return REVIEW_DETAIL_PANE_COPY.renamed(diff.oldPath, diff.newPath)
})
const statusNote = computed(() => {
  const diff = props.diff
  if (diff === null) return null
  if (diff.status === 'added') return REVIEW_DETAIL_PANE_COPY.added
  if (diff.status === 'deleted') return REVIEW_DETAIL_PANE_COPY.deleted
  if (diff.status === 'renamed' && !hasHunks.value) return REVIEW_DETAIL_PANE_COPY.renameOnly
  return null
})
const contextNote = computed(() => {
  const diff = props.diff
  if (diff === null || diff.context !== null) return null
  const reason = diff.contextUnavailableReason
  return reason === null ? null : REVIEW_DETAIL_PANE_COPY.contextUnavailable(reason)
})

function onSplitterWidth(px: number): void {
  layout.setWidth(px, containerRef.value?.offsetParent?.clientWidth ?? REVIEW_DETAIL_PANE_MAX_WIDTH_PX)
}

async function closeDependencyContent(): Promise<void> {
  const anchor = dependencyReturnFocus.value
  dependencyReturnFocus.value = null
  dependencyContent.value = false
  dependencyInsights.clearSelection()
  await nextTick()
  if (anchor?.isConnected) anchor.focus({ preventScroll: true })
}

function onClose(): void {
  if (dependencyContent.value) {
    void closeDependencyContent()
    return
  }
  if (closing.value) return
  const reducedMotion = globalThis.matchMedia?.('(prefers-reduced-motion: reduce)').matches === true
  if (props.animationOrigin === null || reducedMotion) {
    emit('close')
    props.returnFocusTo?.focus({ preventScroll: true })
    return
  }
  closing.value = true
}

function finishClose(): void {
  if (!closing.value) return
  emit('close')
  props.returnFocusTo?.focus({ preventScroll: true })
}

function onAnimationEnd(event: AnimationEvent): void {
  if (event.target !== containerRef.value) return
  if (closing.value) finishClose()
  opening.value = false
}

function onKeydown(event: KeyboardEvent): void {
  if (event.key !== 'Escape') return
  event.preventDefault()
  onClose()
}

onMounted(() => {
  if (props.maximizeOnMount && !layout.maximized.value) layout.toggleMaximized()
  headerRef.value?.focus({ preventScroll: true })
  void nextTick(() => {
    const origin = props.animationOrigin
    const target = containerRef.value?.getBoundingClientRect()
    if (origin !== null && target !== undefined && target.width > 0 && target.height > 0) {
      motionVars.value = {
        '--review-motion-x': `${origin.left - target.left}px`,
        '--review-motion-y': `${origin.top - target.top}px`,
        '--review-motion-scale-x': `${origin.width / target.width}`,
        '--review-motion-scale-y': `${origin.height / target.height}`,
      }
      opening.value = true
    } else {
      opening.value = false
    }
  })
})

defineExpose({ toggleCollapsed: layout.toggleCollapsed, toggleMaximized: layout.toggleMaximized, requestClose: onClose })
</script>

<template>
  <aside
    :id="paneId"
    ref="containerRef"
    role="complementary"
    :aria-label="filePath"
    class="review-detail-pane"
    :class="{ collapsed: layout.collapsed.value, maximized: layout.maximized.value, 'review-detail-pane--opening': opening, 'review-detail-pane--closing': closing }"
    :style="paneStyle"
    @animationend="onAnimationEnd"
    @keydown="onKeydown"
  >
    <GcPaneSplitter
      v-if="!layout.collapsed.value"
      :width="layout.width.value"
      :min="REVIEW_DETAIL_PANE_MIN_WIDTH_PX"
      :max="REVIEW_DETAIL_PANE_MAX_WIDTH_PX"
      :default-width="REVIEW_DETAIL_PANE_DEFAULT_WIDTH_PX"
      :controls="paneId"
      @update:width="onSplitterWidth"
      @toggle-collapsed="layout.toggleCollapsed"
    />
    <div
      v-if="layout.collapsed.value"
      class="review-detail-pane-rail"
    >
      <button
        type="button"
        class="review-detail-pane-icon-button"
        :aria-label="REVIEW_DETAIL_PANE_COPY.reopen"
        @click="layout.toggleCollapsed"
      >
        <GcIcon
          :name="REVIEW_DETAIL_PANE_ICONS.reopen"
          size="control"
        />
      </button>
      <span class="review-detail-pane-rail-label">
        {{ filePath }}
      </span>
    </div>
    <div
      v-else
      class="review-detail-pane-body-wrapper"
    >
      <header
        ref="headerRef"
        tabindex="-1"
        class="review-detail-pane-header"
      >
        <span class="review-detail-pane-path">
          {{ filePath }}
        </span>
        <span class="review-detail-pane-spacer" />
        <GcButton
          size="row"
          variant="ghost"
          :disabled="dependencyContent || reviewNodeId === null || marks.pending || marks.scope === null"
          :title="reviewMarkStatus === 'olderHead' ? REVIEW_DETAIL_PANE_COPY.reviewedAtOlderHead : reviewMarkLabel"
          :aria-label="reviewMarkLabel"
          :data-review-mark="reviewMarkStatus"
          @click="reviewNodeId && marks.toggle(reviewNodeId)"
        >
          {{ reviewMarkStatus === 'olderHead' ? REVIEW_DETAIL_PANE_COPY.reviewedAtOlderHead : reviewMarkLabel }}
        </GcButton>
        <button
          type="button"
          class="review-detail-pane-icon-button"
          :aria-label="layout.maximized.value ? REVIEW_DETAIL_PANE_COPY.restore : REVIEW_DETAIL_PANE_COPY.maximize"
          @click="layout.toggleMaximized"
        >
          <GcIcon
            :name="layout.maximized.value ? REVIEW_DETAIL_PANE_ICONS.restore : REVIEW_DETAIL_PANE_ICONS.maximize"
            size="control"
          />
        </button>
        <button
          type="button"
          class="review-detail-pane-icon-button"
          :aria-label="REVIEW_DETAIL_PANE_COPY.collapse"
          @click="layout.toggleCollapsed"
        >
          <GcIcon
            :name="REVIEW_DETAIL_PANE_ICONS.collapse"
            size="control"
          />
        </button>
        <button
          type="button"
          class="review-detail-pane-icon-button"
          :aria-label="REVIEW_DETAIL_PANE_COPY.close"
          @click="onClose"
        >
          <GcIcon
            :name="REVIEW_DETAIL_PANE_ICONS.close"
            size="control"
          />
        </button>
      </header>
      <GcDependencyDetailPane
        v-if="dependencyContent"
        class="flex-1"
        @close="closeDependencyContent"
      />
      <div
        v-show="!dependencyContent"
        ref="bodyRef"
        class="review-detail-pane-body"
        :aria-busy="loading"
      >
        <slot name="content">
          <GcReviewSectionContext v-if="analysis && reviewNodeId" :analysis="analysis" :node-id="reviewNodeId" @select-node="emit('selectNode', $event)" />
          <div
            v-if="loading"
            class="review-detail-pane-busy"
            role="status"
            :aria-label="REVIEW_DETAIL_PANE_COPY.loading"
          >
            <p>
              {{ REVIEW_DETAIL_PANE_COPY.loading }}
            </p>
            <GcSkeleton
              :lines="REVIEW_SKELETON_LINES.diff"
              mono
            />
          </div>
          <div
            v-else-if="error !== null"
            class="review-detail-pane-error"
            role="alert"
          >
            <p class="review-detail-pane-error-title">
              {{ REVIEW_DETAIL_PANE_COPY.errorTitle }}
            </p>
            <p class="review-detail-pane-error-detail">
              {{ error }}
            </p>
            <div class="review-detail-pane-error-actions">
              <GcButton
                v-if="recovery === 'syncAndRetry'"
                size="row"
                variant="primary"
                :disabled="recovering"
                @click="emit('recover')"
              >
                {{ recovering ? REVIEW_RECOVERY_COPY.syncing : REVIEW_RECOVERY_COPY.syncAndRetry }}
              </GcButton>
              <GcButton
                size="row"
                variant="secondary"
                :disabled="recovering"
                @click="emit('retry')"
              >
                {{ REVIEW_DETAIL_PANE_COPY.retry }}
              </GcButton>
            </div>
          </div>
          <GcEmptyState
            v-else-if="diff === null"
            :icon="REVIEW_ANALYSIS_ICONS.diffPlaceholder"
            :line="REVIEW_ANALYSIS_COPY.exactDiffUnavailable"
            :detail="REVIEW_DETAIL_PANE_COPY.empty"
          />
          <template v-else>
            <GcDiffFileHeader
              ref="fileHeaderRef"
              class="review-detail-pane-file-header"
              :file="diff"
            />
            <p
              v-if="renamedFrom !== null"
              class="review-detail-pane-note"
            >
              {{ renamedFrom }}
            </p>
            <p
              v-if="statusNote !== null"
              class="review-detail-pane-note"
            >
              {{ statusNote }}
            </p>
            <p
              v-if="contextNote !== null"
              class="review-detail-pane-note"
            >
              {{ contextNote }}
            </p>
            <p
              v-if="diff.binary"
              class="review-detail-pane-note"
            >
              {{ DIFF_COPY.binary }}
            </p>
            <p
              v-else-if="!hasHunks"
              class="review-detail-pane-note"
            >
              {{ DIFF_COPY.noHunks }}
            </p>
            <GcReviewCommentableDiff
              v-else
              :scroll-container="bodyRef"
              :sticky-header="fileHeaderElement"
              :hunks="diff.hunks"
              embedded-dependency-pane
              :path="diff.newPath ?? diff.oldPath ?? ''"
              :selected-anchor="anchor"
              :context-key="diff.context?.id ?? ''"
              :review-tab-id="reviewTabId"
              :base-oid="baseOid"
              :head-oid="headOid"
              :comments="comments"
              :pr-author="prAuthor"
              :local-analysis-mode="localAnalysisMode"
              @dependency-details="openDependencyContent"
            />
          </template>
        </slot>
      </div>
    </div>
  </aside>
</template>

<style scoped>
.review-detail-pane {
  display: flex;
  flex-direction: row;
  min-height: 0;
  height: 100%;
  background: var(--gc-elev);
  border-left: var(--gc-size-1) solid var(--gc-bd);
}
.review-detail-pane--opening,
.review-detail-pane--closing {
  transform-origin: top left;
  animation: review-detail-pane-morph 180ms ease-out both;
}
.review-detail-pane--closing { animation-direction: reverse; }
@keyframes review-detail-pane-morph {
  from {
    opacity: 0.72;
    transform: translate3d(var(--review-motion-x, 0px), var(--review-motion-y, 0px), 0)
      scale(var(--review-motion-scale-x, 1), var(--review-motion-scale-y, 1));
  }
  to { opacity: 1; transform: translate3d(0, 0, 0) scale(1, 1); }
}
@media (prefers-reduced-motion: reduce) {
  .review-detail-pane--opening,
  .review-detail-pane--closing { animation: none; }
}
.review-detail-pane.collapsed { width: var(--gc-review-detail-collapsed-width); }
.review-detail-pane.maximized { position: absolute; inset: 0; z-index: 10; width: auto !important; }
.review-detail-pane-body-wrapper { display: flex; min-width: 0; flex: 1; flex-direction: column; min-height: 0; }
.review-detail-pane-header {
  display: flex;
  flex: none;
  align-items: center;
  gap: var(--gc-size-8);
  padding: var(--gc-size-8) var(--gc-size-12);
  border-bottom: var(--gc-size-1) solid var(--gc-bd);
}
.review-detail-pane-header:focus-visible { outline: none; }
.review-detail-pane-path { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: var(--gc-font-mono); font-size: var(--gc-size-12); color: var(--gc-tx2); }
.review-detail-pane-spacer { flex: 1; }
.review-detail-pane-icon-button {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: var(--gc-size-24);
  height: var(--gc-size-24);
  border: none;
  background: transparent;
  color: var(--gc-tx2);
  cursor: pointer;
}
.review-detail-pane-icon-button:hover { color: var(--gc-tx); }
.review-detail-pane-body { display: flex; min-height: 0; flex: 1; flex-direction: column; overflow: auto; }
.review-detail-pane-file-header { position: sticky; top: 0; z-index: 2; border-top: var(--gc-size-1) solid var(--gc-bd); }
.review-detail-pane-busy { display: grid; gap: var(--gc-size-10); padding: var(--gc-size-8); }
.review-detail-pane-busy p { color: var(--gc-tx3); font-size: var(--gc-size-11); }
.review-detail-pane-note {
  padding: var(--gc-size-8) var(--gc-size-12);
  color: var(--gc-tx3);
  font-size: var(--gc-size-11);
  line-height: var(--gc-line-body);
}
.review-detail-pane-error {
  display: grid;
  gap: var(--gc-size-8);
  border-left: var(--gc-size-2) solid var(--gc-red);
  background: var(--gc-elev);
  padding: var(--gc-size-10) var(--gc-size-12);
  font-size: var(--gc-size-11);
  line-height: var(--gc-line-body);
}
.review-detail-pane-error-title { color: var(--gc-red); font-weight: 600; }
.review-detail-pane-error-detail { color: var(--gc-tx2); }
.review-detail-pane-error-actions { display: flex; gap: var(--gc-size-8); }
.review-detail-pane-rail { display: flex; flex: 1; flex-direction: column; align-items: center; gap: var(--gc-size-8); padding: var(--gc-size-8) 0; }
.review-detail-pane-rail-label { writing-mode: vertical-rl; text-orientation: mixed; font-size: var(--gc-size-11); color: var(--gc-tx3); }
</style>
