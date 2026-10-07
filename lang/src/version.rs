//! Version ordering for upgrades. A version is compared token by token: runs of digits numerically,
//! runs of letters alphabetically; separators (. - _ +) are ignored. A trailing alphabetic token
//! marks a pre-release ("1.2.0rc1" < "1.2.0"), a trailing numeric one a later release ("1.2.0.1" > "1.2.0").
//! Packages are ordered by (version, release): `release` counts rebuilds of the same upstream version.

use std::cmp::Ordering;

#[derive(Debug, PartialEq)]
enum Tok {
    Num(String),
    Alpha(String),
}

fn tokens(v: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut numeric = false;
    let flush = |cur: &mut String, numeric: bool, out: &mut Vec<Tok>| {
        if !cur.is_empty() {
            out.push(if numeric {
                Tok::Num(cur.trim_start_matches('0').to_string())
            } else {
                Tok::Alpha(cur.clone())
            });
            cur.clear();
        }
    };
    for c in v.chars() {
        if c.is_ascii_digit() {
            if !numeric {
                flush(&mut cur, numeric, &mut out);
            }
            numeric = true;
            cur.push(c);
        } else if c.is_ascii_alphabetic() {
            if numeric {
                flush(&mut cur, numeric, &mut out);
            }
            numeric = false;
            cur.push(c);
        } else {
            flush(&mut cur, numeric, &mut out);
        }
    }
    flush(&mut cur, numeric, &mut out);
    out
}

pub fn cmp(a: &str, b: &str) -> Ordering {
    let (ta, tb) = (tokens(a), tokens(b));
    for i in 0..ta.len().max(tb.len()) {
        match (ta.get(i), tb.get(i)) {
            (Some(Tok::Num(x)), Some(Tok::Num(y))) => {
                let o = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(Tok::Alpha(x)), Some(Tok::Alpha(y))) => {
                if x != y {
                    return x.cmp(y);
                }
            }
            // numbers sort after letters at the same position (1.2.0 > 1.2.rc)
            (Some(Tok::Num(_)), Some(Tok::Alpha(_))) => return Ordering::Greater,
            (Some(Tok::Alpha(_)), Some(Tok::Num(_))) => return Ordering::Less,
            (Some(Tok::Alpha(_)), None) => return Ordering::Less, // pre-release suffix
            (None, Some(Tok::Alpha(_))) => return Ordering::Greater,
            (Some(Tok::Num(_)), None) => return Ordering::Greater, // extra numeric component
            (None, Some(Tok::Num(_))) => return Ordering::Less,
            (None, None) => {}
        }
    }
    Ordering::Equal
}

/// Compare two (version, release) pairs.
pub fn cmp_release(a: (&str, u32), b: (&str, u32)) -> Ordering {
    cmp(a.0, b.0).then(a.1.cmp(&b.1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Ordering::*;

    #[test]
    fn orders_like_a_package_manager() {
        assert_eq!(cmp("1.2.6", "1.2.6"), Equal);
        assert_eq!(cmp("1.2.6", "1.2.10"), Less, "numeric, not lexicographic");
        assert_eq!(cmp("6.18.55", "6.18.9"), Greater);
        assert_eq!(cmp("2026-09-30", "2026-10-01"), Less);
        assert_eq!(cmp("1.2.0rc1", "1.2.0"), Less, "pre-release is older");
        assert_eq!(cmp("1.2.0", "1.2.0.1"), Less);
        assert_eq!(cmp("1.02", "1.2"), Equal, "leading zeros ignored");
        assert_eq!(cmp("3.5.5", "3.5.9"), Less);
        assert_eq!(cmp("1.0a", "1.0b"), Less);
    }

    #[test]
    fn releases_break_ties() {
        assert_eq!(cmp_release(("1.0", 1), ("1.0", 2)), Less);
        assert_eq!(cmp_release(("1.1", 1), ("1.0", 9)), Greater);
    }
}
