import { defineStore } from 'pinia'
import { shallowRef } from 'vue'
import type { IssueHoverScope } from '@/composables/useIssueHovercard'
import { useIssueHoverStore } from '@/stores/issueHover'
import { useProvidersStore } from '@/stores/providers'
import type { PrInboxRow } from '@/types/generated/bindings'

type ProviderSource = Pick<PrInboxRow, 'connectionId' | 'repositoryFullPath' | 'repositoryRemoteId'>
type ScopeSource = { kind: 'provider'; row: ProviderSource } | { kind: 'local'; repoPath: string }
function sourceKey(source: ScopeSource): string {
  return source.kind === 'local' ? JSON.stringify(['local', source.repoPath])
    : JSON.stringify(['provider', source.row.connectionId, source.row.repositoryFullPath, source.row.repositoryRemoteId])
}

export const useIssueHoverScopesStore = defineStore('issueHoverScopes', () => {
  const scopes = shallowRef(new Map<string, IssueHoverScope>())
  const hover = useIssueHoverStore()
  let generation = 0
  let epoch: string | null = null
  let pending = new Map<string, Promise<void>>()
  let links = new Map<string, ReturnType<typeof hover.resolveLink>>()
  let bindings = new Map<string, ReturnType<typeof hover.repositoryBindings>>()
  let wanted = new Set<string>()
  let reload: (() => Promise<void>) | null = null

  function clear(): void {
    generation += 1
    epoch = null
    scopes.value = new Map()
    pending = new Map()
    links = new Map()
    bindings = new Map()
    wanted = new Set()
    reload = null
  }
  async function ensure(rows: readonly ProviderSource[], localPath: string | null,
    repositoryPaths: readonly string[], identity: string, view: string): Promise<void> {
    const context = JSON.stringify([view, identity])
    if (context !== epoch) { clear(); epoch = context }
    reload = async () => { epoch = null; await ensure(rows, localPath, repositoryPaths, identity, view) }
    const owner = generation
    const current = () => owner === generation
    const retry = async () => { if (current()) await reload?.() }
    const resolveLink = (path: string) => {
      let result = links.get(path)
      if (result === undefined) {
        result = hover.resolveLink(path, view, current, retry)
        links.set(path, result)
      }
      return result
    }
    const sources: ScopeSource[] = localPath === null ? rows.map(row => ({ kind: 'provider', row }))
      : [{ kind: 'local', repoPath: localPath }]
    wanted = new Set(sources.map(sourceKey))
    scopes.value = new Map([...scopes.value].filter(([key]) => wanted.has(key)))
    await Promise.all(sources.map(async source => {
      const key = sourceKey(source)
      const sourceCurrent = () => current() && wanted.has(key)
      if (scopes.value.has(key)) return
      const existing = pending.get(key)
      if (existing !== undefined) return existing
      const work = (async () => {
        const row = source.kind === 'provider' ? source.row : null
        let repoPath = source.kind === 'local' ? source.repoPath : null
        const localLink = repoPath === null ? null : await resolveLink(repoPath)
        if (row !== null) {
          const candidates = await Promise.all(repositoryPaths.map(async path => {
            const link = await resolveLink(path)
            return link?.kind === 'connected' && link.connectionId === row.connectionId
              && link.repository.fullPath === row.repositoryFullPath
              && (link.linkedRemoteId === undefined || link.linkedRemoteId === row.repositoryRemoteId) ? path : null
          }))
          const matches = candidates.filter((path): path is string => path !== null)
          if (matches.length === 1) repoPath = matches[0]
        }
        if (!current()) return
        const connectionId = row?.connectionId ?? (localLink?.kind === 'connected' ? localLink.connectionId : null)
        const fullPath = row?.repositoryFullPath ?? (localLink?.kind === 'connected' ? localLink.repository.fullPath : null)
        const remoteId = row?.repositoryRemoteId ?? (localLink?.kind === 'connected' ? localLink.linkedRemoteId ?? null : null)
        const repository = connectionId === null || fullPath === null ? null
          : await hover.mapRepository(connectionId, fullPath, remoteId, repoPath, view, sourceCurrent, retry, sourceCurrent)
        if (!current()) return
        if (row !== null && repository === null) repoPath = null
        let configured: IssueHoverScope['bindings'] = []
        if (repoPath !== null) {
          let loading = bindings.get(repoPath)
          if (loading === undefined) {
            loading = hover.repositoryBindings(repoPath, view, current, retry)
            bindings.set(repoPath, loading)
          }
          configured = await loading
        }
        if (!current() || !wanted.has(key)) return
        const account = useProvidersStore().accounts.find(item => item.connectionId === connectionId)
        scopes.value = new Map(scopes.value).set(key, {
          identity: JSON.stringify([context, owner, key]), repoPath, bindings: configured, repository,
          provider: repository === null || account === undefined ? null
            : { connectionId: repository.connectionId, fullPath: repository.fullPath, kind: account.kind },
        })
      })().finally(() => { if (current()) pending.delete(key) })
      pending.set(key, work)
      return work
    }))
  }
  function provider(row: ProviderSource): IssueHoverScope | null {
    return scopes.value.get(sourceKey({ kind: 'provider', row })) ?? null
  }
  function local(repoPath: string | null): IssueHoverScope | null {
    return repoPath === null ? null : scopes.value.get(sourceKey({ kind: 'local', repoPath })) ?? null
  }
  return { scopes, ensure, provider, local, clear }
})
