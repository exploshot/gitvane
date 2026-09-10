import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { PATH_SEPARATOR_PATTERN } from '@/constants/repositoryView'
import {
  LAST_PATH_SEGMENT_INDEX,
  REDUNDANT_SEPARATOR_PATTERN,
  REDUNDANT_SEPARATOR_REPLACEMENT,
  TRAILING_SEPARATOR_PATTERN,
  UNC_PATH_PREFIX,
  WORKSPACE_TAB_COPY,
} from '@/constants/workspace'

// see NGG-244: a remote:// endpoint is an opaque, server-issued identifier,
// not a filesystem path - collapsing its "//" would corrupt event matching.
export function canonicalRepositoryPath(path: string): string {
  if (isRemoteRepository(path)) return path
  const uncPrefixed = path.startsWith(UNC_PATH_PREFIX)
  const prefix = uncPrefixed ? UNC_PATH_PREFIX : ''
  const body = path.slice(prefix.length).replace(REDUNDANT_SEPARATOR_PATTERN, REDUNDANT_SEPARATOR_REPLACEMENT)
  const trimmed = body.replace(TRAILING_SEPARATOR_PATTERN, '')
  return `${prefix}${trimmed.length === 0 ? body : trimmed}`
}

export function repositoryPathSegment(path: string): string | null {
  const segments = canonicalRepositoryPath(path)
    .split(PATH_SEPARATOR_PATTERN)
    .filter((segment) => segment.length > 0)
  return segments.at(LAST_PATH_SEGMENT_INDEX) ?? null
}

export function repositoryTabLabel(path: string): string {
  return repositoryPathSegment(path) ?? WORKSPACE_TAB_COPY.unnamedRepository
}
