export const SHORT_OID_LENGTH = 8

export function shortOid(oid: string, density: 'compact' | 'regular' = 'regular'): string {
  return oid.slice(0, density === 'compact' ? SHORT_OID_LENGTH - 1 : SHORT_OID_LENGTH)
}
