import assert from 'node:assert/strict'
import { test } from 'node:test'
import { debVersion } from '../src/deb-version.ts'

// dpkg's order: deb-version(7), "Sorting algorithm"
const weight = character => {
  if (character === undefined || /\d/.test(character)) return 0
  if (character === '~') return -1
  return /[A-Za-z]/.test(character) ? character.charCodeAt(0) : character.charCodeAt(0) + 256
}

function compareParts(left, right) {
  let a = 0
  let b = 0
  while (a < left.length || b < right.length) {
    while ((a < left.length && !/\d/.test(left[a])) || (b < right.length && !/\d/.test(right[b]))) {
      const difference = weight(left[a]) - weight(right[b])
      if (difference !== 0) return Math.sign(difference)
      a += 1
      b += 1
    }
    const digits = (text, from) => /^\d*/.exec(text.slice(from))[0]
    const first = digits(left, a)
    const second = digits(right, b)
    if (Number(first) !== Number(second)) return Math.sign(Number(first) - Number(second))
    a += first.length
    b += second.length
  }
  return 0
}

function compare(left, right) {
  const split = version => {
    const [, epoch = '0', upstream] = /^(?:(\d+):)?(.*)$/.exec(version)
    return [Number(epoch), upstream]
  }
  const [leftEpoch, leftUpstream] = split(left)
  const [rightEpoch, rightUpstream] = split(right)
  return Math.sign(leftEpoch - rightEpoch) || compareParts(leftUpstream, rightUpstream)
}

test('the comparison follows dpkg', () => {
  assert.equal(compare('0.1.0~beta.1', '0.1.0'), -1)
  assert.equal(compare('0.1.0+beta.1', '0.1.0'), 1)
  assert.equal(compare('1:0.1.0', '9.9.9'), 1)
  assert.equal(compare('0.1.0~beta.10', '0.1.0~beta.9'), 1)
})

test('a tag gives the epoch version and the file name without the epoch', () => {
  assert.deepEqual(debVersion('v0.1.0-beta.12'), { control: '1:0.1.0~beta.12', file: '0.1.0-beta.12' })
  assert.deepEqual(debVersion('v0.1.0'), { control: '1:0.1.0', file: '0.1.0' })
  assert.throws(() => debVersion('0.1.0'), /release tag/)
})

test('every later build upgrades the earlier one', () => {
  const tags = ['', 'v0.0.1-beta.1', 'v0.1.0-beta.9', 'v0.1.0-beta.12', 'v0.1.0-rc.1', 'v0.1.0', 'v0.1.1-beta.1']
  const ordered = ['0.1.0', ...tags.slice(1).map(tag => debVersion(tag).control)]
  for (let index = 1; index < ordered.length; index += 1) {
    assert.equal(compare(ordered[index], ordered[index - 1]), 1, `${ordered[index]} over ${ordered[index - 1]}`)
  }
  for (const tag of tags.slice(1)) assert.equal(compare(debVersion('').control, debVersion(tag).control), -1, tag)
})
