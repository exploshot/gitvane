import { describe, expect, it } from 'vitest'

import { registeredCommandNames, rustEnumVariants } from '@/tests/support/rustSource'

describe('Rust source parser', () => {
  it('reads data and unit enum variants across attributes, comments and raw strings', () => {
    const source = `
const DECOY: &str = r#"enum Refusal { Decoy, }"#;
/* enum Refusal { Commented, } */
pub enum Refusal {
    #[error("comma, brace }")]
    First { count: usize },
    Second(u32, Vec<String>),
    Third,
}
`
    expect(rustEnumVariants(source, 'Refusal')).toEqual(['First', 'Second', 'Third'])
  })

  it('refuses missing, duplicate, empty and unsupported enum declarations', () => {
    expect(() => rustEnumVariants('', 'Refusal')).toThrow('Expected exactly one Rust enum')
    expect(() => rustEnumVariants('enum Refusal {} enum Refusal {}', 'Refusal')).toThrow('found 2')
    expect(() => rustEnumVariants('enum Refusal {}', 'Refusal')).toThrow('has no variants')
    expect(() => rustEnumVariants('enum Refusal { First = 1 }', 'Refusal')).toThrow('Unsupported Rust enum')
  })

  it('refuses empty and malformed command registrations', () => {
    expect(() => registeredCommandNames('collect_commands![]')).toThrow('has no commands')
    expect(() => registeredCommandNames('collect_commands![ipc::]')).toThrow('Incomplete command path')
  })
})
