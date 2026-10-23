export const GUEST_ARCHITECTURES = {
  'x86_64-linux': 'linux/amd64',
  'aarch64-linux': 'linux/arm64',
} as const

export type GuestArchitecture = keyof typeof GUEST_ARCHITECTURES

export const NATIVE_GUEST_IMAGE_PACKAGE = 'agent-guest-image'

export class GuestArchitectureRefusal extends Error {
  constructor(message: string) {
    super(message)
    this.name = 'GuestArchitectureRefusal'
  }
}

export function selectGuestArchitecture(requested: string, enginePlatform: string): GuestArchitecture {
  const host = Object.entries(GUEST_ARCHITECTURES)
    .find(([, platform]) => platform === enginePlatform)?.[0] as GuestArchitecture | undefined
  if (host === undefined) {
    throw new GuestArchitectureRefusal(`unsupported engine platform: ${enginePlatform}`)
  }
  if (requested !== '' && !(requested in GUEST_ARCHITECTURES)) {
    throw new GuestArchitectureRefusal(`unsupported guest architecture: ${requested}`)
  }
  return requested === '' ? host : requested as GuestArchitecture
}

export function selectNativeGuestArchitecture(requested: string, enginePlatform: string): GuestArchitecture {
  const arch = selectGuestArchitecture(requested, enginePlatform)
  if (GUEST_ARCHITECTURES[arch] !== enginePlatform) {
    throw new GuestArchitectureRefusal(`guest architecture ${arch} does not match engine platform ${enginePlatform}`)
  }
  return arch
}
