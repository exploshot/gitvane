export const GUEST_ARCHITECTURES = {
  'x86_64-linux': 'linux/amd64',
  'aarch64-linux': 'linux/arm64',
} as const

export type GuestArchitecture = keyof typeof GUEST_ARCHITECTURES

export const NATIVE_GUEST_IMAGE_PACKAGE = 'agent-guest-image'
export const EMULATED_GUEST_IMAGE_PACKAGE = 'agent-guest-image-emulated'

export function guestImagePackage(arch: GuestArchitecture, enginePlatform: string): string {
  return GUEST_ARCHITECTURES[arch] === enginePlatform ? NATIVE_GUEST_IMAGE_PACKAGE : EMULATED_GUEST_IMAGE_PACKAGE
}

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
