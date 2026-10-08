const ENGLISH_PLURAL_RULES = new Intl.PluralRules('en-US')

export function pluralNoun(count: number, singular: string, plural: string = `${singular}s`): string {
  return ENGLISH_PLURAL_RULES.select(count) === 'one' ? singular : plural
}

export function pluralize(count: number, singular: string, plural: string = `${singular}s`): string {
  return `${count} ${pluralNoun(count, singular, plural)}`
}
