//! Loops whose type depends on the order of the walks. Not in Go.
//!
//! While Go computes the type of a loop, the walk goes back through its body.
//! It notes the type of each shared flow node on the way
//! (`Checker::shared_flows`), for the time when the loop had not all its
//! types. When the same walk comes to such a node again, it takes that type.
//! A later walk finds the loop in `flowLoopCache`, so it has noted nothing,
//! and it can end with another type:
//!
//! ```ts
//! let y: U = a; while (cond()) { y = step(y); if (cond()) break; } return y;
//! ```
//!
//! In a store another thread can have the type of the loop. What this checker
//! would have done alone then decides, or all runs would not be equal. So the
//! loop keeps its trail: what its first walk has noted. The first walk of a
//! job that comes to the loop goes on with the trail, as if it had made it.
//!
//! A walk that met such a loop runs again, once as the first walk and once as
//! a later one. Mostly both have the same type. If not, each job computes that
//! type for itself (`never_final`). When another job has walked the loop, a
//! job cannot know if it would be the first one: it can have taken a value for
//! which Go walks the loop. Then its file is checked again (`first_decides`).
//!
//! Without a store nothing here runs.

use crate::checker::checker_p01::FlowLoopKey;
use crate::checker::flow_p1::{FlowState, FlowType, SharedFlow};
use crate::checker::frames::{FlowLoopTrail, FlowLoopType, Frame};
use crate::prelude::*;
use goport_cell::list::{List, Word};

/// How a walk takes the loops that have a trail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum LoopOrder {
    /// As this job finds them.
    #[default]
    Found,
    /// This walk is the first one for each of them.
    First,
    /// All of them have been walked before.
    Later,
}

/// What a walk knows about the loops that it has met.
#[derive(Clone, Copy, Debug, Default)]
pub struct MetLoops {
    order: LoopOrder,
    /// One of them has a trail.
    has_trail: bool,
    /// One of these has grown.
    has_grown: bool,
    /// A loop without a trail, because its type was not complete, has grown.
    /// So the loop around it has notes with other types than later.
    has_grown_part: bool,
    /// After that, the walk has come to a shared node.
    can_differ: bool,
    /// The same for a loop that has not grown. Only a walk that ends with
    /// `never` can have another answer then: a type that is not complete gives
    /// `silentNeverType` in its place.
    can_differ_in_never: bool,
    /// Another job has walked one of them, and this job meets it now for the
    /// first time.
    is_foreign: bool,
    /// This job has walked one of them before.
    is_later: bool,
}

/// What the antecedents of a loop give.
pub(super) struct FoundLoop {
    pub flow_type: FlowType,
    /// A computation inside has given the loop this type.
    pub is_known: bool,
    /// A walk has read the type while the loop had not all its types.
    pub is_read: bool,
    /// The loop got another type after that.
    pub has_grown: bool,
}

impl MetLoops {
    fn with(order: LoopOrder) -> Self {
        Self {
            order,
            ..Self::default()
        }
    }

    /// The walk comes to a flow node that more than one node leads to.
    #[inline(always)]
    pub fn meet_shared_node(&mut self) {
        if self.has_trail {
            self.can_differ_in_never = true;
            self.can_differ |= self.has_grown;
        }
    }

    fn can_give_another(&self, found: TypeId) -> bool {
        self.can_differ
            || self.can_differ_in_never && found.flags().intersects(TypeFlags::NEVER)
    }

    /// The walk has met the ones that `inside` has met.
    fn add(&mut self, inside: Self) {
        self.has_trail |= inside.has_trail;
        self.has_grown |= inside.has_grown;
        self.has_grown_part |= inside.has_grown_part;
        self.is_foreign |= inside.is_foreign;
        self.is_later |= inside.is_later;
    }
}

impl Checker {
    /// The walk `f` has found the type `t` of the loop `key`. Gives back the
    /// one that it takes.
    pub(super) fn meet_loop(&mut self, f: &mut FlowState, key: FlowLoopKey, t: TypeId) -> FlowType {
        let found = FlowType {
            t,
            incomplete: false,
        };
        let trail = self.get(FlowLoopTrail(key));
        let Some(first) = self.start_of_trail(f, trail, found) else {
            return found;
        };
        let is_first = match f.loops.order {
            LoopOrder::Found => {
                let is_new = self.is_new_loop(key);
                f.loops.is_foreign |= is_new;
                f.loops.is_later |= !is_new;
                is_new
            }
            order => order == LoopOrder::First,
        };
        if !is_first {
            return found;
        }
        self.follow_trail(trail);
        first
    }

    /// The loop of `trail` has the type `found`. Gives back the type that its
    /// first walk has found.
    fn start_of_trail(
        &self,
        f: &mut FlowState,
        trail: List<u32>,
        found: FlowType,
    ) -> Option<FlowType> {
        let &[has_grown, t, incomplete, ..] = &*trail.all() else {
            return None;
        };
        let first = FlowType {
            t: TypeId::from_bits(t),
            incomplete: incomplete != 0,
        };
        f.loops.has_trail = true;
        f.loops.has_grown |= has_grown != 0;
        f.loops.can_differ |= first.t != found.t;
        f.loops.can_differ_in_never |= first.incomplete;
        Some(first)
    }

