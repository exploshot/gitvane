import {
  REMOTE_CONNECTION_PRESENTATION_COPY, REMOTE_CONNECTION_TONES, REMOTE_LOSS_DETAILS_COPY,
  REMOTE_LOSS_LIMIT_COPY, REMOTE_LOSS_SIDE_COPY,
} from '@/constants/remoteConnect'
import type { RemoteConnectionPresentationKey } from '@/constants/remoteConnect'
import type { StatusTone } from '@/constants/shell'
import type { RemoteConnectionHealth } from '@/stores/remoteConnections'
import type { RemoteLossCause, RemoteLossTail } from '@/types/generated/bindings'

export function remoteConnectionPresentationKey(health: RemoteConnectionHealth): RemoteConnectionPresentationKey {
  switch (health.status) {
    case 'connected': return 'connected'
    case 'invalidated': return 'syncing'
    case 'reconnecting': return 'reconnecting'
    case 'disconnected': return 'disconnected'
  }
}

export function remoteConnectionTone(health: RemoteConnectionHealth): StatusTone {
  return REMOTE_CONNECTION_TONES[remoteConnectionPresentationKey(health)]
}

export function remoteConnectionLabel(health: RemoteConnectionHealth): string {
  return REMOTE_CONNECTION_PRESENTATION_COPY[remoteConnectionPresentationKey(health)]
}

export function remoteConnectionBannerVisible(health: RemoteConnectionHealth): boolean {
  return health.status === 'disconnected' || health.status === 'reconnecting'
}

function lossTailSection(title: string, tail: RemoteLossTail | null): string[] {
  if (tail === null) return []
  const heading = tail.truncated ? `${title} ${REMOTE_LOSS_DETAILS_COPY.truncated}` : title
  return ['', `${heading}:`, tail.text]
}

export function remoteLossDetails(cause: RemoteLossCause): string {
  return [
    `${REMOTE_LOSS_DETAILS_COPY.side}: ${REMOTE_LOSS_SIDE_COPY[cause.side]}`,
    ...(cause.limit === null ? [] : [`${REMOTE_LOSS_DETAILS_COPY.limit}: ${REMOTE_LOSS_LIMIT_COPY[cause.limit]}`]),
    ...(cause.exitCode === null ? [] : [`${REMOTE_LOSS_DETAILS_COPY.exitCode}: ${cause.exitCode}`]),
    ...lossTailSection(REMOTE_LOSS_DETAILS_COPY.tunnelStderr, cause.tunnelStderr),
    ...lossTailSection(REMOTE_LOSS_DETAILS_COPY.launcherStderr, cause.launcherStderr),
  ].join('\n')
}
