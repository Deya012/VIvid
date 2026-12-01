//! Clean tables are valid only while preparing one submission. Plain title stores have no
//! notification; the next submission must read the records again, even with unchanged epochs.
use std::{cell::{Cell, RefCell}, collections::{BTreeMap, HashMap}};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Dependencies {
    pub memory: u64,
    pub resources: u64,
    pub spans: u64,
}

type Table = (u64, usize, usize); // heap address, first entry, exclusive end

/// The entries of one heap found clean under one set of dependencies: disjoint, merged ranges
/// `start -> end`. A mark under other dependencies replaces them (older marks are only dropped).
#[derive(Default)]
struct Clean {
    dependencies: Option<Dependencies>,
    ranges: BTreeMap<usize, usize>,
}

#[derive(Default)]
pub(super) struct CleanTables {
    active: Cell<bool>,
    entries: RefCell<HashMap<Table, Dependencies>>,
    /// `VICTORY_TABLE_CLEAN_RANGES=1` (off unless set): entries found clean are kept as ranges
    /// ([`Self::merged`]) instead of tables, so that a table over some of them has only the rest read.
    /// After BareMetalVI (GPL-3.0, LakshanSivakumar, 32d825ea9, pull request 681).
    pub ranges: Cell<bool>,
    merged: RefCell<HashMap<u64, Clean>>,
    scratch: RefCell<Vec<(usize, usize)>>,
}

pub(super) struct Preparation<'a>(&'a CleanTables);

impl Drop for Preparation<'_> {
    fn drop(&mut self) {
        self.0.active.set(false);
        self.0.entries.borrow_mut().clear();
        self.0.merged.borrow_mut().clear();
    }
}

