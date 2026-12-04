//! Album order keys (WP-0360 decision order-keys, VV-0360-TD-009): fractional index keys as in
//! rocicorp/fractional-indexing (after David Greenspan's "Implementing Fractional Indexing").
//!
//! A key is ASCII over the base-62 digits `0-9A-Za-z`: an integer part whose head letter gives its
//! length (`a`..`z`: 2..27 characters, `A`..`Z`: 27..2 characters, smaller heads sort first), then
//! a fraction without a trailing `0`. The first key is `a0`. Keys compare byte by byte (the digit
//! order equals ASCII order), never in locale order. A key longer than [`MAX_KEY_LEN`] bytes is
//! never made: the caller respaces the album (new evenly spaced keys) and saves the move after it.

use voxvulgi_kernel::{ErrorCode, SbError};

/// Bytes of the longest key ever written.
pub const MAX_KEY_LEN: usize = 48;

const DIGITS: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const ZERO: u8 = b'0';
/// `a0`: the key of the first member of an empty album.
const INTEGER_ZERO: &str = "a0";

fn digit(b: u8) -> Option<usize> {
    DIGITS.iter().position(|d| *d == b)
}

fn bad_key(text: &str) -> SbError {
    SbError::invalid_input(format!("'{text}' is not an album order key; reload the album and move again."))
}

fn too_long() -> SbError {
    SbError::new(
        ErrorCode::TooLarge,
        format!("The album order needs a key longer than {MAX_KEY_LEN} characters; respace the album and move again."),
    )
}

fn integer_length(head: u8) -> Option<usize> {
    match head {
        b'a'..=b'z' => Some((head - b'a') as usize + 2),
        b'A'..=b'Z' => Some((b'Z' - head) as usize + 2),
        _ => None,
    }
}

/// The integer part and the fraction of a valid key.
fn split(key: &str) -> Result<(&str, &str), SbError> {
    let bytes = key.as_bytes();
    let head = *bytes.first().ok_or_else(|| bad_key(key))?;
    let len = integer_length(head).ok_or_else(|| bad_key(key))?;
    if len > bytes.len() || !bytes.iter().all(|b| digit(*b).is_some()) {
        return Err(bad_key(key));
    }
    Ok(key.split_at(len))
}

/// `true` when `text` is a well-formed key of at most [`MAX_KEY_LEN`] bytes.
pub fn is_key(text: &str) -> bool {
    text.len() <= MAX_KEY_LEN && validate(text).is_ok()
}

fn validate(key: &str) -> Result<(), SbError> {
    // "A" followed by 26 zeros is the smallest integer; it has no key below it and is not a key.
    if key.len() == 27 && key.as_bytes()[0] == b'A' && key.as_bytes()[1..].iter().all(|b| *b == ZERO) {
        return Err(bad_key(key));
    }
    let (_, fraction) = split(key)?;
    if fraction.as_bytes().last() == Some(&ZERO) {
        return Err(bad_key(key));
    }
    Ok(())
}

/// A fraction strictly between fractions `a` and `b` (`b` None: no upper bound). Neither ends in 0.
fn midpoint(a: &[u8], b: Option<&[u8]>) -> Vec<u8> {
    if let Some(b) = b {
        // the longest common prefix, reading `a` padded with zeros
        let mut n = 0;
        while n < b.len() && a.get(n).copied().unwrap_or(ZERO) == b[n] {
            n += 1;
        }
        if n > 0 {
            let mut out = b[..n].to_vec();
            out.extend(midpoint(a.get(n..).unwrap_or(&[]), Some(&b[n..])));
            return out;
        }
    }
    let digit_a = a.first().map(|d| digit(*d).unwrap_or(0)).unwrap_or(0);
    let digit_b = b.map(|b| digit(b[0]).unwrap_or(DIGITS.len())).unwrap_or(DIGITS.len());
    if digit_b - digit_a > 1 {
        vec![DIGITS[(digit_a + digit_b + 1) / 2]]
    } else if let Some(b) = b.filter(|b| b.len() > 1) {
        b[..1].to_vec()
    } else {
        let mut out = vec![DIGITS[digit_a]];
        out.extend(midpoint(a.get(1..).unwrap_or(&[]), None));
        out
    }
}

