<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import GcDefinitionList from '@/components/atoms/GcDefinitionList.vue'
import GcMessageRelay from '@/components/molecules/GcMessageRelay'
import GcIcon from '@/components/atoms/GcIcon.vue'
import {
  ADVISORY_CONFIGURATION_ACTIONS_LABEL, ADVISORY_CONFIGURATION_CLASSES, ADVISORY_CONFIGURATION_COPY,
  ADVISORY_CONFIGURATION_ICONS, advisoryConfigurationState, DEPENDENCY_ACTION_CLASSES,
  DEPENDENCY_CORPUS_FAILURE_COPY,
  DEPENDENCY_DETAIL_COPY as COPY, DEPENDENCY_DETAIL_ICONS, DEPENDENCY_RELEASE_COPY, DEPENDENCY_INTEGRATION_COPY,
  DEPENDENCY_SECTION_HEADING_CLASSES, DEPENDENCY_STATUS_CLASSES, DEPENDENCY_STATUS_COPY,
  dependencyAdvisoryLinks, dependencyDefinitionSections, dependencyFailureReason, dependencyFetchedAt,
} from '@/constants/dependencyInsights'
import type { DefinitionEntry } from '@/constants/definitionList'
import type { AdvisoryBundleProvenance } from '@/types/generated/bindings'
import { useSettingsStore } from '@/stores/settings'
import { corpusSyncRefusalStatus, useDependencyInsightsStore } from '@/stores/dependencyInsights'

const props = withDefaults(defineProps<{ returnFocusTo?: HTMLElement | null }>(), { returnFocusTo: null })
const emit = defineEmits<{ close: [] }>()
const store = useDependencyInsightsStore()
const settings = useSettingsStore()
const header = ref<HTMLElement | null>(null)
const insight = computed(() => store.detail.data)
const identity = computed(() => insight.value?.identity ?? store.selection?.identity ?? null)
const onlineEnabled = computed(() => settings.loaded && !settings.busy
  && !settings.settings.dependencyInsights.offlineOnly && settings.settings.dependencyInsights.onlineScanEnabled)
const refreshDisabled = computed(() => store.selection === null || store.detail.status === 'loading')
const syncRefusal = computed(() => corpusSyncRefusalStatus(store.corpusSyncOutcome))
const security = computed(() => {
  if (syncRefusal.value !== null) return syncRefusal.value
  const data = insight.value
  if (store.detail.status !== 'clear') return store.detail.status
  if (data === null) return 'absent'
  if (data.status !== 'clear') return data.status
  if (data.provenance.freshness !== 'fresh') return data.provenance.freshness
  if (data.resolutionState !== 'resolved' || data.resolved === null || data.identity.source !== 'registry') return 'unknown'
  if (data.findings.length > 0) return 'invalid'
  return 'clear'
})
useBackgroundStatusTask({ kind: 'component-progress', active: () => store.detail.status === 'loading',
  subject: () => COPY.securityLoading, identityKey: () => store.selection?.scope.selectionId ?? null,
  failure: () => store.detail.message })
useBackgroundStatusTask({ kind: 'component-progress', active: () => store.comparison.status === 'loading',
  subject: () => COPY.comparisonLoading, identityKey: () => store.selection?.scope.selectionId ?? null,
  failure: () => store.comparison.message })
useBackgroundStatusTask({ kind: 'component-progress', active: () => store.corpus.status === 'loading',
  subject: () => COPY.corpusLoading, failure: () => store.corpus.message })
const sections = computed(() => {
  const selected = identity.value
  return selected === null ? null : dependencyDefinitionSections(selected, insight.value)
})
const advisoryState = computed(() => advisoryConfigurationState({
  detailStatus: syncRefusal.value ?? store.detail.status,
  corpusFreshness: store.corpusEcosystems.length > 0
    ? store.corpusEcosystems.find(row => row.ecosystem === identity.value?.ecosystem)?.status.provenance.freshness ?? null
    : store.corpus.data?.provenance.freshness ?? null,
  onlineScanEnabled: onlineEnabled.value,
}))
const advisoryCopy = computed(() => ADVISORY_CONFIGURATION_COPY[advisoryState.value])
const syncDisabled = computed(() => !settings.loaded
  || settings.settings.dependencyInsights.enabledEcosystems.length === 0
  || store.corpusSyncInFlight)
