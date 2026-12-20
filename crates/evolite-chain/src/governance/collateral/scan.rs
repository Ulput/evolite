//! Best-effort search windows are scheduling hints, never validity rules.

use super::check::{Anchor, Target};
use std::collections::{HashSet, VecDeque};

const HOUR: i64 = 3_600;
const DAY: i64 = 24 * HOUR;
const MAX_ATTEMPTS: u8 = 7;
const MAX_CURSORS: usize = 32;

#[derive(Default)]
pub(super) struct Cursors(VecDeque<(Target, Cursor)>);

#[derive(Default)]
pub(super) struct Cursor {
    first_seen: i64,
    attempts: u8,
    turn: u64,
    visited: HashSet<u32>,
}

impl Cursors {
    pub fn mark(&mut self, target: Target, height: u32) {
        if let Some((_, cursor)) = self.0.iter_mut().find(|(id, _)| *id == target) {
            cursor.mark(height);
        }
    }

    pub fn next(&mut self, target: Target, first_seen: i64) -> &mut Cursor {
        let old = self.0.iter().position(|(id, _)| *id == target);
        let mut cursor = old
            .and_then(|position| self.0.remove(position))
            .map(|(_, cursor)| cursor)
            .filter(|cursor| cursor.first_seen == first_seen)
            .unwrap_or_default(); // default-ok: a new scan window starts with no visited heights
        cursor.first_seen = first_seen;
        cursor.attempts = cursor.attempts.saturating_add(1).min(MAX_ATTEMPTS);
        cursor.turn = cursor.turn.wrapping_add(1);
        if self.0.len() >= MAX_CURSORS {
            self.0.pop_back();
        }
        self.0.push_front((target, cursor));
        &mut self.0[0].1
    }
}

impl Cursor {
    pub fn mark(&mut self, height: u32) {
        self.visited.insert(height);
    }

    /// Zero-based attempt number for rotating the order of search windows.
    pub fn turn(&self) -> u64 {
        self.turn.saturating_sub(1)
    }

    pub fn windows(&self, object_time: i64, now: i64) -> Windows {
        let back = i64::from(self.attempts) * DAY;
        let extra = back - DAY;
        Windows([
            (
                object_time.saturating_sub((2 * HOUR + extra).min(7 * DAY)),
                object_time.saturating_add(DAY),
            ),
            (
                self.first_seen.saturating_sub(back),
                self.first_seen.saturating_add(2 * HOUR),
            ),
            (now.saturating_sub(back), now),
        ])
    }

    pub fn pending(&self, headers: &[Anchor], windows: &Windows) -> Vec<Anchor> {
        let mut candidates = Vec::new();
        for &header in headers {
            if self.visited.contains(&header.height) {
                continue;
            }
            if let Some(priority) = windows
                .0
                .iter()
                .position(|&(start, end)| (start..=end).contains(&header.time))
            {
                candidates.push((priority, header));
            }
        }
        candidates.sort_by_key(|(priority, _)| *priority);
        candidates.into_iter().map(|(_, header)| header).collect()
    }
}

pub(super) struct Windows([(i64, i64); 3]);

impl Windows {
    #[cfg(test)]
    pub fn oldest(&self) -> i64 {
        self.0[0].0.min(self.0[1].0).min(self.0[2].0)
    }

    pub fn intervals(&self) -> [(i64, i64); 3] {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dashcore::{BlockHash, Txid};

    fn anchor(height: u32, time: i64) -> Anchor {
        Anchor {
            height,
            time,
            hash: BlockHash::all_zeros(),
        }
    }

    #[test]
    fn search_prioritizes_deduplicates_and_resumes_with_a_bounded_extension() {
        let now = 15 * DAY;
        let first = now - 2 * DAY;
        let object = now - 5 * DAY;
        let target = Target {
            object: [9; 32],
            txid: Txid::all_zeros(),
        };
        let headers = [
            anchor(9, now),
            anchor(8, first),
            anchor(7, object),
            anchor(6, object - DAY),
        ];
        let mut cursors = Cursors::default();
        let cursor = cursors.next(target, first);
        assert_eq!(cursor.turn(), 0);
        let candidates = cursor.pending(&headers, &cursor.windows(object, now));
        assert_eq!(
            candidates.iter().map(|a| a.height).collect::<Vec<_>>(),
            [7, 8, 9]
        );
        cursor.mark(7);
        let cursor = cursors.next(target, first);
        assert_eq!(cursor.turn(), 1);
        let candidates = cursor.pending(&headers, &cursor.windows(object, now));
        assert_eq!(
            candidates.iter().map(|a| a.height).collect::<Vec<_>>(),
            [6, 8, 9]
        );
        for _ in 0..10 {
            cursors.next(target, first);
        }
        let cursor = cursors.next(target, first);
        assert!(cursor.windows(object, now).oldest() >= object - 7 * DAY);
        let cursor = cursors.next(target, now);
        assert_eq!(cursor.attempts, 1);
        assert_eq!(cursor.turn(), 0);
        assert!(cursor.visited.is_empty());
        assert_eq!(cursor.pending(&headers, &cursor.windows(now, now)).len(), 1);
    }
}
