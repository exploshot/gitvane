<script setup lang="ts">
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import GcCountBadge from '@/components/atoms/GcCountBadge.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import { computed, ref, watch } from 'vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcSkeleton from '@/components/molecules/GcSkeleton.vue'
import GcConfirmationDialog from '@/components/molecules/GcConfirmationDialog.vue'
import GcRepositoryUnavailableState from '@/components/molecules/GcRepositoryUnavailableState.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'
import GcRefChip from '@/components/atoms/GcRefChip.vue'
import GcTabs from '@/components/molecules/GcTabs.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcStackImportOffer from '@/components/organisms/GcStackImportOffer.vue'
import GcStackUpstreamMergeBanner from '@/components/organisms/GcStackUpstreamMergeBanner.vue'
import GcStackLaneGraph from '@/components/molecules/GcStackLaneGraph.vue'
import GcStackNodeRow from '@/components/molecules/GcStackNodeRow.vue'
import GcStackCandidateRow from '@/components/molecules/GcStackCandidateRow.vue'
import GcStackRestackPreview from '@/components/molecules/GcStackRestackPreview.vue'
import GcStackSubmissionPreview from '@/components/molecules/GcStackSubmissionPreview.vue'
import GcConflictResolutionPanel from '@/components/organisms/GcConflictResolutionPanel.vue'
import GcStackConflictAgentHook from '@/components/organisms/GcStackConflictAgentHook.vue'
import GcStackRail from '@/components/organisms/GcStackRail.vue'
import { useStackPanel } from '@/composables/useStackPanel'
import { STACK_COLUMN_HEADER_CLASSES, STACK_CONFIRMATION_HOOKS, STACK_CONFIRMATION_UI, STACK_LOADING_SKELETON_LINES, STACK_RESTORE_POINT_PREVIEW_LIMIT } from '@/constants/stackView'
import { SECTION_LABEL_CLASSES } from '@/constants/shell'
import { isRepositoryPathUnavailableCode } from '@/constants/repositoryUnavailable'

const props = defineProps<{ repoPath: string | null }>()
const emit = defineEmits<{ openHistory: [oid: string]; openDiff: [oldOid: string, newOid: string] }>()
const {
  stacks, state, repositoryReady, loadFailed, pathUnavailable, stack, visibleStacks, visibleReconciliationError, expandedCommits,
  summaryCounts, rowSummary, rowOutcome, toggleCommits, checkoutStackBranch, adoptTip, adoptCandidate,
  resolveRowConflict, openHistory, openDiff, openPullRequest, copyBranchName, nativeChildByBranch, showRecoveries,
  expandedOperations, confirmingUndo, confirmingCheckoutRefresh, confirmingRestorePointId, confirmingRestorePointRefreshId, selectedBranch, presentationMode,
  editingTitle, titleDraft, importReview, createStackOpen, createStackName, createStackTrunk, createStackBranch,
  createStackBranches, createStackInitialBranches, openCreateStack, submitCreateStack, previewDismissed, resolverOpen, showRestackPreview,
  previewBusy, selectedNode, selectedEdges, selectedSubtreeSize, selectedGate, selectedChildren, walkPosition,
  restorePoints, timeline, modeOptions, chooseMode, stackTitle, beginRename, saveStackName,
  stackFork, stackHealth, branchParent, pullRequestStatus, pullRequestDetail, operationBranchNames, timelineLabel,
  toggleOperation, relativeTimestamp, dateTime, openImport, walkBranch, shapeLabel, canonicalStepOrder,
  nodeOutcome, nodeColors, branchTips, trunkAvailable, continueUpstreamMergeScan, orderedNodes, nextSteps,
  operation, pauses, selectedPause, pausedBranches, canAbort, canCleanUp, restoredOperationId,
  skipped, skippedRows, canUndo, mutationBusy, staleCheckoutRefused, recoveries, provenanceLabel,
  nodeVerdict, nodeMergeBaseCollapse, pausedAnchorDecline, pausedAnchorExplanation, pausedAnchorReparentLabel, pausedAnchorNextStep, nodeResolutionTier,
  nodeResolutionDetail, nodeJoin, operationLabel, selectRecovery, canRecoverSubmission, recoverSubmission, prepareTimelineUndo,
  selectStack, buildPreview, applyRestack, previewSubmission, confirmSubmission, cancelSubmissionPreview, continueNode,
  skipNode, abortOperation, reparentPausedBranch, undoRestack, restorePoint, refreshStaleCheckout, refreshRestorePointCheckout,
  STACK_VIEW_COPY, STACK_ROW_COPY, STACK_STEP_LABELS, STACK_ACTION_LABELS, STACK_OUTCOME_LABELS, isStackScopeExclusion, stackNodeDepth,
  STACK_COPY, STACK_JOIN_GATE_LABELS, STACK_JOIN_GATE_TONES, STACK_OPERATION_STATE_TONES, STACK_RESTORE_POINT_CHECKOUT_STALE, STACK_RESTORE_POINT_REFUSAL_COPY
} = useStackPanel(props, emit)
const showAllRestorePoints = ref(false)
const expandedRestorePoints = ref<string[]>([])
const visibleRestorePoints = computed(() => showAllRestorePoints.value ? restorePoints.value : restorePoints.value.slice(0, STACK_RESTORE_POINT_PREVIEW_LIMIT))
const showRestoreAside = computed(() => stack.value === null && (restorePoints.value.length > 0 || state.value.restorePointLoadState === 'error'))
watch(() => state.value.stacks.length, (count, previous) => {
  if (previous === 0 && count > 0) importReview.value = false
})
const latestUndoableRestackId = computed(() => timeline.value.find((entry) => entry.kind === 'restack' && entry.state.kind === 'completed' && state.value.restoresByStack[entry.stackId]?.operationId !== entry.id)?.id ?? null)
const previewActionLabel = computed(() => {
  if (state.value.previewState === 'loading') return STACK_COPY.buildingPreview
  if (skippedRows.value.size > 0) return STACK_COPY.retrySkipped
  if (summaryCounts.value.complete && visibleReconciliationError.value === null && summaryCounts.value.restack > 0) {
    return STACK_VIEW_COPY.restackBranches(summaryCounts.value.restack)
  }
  return STACK_COPY.buildPreview
})

function requiredSummaryTipOid(branchName: string): string {
  const tipOid = rowSummary(branchName)?.tipOid
  if (tipOid === null || tipOid === undefined) throw new Error('Stack branch summary has no tip')
  return tipOid
}

function toggleRestorePoint(operationId: string) {
  expandedRestorePoints.value = expandedRestorePoints.value.includes(operationId)
    ? expandedRestorePoints.value.filter((id) => id !== operationId)
    : [...expandedRestorePoints.value, operationId]
}
</script>