fn increment_integer(x: &str) -> Option<String> {
    let bytes = x.as_bytes();
    let head = bytes[0];
    let mut digits = bytes[1..].to_vec();
    let mut carry = true;
    for d in digits.iter_mut().rev() {
        let next = digit(*d).unwrap_or(0) + 1;
        if next == DIGITS.len() {
            *d = ZERO;
        } else {
            *d = DIGITS[next];
            carry = false;
            break;
        }
    }
    if carry {
        if head == b'Z' {
            return Some(format!("a{}", ZERO as char));
        }
        if head == b'z' {
            return None;
        }
        let next = head + 1;
        if next > b'a' {
            digits.push(ZERO);
        } else {
            digits.pop();
        }
        return Some(format!("{}{}", next as char, String::from_utf8(digits).ok()?));
    }
    Some(format!("{}{}", head as char, String::from_utf8(digits).ok()?))
}

fn decrement_integer(x: &str) -> Option<String> {
    let bytes = x.as_bytes();
    let head = bytes[0];
    let largest = DIGITS[DIGITS.len() - 1];
    let mut digits = bytes[1..].to_vec();
    let mut borrow = true;
    for d in digits.iter_mut().rev() {
        let value = digit(*d).unwrap_or(0);
        if value == 0 {
            *d = largest;
        } else {
            *d = DIGITS[value - 1];
            borrow = false;
            break;
        }
    }
    if borrow {
        if head == b'a' {
            return Some(format!("Z{}", largest as char));
        }
        if head == b'A' {
            return None;
        }
        let next = head - 1;
        if next < b'Z' {
            digits.push(largest);
        } else {
            digits.pop();
        }
        return Some(format!("{}{}", next as char, String::from_utf8(digits).ok()?));
    }
    Some(format!("{}{}", head as char, String::from_utf8(digits).ok()?))
}

fn joined(integer: &str, fraction: Vec<u8>) -> String {
    let mut out = integer.to_owned();
    out.push_str(&String::from_utf8(fraction).expect("base-62 digits are ASCII"));
    out
}

fn between_unchecked(a: Option<&str>, b: Option<&str>) -> Result<String, SbError> {
    match (a, b) {
        (None, None) => Ok(INTEGER_ZERO.to_owned()),
        (None, Some(b)) => {
            let (ib, fb) = split(b)?;
            if ib.len() == 27 && ib.as_bytes()[0] == b'A' && ib.as_bytes()[1..].iter().all(|d| *d == ZERO) {
                return Ok(joined(ib, midpoint(&[], Some(fb.as_bytes()))));
            }
            if ib < b {
                return Ok(ib.to_owned());
            }
            decrement_integer(ib).ok_or_else(too_long)
        }
        (Some(a), None) => {
            let (ia, fa) = split(a)?;
            Ok(match increment_integer(ia) {
                Some(i) => i,
                None => joined(ia, midpoint(fa.as_bytes(), None)),
            })
        }
        (Some(a), Some(b)) => {
            let (ia, fa) = split(a)?;
            let (ib, fb) = split(b)?;
            if ia == ib {
                return Ok(joined(ia, midpoint(fa.as_bytes(), Some(fb.as_bytes()))));
            }
            let i = increment_integer(ia).ok_or_else(too_long)?;
            if i.as_str() < b {
                Ok(i)
            } else {
                Ok(joined(ia, midpoint(fa.as_bytes(), None)))
            }
        }
    }
}

fn check_bounds(a: Option<&str>, b: Option<&str>) -> Result<(), SbError> {
    for key in [a, b].into_iter().flatten() {
        if key.len() > MAX_KEY_LEN {
            return Err(bad_key(key));
        }
        validate(key)?;
    }
    if let (Some(a), Some(b)) = (a, b) {
        if a >= b {
            return Err(SbError::invalid_input(format!(
                "The order key '{a}' is not before '{b}'; reload the album and move again."
            )));
        }
    }
    Ok(())
}

/// A key strictly between `a` and `b` (None: no bound on that side). `INVALID_INPUT` when a bound
/// is not a key or `a >= b`; `TOO_LARGE` when the key would pass [`MAX_KEY_LEN`] bytes.
pub fn key_between(a: Option<&str>, b: Option<&str>) -> Result<String, SbError> {
    check_bounds(a, b)?;
    let key = between_unchecked(a, b)?;
    if key.len() > MAX_KEY_LEN {
        return Err(too_long());
    }
    Ok(key)
}

