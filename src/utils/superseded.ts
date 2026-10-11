export type Superseded = { status: 'superseded' }

export function isSuperseded(value: unknown): value is Superseded {
  return typeof value === 'object' && value !== null && 'status' in value && value.status === 'superseded'
}
