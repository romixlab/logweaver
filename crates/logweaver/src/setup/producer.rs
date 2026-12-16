//! The application that writes a run, as its record names it.

use eventfull_core::{ProducerOwned, RunRecordOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use super::StartError;

/// The application that writes a run: its name, its package and version, and the commit it was built from.
///
/// [`producer!`](crate::producer) makes one from the calling crate's Cargo package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Producer {
    id: String,
    package: String,
    version: String,
    git_sha: String,
}

impl Producer {
    /// The producer `id`, built from Cargo package `package` at `version`, a semantic version such as `1.4.0-beta.2`.
    pub fn new(id: impl Into<String>, package: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            package: package.into(),
            version: version.into(),
            git_sha: String::new(),
        }
    }

    /// The commit the binary was built from, as the build gives it; none by default.
    pub fn git_sha(mut self, sha: impl Into<String>) -> Self {
        self.git_sha = sha.into();
        self
    }

    /// The run's record of this producer, no inputs or settings.
    pub(crate) fn record(&self) -> Result<RunRecordOwned, StartError> {
        let version = parse_version(&self.version).ok_or_else(|| StartError::Version(self.version.clone()))?;
        Ok(RunRecordOwned {
            producer: ProducerOwned {
                id: self.id.clone(),
                version: FullVersionOwned::new(self.package.clone(), version),
                git_sha: self.git_sha.clone(),
            },
            settings: None,
            inputs: Vec::new(),
            covers: None,
            application: None,
            aliases: Vec::new(),
            covers_parts: Vec::new(),
        })
    }
}

/// The version of semantic-version text `major.minor.patch[-pre][+build]`; `None` when it is not one.
fn parse_version(text: &str) -> Option<VersionOwned> {
    let (rest, build) = match text.split_once('+') {
        Some((rest, build)) => (rest, Some(build)),
        None => (text, None),
    };
    let (core, pre) = match rest.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (rest, None),
    };
    let mut numbers = core.split('.').map(|n| n.parse::<u32>().ok());
    let (major, minor, patch) = (numbers.next()??, numbers.next()??, numbers.next()??);
    if numbers.next().is_some() || pre.is_some_and(str::is_empty) || build.is_some_and(str::is_empty) {
        return None;
    }
    let mut version = VersionOwned::new(major, minor, patch);
    version.pre = pre.map(str::to_owned);
    version.build = build.map(str::to_owned);
    Some(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_text_parses_with_its_pre_release_and_build() {
        let plain = parse_version("0.7.12").unwrap();
        assert_eq!((plain.major.0, plain.minor.0, plain.patch.0), (0, 7, 12));
        assert_eq!((plain.pre, plain.build), (None, None));
        let full = parse_version("1.4.0-beta.2+zstd.1.5").unwrap();
        assert_eq!(full.pre.as_deref(), Some("beta.2"));
        assert_eq!(full.build.as_deref(), Some("zstd.1.5"));
    }

    #[test]
    fn text_that_is_not_semver_is_refused() {
        for text in ["", "1", "1.2", "1.2.3.4", "1.x.3", "1.2.3-", "1.2.3+", "-1.2.3"] {
            assert!(parse_version(text).is_none(), "{text:?}");
        }
    }
}
