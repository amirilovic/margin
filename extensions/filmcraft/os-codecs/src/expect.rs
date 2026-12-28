//! What a test run says about the machine's codecs, from `FILMCRAFT_EXPECT_GST` on Linux.
//!
//! Without it a test accepts either state: it decodes where the codec is there and checks the
//! sentence where it is not. With `1` the codec must be there, and with `0` it must be missing, so
//! a CI job that installed (or removed) a package fails when the machine disagrees. Nothing is
//! skipped either way. Windows has `FILMCRAFT_EXPECT_MF`, which the Windows tests read themselves.

/// What the run expects of a codec.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expect {
    /// `FILMCRAFT_EXPECT_GST=1`.
    Present,
    /// `FILMCRAFT_EXPECT_GST=0`.
    Absent,
    /// Unset: either.
    Either,
}

impl Expect {
    /// The expectation `value` (the variable's text, if set) stands for.
    pub fn from_value(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some("1") => Self::Present,
            Some("0") => Self::Absent,
            _ => Self::Either,
        }
    }

    /// The expectation of this process.
    pub fn from_env() -> Self {
        Self::from_value(std::env::var("FILMCRAFT_EXPECT_GST").ok().as_deref())
    }

    /// Whether `found` (whether the machine has `what`) agrees with the expectation.
    pub fn check(self, found: bool, what: &str) -> Result<(), String> {
        match (self, found) {
            (Self::Present, false) => Err(format!(
                "FILMCRAFT_EXPECT_GST=1 and this machine has no {what}"
            )),
            (Self::Absent, true) => Err(format!(
                "FILMCRAFT_EXPECT_GST=0 and this machine has {what}"
            )),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_variable_is_read_as_one_zero_or_either() {
        assert_eq!(Expect::from_value(Some("1")), Expect::Present);
        assert_eq!(Expect::from_value(Some(" 0 ")), Expect::Absent);
        assert_eq!(Expect::from_value(None), Expect::Either);
        assert_eq!(Expect::from_value(Some("")), Expect::Either);
        assert_eq!(Expect::from_value(Some("yes")), Expect::Either);
    }

    #[test]
    fn a_machine_that_disagrees_fails() {
        assert!(Expect::Present.check(true, "AAC decoder").is_ok());
        assert!(
            Expect::Present
                .check(false, "AAC decoder")
                .unwrap_err()
                .contains("no AAC decoder")
        );
        assert!(Expect::Absent.check(false, "AAC decoder").is_ok());
        assert!(Expect::Absent.check(true, "AAC decoder").is_err());
        assert!(Expect::Either.check(true, "x").is_ok());
        assert!(Expect::Either.check(false, "x").is_ok());
    }
}
