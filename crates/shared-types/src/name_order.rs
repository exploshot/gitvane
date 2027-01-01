use std::cmp::Ordering;

const VERSION_PREFIX: char = 'v';
const BUILD_SEPARATOR: char = '+';
const PRERELEASE_SEPARATOR: char = '-';
const VERSION_SEPARATOR: char = '.';
const MISSING_VERSION_PART: &str = "0";

pub fn compare_names(left: &str, right: &str) -> Ordering {
    compare_numbers_by_value(left.as_bytes(), right.as_bytes()).then_with(|| left.cmp(right))
}

pub fn compare_tags(left: &str, right: &str) -> Ordering {
    match (parse_version(left), parse_version(right)) {
        (Some((left_parts, left_pre)), Some((right_parts, right_pre))) => {
            compare_parts(&left_parts, &right_parts)
                .then_with(|| compare_prereleases(left_pre, right_pre))
                .then_with(|| compare_names(left, right))
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => compare_names(left, right),
    }
}

fn compare_numbers_by_value(left: &[u8], right: &[u8]) -> Ordering {
    let (mut left_index, mut right_index) = (0, 0);
    while left_index < left.len() && right_index < right.len() {
        if left[left_index].is_ascii_digit() && right[right_index].is_ascii_digit() {
            let left_end = digit_run_end(left, left_index);
            let right_end = digit_run_end(right, right_index);
            let left_digits = trimmed(&left[left_index..left_end]);
            let right_digits = trimmed(&right[right_index..right_end]);
            let ordering = left_digits
                .len()
                .cmp(&right_digits.len())
                .then_with(|| left_digits.cmp(right_digits));
            if ordering != Ordering::Equal {
                return ordering;
            }
            left_index = left_end;
            right_index = right_end;
        } else {
            let ordering = left[left_index].cmp(&right[right_index]);
            if ordering != Ordering::Equal {
                return ordering;
            }
            left_index += 1;
            right_index += 1;
        }
    }
    (left.len() - left_index).cmp(&(right.len() - right_index))
}

fn digit_run_end(bytes: &[u8], start: usize) -> usize {
    start + bytes[start..].iter().take_while(|byte| byte.is_ascii_digit()).count()
}

fn trimmed(digits: &[u8]) -> &[u8] {
    let zeros = digits.iter().take_while(|byte| **byte == b'0').count();
    &digits[zeros..]
}

type ParsedVersion<'a> = (Vec<&'a str>, Option<&'a str>);

fn parse_version(name: &str) -> Option<ParsedVersion<'_>> {
    let body = match name.strip_prefix(VERSION_PREFIX) {
        Some(body) => body,
        None => name,
    };
    let version = match body.split_once(BUILD_SEPARATOR) {
        Some((version, _)) => version,
        None => body,
    };
    let (numbers, prerelease) = match version.split_once(PRERELEASE_SEPARATOR) {
        Some((numbers, prerelease)) => (numbers, Some(prerelease)),
        None => (version, None),
    };
    let parts: Vec<&str> = numbers.split(VERSION_SEPARATOR).collect();
    parts
        .iter()
        .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        .then_some((parts, prerelease))
}

fn part_at<'a>(parts: &[&'a str], index: usize) -> &'a str {
    match parts.get(index) {
        Some(part) => part,
        None => MISSING_VERSION_PART,
    }
}

fn compare_parts(left: &[&str], right: &[&str]) -> Ordering {
    (0..left.len().max(right.len()))
        .map(|index| {
            let left = part_at(left, index).as_bytes();
            compare_numbers_by_value(left, part_at(right, index).as_bytes())
        })
        .fold(Ordering::Equal, Ordering::then)
}

fn compare_prereleases(left: Option<&str>, right: Option<&str>) -> Ordering {
    match (left, right) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(left), Some(right)) => compare_names(left, right),
    }
}
