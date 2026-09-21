<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import {
  DEPENDENCY_DETAIL_COPY as COPY, DEPENDENCY_DETAIL_ICONS, DEPENDENCY_RELEASE_COPY, DEPENDENCY_INTEGRATION_COPY,
  DEPENDENCY_STATUS_CLASSES, DEPENDENCY_STATUS_COPY,
} from '@/constants/dependencyInsights'
import { useSettingsStore } from '@/stores/settings'
import { useDependencyInsightsStore } from '@/stores/dependencyInsights'

const props = withDefaults(defineProps<{ returnFocusTo?: HTMLElement | null }>(), { returnFocusTo: null })
const emit = defineEmits<{ close: [] }>()
const store = useDependencyInsightsStore()
const settings = useSettingsStore()
const header = ref<HTMLElement | null>(null)
const insight = computed(() => store.detail.data)
const onlineEnabled = computed(() => settings.loaded && !settings.busy
  && !settings.settings.dependencyInsights.offlineOnly && settings.settings.dependencyInsights.onlineScanEnabled)
const refreshDisabled = computed(() => store.selection === null || store.detail.status === 'loading')
const security = computed(() => {
  const data = insight.value
  if (store.detail.status !== 'clear') return store.detail.status
  if (data === null) return 'absent'
  if (data.provenance.freshness !== 'fresh') return data.provenance.freshness
  if (data.resolutionState !== 'resolved' || data.resolved === null || data.identity.source !== 'registry') return 'unknown'
  if (data.findings.length > 0) return 'invalid'
  return 'clear'
})
const comparisonRows = computed(() => {
  const data = store.comparison.data
  if (data === null) return []
  return [
    { label: COPY.introduced, values: data.introduced.map((item) => item.primary) },
    { label: COPY.fixed, values: data.fixed.map((item) => item.primary) },
    { label: COPY.unchanged, values: data.unchanged.map((item) => item.primary) },
    { label: COPY.added, values: data.added.map((item) => `${item.name} — ${item.manifestPath} (${item.source})`) },
    { label: COPY.removed, values: data.removed.map((item) => `${item.name} — ${item.manifestPath} (${item.source})`) },
    { label: COPY.incomparable, values: data.incomparable.map((item) => `${item.name} — ${item.manifestPath} (${item.source})`) },
  ]
})
const comparisonEvidence = computed(() => {
  const data = store.comparison.data
  if (data === null) return []
  return [
    { label: COPY.baseEvidence, bundles: data.baseProvenance },
    { label: COPY.headEvidence, bundles: data.headProvenance },
  ]
})
function syncCorpus(): void {
  if (!settings.loaded || store.corpus.status === 'loading') return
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
onMounted(() => header.value?.focus({ preventScroll: true }))
</script>

<template>
  <section
    :aria-label="COPY.title"
    class="flex min-h-0 flex-col gap-gc-12 overflow-auto p-gc-12 text-tx2"
    @keydown="onKeydown"
  >
    <header
      ref="header"
      tabindex="-1"
      class="flex items-center justify-between gap-gc-8"
    >
      <h2>
        {{ store.selection?.identity.name ?? COPY.title }}
      </h2>
      <button
        type="button"
        :aria-label="COPY.close"
        @click="close"
      >
        <GcIcon name="close" />
      </button>
    </header>
    <p v-if="store.selection === null">
      {{ COPY.empty }}
    </p>
    <div
      role="status"
      data-security-status
      :data-state="security"
      :class="DEPENDENCY_STATUS_CLASSES[security]"
      :aria-busy="security === 'loading'"
    >
      <GcIcon :name="DEPENDENCY_DETAIL_ICONS[security]" />
      {{ COPY.security }}: {{ DEPENDENCY_STATUS_COPY[security] }}
    </div>
    <p
      v-if="store.detail.message !== null"
      role="alert"
    >
      {{ store.detail.message }}
    </p>
    <div
      data-release-status
      class="text-tx3"
    >
      <GcIcon :name="insight?.releases.state === 'offline' ? 'remote' : 'tag'" />
      {{ COPY.releases }}: {{ DEPENDENCY_RELEASE_COPY[insight?.releases.state ?? 'unknown'] }}
    </div>
    <button
      type="button"
      data-refresh-dependency
      :disabled="refreshDisabled"
      @click="store.analyze()"
    >
      {{ COPY.refresh }}
    </button>
    <button
      type="button"
      data-scan-dependency
      :disabled="refreshDisabled || !onlineEnabled"
      @click="store.analyze(true)"
    >
      {{ DEPENDENCY_INTEGRATION_COPY.onlineScan }}
    </button>
    <p>
      {{ onlineEnabled ? DEPENDENCY_INTEGRATION_COPY.onlineEnabled : DEPENDENCY_INTEGRATION_COPY.onlineDisabled }}
    </p>
    <template v-if="insight !== null">
      <dl data-dependency-identity>
        <dt>
          {{ COPY.manifest }}
        </dt>
        <dd>
          {{ insight.identity.manifestPath }}
        </dd>
        <dt>
          {{ COPY.workspace }}
        </dt>
        <dd>
          {{ insight.identity.workspaceRoot || COPY.repositoryRoot }}
        </dd>
        <dt>
          {{ COPY.packageSource }}
        </dt>
        <dd>
          {{ insight.identity.ecosystem }} / {{ insight.identity.source }}
        </dd>
        <template v-if="insight.identity.aliasOf !== null">
          <dt>
            {{ COPY.alias }}
          </dt>
          <dd>
            {{ insight.identity.aliasOf }}
          </dd>
        </template>
      </dl>
      <dl class="grid gap-gc-8">
        <dt>
          {{ COPY.declared }}
        </dt>
        <dd>
          {{ insight.declared.raw }}
        </dd>
        <dt>
          {{ COPY.resolved }}
        </dt>
        <dd>
          {{ insight.resolved?.version ?? COPY.unknown }}
        </dd>
        <dt>
          {{ COPY.within }}
        </dt>
        <dd>
          {{ insight.releases.state === 'known' ? insight.releases.latestWithinConstraint ?? COPY.unknown : COPY.unknown }}
        </dd>
        <dt>
          {{ COPY.latest }}
        </dt>
        <dd>
          {{ insight.releases.state === 'known' ? insight.releases.latestStableOverall ?? COPY.unknown : COPY.unknown }}
        </dd>
        <dt>
          {{ COPY.source }}
        </dt>
        <dd>
          {{ COPY.osvBulkExport }}
        </dd>
        <dt>
          {{ COPY.revision }}
        </dt>
        <dd class="break-all">
          {{ insight.provenance.bundleRevisionSha256 ?? COPY.unknown }}
        </dd>
        <dt>
          {{ COPY.fetched }}
        </dt>
        <dd>
          {{ insight.provenance.fetchedAtMillis ?? COPY.unknown }}
        </dd>
        <dt>
          {{ COPY.freshness }}
        </dt>
        <dd>
          {{ COPY[insight.provenance.freshness] }}
        </dd>
      </dl>
      <p v-if="insight.releases.state === 'known' && insight.releases.majorUpgrade">
        {{ COPY.major }}
      </p>
      <p v-if="insight.findings.length === 0">
        {{ COPY.noFindings }}
      </p>
      <article
        v-for="finding in insight.findings"
        :key="finding.identifier.primary"
        class="grid gap-gc-8"
      >
        <h3>
          {{ finding.identifier.primary }}
        </h3>
        <p>
          {{ finding.summary }}
        </p>
        <dl>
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
        <p
          v-for="link in finding.links"
          :key="link"
          class="break-all"
        >
          {{ link }}
        </p>
      </article>
    </template>
    <section
      :aria-label="COPY.comparison"
      class="grid gap-gc-8 text-tx3"
    >
      <p>
        {{ COPY.comparisonUnavailable }}
      </p>
      <button
        type="button"
        data-compare
        :disabled="store.selection === null || store.selection.scope.baseRevision === null || store.comparison.status === 'loading'"
        @click="store.compare()"
      >
        {{ COPY.compare }}
      </button>
      <p role="status">
        <GcIcon :name="DEPENDENCY_DETAIL_ICONS[store.comparison.status]" />
        {{ DEPENDENCY_STATUS_COPY[store.comparison.status] }}
      </p>
      <p>
        {{ store.comparison.message ?? COPY.noComparison }}
      </p>
      <section
        v-for="side in comparisonEvidence"
        :key="side.label"
        :aria-label="side.label"
        data-comparison-evidence
      >
        <h3>
          {{ side.label }}
        </h3>
        <p v-if="side.bundles.length === 0">
          {{ COPY.noEvidence }}
        </p>
        <dl
          v-for="(bundle, index) in side.bundles"
          :key="index"
        >
          <dt>
            {{ bundle.ecosystem }} — {{ COPY.source }}
          </dt>
          <dd>
            {{ COPY.osvBulkExport }}
          </dd>
          <dt>
            {{ COPY.revision }}
          </dt>
          <dd class="break-all">
            {{ bundle.provenance.bundleRevisionSha256 ?? COPY.unknown }}
          </dd>
          <dt>
            {{ COPY.fetched }}
          </dt>
          <dd>
            {{ bundle.provenance.fetchedAtMillis ?? COPY.unknown }}
          </dd>
          <dt>
            {{ COPY.freshness }}
          </dt>
          <dd>
            {{ COPY[bundle.provenance.freshness] }}
          </dd>
        </dl>
      </section>
      <dl
        v-for="row in comparisonRows"
        :key="row.label"
      >
        <dt>
          {{ row.label }}
        </dt>
        <dd>
          {{ row.values.join(', ') || COPY.unknown }}
        </dd>
      </dl>
    </section>
    <section
      :aria-label="COPY.corpus"
      class="grid gap-gc-8 text-tx3"
    >
      <button
        type="button"
        :disabled="store.corpus.status === 'loading'"
        @click="store.loadCorpus()"
      >
        {{ COPY.corpusStatus }}
      </button>
      <p role="status">
        <GcIcon :name="DEPENDENCY_DETAIL_ICONS[store.corpus.status]" />
        {{ DEPENDENCY_STATUS_COPY[store.corpus.status] }}
      </p>
      <button
        type="button"
        data-sync-corpus
        :disabled="!settings.loaded || settings.settings.dependencyInsights.enabledEcosystems.length === 0 || store.corpus.status === 'loading'"
        @click="syncCorpus"
      >
        {{ COPY.sync }}
      </button>
      <p>
        {{ COPY.syncLocal }}
      </p>
      <dl v-if="store.corpus.data !== null">
        <dt>
          {{ COPY.freshness }}
        </dt>
        <dd data-corpus-freshness>
          {{ COPY[store.corpus.data.provenance.freshness] }}
        </dd>
        <dt>
          {{ COPY.records }}
        </dt>
        <dd>
          {{ store.corpus.data.recordCount }}
        </dd>
        <dt>
          {{ COPY.corpusBytes }}
        </dt>
        <dd>
          {{ store.corpus.data.occupiedBytes }} / {{ store.corpus.data.budgetBytes }}
        </dd>
        <dt>
          {{ COPY.revision }}
        </dt>
        <dd>
          {{ store.corpus.data.provenance.bundleRevisionSha256 ?? COPY.unknown }}
        </dd>
        <dt>
          {{ COPY.fetched }}
        </dt>
        <dd>
          {{ store.corpus.data.provenance.fetchedAtMillis ?? COPY.unknown }}
        </dd>
        <template
          v-for="row in store.corpus.data.countsByEcosystem"
          :key="row.ecosystem"
        >
          <dt>
            {{ row.ecosystem }}
          </dt>
          <dd>
            {{ row.count }}
          </dd>
        </template>
      </dl>
      <p v-if="store.corpus.message !== null">
        {{ store.corpus.message }}
      </p>
    </section>
  </section>
</template>
