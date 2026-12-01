//! `VICTORY_TRACE_LOADS=1` (off by default): what DirectStorage did with an address, said at an
//! access violation. It tells apart the ways a streamed object can be wrong when the title uses it:
//! its read waits or runs, failed, was cancelled with its queue, ended short, landed and was changed since, or landed and still
//! holds what was read.
//!
//! Reads into physical pages are not followed (their virtual address is the title's), nor is memory
//! the title fills itself. A change is not a fault by itself: the title rewrites pointers in what it
//! loads, so the line gives the bytes read and the bytes now.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock, TryLockError};
use std::time::Duration;

/// Bytes kept of the start of a read, where a resource has its header.
pub(super) const HEAD: usize = 32;
/// Reads remembered; the oldest go first.
const KEPT: usize = 1 << 16;

/// A read that ended.
struct Load {
    at: u64,
    len: u64,
    end: End,
    head: Vec<u8>,
}

/// How a read ended.
#[derive(Clone, Copy)]
pub(super) enum End {
    /// With this many bytes written.
    Wrote(u64),
    Failed,
    /// Its queue closed before it started: what was there stays there.
    Cancelled,
}

/// What became of an address.
#[derive(Debug, PartialEq)]
pub(super) enum Verdict {
    /// No read followed covers it.
    Unknown,
    /// A read that has not started, or runs.
    Waiting,
    Running,
    Failed,
    Cancelled,
    /// Past the end of what its read wrote.
    Short,
    /// Landed; its start is as read, or (what was read, what is there; empty when not readable).
    Same,
    Changed(Vec<u8>, Vec<u8>),
}

#[derive(Default)]
pub(super) struct Ledger {
    loads: VecDeque<Load>,
}

impl Ledger {
    /// A read into `[at, at + len)` ended; `head` starts what it wrote there.
    pub(super) fn ended(&mut self, at: u64, len: u64, end: End, head: Vec<u8>) {
        if self.loads.len() == KEPT {
            self.loads.pop_front();
        }
        self.loads.push_back(Load { at, len, end, head });
    }

    /// The verdict on `addr`. `pending` lists the reads not ended, as (start, length, running);
    /// `now` reads memory. A read not ended goes before one that ended earlier, and of those the
    /// last one counts.
    pub(super) fn verdict(
        &self,
        addr: u64,
        pending: &[(u64, u64, bool)],
        now: impl Fn(u64, usize) -> Option<Vec<u8>>,
    ) -> Verdict {
        let within = |at: u64, len: u64| addr.checked_sub(at).is_some_and(|o| o < len);
        let mut waiting = pending.iter().filter(|p| within(p.0, p.1));
        if let Some(first) = waiting.next() {
            let running = first.2 || waiting.any(|p| p.2);
            return if running { Verdict::Running } else { Verdict::Waiting };
        }
        let Some(load) = self.loads.iter().rev().find(|l| within(l.at, l.len)) else {
            return Verdict::Unknown;
        };
        let written = match load.end {
            End::Wrote(n) => n,
            End::Failed => return Verdict::Failed,
            End::Cancelled => return Verdict::Cancelled,
        };
        if addr - load.at >= written {
            return Verdict::Short;
        }
        let there = now(load.at, load.head.len()).unwrap_or_default();
        if there == load.head {
            Verdict::Same
        } else {
            Verdict::Changed(load.head.clone(), there)
        }
    }
}

static LEDGER: OnceLock<Option<Mutex<Ledger>>> = OnceLock::new();

/// The ledger, when `VICTORY_TRACE_LOADS` is on.
pub(super) fn ledger() -> Option<&'static Mutex<Ledger>> {
    LEDGER
        .get_or_init(|| {
            let on = cfg!(test) || std::env::var_os("VICTORY_TRACE_LOADS").is_some_and(|v| v != "0");
            on.then(|| {
                let _ = victory_loader::native::seh::FAULT_NOTE.set(at_fault);
                Mutex::default()
            })
        })
        .as_ref()
}

