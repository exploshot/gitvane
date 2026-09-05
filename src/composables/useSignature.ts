import { SHELL_COPY } from '@/constants/copy'
import { INITIALS_LENGTH } from '@/constants/repositoryView'
import type { Signature } from '@/types/generated/bindings'

export function signatureInitials(signature: Signature): string {
  const words = signature.name.trim().split(/\s+/).filter((word) => word.length > 0)
  if (words.length === 0) return SHELL_COPY.anonymousInitials
  const letters = words.length === 1
    ? words[0]!.slice(0, INITIALS_LENGTH)
    : `${words[0]!.charAt(0)}${words[words.length - 1]!.charAt(0)}`
  return letters.toUpperCase()
}

export function signatureLabel(signature: Signature): string {
  const name = signature.name.trim()
  return name.length === 0 ? signature.email : name
}