impl CleanTables {
    pub fn begin(&self, enabled: bool) -> Preparation<'_> {
        self.entries.borrow_mut().clear();
        self.merged.borrow_mut().clear();
        self.active.set(enabled);
        Preparation(self)
    }

    pub fn contains(&self, table: Table, dependencies: Dependencies) -> bool {
        if self.ranges.get() {
            return self.gaps(table, dependencies).is_empty();
        }
        self.active.get() && self.entries.borrow().get(&table) == Some(&dependencies)
    }

    /// The parts of `table` not known clean under `dependencies`, in order. Give the vector back
    /// to [`Self::recycle`] when done.
    pub fn gaps(&self, table: Table, dependencies: Dependencies) -> Vec<(usize, usize)> {
        let (heap, first, end) = table;
        let mut gaps = std::mem::take(&mut *self.scratch.borrow_mut());
        gaps.clear();
        if first >= end {
            return gaps;
        }
        let entries = self.merged.borrow();
        let clean = entries.get(&heap).filter(|c| self.active.get() && c.dependencies == Some(dependencies));
        let Some(clean) = clean else {
            gaps.push((first, end));
            return gaps;
        };
        let mut from = first;
        // The range starting at or before `first` may reach into the table; then those after it.
        let before = clean.ranges.range(..=first).next_back().map(|(&a, &b)| (a, b));
        for (a, b) in before.into_iter().chain(clean.ranges.range(first + 1..end).map(|(&a, &b)| (a, b))) {
            if from >= end {
                break;
            }
            if a > from {
                gaps.push((from, a.min(end)));
            }
            from = from.max(b);
        }
        if from < end {
            gaps.push((from, end));
        }
        gaps
    }

    /// All of `table`, as [`Self::gaps`] gives parts of one.
    pub fn whole(&self, (_, first, end): Table) -> Vec<(usize, usize)> {
        let mut gaps = std::mem::take(&mut *self.scratch.borrow_mut());
        gaps.clear();
        gaps.push((first, end));
        gaps
    }

    pub fn recycle(&self, gaps: Vec<(usize, usize)>) {
        *self.scratch.borrow_mut() = gaps;
    }

    pub fn mark(&self, table: Table, dependencies: Dependencies) {
        let (heap, first, end) = table;
        if !self.active.get() || first >= end {
            return;
        }
        if !self.ranges.get() {
            self.entries.borrow_mut().insert(table, dependencies);
            return;
        }
        let mut entries = self.merged.borrow_mut();
        let clean = entries.entry(heap).or_default();
        if clean.dependencies != Some(dependencies) {
            clean.ranges.clear();
            clean.dependencies = Some(dependencies);
        }
        let (mut a, mut b) = (first, end);
        // Merge every range that overlaps or touches [a, b).
        let touching: Vec<usize> = clean
            .ranges
            .range(..=b)
            .rev()
            .take_while(|&(_, &e)| e >= a)
            .map(|(&s, _)| s)
            .collect();
        for s in touching {
            let e = clean.ranges.remove(&s).expect("listed");
            a = a.min(s);
            b = b.max(e);
        }
        clean.ranges.insert(a, b);
    }

    pub fn invalidate(&self, heap: u64, first: usize, end: usize) {
        if !self.active.get() {
            return;
        }
        if !self.ranges.get() {
            self.entries.borrow_mut().retain(|&(h, a, b), _| h != heap || end <= a || b <= first);
            return;
        }
        let mut entries = self.merged.borrow_mut();
        let Some(clean) = entries.get_mut(&heap) else { return };
        let hit: Vec<(usize, usize)> = clean
            .ranges
            .range(..end)
            .rev()
            .take_while(|&(_, &e)| e > first)
            .map(|(&s, &e)| (s, e))
            .collect();
        for (s, e) in hit {
            clean.ranges.remove(&s);
            if s < first {
                clean.ranges.insert(s, first);
            }
            if end < e {
                clean.ranges.insert(end, e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boundaries_dependencies_and_overlapping_writes() {
        let clean = CleanTables::default();
        let deps = Dependencies { memory: 1, resources: 2, spans: 3 };
        let table = (100, 4, 16);
        clean.mark(table, deps);
        assert!(!clean.contains(table, deps));
        {
            let _scope = clean.begin(true);
            clean.mark(table, deps);
            assert!(clean.contains(table, deps));
            assert!(!clean.contains((100, 4, 17), deps));
            assert!(!clean.contains((101, 4, 16), deps));
            for changed in [Dependencies { memory: 2, ..deps }, Dependencies { resources: 3, ..deps }, Dependencies { spans: 4, ..deps }] {
                assert!(!clean.contains(table, changed));
            }
            for range in [(100, 0, 4), (100, 16, 20), (101, 4, 16)] {
                clean.invalidate(range.0, range.1, range.2);
                assert!(clean.contains(table, deps));
            }
            for range in [(3, 5), (15, 17), (5, 6), (0, 20)] {
                clean.mark(table, deps);
                clean.invalidate(100, range.0, range.1);
                assert!(!clean.contains(table, deps));
            }
            clean.mark(table, deps);
        }
        assert!(!clean.contains(table, deps));
        let _scope = clean.begin(true);
        assert!(!clean.contains(table, deps));
    }

    #[test]
    fn overlapping_tables_leave_only_the_unread_part() {
        let clean = CleanTables::default();
        clean.ranges.set(true);
        let deps = Dependencies { memory: 1, resources: 2, spans: 3 };
        let _scope = clean.begin(true);
        assert_eq!(clean.gaps((7, 10, 26), deps), [(10, 26)]);
        clean.mark((7, 10, 26), deps);
        assert_eq!(clean.gaps((7, 14, 30), deps), [(26, 30)]);
        assert_eq!(clean.gaps((7, 4, 12), deps), [(4, 10)]);
        assert_eq!(clean.gaps((7, 4, 40), deps), [(4, 10), (26, 40)]);
        assert!(clean.gaps((7, 12, 20), deps).is_empty());
        assert_eq!(clean.gaps((8, 12, 20), deps), [(12, 20)]);
        clean.mark((7, 30, 40), deps);
        clean.mark((7, 26, 30), deps);
        assert!(clean.gaps((7, 10, 40), deps).is_empty());
        clean.invalidate(7, 20, 22);
        assert_eq!(clean.gaps((7, 10, 40), deps), [(20, 22)]);
        assert!(clean.gaps((7, 10, 20), deps).is_empty() && clean.gaps((7, 22, 40), deps).is_empty());
        let other = Dependencies { spans: 4, ..deps };
        assert_eq!(clean.gaps((7, 10, 12), other), [(10, 12)]);
        clean.mark((7, 10, 12), other);
        assert_eq!(clean.gaps((7, 10, 40), deps), [(10, 40)], "marks under other dependencies replace the old");
    }

    /// The ranges against a set of entries, through random marks, writes and changes of dependencies.
    #[test]
    fn ranges_match_a_set_of_entries() {
        use std::collections::BTreeSet;
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize % n
        };
        let clean = CleanTables::default();
        clean.ranges.set(true);
        let _scope = clean.begin(true);
        let mut deps = Dependencies { memory: 1, resources: 1, spans: 1 };
        let mut model = [BTreeSet::new(), BTreeSet::new()];
        for _ in 0..50_000 {
            let (heap, first) = (next(2), next(60));
            let end = first + next(20);
            match next(40) {
                0 => {
                    deps.resources += 1;
                    model = Default::default();
                }
                1..=8 => {
                    clean.invalidate(heap as u64, first, end);
                    model[heap].retain(|i| !(first..end).contains(i));
                }
                9..=20 => {
                    clean.mark((heap as u64, first, end), deps);
                    model[heap].extend(first..end);
                }
                _ => {
                    let gaps = clean.gaps((heap as u64, first, end), deps);
                    assert!(gaps.iter().all(|g| g.0 < g.1) && gaps.windows(2).all(|w| w[0].1 < w[1].0), "{gaps:?}");
                    let read: Vec<usize> = gaps.iter().flat_map(|&(a, b)| a..b).collect();
                    let want: Vec<usize> = (first..end).filter(|i| !model[heap].contains(i)).collect();
                    assert_eq!(read, want);
                    clean.recycle(gaps);
                }
            }
        }
    }

    #[test]
    fn disabled_never_skips() {
        let clean = CleanTables::default();
        let _scope = clean.begin(false);
        let deps = Dependencies { memory: 1, resources: 1, spans: 1 };
        clean.mark((1, 0, 16), deps);
        assert!(!clean.contains((1, 0, 16), deps));
    }
}
