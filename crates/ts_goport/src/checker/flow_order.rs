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
//! a later one (`Checker::try_out`). Mostly both give the same: the type, the
//! number of errors, and a cycle or none. If not, each job computes that type
//! for itself (`never_final`). When two jobs walk the loop, a job cannot know
//! if it would be the first one: it can have taken a value for which Go walks
//! the loop. Then the program is checked again (`first_decides`).
//!
//! The first walk can need a value that no later walk asks for. When it runs
//! inside of the computation of that value, Go finds a cycle. So the trail has
//! these needs too, and a walk that finds one of them open is as above.
//!
//! In Go the first walk also decides the way through a `finally` block. A walk
//! from behind the block takes only the ways that go on there
//! (`FlowReduceLabelData`), and a walk from inside of it takes all of them. Go
//! keeps the type of a loop, and the types at the shared nodes, without that
//! difference. So the type of a loop that has such a block before it is private
//! to each job, and `Checker::note_first` compares the types of the jobs.
//!
//! Without a store nothing here runs.

use crate::checker::checker_p01::{FlowLoopKey, TypeResolution, TypeSystemEntity};
use crate::checker::flow_p1::{FlowState, FlowType, SharedFlow};
use crate::checker::frames::{FlowLoopTrail, FlowLoopType, Frame};
use crate::prelude::*;
use goport_cell::frames::Time;
use goport_cell::list::{List, Word};
use goport_cell::store_only::HAS_STORE;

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
    /// The start of the trial, when `order` is not `Found`.
    trial: Time,
    /// One of them has a trail.
    has_trail: bool,
    /// One of these has grown.
    has_grown: bool,
    /// A loop without a trail, because its type was not complete, has grown.
    /// So the loop around it has notes with other types than later.
    has_grown_part: bool,
    /// After that, the walk has come to a shared node.
    can_differ: bool,
    /// The same for a loop that has not grown. Then only these walks can have
    /// another answer: one that ends with `never` (a type that is not complete
    /// gives `silentNeverType` in its place), and one with a `has_grown_part`.
    can_differ_in_never: bool,
    /// Another job has walked one of them, and this job meets it now for the
    /// first time.
    is_foreign: bool,
    /// This job has walked one of them before.
    is_later: bool,
    /// `FileJob::finds` when the walk met the first one.
    finds: u32,
    /// It has come to the start of a `finally` block.
    pub meets_finally: bool,
    /// For a walk from a loop: the walk had come to one before the loop.
    has_met_finally: bool,
}

/// The place in a trail that has the number of its needs.
const NEEDS: usize = 3;

