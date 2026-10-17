import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'
import type { Ref } from 'vue'
import * as api from '@/api/dependencyInsights'
import { useDependencyPopover } from '@/composables/useDependencyPopover'
import {
  dependencyEvidenceStatus, DEPENDENCY_DECORATION_LIMITS, DEPENDENCY_DIFF_LINE_LIMIT, DEPENDENCY_GENERATION_INITIAL,
  DEPENDENCY_GENERATION_STEP, DEPENDENCY_INTEGRATION_COPY as COPY, DEPENDENCY_SOURCE_FILES,
  DEPENDENCY_SOURCE_POSITION_BASE, DEPENDENCY_PAYLOAD_LIMITS, dependencyLineKey, dependencySegments,
} from '@/constants/dependencyInsights'
import type { DecorationSpan, DependencyDecorations } from '@/constants/dependencyInsights'
import { corpusSyncRefusalStatus, sameDependencyIdentity, useDependencyInsightsStore } from '@/stores/dependencyInsights'
import type { DependencyViewStatus } from '@/stores/dependencyInsights'
import { useSettingsStore } from '@/stores/settings'
import { useWorkspaceStore } from '@/stores/workspace'
import type { DependencyAnalysisScope, DependencyIdentity, DependencyInsight, DependencyInsightReport, DiffHunk, DiffLine } from '@/types/generated/bindings'

import { errorMessage } from '@/utils/ipcError'

export interface DependencyDiffContext {
  repoPath: string | null
  reviewTabId: string | null
  headRevision: string | null
  baseRevision: string | null
  path: string
  hunks: readonly DiffHunk[]
  expandedLines?: readonly DiffLine[]
  surface: 'pr' | 'history'
}

function isWorkspaceInheritanceField(field: string): boolean {
  const match = /^(workspace|'workspace'|"(?:[^"\\]|\\.)*")\s*=\s*true$/.exec(field)
  if (match === null) return false
  const key = match[1]
  if (key === 'workspace' || key === "'workspace'") return true
  if (key === undefined) return false
  const decoded = key.slice(1, -1).replace(/\\(?:u([0-9a-fA-F]{4})|U([0-9a-fA-F]{8}))/g, (escape, short: string | undefined, long: string | undefined) => {
    const codePoint = Number.parseInt(short ?? long ?? '', 16)
    return codePoint <= 0x10ffff && (codePoint < 0xd800 || codePoint > 0xdfff)
      ? String.fromCodePoint(codePoint) : escape
  })
  return decoded === 'workspace'
}

function hasWorkspaceInheritanceField(declaration: string): boolean {
  if (!declaration.startsWith('{') || !declaration.endsWith('}')) return false
  const fields: string[] = []
  const nesting: string[] = []
  let quote: '"' | "'" | null = null
  let escaped = false
  let fieldStart = 1
  for (let index = fieldStart; index < declaration.length - 1; index += 1) {
    const character = declaration[index]
    if (quote !== null) {
      if (quote === '"' && escaped) escaped = false
      else if (quote === '"' && character === '\\') escaped = true
      else if (character === quote) quote = null
      continue
    }
    if (character === '"' || character === "'") quote = character
    else if (character === '{' || character === '[') nesting.push(character)
    else if (character === '}' || character === ']') {
      const opening = nesting.pop()
      if (opening !== (character === '}' ? '{' : '[')) return false
    } else if (character === ',' && nesting.length === 0) {
      fields.push(declaration.slice(fieldStart, index).trim())
      fieldStart = index + 1
    }
  }
  if (quote !== null || nesting.length !== 0) return false
  fields.push(declaration.slice(fieldStart, -1).trim())
  return fields.some(isWorkspaceInheritanceField)
}

function matchesConstraint(token: string, constraint: string, ecosystem: string, inherited: boolean): boolean {
  if (ecosystem === 'cratesIo' && inherited) {
    const declaration = token.trim()
    return declaration === 'true' || isWorkspaceInheritanceField(declaration)
      || hasWorkspaceInheritanceField(declaration)
  }
  if (token === constraint || token === JSON.stringify(constraint) || token === `'${constraint}'`) return true
  if (ecosystem !== 'npm') return false
  try {
    const decoded: unknown = JSON.parse(`"${token}"`)
    return decoded === constraint
  } catch {
    return false
  }
}