<template>
  <section :aria-label="STACK_COPY.heading" class="sp-shell" :class="{ 'sp-shell--with-inspector': repositoryReady && state.loadState === 'ready' && stack !== null, 'sp-shell--with-restores': repositoryReady && state.loadState === 'ready' && showRestoreAside }">
    <GcRepositoryUnavailableState v-if="pathUnavailable" reason="repository" />
    <GcRepositoryUnavailableState v-else-if="loadFailed" reason="loadFailure" data-stack-load-error />
    <template v-else>
    <GcStackRail
      :repository-ready="repositoryReady" :state="state" :stack="stack"
      :visible-stacks="visibleStacks" :show-recoveries="showRecoveries"
      :recoveries="recoveries" :mutation-busy="mutationBusy"
      :stack-title="stackTitle" :stack-health="stackHealth"
      :shape-label="shapeLabel" :provenance-label="provenanceLabel"
      :operation-label="operationLabel" @select-stack="selectStack"
      @select-recovery="selectRecovery" @review-recoveries="showRecoveries = true"
    />
    <GcSurface variant="island" as="main" class="sp-main">
      <div id="stack-import-review" />
      <div v-show="!importReview || !repositoryReady || state.loadState !== 'ready'" class="sp-main-content">
      <GcStackImportOffer v-if="repositoryReady && state.loadState === 'ready' && state.stacks.length > 0" :repo-path="repoPath" review-target="#stack-import-review" :review-open="importReview" @review="importReview = $event" />
      <GcEmptyState v-if="!repositoryReady" icon="branch" :line="STACK_COPY.idle" data-stack-unavailable />
          <GcSkeleton v-if="repositoryReady && state.loadState === 'loading'" data-stack-loading :label="STACK_COPY.loading" :lines="STACK_LOADING_SKELETON_LINES" />
          <section v-if="state.loadState === 'ready' && state.discoveryState === 'available' && state.discoveryCandidates.length > 0" class="min-w-0 border-b border-bd" data-stack-candidates>
            <GcSectionHeader variant="eyebrow" as="h3" :class="STACK_COLUMN_HEADER_CLASSES" :title="STACK_COPY.discoveryCandidates" />
            <div class="px-gc-8 py-gc-6">
              <GcStackCandidateRow
                v-for="candidate in state.discoveryCandidates" :id="candidate.stack.id" :key="candidate.stack.id"
                :trunk-branch="candidate.stack.trunkBranch"
                :branches="candidate.stack.nodes.map((node) => node.branchName)"
                :overlapping-stack-ids="candidate.overlappingStackIds" :busy="mutationBusy"
                @adopt="adoptCandidate"
              />
            </div>
          </section>
          <GcEmptyState
            v-if="state.loadState === 'ready' && state.stacks.length === 0" icon="branch"
            :line="state.discoveryState === 'repositoryUnavailable' || state.discoveryCandidates.length > 0 || state.importDetection.kind === 'importable' ? STACK_VIEW_COPY.noStacks : STACK_COPY.empty"
            :detail="state.discoveryState === 'repositoryUnavailable' ? STACK_VIEW_COPY.repositoryUnavailable : state.discoveryCandidates.length > 0 ? STACK_VIEW_COPY.candidatesReason : state.importDetection.kind === 'importable' ? STACK_VIEW_COPY.importableReason : state.importDetection.kind === 'unsupportedVersion' ? STACK_VIEW_COPY.unsupportedReason : STACK_VIEW_COPY.noStacksReason"
            layout="stage" data-stack-empty
          >
            <div class="sp-empty-offer">
              <div class="sp-empty-actions">
                <GcButton data-stack-create variant="primary" @click="openCreateStack">{{ STACK_VIEW_COPY.createStack }}</GcButton>
                <GcButton v-if="state.importDetection.kind !== 'importable'" data-stack-import variant="secondary" @click="openImport">{{ STACK_VIEW_COPY.importStack }}</GcButton>
              </div>
              <GcStackImportOffer :repo-path="repoPath" review-target="#stack-import-review" :review-open="importReview" @review="importReview = $event" />
            </div>
          </GcEmptyState>
          <GcEmptyState v-if="state.loadState === 'ready' && stack?.nodes.length === 0 && !trunkAvailable" icon="branch" line="" data-stack-trunk-unavailable />
          <GcSurface variant="island" v-else-if="state.loadState === 'ready' && stack?.nodes.length === 0" class="sp-trunk-empty" data-stack-trunk-empty>
            <GcSectionHeader variant="eyebrow" class="sp-empty-top" :class="STACK_COLUMN_HEADER_CLASSES" :title="STACK_VIEW_COPY.stackOverview"><template #actions><GcRefChip :label="stack.trunkBranch" tone="trunk" /></template></GcSectionHeader>
            <div class="sp-empty-hero"><div class="sp-empty-copy">
              <p :class="SECTION_LABEL_CLASSES">{{ STACK_VIEW_COPY.buildFromTrunk }}</p>
              <GcEmptyState class="sp-trunk-message" icon="branch" layout="stage" appearance="stackTrunk" heading :line="STACK_VIEW_COPY.trunkOnlyHeading" :detail="STACK_VIEW_COPY.trunkOnlyDetail(stack.trunkBranch)">
                <GcButton data-stack-create variant="primary" @click="openCreateStack">{{ STACK_VIEW_COPY.createStack }}</GcButton>
                <GcButton v-if="state.importDetection.kind !== 'importable'" data-stack-import variant="secondary" @click="openImport">{{ STACK_VIEW_COPY.importStack }}</GcButton>
              </GcEmptyState>
            </div>
            </div>
            <div class="sp-empty-bottom"><GcStatusPill tone="success" :label="STACK_VIEW_COPY.healthyTrunk" /><span>{{ STACK_VIEW_COPY.readyForBranch }}</span></div>
          </GcSurface>

      <form v-if="createStackOpen && repositoryReady && state.loadState === 'ready'" data-stack-create-form class="sp-create-form" @submit.prevent="submitCreateStack">
        <GcFormField :label="STACK_VIEW_COPY.createStackName"><GcTextInput v-model="createStackName" data-stack-create-name :disabled="state.createBusy" /></GcFormField>
        <GcFormField :label="STACK_VIEW_COPY.createStackTrunk"><GcSelect v-model="createStackTrunk" data-stack-create-trunk :disabled="state.createBusy || createStackBranches.length === 0"><option v-for="branch in createStackBranches" :key="branch" :value="branch">{{ branch }}</option></GcSelect></GcFormField>
        <GcFormField :label="STACK_VIEW_COPY.createStackInitialBranch"><GcSelect v-model="createStackBranch" data-stack-create-branch :disabled="state.createBusy || createStackInitialBranches.length === 0"><option v-for="branch in createStackInitialBranches" :key="branch" :value="branch">{{ branch }}</option></GcSelect></GcFormField>
        <GcButton data-stack-create-save variant="primary" :disabled="state.createBusy || createStackInitialBranches.length === 0" @click="submitCreateStack">{{ STACK_VIEW_COPY.createStackSave }}</GcButton>
        <GcButton data-stack-create-cancel variant="ghost" :disabled="state.createBusy" @click="createStackOpen = false">{{ STACK_VIEW_COPY.createStackCancel }}</GcButton>
      </form>

      <template v-if="repositoryReady && state.loadState === 'ready' && state.discoveryState === 'available' && stack !== null && stack.nodes.length > 0">
        <GcSurface variant="island" as="header" class="sp-title"><div class="sp-title-meta">
          <GcSectionHeader variant="eyebrow" :title="STACK_VIEW_COPY.stackOverview" />
          <GcStatusPill data-stack-provenance-badge tone="neutral" :label="provenanceLabel(stack)" />
        </div>
        <div class="sp-title-name"><h2>{{ stackTitle(stack) }}</h2><GcButton data-stack-rename variant="ghost" :disabled="mutationBusy" @click="beginRename">{{ STACK_VIEW_COPY.renameStack }}</GcButton></div>
        <div v-if="editingTitle" class="sp-name-editor"><GcFormField inline :label="STACK_VIEW_COPY.nameLabel"><GcTextInput id="stack-display-name" v-model="titleDraft" data-stack-name-input :disabled="state.renameBusy" @keydown.enter.prevent="saveStackName" /></GcFormField><GcButton data-stack-rename-save :disabled="state.renameBusy" @click="saveStackName">{{ STACK_VIEW_COPY.saveName }}</GcButton><GcButton data-stack-rename-cancel variant="ghost" :disabled="state.renameBusy" @click="editingTitle = false">{{ STACK_VIEW_COPY.cancelName }}</GcButton></div>

        <p class="sp-subtitle">{{ STACK_VIEW_COPY.builtOn(stack.trunkBranch, stack.nodes.length, '') }}<GcOidToken :oid="stackFork(stack)" mode="full" /></p>
        <div class="sp-mode-row"><GcTabs :label="STACK_VIEW_COPY.mode" :model-value="presentationMode" :tabs="modeOptions" @update:model-value="chooseMode" /><GcSectionHeader variant="eyebrow" :title="STACK_ROW_COPY.summary" /></div>
        <div class="sp-summary" role="status" data-stack-summary>
          <template v-if="summaryCounts.complete">
            <GcStatusPill tone="success" :label="STACK_ROW_COPY.inSyncCount(summaryCounts.inSync)" dot />
            <GcStatusPill tone="warning" :label="STACK_ROW_COPY.restackCount(summaryCounts.restack)" dot />
            <GcStatusPill tone="info" :label="STACK_ROW_COPY.driftCount(summaryCounts.drifted)" dot />
          </template>
          <time v-if="state.lastRefreshedAt !== null" :datetime="dateTime(state.lastRefreshedAt)" class="sp-updated">{{ STACK_ROW_COPY.lastRefresh(relativeTimestamp(state.lastRefreshedAt)) }}</time>
          <span v-else class="sp-updated">{{ STACK_ROW_COPY.neverRefreshed }}</span>
        </div><div class="sp-tools">
              <GcButton
                data-stack-build-preview variant="primary" :disabled="previewBusy || mutationBusy"
                @click="buildPreview()"
              >
                {{ previewActionLabel }}
              </GcButton>
              <GcButton
                data-stack-submission-preview-open variant="secondary"
                :disabled="previewBusy || mutationBusy"
                @click="previewSubmission()"
              >
                {{ STACK_COPY.submissionPreview }}
              </GcButton>
          <GcButton data-stack-check-merges variant="ghost" :disabled="mutationBusy" @click="continueUpstreamMergeScan">{{ STACK_VIEW_COPY.checkMerges }}</GcButton>
          <GcButton data-stack-more class="sp-more" variant="secondary" :aria-label="STACK_VIEW_COPY.moreActions" @click="showRecoveries = !showRecoveries">{{ STACK_VIEW_COPY.moreGlyph }}</GcButton>
        </div></GcSurface>

        <GcButton v-if="state.branchSummaryState === 'error'" data-stack-row-retry @click="repoPath !== null && stacks.readBranchSummaries(repoPath, stack)">{{ STACK_ROW_COPY.retry }}</GcButton>
        <p v-if="showRestackPreview && state.preview?.rootBranch" data-stack-preview-scope>{{ STACK_VIEW_COPY.subtreeScope(state.preview.rootBranch) }}</p>
        <p v-if="state.submissionPreview?.rootBranch" data-stack-submission-scope>{{ STACK_VIEW_COPY.subtreeScope(state.submissionPreview.rootBranch) }}</p>
        <GcStackUpstreamMergeBanner v-if="state.submissionPreview === null && (state.upstreamMergeBanner === null || state.upstreamMergeBanner.stackId === stack.id)" :repo-path="repoPath" @continue-scan="continueUpstreamMergeScan" />
        <p v-if="state.upstreamMergeReparentedEdge !== null" data-stack-reparent-upstream-merge-done role="status">{{ STACK_COPY.upstreamMergeReparented(state.upstreamMergeReparentedEdge.childBranch, state.upstreamMergeReparentedEdge.parentBranch) }}</p>

          <GcSurface variant="island" class="sp-lanes" :data-stack-mode="presentationMode"><div class="sp-branches-head"><strong>{{ STACK_VIEW_COPY.branches }}</strong><span>{{ STACK_VIEW_COPY.branchHint }}</span></div><GcStackLaneGraph :stack="stack" :canonical-step-order="canonicalStepOrder" :native-child-by-branch="presentationMode === 'native' ? nativeChildByBranch : {}" :selected-branch="selectedBranch" :current-branch="state.branchSummaries.find((row) => row.checkedOut)?.branchName ?? null" :node-colors="nodeColors" :expanded-branches="expandedCommits" :compact="presentationMode === 'native'" :show-step="false" :show-legend="false" :overview="presentationMode === 'tree'" @select="selectedBranch = $event">
            <template #state="{ row }">
              <GcStackNodeRow v-if="row.node !== null" compact lane :branch-name="row.branchName" :verdict="!showRestackPreview || nodeOutcome(row.branchName) !== null ? null : nodeVerdict(row.branchName)"
                :outcome="nodeOutcome(row.branchName)" :state-label="state.submissionPreview?.layersBottomToTop.some((layer) => layer.branchName === row.branchName) ? STACK_VIEW_COPY.layer(stackNodeDepth(stack, row.branchName) + 1) : undefined" :depth="stackNodeDepth(stack, row.branchName)"
                :parent-branches="stack.edges.filter((edge) => edge.childBranch === row.branchName).map((edge) => edge.parentBranch).join(', ')"
                :paused="pausedBranches.has(row.branchName)" :skipped="skippedRows.has(row.branchName)"
                :frozen="stack.frozenBranches?.includes(row.branchName) === true"
                :merge-base-collapse="nodeMergeBaseCollapse(row.branchName)" :join="nodeJoin(row.branchName)" />
              <GcStatusPill v-else tone="success" :label="STACK_VIEW_COPY.trunk" />
            </template>
            <template #pull-request="{ row }">
              <GcStatusPill v-if="row.node !== null" :tone="pullRequestStatus(row.branchName).tone" :label="pullRequestStatus(row.branchName).label" />
            </template>
            <template #parent-base="{ row }">
              <span v-if="row.node !== null && branchParent(row.branchName) !== null" :title="branchParent(row.branchName)?.name">{{ STACK_VIEW_COPY.parentBase(branchParent(row.branchName)!.name, '') }}<GcOidToken :oid="branchParent(row.branchName)!.fork" mode="full" /></span>
              <span v-else>{{ STACK_VIEW_COPY.forkPoint('') }}<GcOidToken :oid="stackFork(stack)" mode="full" /></span>
            </template>
            <template #tip="{ row }"><GcOidToken v-if="row.node === null" :oid="stackFork(stack)" mode="full" /><GcOidToken v-else-if="rowSummary(row.branchName)?.tipOid" :oid="requiredSummaryTipOid(row.branchName)" mode="compact" /></template>
            <template #ahead-behind="{ row }"><span v-if="row.node !== null && rowSummary(row.branchName)?.unavailable === null">{{ STACK_VIEW_COPY.aheadBehindCompact(rowSummary(row.branchName)!.ahead, rowSummary(row.branchName)!.behind) }}</span></template>
            <template #details="{ row }">
              <div v-if="row.node !== null" class="sp-row-details" :data-stack-row-details="row.branchName">
                <div class="sp-row-meta">
                  <span>{{ STACK_VIEW_COPY.tip }} <GcOidToken v-if="rowSummary(row.branchName)?.tipOid" :oid="requiredSummaryTipOid(row.branchName)" mode="compact" /></span>
                  <GcStatusPill v-if="rowSummary(row.branchName)?.checkedOut" tone="success" :label="STACK_ROW_COPY.checkedOut" />
                  <span v-if="rowSummary(row.branchName) && rowSummary(row.branchName)?.unavailable === null" data-stack-ahead-behind>{{ STACK_ROW_COPY.aheadBehind(rowSummary(row.branchName)!.ahead, rowSummary(row.branchName)!.behind) }}</span>
                  <span v-if="rowSummary(row.branchName) && rowSummary(row.branchName)?.unavailable === null" data-stack-change-size>{{ STACK_ROW_COPY.changeSize(rowSummary(row.branchName)!.filesChanged, rowSummary(row.branchName)!.additions, rowSummary(row.branchName)!.deletions) }}</span>
                  <span v-if="row.node.providerBinding && !pullRequestStatus(row.branchName).unavailable" data-stack-pr-state>{{ row.node.providerBinding.provider }} #{{ row.node.providerBinding.changeRequestNumber }} · {{ rowSummary(row.branchName)?.pullRequest?.state }}</span>
                  <span v-if="!pullRequestStatus(row.branchName).unavailable && rowSummary(row.branchName)?.pullRequest?.ciStatus" data-stack-pr-ci>{{ STACK_ROW_COPY.ci(rowSummary(row.branchName)!.pullRequest!.ciStatus!) }}</span>
                  <span v-if="!pullRequestStatus(row.branchName).unavailable && rowSummary(row.branchName)?.pullRequest?.reviewDecision" data-stack-pr-review>{{ STACK_ROW_COPY.review(rowSummary(row.branchName)!.pullRequest!.reviewDecision!) }}</span>
                </div>
                <div class="sp-row-actions">
                  <GcButton :data-stack-checkout="row.branchName" size="row" variant="ghost" :disabled="mutationBusy || rowSummary(row.branchName)?.checkedOut" @click.stop="checkoutStackBranch(row.branchName)">{{ STACK_ROW_COPY.checkout }}</GcButton>
                  <GcButton :data-stack-restack="row.branchName" size="row" variant="ghost" :disabled="mutationBusy || previewBusy" @click.stop="buildPreview(row.branchName)">{{ STACK_ROW_COPY.restack }}</GcButton>
                  <GcButton v-if="nodeOutcome(row.branchName) === 'conflicted'" :data-stack-resolve="row.branchName" size="row" variant="ghost" @click.stop="resolveRowConflict(row.branchName)">{{ STACK_ROW_COPY.resolveConflict }}</GcButton>
                  <GcButton v-if="nodeOutcome(row.branchName) === 'parentMerged'" :data-stack-review-merge="row.branchName" size="row" variant="ghost" @click.stop="continueUpstreamMergeScan">{{ STACK_ROW_COPY.reviewMerge }}</GcButton>
                  <GcButton v-if="rowSummary(row.branchName)?.canAdoptTip && (rowOutcome(row.branchName) === 'tipMovedExternally' || rowOutcome(row.branchName) === 'parentMovedAndTipMovedExternally')" :data-stack-adopt="row.branchName" size="row" variant="ghost" :disabled="mutationBusy || state.branchActionBusy !== null" @click.stop="adoptTip(row.branchName)">{{ STACK_ROW_COPY.adoptTip }}</GcButton>
                  <GcButton :data-stack-history="row.branchName" size="row" variant="ghost" :disabled="rowSummary(row.branchName)?.tipOid == null || rowSummary(row.branchName)?.unavailable !== null" @click.stop="openHistory(row.branchName)">{{ STACK_ROW_COPY.openHistory }}</GcButton>
                  <GcButton :data-stack-diff="row.branchName" size="row" variant="ghost" :disabled="rowSummary(row.branchName)?.tipOid == null || rowSummary(row.branchName)?.baseOid == null || rowSummary(row.branchName)?.unavailable !== null" @click.stop="openDiff(row.branchName)">{{ STACK_ROW_COPY.openDiff }}</GcButton>
                  <GcButton v-if="row.node.providerBinding" :data-stack-open-pr="row.branchName" size="row" variant="ghost" @click.stop="openPullRequest(row.branchName)">{{ STACK_ROW_COPY.openPullRequest }}</GcButton>
                  <GcButton :data-stack-copy="row.branchName" size="row" variant="ghost" @click.stop="copyBranchName(row.branchName)">{{ STACK_ROW_COPY.copyName }}</GcButton>
                  <GcButton :data-stack-toggle-commits="row.branchName" size="row" variant="ghost" :aria-expanded="expandedCommits.includes(row.branchName)" :disabled="!rowSummary(row.branchName) || rowSummary(row.branchName)?.unavailable !== null" @click.stop="toggleCommits(row.branchName)">{{ expandedCommits.includes(row.branchName) ? STACK_ROW_COPY.hideCommits : STACK_ROW_COPY.showCommits }}<template v-if="rowSummary(row.branchName)?.unavailable === null"> · {{ STACK_ROW_COPY.commits(rowSummary(row.branchName)!.ahead) }}</template></GcButton>
                </div>
                <div v-if="expandedCommits.includes(row.branchName)" class="sp-row-commits" :data-stack-commits="row.branchName">
                  <ol><li v-for="commit in rowSummary(row.branchName)?.commits ?? []" :key="commit.oid"><GcListRow :full-title="commit.subject" density="compact" @click.stop="emit('openHistory', commit.oid)"><template #leading><GcOidToken :oid="commit.oid" mode="compact" /></template><template #title>{{ commit.subject }}</template></GcListRow></li></ol>
                  <p v-if="rowSummary(row.branchName)?.commitsTruncated">{{ STACK_ROW_COPY.moreCommits }}</p>
                </div>

              </div>
              <span v-else />
            </template>
          </GcStackLaneGraph></GcSurface>


              <GcStackRestackPreview
                v-if="state.preview !== null && showRestackPreview" :stack="stack" :preview="state.preview"
                :next-steps="nextSteps" :applying="state.applyBusy" :blocked="mutationBusy" :branch-tips="branchTips"
                @apply="applyRestack" @cancel="previewDismissed = true"
              />

              <GcStackSubmissionPreview
                v-if="state.submissionPreview !== null || state.submissionReceipt !== null"
                :preview="state.submissionPreview" :receipt="state.submissionReceipt" :busy="state.submissionBusy"
                @confirm="confirmSubmission" @cancel="cancelSubmissionPreview"
              />
      </template>
            <div v-if="operation !== null && restoredOperationId !== operation.id && !showRestackPreview && state.submissionPreview === null" data-ui="stacks.operation" class="flex flex-col gap-gc-8 border-t border-bd pt-gc-12">
              <details v-if="stack !== null && operation.stackId === stack.id" data-stack-operation-history>
                <summary class="text-gc-12 text-tx2">{{ STACK_COPY.operationHistory }}</summary>
                <ol>
                  <GcStackNodeRow
                    v-for="node in orderedNodes" :key="node.branchName"
                    :branch-name="node.branchName" :verdict="null" historical
                    :resolution-tier="nodeResolutionTier(node.branchName)"
                    :resolution-detail="nodeResolutionDetail(node.branchName)"
                  />
                </ol>
              </details>
              <table v-if="operation.steps.length > 0" data-stack-step-table class="sp-table">
                <caption>{{ STACK_VIEW_COPY.steps }}</caption>
                <thead><tr><th>{{ STACK_VIEW_COPY.step }}</th><th>{{ STACK_VIEW_COPY.branch }}</th><th>{{ STACK_VIEW_COPY.action }}</th><th>{{ STACK_VIEW_COPY.state }}</th></tr></thead>
                <tbody><tr v-for="step in operation.steps" :key="step.ordinal"><td>{{ step.ordinal + 1 }}</td><td>{{ step.branchName }}</td><td>{{ STACK_ACTION_LABELS[step.action.kind] }}</td><td>{{ isStackScopeExclusion(operation, step) ? STACK_VIEW_COPY.outsideSubtree : STACK_STEP_LABELS[step.state] }}</td></tr></tbody>
              </table>
              <GcStatusPill
                :data-stack-operation-state="operation.state.kind"
                :tone="operation.state.kind === 'completed' && skipped.roots.length > 0 ? 'warning' : STACK_OPERATION_STATE_TONES[operation.state.kind]"
                :label="operationLabel(operation)"
              />
              <template v-if="operation.state.kind === 'paused' && selectedPause !== null">
                <nav v-if="pauses.length > 1" class="flex flex-wrap gap-gc-4">
                  <GcButton unstyled
                    v-for="pause in pauses" :key="pause.branchName" type="button"
                    :data-stack-select-pause="pause.branchName"
                    class="rounded-gc-6 border px-gc-8 py-gc-4 text-gc-11_5"
                    :class="pause.branchName === selectedPause.branchName ? 'border-ac text-tx' : 'border-bd text-tx2'"
                    @click="repoPath !== null && stacks.selectPause(repoPath, pause.branchName)"
                  >{{ pause.branchName }}</GcButton>
                </nav>
                <section
                  v-if="pausedAnchorDecline !== null && pausedAnchorExplanation !== null"
                  :data-stack-pause-anchor-decline="pausedAnchorDecline"
                  class="flex flex-col gap-gc-4 rounded-gc-6 border border-amber p-gc-8"
                >
                  <GcSectionHeader variant="eyebrow" as="h4" :title="STACK_COPY.anchorDeclineHeading" class="mt-gc-8" />
                  <p class="text-gc-11_5 text-tx2">{{ pausedAnchorExplanation }}</p>
                  <p data-stack-pause-anchor-next-step class="text-gc-11_5 text-tx2">{{ pausedAnchorNextStep }}</p>
                  <GcButton
                    v-if="pausedAnchorReparentLabel !== null" data-stack-pause-reparent-upstream-merge
                    :disabled="state.upstreamMergeReparentBusy || mutationBusy" @click="reparentPausedBranch"
                  >{{ state.upstreamMergeReparentBusy ? STACK_COPY.upstreamMergeReparenting : pausedAnchorReparentLabel }}</GcButton>
                </section>
                <section v-if="selectedPause.divergedPaths.length > 0" data-stack-diverged class="rounded-gc-6 border border-amber p-gc-8">
                  <GcSectionHeader variant="eyebrow" as="h4" :title="STACK_COPY.divergedHeading" class="mt-gc-8" />
                  <p class="text-gc-11_5 text-tx2">{{ STACK_COPY.divergedExplainer }}</p>
                  <ul class="mt-gc-4 flex flex-col gap-gc-2">
                    <li v-for="path in selectedPause.divergedPaths" :key="path" class="font-mono text-gc-11_5 text-tx2">{{ path }}</li>
                  </ul>
                </section>
                <div data-stack-pause-details class="sp-pause">
                  <strong>{{ selectedPause.branchName }}</strong>
                  <p>{{ STACK_VIEW_COPY.worktree }}: <code>{{ selectedPause.worktreePath }}</code></p>
                  <GcSectionHeader variant="eyebrow" as="h4" :title="STACK_VIEW_COPY.conflicts" />
                  <ul><li v-for="path in selectedPause.conflictedPaths" :key="path">{{ path }}</li></ul>
                  <ul><li v-for="branch in selectedPause.blockedDescendants" :key="branch">{{ branch }}</li></ul>
                  <GcButton data-stack-open-resolver :aria-expanded="resolverOpen" @click="resolverOpen = !resolverOpen">{{ STACK_VIEW_COPY.resolver }}</GcButton>
                </div>
                <GcConflictResolutionPanel v-if="resolverOpen" :repo-path="selectedPause.worktreePath">
                  <template v-if="selectedPause.reason === 'conflict' && repoPath !== null" #agent>
                    <GcStackConflictAgentHook
                      :repo-path="repoPath" :operation-id="operation.id" :branch-name="selectedPause.branchName"
                      @applied="resolverOpen = false"
                    />
                  </template>
                </GcConflictResolutionPanel>
                <div class="flex gap-gc-8">
                  <GcButton data-stack-continue :disabled="state.operationBusy" variant="primary" @click="continueNode(selectedPause.branchName)">{{ STACK_COPY.continue }}</GcButton>
                  <GcButton data-stack-skip :disabled="state.operationBusy" @click="skipNode(selectedPause.branchName)">{{ STACK_COPY.skip }}</GcButton>
                </div>
              </template>
              <GcButton v-if="canAbort" data-stack-abort :disabled="state.operationBusy" @click="abortOperation">
                {{ state.operationBusy ? STACK_COPY.aborting : STACK_COPY.abort }}
              </GcButton>
              <GcButton v-if="canCleanUp" data-stack-cleanup :disabled="state.operationBusy" @click="abortOperation">
                {{ state.operationBusy ? STACK_COPY.cleaningUp : STACK_COPY.cleanUp }}
              </GcButton>

              <template v-if="canUndo">
                <GcButton
                  v-if="!confirmingUndo" data-stack-undo :disabled="mutationBusy"
                  @click="confirmingUndo = true"
                >{{ STACK_COPY.undo }}</GcButton>
                <GcConfirmationDialog
                  v-else :body="STACK_COPY.undoConfirmQuestion"
                  :busy="mutationBusy" :cancel-disabled="mutationBusy"
                  :cancel-label="STACK_COPY.undoCancel"
                  :confirm-label="state.restoreBusy ? STACK_COPY.undoing : STACK_COPY.undoConfirm"
                  :ui="STACK_CONFIRMATION_UI.undo" :hooks="STACK_CONFIRMATION_HOOKS.undo" @confirm="undoRestack" @cancel="confirmingUndo = false"
                />
              </template>
            </div>

      </div>
    </GcSurface>
    <GcSurface variant="island" v-if="repositoryReady && state.loadState === 'ready' && (stack !== null || showRestoreAside)" as="aside" :class="stack === null ? 'sp-restores-aside' : 'sp-inspector'">

        <GcSurface variant="island" v-if="stack !== null && stack.nodes.length > 0" as="section" class="sp-detail" data-stack-selected-detail>
          <GcSectionHeader variant="eyebrow" :title="STACK_VIEW_COPY.details" />
          <template v-if="selectedNode !== null">
            <GcSectionHeader variant="eyebrow" as="h3" :title="rowSummary(selectedNode.branchName)?.checkedOut ? STACK_VIEW_COPY.branchState : STACK_VIEW_COPY.selectedBranch" class="my-gc-12" />
            <strong class="sp-detail-branch font-mono">{{ selectedNode.branchName }}</strong>
            <GcStatusPill v-if="selectedGate !== null" :tone="STACK_JOIN_GATE_TONES[selectedGate]" :label="STACK_JOIN_GATE_LABELS[selectedGate]" />
            <dl>
              <dt>{{ STACK_VIEW_COPY.state }}</dt><dd><GcStatusPill :tone="rowOutcome(selectedNode.branchName) === 'inSync' ? 'success' : 'neutral'" :label="rowOutcome(selectedNode.branchName) === null ? STACK_COPY.nodeNotChecked : STACK_OUTCOME_LABELS[rowOutcome(selectedNode.branchName)!]" /></dd>
              <template v-for="edge in selectedEdges" :key="edge.parentBranch"><dt>{{ STACK_VIEW_COPY.parent }}</dt><dd><GcOidToken :oid="edge.forkOid" mode="compact" /></dd></template>
              <dt>{{ STACK_VIEW_COPY.tip }}</dt><dd><GcOidToken :oid="selectedNode.tipOid" mode="compact" /></dd>
              <dt>{{ STACK_VIEW_COPY.children }}</dt><dd>{{ selectedChildren.join(', ') }}</dd>
              <dt>{{ STACK_VIEW_COPY.subtree }}</dt><dd>{{ selectedSubtreeSize }}</dd>
              <dt>{{ STACK_VIEW_COPY.pullRequest }}</dt><dd><GcStatusPill :tone="pullRequestDetail(selectedNode.branchName).tone" :label="pullRequestDetail(selectedNode.branchName).label" /></dd>
              <dt>{{ STACK_VIEW_COPY.base }}</dt><dd>{{ selectedNode.providerBinding?.targetBranch ?? '' }}</dd>
              <dt>{{ STACK_VIEW_COPY.aheadBehind }}</dt><dd>{{ rowSummary(selectedNode.branchName)?.unavailable === null ? `${rowSummary(selectedNode.branchName)!.ahead} / ${rowSummary(selectedNode.branchName)!.behind}` : '' }}</dd>
            </dl>
            <details class="sp-detail-actions"><summary>{{ STACK_VIEW_COPY.branchActions }}</summary><div class="sp-tools">
              <GcButton data-stack-restack-subtree :disabled="previewBusy || mutationBusy" @click="buildPreview(selectedNode.branchName)">{{ STACK_VIEW_COPY.restackSubtree }}</GcButton>
              <GcButton data-stack-submit-subtree :disabled="previewBusy || mutationBusy" @click="previewSubmission(selectedNode.branchName)">{{ STACK_VIEW_COPY.submitSubtree }}</GcButton>
            </div></details>
            <div class="sp-walk"><span>{{ STACK_VIEW_COPY.walk(walkPosition + 1, orderedNodes.length) }}</span><div><GcButton data-stack-walk-prev variant="ghost" :disabled="walkPosition <= 0" @click="walkBranch(-1)">{{ STACK_VIEW_COPY.previous }}</GcButton><GcButton data-stack-walk-next variant="ghost" :disabled="walkPosition >= orderedNodes.length - 1" @click="walkBranch(1)">{{ STACK_VIEW_COPY.next }}</GcButton></div></div>
          </template>
          <GcEmptyState v-else icon="branch" :line="STACK_VIEW_COPY.noSelection" layout="stage" />
        </GcSurface>
        <GcSurface v-if="stack !== null" variant="island" as="section" class="sp-detail sp-timeline-section" data-stack-timeline>
          <GcSectionHeader variant="eyebrow" :class="STACK_COLUMN_HEADER_CLASSES" :title="STACK_VIEW_COPY.timeline" />
          <ol class="sp-timeline">
            <li v-for="entry in timeline" :key="entry.id" :data-stack-timeline-operation="entry.id">
              <GcListRow :full-title="timelineLabel(entry)" as="div" role="group" tabindex="-1" density="compact" class="sp-timeline-entry" @click="toggleOperation(entry.id)">
                <template #title><GcButton unstyled type="button" :aria-expanded="expandedOperations.has(entry.id)" @click.stop="toggleOperation(entry.id)"><span class="sp-chevron">{{ expandedOperations.has(entry.id) ? STACK_VIEW_COPY.expandedGlyph : STACK_VIEW_COPY.collapsedGlyph }}</span><strong>{{ timelineLabel(entry) }}</strong></GcButton></template>
                <template #meta><time :datetime="dateTime(entry.updatedAtUnixMs)">{{ relativeTimestamp(entry.updatedAtUnixMs) }}</time></template>
                <template #actions><GcButton v-if="entry.kind === 'restack' && entry.state.kind === 'completed' && state.restoresByStack[entry.stackId]?.operationId !== entry.id" data-stack-timeline-undo class="sp-timeline-undo" size="row" variant="ghost" :class="{ 'is-latest': entry.id === latestUndoableRestackId }" :disabled="mutationBusy" @click.stop="prepareTimelineUndo(entry)">{{ STACK_COPY.undo }}</GcButton></template>
              </GcListRow>
              <ul v-if="expandedOperations.has(entry.id)" class="sp-operation-branches"><li v-for="branchName in operationBranchNames(entry)" :key="branchName">{{ branchName }}</li><li v-if="state.restorePoints.some((point) => point.operationId === entry.id)">{{ STACK_VIEW_COPY.restorePointLabel }} · {{ stack?.trunkBranch }}</li></ul>
              <p v-if="entry.kind === 'submit' && entry.steps.some((step) => step.state === 'uncertain')">{{ STACK_VIEW_COPY.uncertainSubmissionGuidance }}</p>
              <GcButton v-if="canRecoverSubmission(entry)" :data-stack-recover="entry.id" :disabled="mutationBusy" @click="recoverSubmission(entry)">{{ state.operationBusy && operation?.id === entry.id ? STACK_VIEW_COPY.recoveringSubmission : STACK_VIEW_COPY.recoverSubmission }}</GcButton>
            </li>
          </ol>
          <p class="sp-operations-footer">{{ STACK_VIEW_COPY.restorePointNote }}</p>
        </GcSurface>
          <template v-if="staleCheckoutRefused">
            <GcButton
              v-if="!confirmingCheckoutRefresh" data-stack-refresh-checkout :disabled="mutationBusy"
              @click="confirmingCheckoutRefresh = true"
            >{{ STACK_COPY.refreshCheckout }}</GcButton>
            <GcConfirmationDialog
              v-else :body="STACK_COPY.refreshCheckoutConfirmQuestion"
              :busy="mutationBusy" :cancel-disabled="mutationBusy"
              :cancel-label="STACK_COPY.refreshCheckoutCancel"
              :confirm-label="state.checkoutRefreshBusy ? STACK_COPY.refreshingCheckout : STACK_COPY.refreshCheckoutConfirm"
              :ui="STACK_CONFIRMATION_UI.refreshCheckout" :hooks="STACK_CONFIRMATION_HOOKS.refreshCheckout" @confirm="refreshStaleCheckout" @cancel="confirmingCheckoutRefresh = false"
            />
          </template>
          <GcSurface variant="island" data-stack-restore-points class="sp-detail sp-restore-points flex flex-col gap-gc-8">
            <GcSectionHeader variant="eyebrow" :title="STACK_COPY.restorePointsHeading" />
            <GcRepositoryUnavailableState v-if="state.restorePointLoadState === 'error' && state.restorePointError !== null && isRepositoryPathUnavailableCode(state.restorePointError.code)" reason="path" />
            <GcEmptyState v-else-if="state.restorePointLoadState === 'error'" icon="clock" :line="STACK_COPY.restorePointsNotLoaded">
              <GcButton data-stack-restore-points-retry @click="repoPath !== null && stacks.loadRestorePoints(repoPath)">{{ STACK_ROW_COPY.retry }}</GcButton>
            </GcEmptyState>
            <GcEmptyState v-else-if="state.restorePointLoadState === 'ready' && state.restorePoints.length === 0" data-stack-restore-points-empty icon="clock" :line="STACK_COPY.restorePointsEmpty" />
            <ol class="sp-restore-list"><li v-for="point in visibleRestorePoints" :key="point.operationId" :data-stack-restore-point="point.operationId" class="sp-restore-point">
              <div class="sp-restore-row">
                <div class="sp-restore-label">
                  <strong data-stack-restore-title :title="`${point.stackId ?? STACK_COPY.restorePointUnknownStack} — ${point.operationId}`" class="text-gc-12 text-tx">{{ STACK_COPY.restorePointOperation }}</strong>
                  <GcCountBadge :count="STACK_COPY.nodeCount(point.branches.length)" />
                  <time v-if="point.writtenAtUnixMs !== null" :datetime="dateTime(point.writtenAtUnixMs)" class="text-gc-11_5 text-tx3">{{ relativeTimestamp(point.writtenAtUnixMs) }}</time>
                  <GcStatusPill v-if="point.status.kind === 'refused' && point.status.reason === 'stackChanged'" data-stack-restore-refused tone="neutral" :label="STACK_COPY.restorePointStackChanged" />
                  <GcStatusPill v-else-if="point.status.kind === 'refused'" data-stack-restore-refused tone="warning" :label="STACK_RESTORE_POINT_REFUSAL_COPY[point.status.reason]" />
                </div>
                <GcButton v-if="point.status.kind === 'restorable' && !state.restorePointOperationErrors[point.operationId] && confirmingRestorePointId !== point.operationId" data-stack-restore-action size="row" variant="ghost" :disabled="mutationBusy" @click="confirmingRestorePointId = point.operationId">{{ STACK_COPY.undo }}</GcButton>
              </div>
              <GcButton class="sp-restore-disclosure" size="textXs" variant="ghost" :aria-expanded="expandedRestorePoints.includes(point.operationId)" @click="toggleRestorePoint(point.operationId)"><GcIcon :name="expandedRestorePoints.includes(point.operationId) ? 'chevronDown' : 'chevronRight'" size="tiny" aria-hidden="true" />{{ STACK_VIEW_COPY.showBranches(point.branches.length) }}</GcButton>
              <ul v-if="expandedRestorePoints.includes(point.operationId)" class="sp-restore-branches"><li v-for="branch in point.branches" :key="branch.branchName" class="text-gc-12 font-mono text-tx2">{{ STACK_COPY.restorePointBranch(branch.branchName, '') }}<GcOidToken :oid="branch.targetOid" mode="compact" /></li></ul>
              <GcConfirmationDialog
                v-if="point.status.kind === 'restorable' && !state.restorePointOperationErrors[point.operationId] && confirmingRestorePointId === point.operationId"
                :body="STACK_COPY.undoConfirmQuestion" :busy="mutationBusy"
                :cancel-disabled="mutationBusy"
                :cancel-label="STACK_COPY.undoCancel" :confirm-label="STACK_COPY.undoConfirm"
                :ui="STACK_CONFIRMATION_UI.restorePoint" :hooks="STACK_CONFIRMATION_HOOKS.restorePoint" @confirm="restorePoint(point.operationId)"
                @cancel="confirmingRestorePointId = null"
              />
              <template v-if="point.status.kind === 'refused' && point.status.reason === STACK_RESTORE_POINT_CHECKOUT_STALE">
                <GcButton
                  v-if="confirmingRestorePointRefreshId !== point.operationId" data-stack-restore-point-refresh :disabled="mutationBusy"
                  @click="confirmingRestorePointRefreshId = point.operationId"
                >{{ STACK_COPY.refreshCheckout }}</GcButton>
                <GcConfirmationDialog
                  v-else :body="STACK_COPY.refreshCheckoutConfirmQuestion"
                  :busy="mutationBusy" :cancel-disabled="mutationBusy"
                  :cancel-label="STACK_COPY.refreshCheckoutCancel"
                  :confirm-label="state.checkoutRefreshBusy ? STACK_COPY.refreshingCheckout : STACK_COPY.refreshCheckoutConfirm"
                  :ui="STACK_CONFIRMATION_UI.restorePointRefresh" :hooks="STACK_CONFIRMATION_HOOKS.restorePointRefresh"
                  @confirm="refreshRestorePointCheckout(point.operationId)"
                  @cancel="confirmingRestorePointRefreshId = null"
                />
              </template>
            </li></ol>
            <GcButton v-if="restorePoints.length > STACK_RESTORE_POINT_PREVIEW_LIMIT" class="sp-restore-show-all" size="textXs" variant="ghost" :aria-expanded="showAllRestorePoints" @click="showAllRestorePoints = !showAllRestorePoints">{{ showAllRestorePoints ? STACK_VIEW_COPY.showFewerRestorePoints : STACK_VIEW_COPY.showAllRestorePoints(restorePoints.length) }}</GcButton>
          </GcSurface>
    </GcSurface>
    </template>
  </section>
