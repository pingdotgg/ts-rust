//! The order in which the workers of a store check the files. Not in Go.
//!
//! A worker that needs a type which another worker is making makes it, too.
//! So two workers must not need the same large type at the same time. Most of
//! the large types of a file come from its imports, and a file that comes after
//! its imports finds them.
// PERF: with the heaviest file first, 12 workers were in one type of the T3
// mobile app for 70% of the check. User cycles in G and wall time in ms with 16
// workers, before and after: t3-web 35.4 to 14.0 (602 to 279), t3-mobile 20.7 to
// 10.0 (360 to 206), client-runtime 11.7 to 7.1 (204 to 146).

use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};

/// The files that no worker has taken. A file is a position in `Pass::files`.
#[derive(Default)]
pub(super) struct FileQueue {
    /// The work of each file.
    weights: Vec<u64>,
    importers: Vec<Vec<usize>>,
    /// How many imports of each file are not checked, or None for a file that
    /// is not in the queue.
    open_imports: Vec<Option<usize>>,
    /// The files whose imports are checked, and their weights. It can have
    /// files that are taken, as the next two lists.
    ready: BinaryHeap<(u64, Reverse<usize>)>,
    /// The files in program order.
    in_order: VecDeque<usize>,
    /// The heaviest file first.
    by_weight: VecDeque<usize>,
    /// The number of files.
    len: usize,
    /// The weight of all files.
    left: u64,
    threads: u64,
}

impl FileQueue {
    /// `files` are in program order. `imports` has the checked files that each
    /// file imports, without a cycle.
    pub fn new(
        files: Vec<usize>,
        weights: Vec<u64>,
        imports: &[Vec<usize>],
        threads: usize,
    ) -> Self {
        let mut importers = vec![Vec::new(); weights.len()];
        let mut open_imports = vec![None; weights.len()];
        for &file in &files {
            open_imports[file] = Some(imports[file].len());
            for &import in &imports[file] {
                importers[import].push(file);
            }
        }
        let is_ready = |file: &&usize| open_imports[**file] == Some(0);
        let ready = files.iter().filter(is_ready);
        let ready = ready.map(|&file| (weights[file], Reverse(file))).collect();
        let mut by_weight = files.clone();
        by_weight.sort_by_key(|&file| Reverse(weights[file]));
        Self {
            len: files.len(),
            left: files.iter().map(|&file| weights[file]).sum(),
            ready,
            in_order: files.into(),
            by_weight: by_weight.into(),
            weights,
            importers,
            open_imports,
            threads: threads as u64,
        }
    }

    /// For tests: this order.
    pub fn fixed(files: Vec<usize>, count: usize) -> Self {
        let mut queue = Self::new(files.clone(), vec![0; count], &vec![Vec::new(); count], 0);
        // `next` takes the heaviest file.
        queue.by_weight = files.into();
        queue
    }

    /// Takes a file.
    pub fn next(&mut self) -> Option<usize> {
        let Self {
            open_imports,
            by_weight,
            in_order,
            ..
        } = self;
        let waits = |&file: &usize| open_imports[file].is_some();
        for list in [&mut *by_weight, in_order] {
            while !waits(list.front()?) {
                list.pop_front();
            }
        }
        // PERF: when a file takes longer than all others do on the other
        // threads, it must not start last. The time for a weight varies by a
        // factor of 3. t3-server: 390 to 365 ms.
        let heaviest = by_weight[0];
        let file = if self.weights[heaviest] * self.threads * 3 >= self.left {
            heaviest
        } else {
            let mut ready = std::iter::from_fn(|| self.ready.pop());
            let ready = ready.find(|(_, Reverse(file))| waits(file));
            ready.map_or(in_order[0], |(_, Reverse(file))| file)
        };
        self.open_imports[file] = None;
        self.len -= 1;
        self.left -= self.weights[file];
        Some(file)
    }

    /// The check of `file` has ended.
    pub fn done(&mut self, file: usize) {
        let Some(importers) = self.importers.get_mut(file) else {
            return;
        };
        for importer in std::mem::take(importers) {
            if let Some(open) = &mut self.open_imports[importer] {
                *open -= 1;
                if *open == 0 {
                    self.ready.push((self.weights[importer], Reverse(importer)));
                }
            }
        }
    }

    #[cfg(debug_assertions)]
    pub fn len(&self) -> usize {
        self.len
    }
}

#[cfg(test)]
mod tests {
    use super::FileQueue;

    /// Each file comes once: when its imports are checked, or when no file is
    /// like that, and a heavy file in time.
    #[test]
    fn a_file_comes_after_its_imports() {
        let mut imports = vec![vec![], vec![0], vec![0], vec![1, 2]];
        imports.resize(8, vec![]);
        let mut queue = FileQueue::new((0..8).collect(), vec![1; 8], &imports, 0);
        let mut take = |count| -> Vec<_> { (0..count).filter_map(|_| queue.next()).collect() };
        // 1, 2 and 3 wait for 0, until nothing else is left.
        assert_eq!(take(6), [0, 4, 5, 6, 7, 1]);
        queue.done(0);
        queue.done(1);
        assert_eq!(queue.next(), Some(2));
        assert_eq!(queue.next(), Some(3));
        assert_eq!(queue.next(), None);

        let mut queue = FileQueue::new((0..8).collect(), vec![1, 1, 1, 9, 1, 1, 1, 1], &imports, 1);
        assert_eq!(queue.next(), Some(3));
        assert_eq!(queue.next(), Some(0));
        queue.done(0);
        assert_eq!(queue.next(), Some(1));
    }
}