export function useDependencyDiffInsights(input: Readonly<Ref<DependencyDiffContext>>, preserveSelectionOnDispose: () => boolean = () => false) {
  const selectionId = crypto.randomUUID()
  const settings = useSettingsStore()
  const workspace = useWorkspaceStore()
  const store = useDependencyInsightsStore()
  store.startCorpusEvents()
  const report = shallowRef<DependencyInsightReport | null>(null)
  const repository = shallowRef<api.DependencyRepositoryTarget | null>(null)
  const status = ref<DependencyViewStatus>('absent')
  const message = ref<string | null>(null)
  const detailsOpen = ref(false)
  const returnFocusTo = shallowRef<HTMLElement | null>(null)
  let selectionGeneration: number | null = null
  let generation = DEPENDENCY_GENERATION_INITIAL
  let observedCorpusSyncGeneration = store.corpusSyncGeneration
  const eligible = computed(() => DEPENDENCY_SOURCE_FILES.some(name => input.value.path === name || input.value.path.endsWith(`/${name}`)))
  const scope = computed<DependencyAnalysisScope | null>(() => input.value.headRevision === null ? null : {
    selectionId, generation: DEPENDENCY_GENERATION_STEP,
    headRevision: input.value.headRevision, baseRevision: input.value.baseRevision,
    ecosystems: [...settings.settings.dependencyInsights.enabledEcosystems],
  })
  const onlineEnabled = computed(() => settings.loaded && !settings.busy
    && !settings.settings.dependencyInsights.offlineOnly && settings.settings.dependencyInsights.onlineScanEnabled)
  const contextKey = computed(() => JSON.stringify([
    input.value.repoPath, input.value.reviewTabId, scope.value, input.value.path, input.value.surface,
    onlineEnabled.value,
  ]))
  function selectedInsight(identity: DependencyIdentity, version: string | null): DependencyInsight | null {
    if (report.value === null) return null
    let selected: DependencyInsight | null = null
    for (const insight of report.value.insights) {
      if (!sameDependencyIdentity(insight.identity, identity) || (insight.resolved?.version ?? null) !== version) continue
      if (selected !== null) return null
      selected = insight
    }
    if (selected === null) return null
    return {
      ...selected,
      status: corpusSyncRefusalStatus(store.corpusSyncOutcome) !== null ? 'failed' : report.value.truncated ? 'unknown' : selected.status,
    }
  }
  const popover = useDependencyPopover(contextKey, async (identity, version) => {
    const selected = selectedInsight(identity, version)
    if (selected === null) {
      throw new api.DependencyInsightsApiError({ code: 'validation', message: COPY.repositoryUnavailable })
    }
    return selected
  })
  async function analyze(online = false, preserveDetails = false): Promise<void> {
    if (online && report.value === null) {
      const context = contextKey.value
      await analyze(false, preserveDetails)
      if (report.value === null || context !== contextKey.value) return
    }
    const visible = new Map<string, { identity: DependencyIdentity; version: string | null }>()
    if (online) {
      for (const decoration of [...(mapped.value.decorations?.values() ?? [])].flat()) {
        const selector = { identity: decoration.identity, version: decoration.version }
        visible.set(JSON.stringify(selector), selector)
      }
    }
    const token = generation + DEPENDENCY_GENERATION_STEP
    generation = token
    const current = () => token === generation
    popover.dismiss()
    if (!preserveDetails) closeDetails()
    report.value = null
    message.value = null
    repository.value = null
    if (!eligible.value) { status.value = 'absent'; return }
    if (online && !onlineEnabled.value) { message.value = COPY.onlineDisabled; status.value = 'offline'; return }
    const selectedScope = scope.value === null ? null : { ...scope.value, generation: token }
    if (selectedScope === null) { message.value = COPY.repositoryUnavailable; status.value = 'unsupported'; return }
    status.value = 'loading'
    try {
      let target: api.DependencyRepositoryTarget
      if (input.value.reviewTabId !== null || input.value.repoPath === null) {
        const tab = workspace.tabs.find(item => item.id === input.value.reviewTabId)
        if (tab === undefined || tab.kind !== 'review' || tab.reviewSource !== 'provider') {
          message.value = COPY.repositoryUnavailable
          status.value = 'unsupported'
          return
        }
        target = {
          repoPath: null,
          review: {
            connectionId: tab.review.connectionId,
            remoteId: tab.review.remoteId,
            fullPath: tab.review.fullPath,
            number: tab.review.number,
          },
        }
      } else {
        const path = input.value.repoPath
        if (path.length === 0 || path.length > DEPENDENCY_PAYLOAD_LIMITS.path || path.includes('\0')) {
          throw new api.DependencyInsightsApiError({ code: 'validation', message: COPY.repositoryUnavailable })
        }
        target = { repoPath: path, review: null }
      }
      repository.value = target
      const result = online
        ? await api.scanDependenciesOnline(target, selectedScope, [...visible.values()])
        : await api.analyzeDependencies(target, selectedScope)
      if (!current()) return
      if (result.scope.selectionId !== selectedScope.selectionId || result.scope.generation !== selectedScope.generation
        || result.scope.headRevision !== selectedScope.headRevision || result.scope.baseRevision !== selectedScope.baseRevision
        || result.scope.ecosystems.join() !== selectedScope.ecosystems.join()) {
        message.value = COPY.repositoryUnavailable
        status.value = 'invalid'
        return
      }
      report.value = result
      if (result.truncated) message.value = COPY.truncated
      status.value = corpusSyncRefusalStatus(store.corpusSyncOutcome) ?? dependencyEvidenceStatus(result.provenance)
    } catch (reason: unknown) {
      if (!current()) return
      message.value = errorMessage(reason, COPY.repositoryUnavailable)
      status.value = reason instanceof api.DependencyInsightsApiError && reason.ipcError.code === 'validation' ? 'invalid' : 'failed'
    }
  }
  const mapped = computed(() => {
    const result = new Map<string, DecorationSpan[]>()
    const data = report.value
    if (data === null) return { decorations: undefined, incomplete: false }
    if (input.value.hunks.length > DEPENDENCY_DIFF_LINE_LIMIT) return { decorations: undefined, incomplete: true }
    const lines: DiffLine[] = []
    for (const hunk of input.value.hunks) {
      if (lines.length + hunk.lines.length > DEPENDENCY_DIFF_LINE_LIMIT) return { decorations: undefined, incomplete: true }
      for (const line of hunk.lines) lines.push(line)
    }
    const expandedLines = input.value.expandedLines ?? []
    if (lines.length + expandedLines.length > DEPENDENCY_DIFF_LINE_LIMIT) return { decorations: undefined, incomplete: true }
    for (const line of expandedLines) lines.push(line)
    const byNumber = new Map(lines.filter(line => line.origin !== 'deletion').map(line => [line.newLineno, line]))
    let incomplete = false
    for (const insight of data.insights) {
      const manifest = insight.identity.manifestPath === input.value.path
      if (!manifest && insight.resolved?.lockfilePath !== input.value.path) continue
      const span = manifest ? insight.declared.span : insight.resolved?.span ?? null
      const sourceText = manifest ? insight.declared.raw : insight.resolved?.version
      if (span === null) { incomplete = true; continue }
      const line = byNumber.get(span.line)
      if (line === undefined) continue
      const key = dependencyLineKey(line)
      const spans = result.get(key) ?? []
      const decoration: DecorationSpan = {
        span, lineByteStart: span.byteStart - span.column + DEPENDENCY_SOURCE_POSITION_BASE,
        content: line.content, identity: insight.identity, version: insight.resolved?.version ?? null,
        status: corpusSyncRefusalStatus(store.corpusSyncOutcome) !== null ? 'failed' : data.truncated ? 'unknown' : insight.status,
        freshness: insight.provenance.freshness,
      }
      if (span.column < DEPENDENCY_SOURCE_POSITION_BASE || spans.length >= DEPENDENCY_DECORATION_LIMITS.spansPerLine) {
        incomplete = true
        continue
      }
      const segments = dependencySegments(line, new Map([[key, [decoration]]]))
      const token = segments?.find(segment => segment.decoration !== null)?.text
      if (token === undefined || sourceText === undefined || !matchesConstraint(
        token, sourceText, insight.identity.ecosystem, manifest && insight.declared.kind === 'inherited',
      )) {
        incomplete = true
        continue
      }
      spans.push(decoration)
      result.set(key, spans)
    }
    for (const line of lines) {
      const key = dependencyLineKey(line)
      const spans = result.get(key)
      if (spans === undefined) continue
      spans.sort((left, right) => left.span.byteStart - right.span.byteStart)
      if (dependencySegments(line, result) === null) { result.delete(key); incomplete = true }
    }
    const decorations: DependencyDecorations | undefined = result.size === 0 ? undefined : result
    return { decorations, incomplete }
  })
  watch(() => [status.value, message.value] as const, ([currentStatus, currentMessage]) => {
    if (!eligible.value) return
    const subject = JSON.stringify([input.value.repoPath, input.value.headRevision, input.value.path])
    if (currentMessage !== null) store.publishDiffFailure(subject, currentMessage)
    else store.publishDiffStatus(subject, currentStatus, null)
  })
  watch(() => mapped.value.incomplete, incomplete => {
    if (incomplete && eligible.value) store.publishDiffMapping(JSON.stringify([
      input.value.repoPath, input.value.headRevision, input.value.path,
    ]))
  })
  const summary = computed(() => {
    const own = (report.value?.insights ?? []).filter(insight =>
      insight.identity.manifestPath === input.value.path || insight.resolved?.lockfilePath === input.value.path)
    return { dependencies: own.length, advisories: own.reduce((total, insight) => total + insight.findings.length, 0) }
  })
  async function openDetails(identity: DependencyIdentity): Promise<boolean> {
    const repositoryTarget = repository.value
    const selectedScope = scope.value
    const popoverTarget = popover.target.value
    if (popoverTarget === null || !sameDependencyIdentity(popoverTarget.identity, identity)) return false
    const selected = selectedInsight(identity, popoverTarget.version)
    if (repositoryTarget === null || selectedScope === null || selected === null) return false
    returnFocusTo.value = popover.target.value?.anchor ?? null
    detailsOpen.value = true
    popover.dismiss()
    const pending = store.select({ target: repositoryTarget, scope: selectedScope, identity, version: selected.resolved?.version ?? null }, selected)
    const selectedGeneration = store.requestGeneration
    selectionGeneration = selectedGeneration
    await pending
    return detailsOpen.value && selectedGeneration === store.requestGeneration
  }
  function closeDetails(): void {
    const anchor = detailsOpen.value && selectionGeneration === store.requestGeneration ? returnFocusTo.value : null
    returnFocusTo.value = null
    if (detailsOpen.value && selectionGeneration === store.requestGeneration) store.clearSelection()
    selectionGeneration = null
    detailsOpen.value = false
    if (anchor?.isConnected) anchor.focus({ preventScroll: true })
  }
  watch(() => store.requestGeneration, () => {
    if (selectionGeneration !== null && selectionGeneration !== store.requestGeneration) {
      selectionGeneration = null
      detailsOpen.value = false
      returnFocusTo.value = null
    }
  })
  watch(contextKey, () => { closeDetails(); void analyze(onlineEnabled.value) }, { immediate: true, flush: 'sync' })
  watch(() => store.corpusSyncGeneration, () => {
    if (!eligible.value) { observedCorpusSyncGeneration = store.corpusSyncGeneration; return }
    if (observedCorpusSyncGeneration === store.corpusSyncGeneration) return
    observedCorpusSyncGeneration = store.corpusSyncGeneration
    const online = onlineEnabled.value
    void analyze(online, true)
    if (detailsOpen.value && store.selection !== null) void store.analyze(online)
  })
  onScopeDispose(() => { generation += DEPENDENCY_GENERATION_STEP; if (!preserveSelectionOnDispose()) closeDetails() })
  return { eligible, status, message, report, mapped, summary, popover, contextKey, onlineEnabled, analyze, openDetails, closeDetails, detailsOpen, returnFocusTo }
}
