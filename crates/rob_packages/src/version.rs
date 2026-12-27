//! `1.2.0`

use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
}

impl Version {
    /// Whether a program made for one can use the other. Before 1.0, each `0.x` can break
    /// everything.
    pub fn is_compatible(self, other: Self) -> bool {
        self.major == other.major && (self.major > 0 || self.minor == other.minor)
    }

    /// The version of a tag: `v1.2.0`. The other tags are not versions.
    pub fn of_tag(tag: &str) -> Option<Self> {
        tag.strip_prefix('v')?.parse().ok()
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl FromStr for Version {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let number = |part: &str| {
            // One way to write each version: no `01`, no `+1`.
            let number: u64 = part.parse().ok()?;
            (number.to_string() == part).then_some(number)
        };
        let numbers: Option<Vec<u64>> = text.split('.').map(number).collect();
        match numbers.as_deref() {
            Some([major, minor, patch]) => Ok(Self {
                major: *major,
                minor: *minor,
                patch: *patch,
            }),
            _ => Err(format!(
                "'{text}' is not a version: it has three numbers, as in '1.2.0'"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        let version = |text: &str| text.parse::<Version>().unwrap();
        assert!(version("1.10.0") > version("1.9.3"));
        assert_eq!(version("1.2.3").to_string(), "1.2.3");
        assert!(version("1.2.0").is_compatible(version("1.9.0")));
        assert!(!version("1.2.0").is_compatible(version("2.0.0")));
        assert!(version("0.3.1").is_compatible(version("0.3.7")));
        assert!(!version("0.3.1").is_compatible(version("0.4.0")));
        for wrong in [
            "", "1", "1.2", "1.2.3.4", "01.2.3", "+1.2.3", "1.2.3-a", "v1.2.3",
        ] {
            assert!(wrong.parse::<Version>().is_err(), "{wrong}");
        }
        assert_eq!(Version::of_tag("v1.2.0"), Some(version("1.2.0")));
        assert_eq!(Version::of_tag("1.2.0"), None);
    }
}