/// `n` sorted, distinct keys strictly between `a` and `b`: evenly spaced by bisection between two
/// bounds, consecutive integers after `a` or before `b` alone (short keys for bulk adds).
pub fn keys_between(a: Option<&str>, b: Option<&str>, n: usize) -> Result<Vec<String>, SbError> {
    check_bounds(a, b)?;
    let keys = n_between(a, b, n)?;
    if keys.iter().any(|k| k.len() > MAX_KEY_LEN) {
        return Err(too_long());
    }
    Ok(keys)
}

fn n_between(a: Option<&str>, b: Option<&str>, n: usize) -> Result<Vec<String>, SbError> {
    match n {
        0 => Ok(Vec::new()),
        1 => Ok(vec![between_unchecked(a, b)?]),
        _ => match (a, b) {
            (_, None) => {
                let mut out = Vec::with_capacity(n);
                let mut last = between_unchecked(a, None)?;
                out.push(last.clone());
                for _ in 1..n {
                    last = between_unchecked(Some(&last), None)?;
                    out.push(last.clone());
                }
                Ok(out)
            }
            (None, Some(_)) => {
                let mut out = Vec::with_capacity(n);
                let mut first = between_unchecked(None, b)?;
                out.push(first.clone());
                for _ in 1..n {
                    first = between_unchecked(None, Some(&first))?;
                    out.push(first.clone());
                }
                out.reverse();
                Ok(out)
            }
            (Some(_), Some(_)) => {
                let mid = n / 2;
                let c = between_unchecked(a, b)?;
                let mut out = n_between(a, Some(&c), mid)?;
                out.push(c.clone());
                out.extend(n_between(Some(&c), b, n - mid - 1)?);
                Ok(out)
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kb(a: Option<&str>, b: Option<&str>) -> String {
        key_between(a, b).unwrap()
    }

    /// A small deterministic generator (xorshift) for the property tests.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    #[test]
    fn wp0360_order_key_between_prepend_append() {
        // the rocicorp/fractional-indexing reference table
        let table: [(Option<&str>, Option<&str>, &str); 14] = [
            (None, None, "a0"),
            (None, Some("a0"), "Zz"),
            (None, Some("Zz"), "Zy"),
            (Some("a0"), None, "a1"),
            (Some("a1"), None, "a2"),
            (Some("a0"), Some("a1"), "a0V"),
            (Some("a1"), Some("a2"), "a1V"),
            (Some("a0V"), Some("a1"), "a0l"),
            (Some("Zz"), Some("a0"), "ZzV"),
            (Some("Zz"), Some("a1"), "a0"),
            (None, Some("Y00"), "Xzzz"),
            (Some("bzz"), None, "c000"),
            (Some("a0"), Some("a0V"), "a0G"),
            (Some("a0"), Some("a0G"), "a08"),
        ];
        for (a, b, want) in table {
            assert_eq!(kb(a, b), want, "between {a:?} and {b:?}");
        }
        assert_eq!(kb(Some("b125"), Some("b129")), "b127");
        assert_eq!(kb(Some("a0"), Some("a0V")), "a0G");
        assert_eq!(kb(Some("b0zzz"), None), "b10", "the integer part counts up and the fraction goes");
        assert_eq!(kb(Some("zzzzzzzzzzzzzzzzzzzzzzzzzzz"), None), "zzzzzzzzzzzzzzzzzzzzzzzzzzzV", "past the largest integer a fraction is added");
        // prepend and append to an album from its first and last member
        let mut keys = vec![kb(None, None)];
        for _ in 0..50 {
            keys.push(kb(keys.last().map(String::as_str), None));
            keys.insert(0, kb(None, keys.first().map(String::as_str)));
        }
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted, "byte order equals album order");
        assert!(keys.iter().all(|k| is_key(k) && k.len() <= 3), "{keys:?}");
        // inserting between neighbours keeps the order
        for i in 0..keys.len() - 1 {
            let k = kb(Some(&keys[i]), Some(&keys[i + 1]));
            assert!(keys[i] < k && k < keys[i + 1]);
        }
        // byte order, not locale order: digits < upper case < lower case
        assert!(kb(Some("a0"), Some("a1")).as_bytes() > b"a0".as_slice());
        assert!("aZ" < "aa" && "a9" < "aA");
    }

    #[test]
    fn wp0360_order_key_n_keys_sorted_distinct() {
        for (a, b) in [(None, None), (Some("a0"), None), (None, Some("a0")), (Some("a0"), Some("a1")), (Some("a0V"), Some("a0l")), (Some("Zz"), Some("b00"))] {
            for n in [0, 1, 2, 3, 7, 200, 2_000] {
                let keys = keys_between(a, b, n).unwrap();
                assert_eq!(keys.len(), n);
                for pair in keys.windows(2) {
                    assert!(pair[0] < pair[1], "{a:?} {b:?} n {n}: {pair:?}");
                }
                for k in &keys {
                    assert!(is_key(k), "{k}");
                    assert!(a.map_or(true, |a| a < k.as_str()) && b.map_or(true, |b| k.as_str() < b));
                }
            }
        }
        // appending 2,000 after the last member gives short integer keys
        let keys = keys_between(Some("a0"), None, 2_000).unwrap();
        assert!(keys.iter().all(|k| k.len() <= 3), "{}", keys.last().unwrap());
        // evenly spaced between two neighbours: 200 keys stay short
        let keys = keys_between(Some("a0"), Some("a1"), 200).unwrap();
        assert!(keys.iter().all(|k| k.len() <= 6), "{keys:?}");

        // property: random inserts into a list keep it sorted and distinct
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let mut list: Vec<String> = vec![kb(None, None)];
        for _ in 0..3_000 {
            let at = rng.below(list.len() + 1);
            let a = at.checked_sub(1).map(|i| list[i].as_str());
            let b = list.get(at).map(String::as_str);
            match key_between(a, b) {
                Ok(k) => list.insert(at, k),
                Err(e) => {
                    assert_eq!(e.code, ErrorCode::TooLarge);
                    break;
                }
            }
        }
        for pair in list.windows(2) {
            assert!(pair[0] < pair[1]);
        }
        assert!(list.iter().all(|k| is_key(k)));
    }

    #[test]
    fn wp0360_order_key_max_len_refused() {
        // always inserting right after the first member lengthens the fraction until the limit
        let first = kb(None, None);
        let mut next = kb(Some(&first), None);
        let mut longest = 0;
        let refused = loop {
            match key_between(Some(&first), Some(&next)) {
                Ok(k) => {
                    assert!(first < k && k < next);
                    longest = longest.max(k.len());
                    next = k;
                }
                Err(e) => break e,
            }
        };
        assert_eq!(refused.code, ErrorCode::TooLarge);
        assert!(refused.message.contains("respace"), "{}", refused.message);
        assert_eq!(longest, MAX_KEY_LEN, "keys grow up to the limit and never past it");
        // keys_between refuses as a whole
        let long_a = format!("a0{}", "0".repeat(MAX_KEY_LEN - 3) + "1");
        let long_b = format!("a0{}", "0".repeat(MAX_KEY_LEN - 3) + "2");
        assert!(is_key(&long_a) && is_key(&long_b) && long_a.len() == MAX_KEY_LEN);
        assert_eq!(keys_between(Some(&long_a), Some(&long_b), 3).unwrap_err().code, ErrorCode::TooLarge);
        // refusals: a >= b, malformed keys, trailing zero, the smallest integer
        for (a, b) in [(Some("a1"), Some("a0")), (Some("a1"), Some("a1"))] {
            assert_eq!(key_between(a, b).unwrap_err().code, ErrorCode::InvalidInput, "{a:?} {b:?}");
            assert_eq!(keys_between(a, b, 2).unwrap_err().code, ErrorCode::InvalidInput);
        }
        let smallest = format!("A{}", "0".repeat(26));
        let too_long_key = format!("a0{}1", "0".repeat(MAX_KEY_LEN - 2));
        assert!(validate(&too_long_key).is_ok(), "well formed but longer than the limit");
        for bad in ["", "a", "a00", "a0 ", "a0-", "0", "é0", "b1", smallest.as_str(), too_long_key.as_str()] {
            assert!(!is_key(bad), "{bad:?}");
            assert_eq!(key_between(Some(bad), None).unwrap_err().code, ErrorCode::InvalidInput, "{bad:?}");
            assert_eq!(key_between(None, Some(bad)).unwrap_err().code, ErrorCode::InvalidInput, "{bad:?}");
        }
        let above_smallest = format!("A{}1", "0".repeat(25));
        for good in ["a0", "a1V", "Zz", "b12", "zzzzzzzzzzzzzzzzzzzzzzzzzzz", above_smallest.as_str()] {
            assert!(is_key(good), "{good}");
        }
    }
}
