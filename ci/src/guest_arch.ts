export const GUEST_ARCHITECTURES = {
  'x86_64-linux': 'x86_64',
  'aarch64-linux': 'aarch64',
} as const

export type GuestArchitecture = keyof typeof GUEST_ARCHITECTURES

export class GuestArchitectureRefusal extends Error {
  constructor(message: string) {
    super(message)
    this.name = 'GuestArchitectureRefusal'
  }
}

export function selectGuestArchitecture(requested: string, engineMachine: string): GuestArchitecture {
  const host = Object.entries(GUEST_ARCHITECTURES)
    .find(([, machine]) => machine === engineMachine)?.[0] as GuestArchitecture | undefined
  if (host === undefined) {
    throw new GuestArchitectureRefusal(`unsupported engine architecture: ${engineMachine}`)
  }
  if (requested !== '' && !(requested in GUEST_ARCHITECTURES)) {
    throw new GuestArchitectureRefusal(`unsupported guest architecture: ${requested}`)
  }
  if (requested !== '' && requested !== host) {
    throw new GuestArchitectureRefusal(`guest ${requested} differs from engine ${host}`)
  }
  return host
}