/// Tries for a lock at a fault, and the wait between two: 10 ms in all. The holders do not touch
/// title memory, so they go on while this thread waits, unless it is one of them.
const TRIES: u32 = 50;
const BETWEEN: Duration = Duration::from_micros(200);

/// `take`'s answer, asked again while there is none.
fn patiently<T>(mut take: impl FnMut() -> Option<T>) -> Option<T> {
    (0..TRIES).find_map(|n| {
        if n > 0 {
            std::thread::sleep(BETWEEN);
        }
        take()
    })
}

/// At an access violation: the verdict on every register and stack word that a read covers.
fn at_fault(registers: &[u64; 16]) {
    if let Some(ledger) = ledger() {
        for line in lines(ledger, super::dstorage::pending_loads, registers) {
            tracing::warn!("loads: {line}");
        }
    }
}

/// What `at_fault` says. The reads not ended are listed first: one that ends meanwhile is then in
/// the ledger too, never in neither. Without one of the two, the other still answers, and a line
/// says so.
fn lines(
    ledger: &Mutex<Ledger>,
    pending: impl FnMut() -> Option<Vec<(u64, u64, bool)>>,
    registers: &[u64; 16],
) -> Vec<String> {
    let mut out = Vec::new();
    let pending = patiently(pending).unwrap_or_else(|| {
        out.push("the scheduler stayed locked: reads not ended are unknown".to_owned());
        Vec::new()
    });
    let empty = Ledger::default();
    let taken = patiently(|| match ledger.try_lock() {
        Ok(l) => Some(l),
        Err(TryLockError::Poisoned(l)) => Some(l.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    });
    if taken.is_none() {
        out.push("the ledger stayed locked: reads that ended are unknown".to_owned());
    }
    let ledger = taken.as_deref().unwrap_or(&empty);
    let read = |at: u64, len: usize| {
        let mut out = vec![0; len];
        victory_gpu::native::safe_read(at as *const u8, &mut out).then_some(out)
    };
    let stack = read(registers[4], 64 * 8).unwrap_or_default();
    let stack = stack.as_chunks().0.iter().enumerate();
    let stack = stack.map(|(i, &w)| (format!("[rsp+{:#x}]", 8 * i), u64::from_le_bytes(w)));
    let names = [
        "rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11", "r12",
        "r13", "r14", "r15",
    ];
    let registers = names.iter().zip(registers).map(|(n, &v)| ((*n).to_owned(), v));
    let mut said = 0;
    for (name, value) in registers.chain(stack) {
        let verdict = ledger.verdict(value, &pending, read);
        if verdict != Verdict::Unknown {
            said += 1;
            out.push(format!("{name} {value:#x}: {verdict:02x?}"));
        }
    }
    let waiting = pending.len();
    out.push(format!("{said} words a read covers at this fault, {waiting} reads not ended"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: u64 = 0x10_0000;

    /// The hypotheses on the story crash (24:39), each with the state it would leave: every one gets
    /// a verdict of its own, so a fault's line rules the others out for that object.
    #[test]
    fn each_way_a_streamed_object_goes_wrong_has_its_own_verdict() {
        let head: Vec<u8> = (1..=HEAD as u8).collect();
        let here = |_: u64, n: usize| Some((1..=n as u8).collect::<Vec<u8>>());
        let mut l = Ledger::default();
        assert_eq!(l.verdict(AT, &[], here), Verdict::Unknown);
        // Bytes not there yet: the read waits, or runs.
        assert_eq!(l.verdict(AT + 8, &[(AT, 64, false)], here), Verdict::Waiting);
        assert_eq!(l.verdict(AT + 8, &[(AT, 64, true)], here), Verdict::Running);
        // Failed, or short of the address.
        l.ended(AT, 64, End::Failed, vec![]);
        assert_eq!(l.verdict(AT + 8, &[], here), Verdict::Failed);
        l.ended(AT, 64, End::Wrote(40), head.clone());
        assert_eq!(l.verdict(AT + 40, &[], here), Verdict::Short);
        assert_eq!(l.verdict(AT + 39, &[], here), Verdict::Same);
        // Cancelled with its queue.
        l.ended(AT, 64, End::Cancelled, vec![]);
        assert_eq!(l.verdict(AT + 8, &[], here), Verdict::Cancelled);
        // Landed whole: untouched, or written over since.
        l.ended(AT, 64, End::Wrote(64), head.clone());
        assert_eq!(l.verdict(AT + 63, &[], here), Verdict::Same);
        let mut over = head.clone();
        over[8] = 0x17;
        let there = over.clone();
        let verdict = l.verdict(AT + 8, &[], |_, _| Some(there.clone()));
        assert_eq!(verdict, Verdict::Changed(head.clone(), over));
        let gone = l.verdict(AT + 8, &[], |_, _| None);
        assert_eq!(gone, Verdict::Changed(head, vec![]));
    }

    /// The memory is loaded again: the read not ended counts, then the last to end; and a range ends
    /// at its length, with no wrap below it.
    #[test]
    fn the_latest_read_of_an_address_counts() {
        let same = |_: u64, n: usize| Some(vec![7; n]);
        let mut l = Ledger::default();
        l.ended(AT, 64, End::Wrote(64), vec![7; HEAD]);
        assert_eq!(l.verdict(AT, &[(AT, 64, false)], same), Verdict::Waiting);
        let two = [(AT, 64, false), (AT, 64, true)];
        assert_eq!(l.verdict(AT, &two, same), Verdict::Running);
        l.ended(AT, 32, End::Failed, vec![]);
        assert_eq!(l.verdict(AT, &[], same), Verdict::Failed);
        assert_eq!(l.verdict(AT + 32, &[], same), Verdict::Same);
        assert_eq!(l.verdict(AT + 64, &[], same), Verdict::Unknown);
        assert_eq!(l.verdict(AT - 1, &[], same), Verdict::Unknown);
        for _ in 0..KEPT {
            l.ended(1, 1, End::Wrote(1), vec![]);
        }
        assert_eq!(l.verdict(AT, &[], same), Verdict::Unknown, "the oldest went");
    }

    /// A lock held a few milliseconds by another thread at the fault no longer costs the verdict;
    /// one that stays held costs its own half only, and a line says so.
    #[test]
    fn a_fault_waits_for_the_locks_and_answers_without_them() {
        let mut l = Ledger::default();
        l.ended(AT, 64, End::Failed, vec![]);
        let ledger = Mutex::new(l);
        let mut registers = [0; 16];
        registers[1] = AT + 8;
        let failed = |lines: &[String]| lines.iter().any(|l| l.starts_with("rcx") && l.ends_with("Failed"));
        // Busy at first: the list of reads, then the ledger.
        let mut asked = 0;
        let busy = || {
            asked += 1;
            (asked > 3).then(Vec::new)
        };
        assert!(failed(&lines(&ledger, busy, &registers)));
        let (held, is_held) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(|| {
                let guard = ledger.lock().unwrap();
                held.send(()).unwrap();
                std::thread::sleep(Duration::from_millis(3));
                drop(guard);
            });
            is_held.recv().unwrap();
            assert!(failed(&lines(&ledger, || Some(vec![]), &registers)));
        });
        // Held for good.
        let without = lines(&ledger, || None, &registers);
        assert!(failed(&without) && without[0].contains("scheduler stayed locked"), "{without:?}");
        let guard = ledger.lock().unwrap();
        let without = lines(&ledger, || Some(vec![(AT, 64, true)]), &registers);
        drop(guard);
        assert!(without[0].contains("ledger stayed locked"), "{without:?}");
        assert!(without.iter().any(|l| l.starts_with("rcx") && l.ends_with("Running")), "{without:?}");
    }
}
