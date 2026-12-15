//! What changed per callsite between two profiles.

use std::collections::BTreeMap;

use super::{Profile, SiteTime};

/// A callsite's time before and after.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteChange {
    /// The callsite's name; `None` for marks whose callsite has no definition.
    pub name: Option<String>,
    /// Its time in the profile before; `None` when it had no marks there.
    pub before: Option<SiteTime>,
    /// Its time in the profile after; `None` when it has no marks there.
    pub after: Option<SiteTime>,
}

impl SiteChange {
    /// How much the total time of its spans grew, in nanoseconds; less than 0 when it shrank.
    #[must_use]
    pub fn grown(&self) -> i128 {
        let total = |t: &Option<SiteTime>| t.as_ref().map_or(0, |t| i128::from(t.total.get()));
        total(&self.after).saturating_sub(total(&self.before))
    }
}

impl Profile {
    /// Each callsite of this profile or of `after`, as it changed: first the callsites seen in one only, then the
    /// others; each part the one whose time changed most first, then by name.
    ///
    /// Two profiles of runs of different builds compare by callsite name: a callsite renamed shows as one gone and
    /// one new.
    #[must_use]
    pub fn diff(&self, after: &Self) -> Vec<SiteChange> {
        let mut changes: BTreeMap<Option<String>, SiteChange> = BTreeMap::new();
        let sides = self
            .sites
            .iter()
            .map(|s| (s, false))
            .chain(after.sites.iter().map(|s| (s, true)));
        for (site, is_after) in sides {
            let change = changes.entry(site.name.clone()).or_insert_with(|| SiteChange {
                name: site.name.clone(),
                before: None,
                after: None,
            });
            let side = if is_after {
                &mut change.after
            } else {
                &mut change.before
            };
            *side = Some(site.clone());
        }
        let mut changes: Vec<SiteChange> = changes.into_values().collect();
        changes.sort_by_key(|c| {
            let both = c.before.is_some() && c.after.is_some();
            (both, std::cmp::Reverse(c.grown().unsigned_abs()))
        });
        changes
    }
}