</template>

<style scoped>
.sp-shell { display: grid; grid-template-columns: var(--gc-size-260) minmax(0, 1fr); grid-template-rows: minmax(0, 1fr); align-items: stretch; flex: 1; min-height: 0; min-width: 0; gap: var(--gc-island-gap); padding: var(--gc-island-gap); font-size: var(--gc-size-12); }
.sp-shell--with-inspector, .sp-shell--with-restores { grid-template-columns: var(--gc-size-260) minmax(0, 1fr) var(--gc-size-360); }
.sp-shell > [data-repository-unavailable] { grid-column: 1 / -1; }
.sp-rail, .sp-main, .sp-inspector, .sp-restores-aside { min-width: 0; overflow: auto; }
.sp-rail { grid-column: 1; grid-row: 1; display: flex; flex-direction: column; padding: 0; }
.sp-main { grid-column: 2; grid-row: 1; display: flex; flex-direction: column; padding: 0; }
.sp-main-content { display: flex; flex: 1; flex-direction: column; }
.sp-inspector, .sp-restores-aside { grid-column: 3; grid-row: 1; padding: 0; }
.sp-empty-offer { width: 100%; max-width: var(--gc-size-850); text-align: left; }
.sp-empty-actions { display: flex; justify-content: center; gap: var(--gc-size-8); }
.sp-main-content > [data-stack-empty] { flex: 1; }
.sp-main-content > [data-stack-empty] :deep(.gc-empty-state-actions) { display: block; width: 100%; }
.sp-title { padding: var(--gc-size-20) var(--gc-size-22) var(--gc-size-18); border: 0; border-bottom: 1px solid var(--gc-bd); border-radius: 0; box-shadow: none; }
.sp-title-meta { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-8); margin-top: var(--gc-size-8); }
.sp-subtitle { margin: var(--gc-size-7) 0 var(--gc-size-14); color: var(--gc-tx2); font-size: var(--gc-size-12); }
.sp-mode-row { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-8); }
.sp-summary { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-8); color: var(--gc-tx2); margin-top: var(--gc-size-14); padding-top: var(--gc-size-14); border-top: 1px solid var(--gc-bd2); }
.sp-summary strong { color: var(--gc-tx); }
.sp-updated { margin-left: auto; white-space: nowrap; }
.sp-title h2 { font-size: var(--gc-size-24); }
.sp-title-name, .sp-name-editor { display: flex; align-items: center; gap: var(--gc-size-8); flex-wrap: wrap; }
.sp-title-name h2 { min-width: 0; overflow-wrap: anywhere; }
.sp-name-editor { margin-top: var(--gc-size-8); }
.sp-name-editor input { min-width: var(--gc-size-180); padding: var(--gc-size-6) var(--gc-size-8); border: 1px solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-elev); color: var(--gc-tx); }
.sp-create-form { display: flex; flex-wrap: wrap; align-items: end; gap: var(--gc-size-8); padding: var(--gc-size-18); border: 1px solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-elev); }
.sp-create-form label { display: flex; flex-direction: column; gap: var(--gc-size-6); color: var(--gc-tx2); font-size: var(--gc-size-12); }
.sp-create-form input, .sp-create-form select { min-width: var(--gc-size-180); padding: var(--gc-size-6) var(--gc-size-8); border: 1px solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-bg); color: var(--gc-tx); }
.sp-create-form p { flex-basis: 100%; color: var(--gc-tx2); font-size: var(--gc-size-12); }
.sp-title .sp-tools { margin-top: var(--gc-size-14); }
.sp-title .sp-more { margin-left: auto; }
.sp-lanes { padding: 0; margin: 0; border: 0; border-radius: 0; box-shadow: none; }
.sp-branches-head { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-8); min-height: var(--gc-size-48); padding: 0 var(--gc-size-18); border-bottom: 1px solid var(--gc-bd); }
.sp-branches-head strong { font-size: var(--gc-size-13); }
.sp-branches-head span { color: var(--gc-tx3); font-size: var(--gc-size-11); }
.sp-trunk-empty { display: flex; flex: 1; flex-direction: column; padding: 0; border: 0; box-shadow: none; }
.sp-empty-hero { display: flex; align-items: center; justify-content: center; flex: 1; min-width: 0; padding: var(--gc-size-44); }
.sp-empty-copy { width: 100%; max-width: var(--gc-size-392); text-align: center; }
.sp-empty-bottom { display: flex; align-items: center; gap: var(--gc-size-10); margin-top: auto; padding: var(--gc-size-20) var(--gc-size-16); border-top: 1px solid var(--gc-bd); color: var(--gc-tx3); font-size: var(--gc-size-11); }
.sp-summary-error { padding: var(--gc-size-8); border: 1px solid var(--gc-bd); border-radius: var(--gc-size-6); }
.sp-row-details { display: flex; flex-direction: column; gap: var(--gc-size-4); min-width: 0; color: var(--gc-tx2); }
.sp-row-meta, .sp-row-actions { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-6); }
.sp-row-meta { color: var(--gc-tx3); }
.sp-row-explanation { color: var(--gc-tx2); }
.sp-row-commits { overflow: auto; max-height: var(--gc-size-180); border-top: 1px solid var(--gc-bd); padding-top: var(--gc-size-6); }
.sp-title h2 { font-weight: 600; }
.sp-tools { display: flex; flex-wrap: wrap; gap: var(--gc-size-6); margin-top: var(--gc-size-8); }
.sp-detail { padding: var(--gc-size-18) var(--gc-size-16); margin: 0; border: 0; border-bottom: 1px solid var(--gc-bd); border-radius: 0; box-shadow: none; }
.sp-timeline-section { padding: 0; }
.sp-timeline { padding: var(--gc-size-8) var(--gc-size-16) 0; }
.sp-timeline-entry { padding-left: 0; padding-right: 0; }
.sp-restore-points { border-bottom: 0; }
.sp-detail-branch { display: block; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--gc-teal); margin-bottom: var(--gc-size-16); }
.sp-detail-actions { color: var(--gc-tx3); font-size: var(--gc-size-11); }
.sp-detail-actions summary { cursor: pointer; }
.sp-walk { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-8); border-top: 1px solid var(--gc-bd2); padding-top: var(--gc-size-13); margin-top: var(--gc-size-16); color: var(--gc-tx3); white-space: nowrap; }
.sp-walk > div { display: flex; }
.sp-detail dl { display: grid; grid-template-columns: var(--gc-size-90) minmax(0, 1fr); gap: var(--gc-size-9) var(--gc-size-10); margin: var(--gc-size-16) 0; font-size: var(--gc-size-11_5); }
.sp-detail dd, .sp-binding { overflow-wrap: anywhere; }
.sp-detail dt, .sp-timeline time { color: var(--gc-tx3); }
.sp-timeline li { border-bottom: var(--gc-size-1) solid var(--gc-bd2); }
.sp-timeline-entry { white-space: nowrap; }
.sp-restore-row { display: grid; grid-template-columns: minmax(0, 1fr) auto; align-items: center; gap: var(--gc-size-8); }
.sp-restore-row > button { flex-shrink: 0; white-space: nowrap; }
.sp-timeline-undo { opacity: 0; pointer-events: none; transition: opacity 120ms ease; }
.sp-timeline-undo.is-latest, .sp-timeline li:hover .sp-timeline-undo, .sp-timeline li:focus-within .sp-timeline-undo { opacity: 1; pointer-events: auto; }
.sp-timeline-undo:hover, .sp-timeline-undo:focus-visible { background: var(--gc-elev2); color: var(--gc-tx); }
.sp-chevron { display: inline-block; width: var(--gc-size-14); color: var(--gc-ac); }
.sp-operation-branches { margin: var(--gc-size-9) 0 0 var(--gc-size-9); border-left: 1px solid var(--gc-bd); padding-left: var(--gc-size-11); font: var(--gc-size-10)/1.8 var(--gc-font-mono); color: var(--gc-tx2); }
.sp-operation-branches li { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.sp-operations-footer { margin: var(--gc-size-14) var(--gc-size-16) 0; padding: var(--gc-size-12) 0 var(--gc-size-18); border-top: 1px solid var(--gc-bd); color: var(--gc-tx3); font-size: var(--gc-size-10_5); }
.sp-restore-point { border-top: var(--gc-size-1) solid var(--gc-bd); padding-top: var(--gc-size-8); }
.sp-restore-label { display: flex; flex-wrap: wrap; min-width: 0; align-items: center; gap: var(--gc-size-4); }
.sp-restore-label strong { overflow: hidden; text-overflow: ellipsis; }
.sp-restore-label time { flex-shrink: 0; }
.sp-restore-disclosure, .sp-restore-show-all { color: var(--gc-ac2); }
.sp-restore-disclosure:hover, .sp-restore-disclosure:focus-visible, .sp-restore-show-all:hover, .sp-restore-show-all:focus-visible { color: var(--gc-tx); }
.sp-restore-branches { padding: var(--gc-size-6) 0 0 var(--gc-size-12); overflow-wrap: anywhere; }
.sp-table { width: 100%; text-align: left; border-collapse: collapse; }
.sp-table th, .sp-table td { padding: 8px 6px; border-bottom: 1px solid var(--gc-bd); }
.sp-pause { padding: 12px; border: 1px solid var(--gc-amber); border-radius: 8px; background: var(--gc-review-primary-bg); overflow-wrap: anywhere; }
@media (max-width: 1150px) {
  .sp-shell--with-inspector, .sp-shell--with-restores { grid-template-columns: var(--gc-size-260) minmax(0, 1fr); }
  .sp-inspector, .sp-restores-aside { grid-column: 2; grid-row: 2; max-height: var(--gc-size-392); }
  .sp-empty-hero { padding: var(--gc-size-24); }
}
@media (hover: none) {
  .sp-timeline-undo { opacity: 1; pointer-events: auto; }
}
</style>
