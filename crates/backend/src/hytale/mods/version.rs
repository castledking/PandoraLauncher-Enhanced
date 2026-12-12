//! Versions and version ranges as Hytale's server reads them in mod manifests, so Pandora flags the
//! same mods the server warns about or refuses. Ported from `com.hypixel.hytale.common.semver` in
//! the 0.9.0-pre.1 jar (2026-12-11):
//!
//! - `*` or nothing matches everything. `||` separates alternatives.
//! - `a - b` is `>=a <=b`. `~v` stays below the next minor version (the next major when the minor is
//!   0), and `^v` below the next major (the next minor when the major is 0, the next patch when the
//!   minor is 0 too).
//! - Comparators are `>=`, `<=`, `>`, `<` and `=`, joined by spaces to require all of them.
//! - A bare version is a range only when its patch is 0: `1.2.0` (or `1.2`, `1.2.x`) is
//!   `>=1.2.0 <1.3.0`, `1.0.0` (or `1`, `1.x`) is `>=1.0.0 <2.0.0`, and `0` matches everything. A
//!   bare `1.2.3` is an error.
//! - Like npm, a pre-release version only matches a comparator that names a pre-release of the same
//!   major, minor and patch, so `>=0.8.0` doesn't match `0.9.0-pre.1`.

use std::cmp::Ordering;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
    pre_release: Vec<String>,
}

