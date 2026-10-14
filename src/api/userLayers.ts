import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'

export interface UserLayerBuildRequest {
  name: string
  packages: string[]
  flakeRef: string | null
}

export interface UserLayerStatus {
  name: string
  active: boolean
  installed: boolean
  corrupt: boolean
  incompatible: boolean
  nixpkgsRevision: string | null
  sha256: string | null
  bytes: number | null
  unverified: boolean
}

export type UserLayerBuildStage = 'fetching' | 'starting' | 'building' | 'installing' | 'activating'

export interface UserLayerBuildProgress {
  name: string
  stage: UserLayerBuildStage
  completedUnits: number
  totalUnits: number
}

const USER_LAYER_BUILD_PROGRESS_EVENT = 'user-layer-build-progress'

const USER_LAYER_COMMANDS = {
  status: 'get_user_layer_status',
  build: 'build_user_layer',
  activate: 'activate_user_layer',
  remove: 'remove_user_layer',
} as const

export const userLayerApi = {
  status: () => invoke<UserLayerStatus[]>(USER_LAYER_COMMANDS.status),
  build: (request: UserLayerBuildRequest) => invoke<UserLayerStatus>(USER_LAYER_COMMANDS.build, { request }),
  listenProgress: (handler: (progress: UserLayerBuildProgress) => void) =>
    listen<UserLayerBuildProgress>(USER_LAYER_BUILD_PROGRESS_EVENT, event => handler(event.payload)),
  activate: (name: string) => invoke<UserLayerStatus>(USER_LAYER_COMMANDS.activate, { name }),
  remove: (name: string) => invoke<void>(USER_LAYER_COMMANDS.remove, { name }),
}