const comparisonRows = computed<DefinitionEntry[]>(() => {
  const data = store.comparison.data
  if (data === null) return []
  return [
    { id: 'introduced', label: COPY.introduced, value: data.introduced.map((item) => item.primary).join(', ') || COPY.unknown },
    { id: 'fixed', label: COPY.fixed, value: data.fixed.map((item) => item.primary).join(', ') || COPY.unknown },
    { id: 'unchanged', label: COPY.unchanged, value: data.unchanged.map((item) => item.primary).join(', ') || COPY.unknown },
    { id: 'added', label: COPY.added, value: data.added.map((item) => `${item.name} — ${item.manifestPath} (${item.source})`).join(', ') || COPY.unknown },
    { id: 'removed', label: COPY.removed, value: data.removed.map((item) => `${item.name} — ${item.manifestPath} (${item.source})`).join(', ') || COPY.unknown },
    { id: 'incomparable', label: COPY.incomparable, value: data.incomparable.map((item) => `${item.name} — ${item.manifestPath} (${item.source})`).join(', ') || COPY.unknown },
  ]
})
const comparisonEvidence = computed(() => {
  const data = store.comparison.data
  if (data === null) return []
  return [
    { id: 'base', label: COPY.baseEvidence, bundles: data.baseProvenance },
    { id: 'head', label: COPY.headEvidence, bundles: data.headProvenance },
  ]
})
const corpusEntries = computed<DefinitionEntry[]>(() => {
  const data = store.corpus.data
  if (data === null) return []
  return [
    { id: 'corpusFreshness', label: COPY.freshness,
      value: store.corpusSyncFailures.length > 0 ? COPY.partial : COPY[data.provenance.freshness] },
    { id: 'corpusRecords', label: COPY.records, value: `${data.recordCount}` },
    { id: 'corpusBytes', label: COPY.corpusBytes, value: `${data.occupiedBytes} / ${data.budgetBytes}` },
    { id: 'corpusRevision', label: COPY.revision, value: data.provenance.bundleRevisionSha256 ?? COPY.unknown, monospace: true },
    { id: 'corpusFetched', label: COPY.fetched, value: dependencyFetchedAt(data.provenance.fetchedAtMillis) },
    ...(store.corpusEcosystems.length > 0
      ? store.corpusEcosystems.map((row) => {
        const failure = store.corpusSyncFailures.find(item => item.ecosystem === row.ecosystem)
        return { id: `corpus-${row.ecosystem}`, label: row.ecosystem,
          value: failure === undefined
            ? `${COPY[row.status.provenance.freshness]} · ${row.status.recordCount} ${COPY.records}`
            : DEPENDENCY_CORPUS_FAILURE_COPY[failure.reason] }
      })
      : data.countsByEcosystem.map((row) => ({ id: `corpus-${row.ecosystem}`, label: row.ecosystem, value: `${row.count}` }))),
  ]
})
function evidenceEntries(bundle: AdvisoryBundleProvenance): DefinitionEntry[] {
  return [
    { id: 'evidenceSource', label: `${bundle.ecosystem} — ${COPY.source}`, value: COPY.osvBulkExport },
    { id: 'evidenceRevision', label: COPY.revision, value: bundle.provenance.bundleRevisionSha256 ?? COPY.unknown, monospace: true },
    { id: 'evidenceFetched', label: COPY.fetched, value: dependencyFetchedAt(bundle.provenance.fetchedAtMillis) },
    { id: 'evidenceFreshness', label: COPY.freshness, value: COPY[bundle.provenance.freshness] },
  ]
}
function syncCorpus(): void {
  if (syncDisabled.value) return
  const configured = settings.settings.dependencyInsights
  void store.loadCorpus({ ecosystems: [...configured.enabledEcosystems], budgetBytes: configured.corpusBudgetBytes, force: false })
}
function close(): void {
  store.clearSelection()
  emit('close')
  props.returnFocusTo?.focus({ preventScroll: true })
}
function onKeydown(event: KeyboardEvent): void {
  if (event.key !== 'Escape') return
  event.preventDefault()
  event.stopPropagation()
  close()
}
onMounted(() => {
  header.value?.focus({ preventScroll: true })
  if (store.corpus.status === 'absent' && store.corpus.data === null) void store.loadCorpus()
})
watch(onlineEnabled, (enabled, wasEnabled) => {
  if (enabled && !wasEnabled && store.selection !== null) void store.analyze(true)
})
</script>

