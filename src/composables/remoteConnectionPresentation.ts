import { REMOTE_CONNECTION_PRESENTATION_COPY, REMOTE_CONNECTION_TONES } from '@/constants/remoteConnect'
import type { RemoteConnectionPresentationKey } from '@/constants/remoteConnect'
import type { StatusTone } from '@/constants/shell'
import type { RemoteConnectionHealth } from '@/stores/remoteConnections'

// see NGG-244: only 'connected' | 'syncing' | 'disconnected' are backed by a
// real RemoteRepositoryEventKind. A terminal Disconnected event (either
// reason) always maps to 'disconnected' - there is no Reconnecting DTO.
export function remoteConnectionPresentationKey(health: RemoteConnectionHealth): RemoteConnectionPresentationKey {
  switch (health.status) {
    case 'connected': return 'connected'
    case 'invalidated': return 'syncing'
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
  return health.status === 'disconnected'
}
