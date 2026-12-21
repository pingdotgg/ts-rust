//! Fast mode: the check of a program as Go does it, by checkers that share
//! nothing. Not in Go.
//!
//! It gives the result when the pass has none (`fast_check`, "No result"). That
//! can show late. So the check begins on threads of its own as soon as the pass
//! has a sign and leaves enough threads without a file
//! (`Pass::wait_for_doubt`). It only takes the time: the pass alone says if
//! somebody needs it.

use super::fast_check::Check;
use super::{
    CheckerPool, JobReceiver, POOLS, end_checkers, for_each_checker_group_do, held_tables,
    job_result, place_in_go, prog, send_to_pool, start_checkers, with_checker_at,
};
use crate::ast::Node;
use crate::checker::Checker;
use crate::core::Diagnostic;
use crate::modulespecifiers::host::{Lookups, use_lookups, with_lookups};
use crate::switch::OfThreads;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The results of one checker by file position. None when it has left.
type Found = Option<(Vec<(usize, Vec<Diagnostic>)>, Lookups)>;

pub(super) struct SecondCheck {
    pool: CheckerPool,
    found: Vec<JobReceiver<Found>>,
    /// Nobody needs it (`Checker::is_stopped`).
    is_stopped: OfThreads<AtomicBool>,
}

impl SecondCheck {
    pub fn start(files: &[Node], check: Check) -> SecondCheck {
        let count = held_tables(prog()).go_split.checker_count();
        let mut pool = start_checkers(count, false, Checker::again);
        let is_stopped = OfThreads::new(AtomicBool::new(false));
        let found = (0..count).map(|me| {
            let files = files.iter().copied().enumerate();
            let mine = files.filter(|&(_, file)| place_in_go(file).0 == me);
            let mine: Vec<(usize, Node)> = mine.collect();
            let is_stopped = OfThreads::clone(&is_stopped);
            let job = move || {
                crate::gostd::stack::begin_depth(usize::MAX);
                with_checker_at(me, |checker| {
                    checker.is_stopped = Some(OfThreads::clone(&is_stopped));
                    let found = with_lookups(|| {
                        // Then the checker can check nothing more.
                        let goes_on = |_: &(usize, Node)| {
                            !is_stopped.load(Ordering::Relaxed) && !prog().is_cancelled()
                        };
                        let mine = mine.into_iter().take_while(goes_on);
                        mine.map(|(i, file)| (i, check(checker, file))).collect()
                    });
                    checker.is_stopped = None;
                    found
                })
            };
            // The caller checks once more when it finds a panic, and prints it.
            send_to_pool(&mut pool, me, move || crate::core::go_recover(job).ok())
        });
        let found = found.collect();
        SecondCheck {
            pool,
            found,
            is_stopped,
        }
    }

    /// The pass has a result.
    pub fn stop(self) {
        self.is_stopped.store(true, Ordering::Relaxed);
        self.pool.shut_down_in_background();
    }

    /// The pass has none. Its checkers end, and the ones of this check are the
    /// checkers of the program. The diagnostics by file position.
    pub fn finish(self, files: &Arc<Vec<Node>>, check: Check) -> Vec<Vec<Diagnostic>> {
        end_checkers();
        let found: Vec<Found> = (self.found.into_iter())
            .map(|found| job_result(found).ok().flatten())
            .collect();
        let Some(found) = found.into_iter().collect::<Option<Vec<_>>>() else {
            // A checker that can stop leaves before its stack is full.
            self.pool.shut_down();
            return for_each_checker_group_do(files, check);
        };
        let mut diagnostics = vec![Vec::new(); files.len()];
        for (found, lookups) in found {
            use_lookups(&lookups);
            for (i, result) in found {
                diagnostics[i] = result;
            }
        }
        let tables = held_tables(prog());
        let checkers = tables.file_associations.get().expect("a pool before");
        for &file in &tables.source_files {
            checkers[file.file_index()].store(place_in_go(file).0, Ordering::Relaxed);
        }
        POOLS.with(|pools| pools.borrow_mut().insert(prog().id, self.pool));
        diagnostics
    }
}