<template>
  <section
    :aria-label="COPY.title"
    class="flex min-h-0 flex-col gap-gc-14 overflow-auto p-gc-14 text-tx2"
    @keydown="onKeydown"
  >
    <header
      ref="header"
      tabindex="-1"
      class="flex items-center justify-between gap-gc-8"
    >
      <h2 class="min-w-0 break-words text-gc-13 font-semibold leading-gc-identity text-tx">
        {{ store.selection?.identity.name ?? COPY.title }}
      </h2>
      <button
        type="button"
        class="rounded-gc-3 px-gc-6 py-gc-4 text-tx3 hover:bg-elev"
        :aria-label="COPY.close"
        @click="close"
      >
        <GcIcon name="close" />
      </button>
    </header>
    <p v-if="store.selection === null">
      {{ COPY.empty }}
    </p>
    <section class="grid gap-gc-6">
      <h3 :class="DEPENDENCY_SECTION_HEADING_CLASSES">
        {{ COPY.security }}
      </h3>
      <p
        v-if="security !== 'loading'"
        role="status"
        data-security-status
        :data-state="security"
        :class="DEPENDENCY_STATUS_CLASSES[security]"
        class="flex items-start gap-gc-6 leading-gc-description"
      >
        <GcIcon :name="DEPENDENCY_DETAIL_ICONS[security]" />
        {{ DEPENDENCY_STATUS_COPY[security] }}
      </p>
      <p
        v-if="insight?.unsupportedReason"
        data-unsupported-reason
        class="leading-gc-description text-tx3"
      >
        {{ insight.unsupportedReason }}
      </p>
      <p
        v-if="dependencyFailureReason(insight) !== null"
        data-failure-reason
        class="leading-gc-description text-tx3"
      >
        {{ dependencyFailureReason(insight) }}
      </p>
      <p
        v-if="store.detail.message !== null"
        role="alert"
        class="leading-gc-description text-tx3"
      >
        {{ store.detail.message }}
      </p>
    </section>
    <section
      data-advisory-configuration
      :data-state="advisoryState"
      :class="ADVISORY_CONFIGURATION_CLASSES[advisoryState]"
      class="grid gap-gc-8 rounded-gc-8 border border-dashed p-gc-12"
    >
      <p class="flex items-start gap-gc-6 font-semibold leading-gc-description">
        <GcIcon :name="ADVISORY_CONFIGURATION_ICONS[advisoryState]" />
        {{ advisoryCopy.title }}
      </p>
      <p class="leading-gc-description text-tx3">
        {{ advisoryCopy.body }}
      </p>
      <div
        v-if="advisoryState !== 'failed' || syncRefusal !== null"
        data-advisory-actions
        :aria-label="ADVISORY_CONFIGURATION_ACTIONS_LABEL"
        role="group"
        class="flex flex-wrap gap-gc-8"
      >
        <button
          type="button"
          data-sync-corpus
          :class="DEPENDENCY_ACTION_CLASSES"
          :disabled="syncDisabled"
          @click="syncCorpus"
        >
          <GcIcon name="remote" />
          {{ COPY.sync }}
        </button>
        <button
          type="button"
          data-scan-dependency
          :class="DEPENDENCY_ACTION_CLASSES"
          :disabled="refreshDisabled || !onlineEnabled"
          :title="onlineEnabled ? DEPENDENCY_INTEGRATION_COPY.onlineEnabled : DEPENDENCY_INTEGRATION_COPY.onlineDisabled"
          @click="store.analyze(true)"
        >
          <GcIcon name="scanSearch" />
          {{ DEPENDENCY_INTEGRATION_COPY.onlineScan }}
        </button>
      </div>
      <p class="leading-gc-description text-tx3">
        {{ onlineEnabled ? DEPENDENCY_INTEGRATION_COPY.onlineEnabled : DEPENDENCY_INTEGRATION_COPY.onlineDisabled }}
      </p>
      <p class="leading-gc-description text-tx3">
        {{ COPY.syncLocal }}
      </p>
    </section>
    <div class="flex flex-wrap gap-gc-8">
      <button
        type="button"
        data-refresh-dependency
        :class="DEPENDENCY_ACTION_CLASSES"
        :disabled="refreshDisabled"
        @click="store.analyze()"
      >
        <GcIcon name="clock" />
        {{ COPY.refresh }}
      </button>
    </div>
    <template v-if="sections !== null">
      <GcDefinitionList
        data-release-status
        :section-id="sections.updates.id"
        :heading="sections.updates.heading"
        :entries="sections.updates.entries"
      >
        <template #lead>
          <p class="flex items-start gap-gc-6 leading-gc-description">
            <GcIcon :name="insight?.releases.state === 'offline' ? 'remote' : 'tag'" />
            {{ COPY.releases }}: {{ DEPENDENCY_RELEASE_COPY[insight?.releases.state ?? 'unknown'] }}
          </p>
        </template>
        <template #footer>
          <p
            v-if="insight !== null && insight.releases.state === 'known' && insight.releases.majorUpgrade"
            class="leading-gc-description"
          >
            {{ COPY.major }}
          </p>
        </template>
      </GcDefinitionList>
      <GcDefinitionList
        :section-id="sections.manifest.id"
        :heading="sections.manifest.heading"
        :entries="sections.manifest.entries"
      />
      <GcDefinitionList
        :section-id="sections.advisory.id"
        :heading="sections.advisory.heading"
        :entries="sections.advisory.entries"
      />
    </template>
    <template v-if="insight !== null">
      <p v-if="insight.findings.length === 0">
        {{ COPY.noFindings }}
      </p>
      <article
        v-for="finding in insight.findings"
        :key="finding.identifier.primary"
        class="grid gap-gc-8 rounded-gc-8 border border-bd p-gc-12"
      >
        <h3 class="font-semibold text-tx">
          {{ finding.identifier.primary }}
        </h3>
        <p class="leading-gc-description">
          {{ finding.summary }}
        </p>
        <dl class="gc-finding-grid">
          <dt>
            {{ COPY.aliases }}
          </dt>
          <dd>
            {{ finding.identifier.aliases.join(', ') || COPY.unknown }}
          </dd>
          <dt>
            {{ COPY.severity }}
          </dt>
          <dd>
            {{ finding.severity.kind === 'known' ? finding.severity.vector : COPY.unknown }}
          </dd>
          <dt>
            {{ COPY.fixedVersions }}
          </dt>
          <dd>
            {{ finding.fixedVersions.join(', ') || COPY.unknown }}
          </dd>
          <dt>
            {{ COPY.licence }}
          </dt>
          <dd>
            {{ finding.sourceLicence || COPY.unknown }}
          </dd>
          <dt>
            {{ COPY.affectedVersions }}
          </dt>
          <dd>
            {{ finding.affectedVersions.join(', ') || COPY.unknown }}
          </dd>
          <dt>
            {{ COPY.ranges }}
          </dt>
          <dd
            v-for="(range, index) in finding.affectedRanges"
            :key="index"
          >
            {{ COPY.rangeKind }}: {{ COPY[range.kind] }};
            {{ COPY.introduced }}: {{ range.introduced }};
            {{ COPY.fixed }}: {{ range.fixed ?? COPY.unknown }};
            {{ COPY.lastAffected }}: {{ range.lastAffected ?? COPY.unknown }};
            {{ COPY.limit }}: {{ range.limit ?? COPY.unknown }}
          </dd>
        </dl>
        <a
          v-for="link in dependencyAdvisoryLinks(finding.links)"
          :key="link"
          :href="link"
          target="_blank"
          rel="noopener noreferrer"
          class="break-all text-ac2 underline"
        >
          {{ link }}
        </a>
      </article>
    </template>
    <section
      :aria-label="COPY.comparison"
      class="grid gap-gc-8 text-tx3"
    >
      <h3 :class="DEPENDENCY_SECTION_HEADING_CLASSES">
        {{ COPY.comparison }}
      </h3>
      <p class="leading-gc-description">
        {{ COPY.comparisonUnavailable }}
      </p>
      <div class="flex flex-wrap items-center gap-gc-8">
        <button
          type="button"
          data-compare
          :class="DEPENDENCY_ACTION_CLASSES"
          :disabled="store.selection === null || store.selection.scope.baseRevision === null || store.comparison.status === 'loading'"
          @click="store.compare()"
        >
          <GcIcon name="fileDiff" />
          {{ COPY.compare }}
        </button>
        <p
          v-if="store.comparison.status !== 'loading'"
          role="status"
          class="flex items-center gap-gc-6"
        >
          <GcIcon :name="DEPENDENCY_DETAIL_ICONS[store.comparison.status]" />
          {{ DEPENDENCY_STATUS_COPY[store.comparison.status] }}
        </p>
      </div>
      <p class="leading-gc-description">
        {{ store.comparison.message ?? COPY.noComparison }}
      </p>
      <section
        v-for="side in comparisonEvidence"
        :key="side.id"
        :aria-label="side.label"
        data-comparison-evidence
        class="grid gap-gc-8"
      >
        <h4 :class="DEPENDENCY_SECTION_HEADING_CLASSES">
          {{ side.label }}
        </h4>
        <p v-if="side.bundles.length === 0">
          {{ COPY.noEvidence }}
        </p>
        <GcDefinitionList
          v-for="(bundle, index) in side.bundles"
          :key="index"
          :section-id="`evidence-${side.id}-${index}`"
          :entries="evidenceEntries(bundle)"
        />
      </section>
      <GcDefinitionList
        v-if="comparisonRows.length > 0"
        section-id="comparison"
        :entries="comparisonRows"
      />
    </section>
    <section
      :aria-label="COPY.corpus"
      class="grid gap-gc-8 text-tx3"
    >
      <h3 :class="DEPENDENCY_SECTION_HEADING_CLASSES">
        {{ COPY.corpus }}
      </h3>
      <div class="flex flex-wrap items-center gap-gc-8">
        <button
          type="button"
          :class="DEPENDENCY_ACTION_CLASSES"
          :disabled="store.corpus.status === 'loading'"
          @click="store.loadCorpus()"
        >
          <GcIcon name="search" />
          {{ COPY.corpusStatus }}
        </button>
        <p
          v-if="store.corpus.status !== 'loading'"
          role="status"
          class="flex items-center gap-gc-6"
        >
          <GcIcon :name="DEPENDENCY_DETAIL_ICONS[store.corpus.status]" />
          {{ DEPENDENCY_STATUS_COPY[store.corpus.status] }}
        </p>
      </div>
      <GcDefinitionList
        v-if="corpusEntries.length > 0"
        section-id="corpus"
        :entries="corpusEntries"
      />
      <GcMessageRelay v-if="store.corpus.message !== null" :message="store.corpus.message" />
      <GcMessageRelay v-for="failure in store.corpusSyncFailures" :key="failure.ecosystem" :message="failure.message" />
    </section>
  </section>
</template>

<style scoped>
.gc-finding-grid {
  display: grid;
  grid-template-columns: minmax(0, var(--gc-definition-label-width)) minmax(0, 1fr);
  align-items: baseline;
  gap: var(--gc-size-4) var(--gc-size-12);
  margin: 0;
}
.gc-finding-grid dt {
  min-width: 0;
  color: var(--gc-tx3);
  font-size: var(--gc-size-11_5);
  line-height: var(--gc-line-description);
  overflow-wrap: break-word;
}
.gc-finding-grid dd {
  min-width: 0;
  margin: 0;
  grid-column: 2;
  color: var(--gc-tx);
  font-size: var(--gc-size-11_5);
  line-height: var(--gc-line-description);
  overflow-wrap: anywhere;
}
</style>