impl Version {
    /// Reads `1.2.3`, `1.2.3-pre.1` and `1.2.3+build`, optionally after a `v` or `=`. Missing minor
    /// or patch numbers count as 0.
    pub fn parse(text: &str) -> Option<Self> {
        let mut text = text.trim();
        for _ in 0..2 {
            text = text.strip_prefix(['=', 'v']).unwrap_or(text);
        }
        let text = text.trim();
        let text = text.split_once('+').map_or(text, |(version, _build)| version);
        let (numbers, pre_release) = match text.split_once('-') {
            Some((numbers, pre_release)) => (numbers, Some(pre_release)),
            None => (text, None),
        };
        let mut parts = numbers.split('.');
        let mut next = || -> Option<u64> {
            match parts.next() {
                None => Some(0),
                Some(part) if !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()) => part.parse().ok(),
                Some(_) => None,
            }
        };
        let (major, minor, patch) = (next()?, next()?, next()?);
        if parts.next().is_some() {
            return None;
        }
        let pre_release = match pre_release {
            Some(pre_release) => {
                let identifiers: Vec<String> = pre_release.split('.').map(str::to_owned).collect();
                if identifiers.iter().any(String::is_empty) {
                    return None;
                }
                identifiers
            },
            None => Vec::new(),
        };
        Some(Self {
            major,
            minor,
            patch,
            pre_release,
        })
    }

    fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self {
            major,
            minor,
            patch,
            pre_release: Vec::new(),
        }
    }

    fn same_release(&self, other: &Self) -> bool {
        (self.major, self.minor, self.patch) == (other.major, other.minor, other.patch)
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| {
                match (self.pre_release.is_empty(), other.pre_release.is_empty()) {
                    (true, true) => Ordering::Equal,
                    // A pre-release comes before its release
                    (true, false) => Ordering::Greater,
                    (false, true) => Ordering::Less,
                    (false, false) => {
                        for (a, b) in self.pre_release.iter().zip(&other.pre_release) {
                            let ordering = match (a.parse::<u64>(), b.parse::<u64>()) {
                                (Ok(a), Ok(b)) => a.cmp(&b),
                                (Ok(_), Err(_)) => Ordering::Less,
                                (Err(_), Ok(_)) => Ordering::Greater,
                                (Err(_), Err(_)) => a.cmp(b),
                            };
                            if ordering != Ordering::Equal {
                                return ordering;
                            }
                        }
                        self.pre_release.len().cmp(&other.pre_release.len())
                    },
                }
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
    Equal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Comparator {
    op: Op,
    version: Version,
}

impl Comparator {
    fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (op, rest) = [
            (">=", Op::GreaterOrEqual),
            ("<=", Op::LessOrEqual),
            (">", Op::Greater),
            ("<", Op::Less),
            ("=", Op::Equal),
        ]
        .into_iter()
        .find_map(|(prefix, op)| text.strip_prefix(prefix).map(|rest| (op, rest)))?;
        Some(Self {
            op,
            version: Version::parse(rest)?,
        })
    }

    fn has_op(text: &str) -> bool {
        text.starts_with(['>', '<', '='])
    }

    fn matches(&self, version: &Version) -> bool {
        let ordering = version.cmp(&self.version);
        match self.op {
            Op::Greater => ordering == Ordering::Greater,
            Op::GreaterOrEqual => ordering != Ordering::Less,
            Op::Less => ordering == Ordering::Less,
            Op::LessOrEqual => ordering != Ordering::Greater,
            Op::Equal => ordering == Ordering::Equal,
        }
    }
}

/// A pre-release only matches when one of `comparators` names a pre-release of the same version.
fn pre_release_allowed(version: &Version, comparators: &[Comparator]) -> bool {
    version.pre_release.is_empty()
        || comparators
            .iter()
            .any(|comparator| !comparator.version.pre_release.is_empty() && comparator.version.same_release(version))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Alternative {
    One(Comparator),
    All(Vec<Comparator>),
}

impl Alternative {
    fn between(low: Version, high: Version) -> Self {
        Self::All(vec![
            Comparator {
                op: Op::GreaterOrEqual,
                version: low,
            },
            Comparator {
                op: Op::Less,
                version: high,
            },
        ])
    }

    fn matches(&self, version: &Version) -> bool {
        match self {
            Self::One(comparator) => {
                comparator.matches(version) && pre_release_allowed(version, std::slice::from_ref(comparator))
            },
            Self::All(comparators) => {
                comparators.iter().all(|comparator| comparator.matches(version))
                    && pre_release_allowed(version, comparators)
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Range {
    /// Empty for `*`, which matches everything.
    alternatives: Vec<Alternative>,
}

impl Range {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() || text == "*" {
            return Some(Self {
                alternatives: Vec::new(),
            });
        }
        let alternatives = text.split("||").map(parse_alternative).collect::<Option<Vec<_>>>()?;
        Some(Self { alternatives })
    }

    pub fn matches(&self, version: &Version) -> bool {
        self.alternatives.is_empty() || self.alternatives.iter().any(|alternative| alternative.matches(version))
    }
}

fn parse_alternative(text: &str) -> Option<Alternative> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if text.contains(" - ") {
        let (low, high) = text.split_once(" - ")?;
        if high.contains(" - ") {
            return None;
        }
        return Some(Alternative::All(vec![
            Comparator {
                op: Op::GreaterOrEqual,
                version: Version::parse(low)?,
            },
            Comparator {
                op: Op::LessOrEqual,
                version: Version::parse(high)?,
            },
        ]));
    }
    if let Some(rest) = text.strip_prefix('~') {
        let version = Version::parse(rest)?;
        let high = if version.minor > 0 {
            Version::new(version.major, version.minor + 1, 0)
        } else {
            Version::new(version.major + 1, 0, 0)
        };
        return Some(Alternative::between(version, high));
    }
    if let Some(rest) = text.strip_prefix('^') {
        let version = Version::parse(rest)?;
        let high = if version.major > 0 {
            Version::new(version.major + 1, 0, 0)
        } else if version.minor > 0 {
            Version::new(0, version.minor + 1, 0)
        } else {
            Version::new(0, 0, version.patch + 1)
        };
        return Some(Alternative::between(version, high));
    }
    if text.contains(' ') {
        let comparators = text.split_whitespace().map(Comparator::parse).collect::<Option<Vec<_>>>()?;
        return Some(Alternative::All(comparators));
    }
    if Comparator::has_op(text) {
        return Some(Alternative::One(Comparator::parse(text)?));
    }

    let version = Version::parse(&text.replace(['x', '*'], "0"))?;
    if (version.major, version.minor, version.patch) == (0, 0, 0) {
        Some(Alternative::One(Comparator {
            op: Op::GreaterOrEqual,
            version: Version::new(0, 0, 0),
        }))
    } else if version.minor == 0 && version.patch == 0 {
        let high = Version::new(version.major + 1, 0, 0);
        Some(Alternative::between(version, high))
    } else if version.patch == 0 {
        let high = Version::new(version.major, version.minor + 1, 0);
        Some(Alternative::between(version, high))
    } else {
        // The server rejects a bare full version: it wants `=1.2.3`, `^1.2.3` or `~1.2.3`
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{Range, Version};

    fn matches(range: &str, version: &str) -> bool {
        Range::parse(range)
            .unwrap_or_else(|| panic!("{range} should parse"))
            .matches(&Version::parse(version).unwrap())
    }

    #[test]
    fn versions_order_like_semver() {
        let ordered = [
            "0.8.0",
            "0.8.1",
            "0.9.0-pre.1",
            "0.9.0-pre.1.1",
            "0.9.0-pre.2",
            "0.9.0-rc",
            "0.9.0",
            "1.0.0",
        ];
        for pair in ordered.windows(2) {
            assert!(Version::parse(pair[0]).unwrap() < Version::parse(pair[1]).unwrap(), "{pair:?}");
        }
        assert_eq!(Version::parse("1.2"), Version::parse("1.2.0+build.5"));
        assert_eq!(Version::parse("v1.2.0"), Version::parse("1.2"));
        for bad in ["", "1.2.3.4", "a.b", "1.-2", "1.2.3-", "1..2"] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn ranges_follow_the_servers_rules() {
        assert!(matches("*", "0.9.0-pre.1.1"));
        assert!(matches("", "1.0.0"));
        assert!(matches(">=0.8.0", "0.8.1"));
        assert!(!matches(">=0.8.0", "0.7.9"));
        assert!(matches(">=0.8.0 <0.9.0", "0.8.5"));
        assert!(!matches(">=0.8.0 <0.9.0", "0.9.0"));
        assert!(matches("=0.8.1", "0.8.1"));
        assert!(matches("0.8.0 - 0.8.5", "0.8.5"));
        assert!(matches("<0.8.0 || >=1.0.0", "1.2.0"));
        assert!(!matches("<0.8.0 || >=1.0.0", "0.9.0"));

        assert!(matches("^1.2.3", "1.9.0"));
        assert!(!matches("^1.2.3", "2.0.0"));
        assert!(matches("^0.8.1", "0.8.9"));
        assert!(!matches("^0.8.1", "0.9.0"));
        assert!(!matches("^0.0.3", "0.0.4"));
        assert!(matches("~0.8.1", "0.8.9"));
        assert!(!matches("~0.8.1", "0.9.0"));
        // Not npm: a minor of 0 lets ~ run to the next major
        assert!(matches("~1.0.3", "1.5.0"));

        assert!(matches("0.8.0", "0.8.4"));
        assert!(!matches("0.8.0", "0.9.0"));
        assert!(matches("0.8", "0.8.4"));
        assert!(matches("0.x", "0.9.0"));
        assert!(matches("1", "1.4.0"));
        assert!(!matches("1.x", "2.0.0"));
        assert!(Range::parse("0.8.1").is_none(), "a bare full version isn't a range");
        assert!(Range::parse(">=0.8.0 ||").is_none());
        assert!(Range::parse("1 - 2 - 3").is_none());
    }

    #[test]
    fn pre_releases_only_match_ranges_that_name_one() {
        assert!(!matches(">=0.8.0", "0.9.0-pre.1.1"));
        assert!(matches(">=0.9.0-pre.1", "0.9.0-pre.1.1"));
        assert!(!matches(">=0.9.0-pre.1", "0.9.1-pre.1"));
        assert!(matches(">=0.9.0-pre.1 <1.0.0", "0.9.0-pre.2"));
        assert!(!matches("^0.9.0", "0.9.0-pre.1.1"));
    }
}
