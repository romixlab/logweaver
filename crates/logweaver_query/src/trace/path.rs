//! A trace's critical path: the stretches of its nodes that its end waited on.

use eventfull_time::Tick;

use super::{NodeId, Trace};

/// A stretch of the critical path: a node working on its own, none of its children on the path meanwhile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    /// The node.
    pub node: NodeId,
    /// Where the stretch starts, on the trace's clock.
    pub start: Tick,
    /// Where it ends, on the trace's clock.
    pub end: Tick,
}

/// A node being walked: the part of it left to walk and its children not walked yet.
struct Frame {
    node: NodeId,
    /// The start of the node, clipped to its parent's.
    floor: i64,
    /// Where the path stands, walking back from the node's end.
    until: i64,
    /// Its children with a duration, the one that ends last first.
    children: Vec<NodeId>,
    next: usize,
}

impl Trace {
    /// The critical path of the tree under `root`, in order of time: the stretches its end waited on.
    ///
    /// The walk starts at the root's end and goes back. Of the children that end before where it stands, the one
    /// that ends last is on the path, from its end clipped to where the walk stands; the walk enters it, then goes on
    /// from its start. Stretches no child covers are the node's own. A child that starts before its parent is
    /// clipped to its parent's start; instants take no time and are not on the path.
    ///
    /// Empty when `root` is not a node of the trace.
    #[must_use]
    pub fn critical_path(&self, root: NodeId) -> Vec<Step> {
        let mut steps = Vec::new();
        let Some(node) = self.node(root) else {
            return steps;
        };
        let mut stack = vec![self.frame(root, node.start.0, node.end.0)];
        while let Some(frame) = stack.last_mut() {
            let Some(&child) = frame.children.get(frame.next) else {
                if frame.until > frame.floor {
                    steps.push(Step {
                        node: frame.node,
                        start: Tick(frame.floor),
                        end: Tick(frame.until),
                    });
                }
                stack.pop();
                continue;
            };
            frame.next = frame.next.saturating_add(1);
            let Some(node) = self.node(child) else {
                continue;
            };
            let (start, end) = (node.start.0.max(frame.floor), node.end.0.min(frame.until));
            if start >= end {
                continue;
            }
            if end < frame.until {
                steps.push(Step {
                    node: frame.node,
                    start: Tick(end),
                    end: Tick(frame.until),
                });
            }
            frame.until = start;
            let next = self.frame(child, start, end);
            stack.push(next);
        }
        steps.reverse();
        steps
    }

    /// The frame of node `id` walked from `until` back to `floor`.
    fn frame(&self, id: NodeId, floor: i64, until: i64) -> Frame {
        let mut children: Vec<NodeId> = self
            .node(id)
            .map(|n| n.children.iter().copied())
            .into_iter()
            .flatten()
            .filter(|c| self.node(*c).is_some_and(|c| !c.is_instant()))
            .collect();
        children.sort_by_key(|c| self.node(*c).map(|c| std::cmp::Reverse((c.end, c.start))));
        Frame {
            node: id,
            floor,
            until,
            children,
            next: 0,
        }
    }
}