fn words_of(resolution: &TypeResolution) -> [u32; 2] {
    let object = match resolution.target {
        TypeSystemEntity::Node(node) => node.to_bits(),
        TypeSystemEntity::Symbol(symbol) => symbol.to_bits(),
        TypeSystemEntity::Type(t) => t.to_bits(),
        TypeSystemEntity::Signature(signature) => signature.to_bits(),
    };
    [resolution.property_name.0 as u32, object]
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
    /// For a walk inside of the walk of `self`.
    fn inside(self) -> Self {
        Self {
            order: self.order,
            trial: self.trial,
            has_met_finally: self.has_met_finally || self.meets_finally,
            ..Self::default()
        }
    }

    /// The walk comes to a flow node that more than one node leads to.
    #[inline(always)]
    pub fn meet_shared_node(&mut self) {
        if HAS_STORE && self.has_trail {
            self.can_differ_in_never = true;
            self.can_differ |= self.has_grown;
        }
    }

    fn can_give_another(&self, found: TypeId) -> bool {
        let is_never = || found.flags().intersects(TypeFlags::NEVER);
        self.can_differ || self.can_differ_in_never && (self.has_grown_part || is_never())
    }

    /// The walk has met the ones that `inside` has met.
    fn add(&mut self, inside: Self) {
        if !self.has_trail {
            self.finds = inside.finds;
        }
        self.has_trail |= inside.has_trail;
        self.has_grown |= inside.has_grown;
        self.has_grown_part |= inside.has_grown_part;
        self.is_foreign |= inside.is_foreign;
        self.is_later |= inside.is_later;
        self.meets_finally |= inside.meets_finally;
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
                if self.is_in_need(trail) {
                    if is_new {
                        self.first_decides();
                    }
                    self.never_final();
                }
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
        let &[has_grown, t, incomplete, _, ..] = &*trail.all() else {
            return None;
        };
        let first = FlowType {
            t: TypeId::from_bits(t),
            incomplete: incomplete != 0,
        };
        if !f.loops.has_trail {
            f.loops.has_trail = true;
            f.loops.finds = self.job.finds;
        }
        f.loops.has_grown |= has_grown != 0;
        f.loops.can_differ |= first.t != found.t;
        f.loops.can_differ_in_never |= first.incomplete;
        Some(first)
    }

    /// Goes on as the walk that has made `trail`.
    fn follow_trail(&mut self, trail: List<u32>) {
        let low = self.low();
        // Without a trail there are no notes.
        let needs = trail.all().get(NEEDS).copied().unwrap_or_default();
        let notes = NEEDS + 1 + 2 * needs as usize;
        let mut words = trail.into_iter().skip(notes);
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
        let inside = f.loops.inside();
        let around = std::mem::replace(&mut f.loops, inside);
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
        // A type that the walk has noted before it came to the loop can be from the
        // way through a `finally` block, too.
        let has_noted = first > f.shared_flow_start as usize;
        let is_behind_finally = inside.meets_finally || inside.has_met_finally && has_noted;
        if is_behind_finally {
            self.never_final();
        }
        if found.incomplete {
            f.loops.has_grown_part |= has_grown;
            f.loops.can_differ |= inside.can_differ;
            f.loops.can_differ_in_never |= inside.can_differ_in_never;
            if is_behind_finally && inside.has_trail && order == LoopOrder::Found {
                // The walk is the first one of an earlier loop, or so it seems: this
                // job can have taken a value for which Go walks that loop. Then Go
                // has the type of this loop now.
                let later = self.try_order(f, LoopOrder::Later, walk).0;
                if !later.incomplete {
                    self.note_first(key, later.t);
                }
            }
            self.end(frame);
            return found;
        }
        if order != LoopOrder::Found {
            // Only this trial has it.
            self.depends_on(inside.trial);
        } else {
            if inside.can_give_another(found.t) {
                self.compare_loop_orders(f, found, &walk);
            }
            if is_behind_finally && self.note_first_of(key, found.t, false) {
                self.first_decides();
            }
        }
        if is_read || inside.has_trail {
            let (trail, needs) = if inside.is_later {
                self.with_needs(|c| {
                    let trial = c.try_order(f, LoopOrder::First, |c, f| {
                        let first = c.shared_flows.len();
                        let found = walk(c, f);
                        c.trail_since(first, found, has_grown)
                    });
                    trial.0
                })
            } else {
                (self.trail_since(first, found, has_grown), Vec::new())
            };
            if trail.len() > NEEDS + 1 || trail[2] != 0 || !needs.is_empty() {
                let trail = self.trail_with(trail, &needs);
                let _ = self.set(FlowLoopTrail(key), trail);
                if self.is_in_need(trail) {
                    self.never_final();
                }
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
    fn trail_since(&self, first: usize, found: FlowType, has_grown: bool) -> Vec<u32> {
        let mut trail = vec![
            u32::from(has_grown),
            found.t.to_bits(),
            u32::from(found.incomplete),
            0,
        ];
        for noted in &self.shared_flows[first..] {
            let FlowType { t, incomplete } = noted.flow_type;
            if has_grown || incomplete {
                trail.extend([noted.flow.to_bits(), t.to_bits(), u32::from(incomplete)]);
            }
        }
        trail
    }

    fn trail_with(&self, mut trail: Vec<u32>, needs: &[[u32; 2]]) -> List<u32> {
        trail[NEEDS] = needs.len() as u32;
        trail.splice(NEEDS + 1..NEEDS + 1, needs.iter().flatten().copied());
        self.list(&trail)
    }

    /// Runs a trial. Gives its result, and the values of the resolution stack
    /// that it has asked for and that are not known now.
    fn with_needs<R>(&mut self, trial: impl FnOnce(&mut Self) -> R) -> (R, Vec<[u32; 2]>) {
        let around = self.resolution_log.replace(Vec::new());
        let result = trial(self);
        let log = std::mem::replace(&mut self.resolution_log, around).unwrap_or_default();
        let mut needs: Vec<_> = (log.iter())
            .filter(|&asked| !self.type_resolution_has_property(asked))
            .map(words_of)
            .collect();
        needs.sort_unstable();
        needs.dedup();
        if let Some(around) = &mut self.resolution_log {
            around.extend(log);
        }
        (result, needs)
    }

    /// For `push_type_resolution`.
    #[cold]
    pub(super) fn log_resolution(
        &mut self,
        target: TypeSystemEntity,
        property_name: TypeSystemPropertyName,
    ) {
        if let Some(log) = &mut self.resolution_log {
            log.push(TypeResolution {
                time: 0,
                target,
                property_name,
                result: true,
            });
        }
    }

    /// The first walk of the loop of `trail` needs a value that is computed
    /// now. So in that order Go finds a cycle here, which gives the value the
    /// type `any`.
    fn is_in_need(&self, trail: List<u32>) -> bool {
        let words = trail.all();
        let needs = words[NEEDS + 1..]
            .chunks_exact(2)
            .take(words[NEEDS] as usize);
        let mut needs = needs.map(|need| [need[0], need[1]]);
        needs.any(|need| (self.type_resolutions.iter()).any(|open| words_of(open) == need))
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
        if HAS_STORE && f.loops.has_trail && f.loops.can_give_another(found.t) {
            self.compare_loop_orders(f, found, &walk);
        }
    }

    /// Runs `walk` in another order. It leaves nothing. Also true when it has
    /// found a cycle.
    fn try_order<R>(
        &mut self,
        f: &FlowState,
        order: LoopOrder,
        walk: impl FnOnce(&mut Checker, &mut FlowState) -> R,
    ) -> (R, bool) {
        self.try_out(|c| {
            let first = c.shared_flows.len();
            let mut f = f.clone();
            f.shared_flow_start = first as i32;
            f.loops = MetLoops {
                order,
                trial: c.now(),
                ..MetLoops::default()
            };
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
        // Also an error or a cycle can be there in one order only. The trials
        // do not find the errors of a fact that `walk` has computed. So when
        // it has found more, nobody knows.
        let finds = self.job.finds.wrapping_sub(f.loops.finds);
        let mut is_final = [true; 2];
        let mut trials = [LoopOrder::First, LoopOrder::Later]
            .into_iter()
            .zip(&mut is_final);
        let [first, later] = [(); 2].map(|()| {
            let (order, is_final) = trials.next().expect("two trials");
            self.try_order(f, order, |c, f| {
                let before = c.job.finds;
                let found = walk(c, f);
                *is_final = c.low() != 0;
                // Then the loop has no type yet. The next walk through it can
                // find more.
                let is_part = found.incomplete && f.loops.has_grown_part;
                (found.t, c.job.finds - before, is_part)
            })
        });
        if first != later || first.0.0 != found.t || finds > first.0.1 {
            // In another run the job of the other file comes first.
            let is_foreign = get_source_file_of_node(f.reference) != self.job.outputs().file;
            if is_foreign || f.loops.is_foreign {
                self.first_decides();
            }
            self.never_final();
        } else if is_final[0] != is_final[1] {
            // One order needs a value that is open now, and gets the answer of a
            // cycle. In another job it is not open, and the cycle can be here.
            self.never_final();
        }
    }
}
