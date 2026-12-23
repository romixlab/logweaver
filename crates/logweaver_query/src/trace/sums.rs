//! A trace's time summed per callsite and the values of chosen fields.

use std::collections::BTreeMap;

use exact_units::{Count, Nanos, units};
use logweaver_redact::{Policy, Redacted};

use super::Trace;

/// The nodes of one callsite with the same values of the fields asked for, and their time summed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sum {
    /// The callsite's name; `None` for nodes whose definition is missing.
    pub name: Option<String>,
    /// The values of the fields asked for, in their order, as text the policy lets through; `None` where neither the
    /// node nor a node above it has the field, or the policy drops its value.
    pub key: Vec<Option<String>>,
    /// The nodes.
    pub count: Count<units::Item, u64>,
    /// Their [`super::Node::total`] summed.
    pub total: Nanos<u64>,
    /// Their [`super::Node::self_time`] summed.
    pub self_time: Nanos<u64>,
}

impl Trace {
    /// The nodes grouped by callsite and the values of `fields`, the group with the most self time first.
    ///
    /// A node without one of the fields takes the value of the nearest node above it that has it: the work of a job
    /// on several machines groups under the pass and machine its unit of work names.
    ///
    /// `policy` replaces the private values in the keys; a secret one is hidden under every policy. Nodes are grouped
    /// by what it lets through: values of one shape are one group under [`Policy::Shape`], and [`Policy::Hash`] keeps
    /// different values apart.
    #[must_use]
    pub fn sums(&self, fields: &[&str], policy: &Policy) -> Vec<Sum> {
        let mut values: Vec<Vec<Option<String>>> = Vec::with_capacity(self.nodes.len());
        let mut groups: BTreeMap<(Option<String>, Vec<Option<String>>), Sum> = BTreeMap::new();
        for node in &self.nodes {
            let above = node.parent.and_then(|p| values.get(p.0));
            let key: Vec<Option<String>> = fields
                .iter()
                .enumerate()
                .map(|(i, name)| match node.redacted(name, policy) {
                    // Its own value, though not told: the one of a node above would be wrong
                    Some(Redacted::Dropped) => None,
                    Some(value) => Some(value.to_string()),
                    None => above.and_then(|a| a.get(i).cloned().flatten()),
                })
                .collect();
            let name = node.name().map(str::to_owned);
            let sum = groups.entry((name.clone(), key.clone())).or_insert_with(|| Sum {
                name,
                key: key.clone(),
                count: Count::new(0),
                total: Nanos::new(0),
                self_time: Nanos::new(0),
            });
            sum.count = Count::new(sum.count.get().saturating_add(1));
            sum.total = Nanos::new(sum.total.get().saturating_add(node.total.get()));
            sum.self_time = Nanos::new(sum.self_time.get().saturating_add(node.self_time.get()));
            values.push(key);
        }
        let mut sums: Vec<Sum> = groups.into_values().collect();
        sums.sort_by_key(|s| std::cmp::Reverse(s.self_time.get()));
        sums
    }
}