    /// Goes on as the walk that has made `trail`.
    fn follow_trail(&mut self, trail: List<u32>) {
        let low = self.low();
        let mut words = trail.into_iter().skip(3);
        while let (Some(flow), Some(t), Some(incomplete)) =
            (words.next(), words.next(), words.next())
        {
            self.shared_flows.push(SharedFlow {
                low,
                flow: FlowNodeId::from_bits(flow),
                flow_type: FlowType {
                    t: TypeId::from_bits(t),
                    incomplete: incomplete != 0,
                },
            });
        }
    }

    /// Computes the type of the loop `flow`, as `begin_fact` and `finish`.
    pub(super) fn walk_loop_in_store(
        &mut self,
        f: &mut FlowState,
        flow: FlowNodeId,
        key: FlowLoopKey,
    ) -> FlowType {
        let slot = FlowLoopType(key);
        let first = self.shared_flows.len();
        let order = f.loops.order;
        let around = std::mem::replace(&mut f.loops, MetLoops::with(order));
        let frame: Frame = self.begin_fact(slot);
        let walk = |c: &mut Checker, f: &mut FlowState| {
            c.get_type_at_flow_loop_antecedents(f, flow, key).flow_type
        };
        let FoundLoop {
            flow_type: found,
            is_read,
            has_grown,
            ..
        } = self.get_type_at_flow_loop_antecedents(f, flow, key);
        let inside = f.loops;
        f.loops = around;
        f.loops.add(inside);
        let has_grown = has_grown || inside.has_grown || inside.has_grown_part;
        if found.incomplete {
            f.loops.has_grown_part |= has_grown;
            f.loops.can_differ |= inside.can_differ;
            f.loops.can_differ_in_never |= inside.can_differ_in_never;
            self.end(frame);
            return found;
        }
        if order != LoopOrder::Found {
            // Only this trial has it.
            self.never_final();
        } else if inside.can_give_another(found.t) {
            self.compare_loop_orders(f, found, &walk);
        }
        if is_read || inside.has_trail {
            let trail = if inside.is_later {
                self.try_order(f, LoopOrder::First, |c, f| {
                    let first = c.shared_flows.len();
                    let found = walk(c, f);
                    c.trail_since(first, found, has_grown)
                })
            } else {
                self.trail_since(first, found, has_grown)
            };
            if let Some(trail) = trail {
                let trail = self.list(&trail);
                let _ = self.set(FlowLoopTrail(key), trail);
            }
        }
        let losses = self.losses();
        let t = self.finish(frame, slot, found.t);
        let is_lost = losses != self.losses();
        let trail = self.get(FlowLoopTrail(key));
        if is_lost {
            // What the walk has noted since then belongs to nobody. It goes on
            // as the first walk, because it did not find the loop.
            self.shared_flows.truncate(first);
            self.follow_trail(trail);
        }
        let found = FlowType {
            t,
            incomplete: false,
        };
        if self.start_of_trail(f, trail, found).is_some() {
            self.is_new_loop(key);
        }
        found
    }

    /// The `FlowLoopTrail` of a walk that has found `found` and has noted what
    /// is there since `first`. When the loop has not grown, the complete types
    /// are the same in each walk.
    fn trail_since(&self, first: usize, found: FlowType, has_grown: bool) -> Option<Vec<u32>> {
        let mut trail = vec![
            u32::from(has_grown),
            found.t.to_bits(),
            u32::from(found.incomplete),
        ];
        for noted in &self.shared_flows[first..] {
            let FlowType { t, incomplete } = noted.flow_type;
            if has_grown || incomplete {
                trail.extend([noted.flow.to_bits(), t.to_bits(), u32::from(incomplete)]);
            }
        }
        (trail.len() > 3 || found.incomplete).then_some(trail)
    }

    /// `walk` has given `found` for `f`. When Go can have another answer in
    /// another order, no other job may have this one.
    #[inline]
    pub(super) fn check_loop_order(
        &mut self,
        f: &FlowState,
        found: FlowType,
        walk: impl Fn(&mut Checker, &mut FlowState) -> FlowType,
    ) {
        if f.loops.has_trail && f.loops.can_give_another(found.t) {
            self.compare_loop_orders(f, found, &walk);
        }
    }

    /// Runs `walk` in another order. It leaves nothing.
    fn try_order<R>(
        &mut self,
        f: &FlowState,
        order: LoopOrder,
        walk: impl FnOnce(&mut Checker, &mut FlowState) -> R,
    ) -> R {
        self.try_out(|c| {
            let first = c.shared_flows.len();
            let mut f = f.clone();
            f.shared_flow_start = first as i32;
            f.loops = MetLoops::with(order);
            let result = walk(c, &mut f);
            c.shared_flows.truncate(first);
            result
        })
    }

    #[cold]
    fn compare_loop_orders(
        &mut self,
        f: &FlowState,
        found: FlowType,
        walk: &dyn Fn(&mut Checker, &mut FlowState) -> FlowType,
    ) {
        let is_same = [LoopOrder::First, LoopOrder::Later]
            .iter()
            .all(|&order| self.try_order(f, order, |c, f| walk(c, f).t) == found.t);
        if !is_same {
            if f.loops.is_foreign {
                self.first_decides();
            }
            self.never_final();
        }
    }
}
