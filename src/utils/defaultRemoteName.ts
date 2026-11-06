import { REPOSITORY_DEFAULT_REMOTE } from '@/constants/repositoryCommands'
import type { RemoteEntry } from '@/types/generated/bindings'

export function defaultRemoteName(remotes: readonly RemoteEntry[], remembered: string | null): string | null {
  if (remembered !== null && remotes.some(remote => remote.name === remembered)) return remembered
  if (remotes.some(remote => remote.name === REPOSITORY_DEFAULT_REMOTE)) return REPOSITORY_DEFAULT_REMOTE
  const [only] = remotes
  return remotes.length === 1 && only !== undefined ? only.name : null
}

export function defaultRemoteTargets(remotes: readonly RemoteEntry[], remembered: string | null): string[] {
  const single = defaultRemoteName(remotes, remembered)
  return single === null ? remotes.map(remote => remote.name) : [single]
}
