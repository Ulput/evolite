//! Indexed synthetic fixtures. A replay number is public test data only.
//! Changing the stream, corpus, traversal or reduction rules requires a new version.
#![cfg(test)]

mod shrink;
mod tests;

use std::{fmt, str::FromStr};

pub(crate) use shrink::{Failure, Outcome, Record, ReplayError, minimize, verify};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Replay {
    pub(crate) seed: u64,
    pub(crate) index: u32,
}

impl fmt::Display for Replay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "g1:{:016x}:{:08x}", self.seed, self.index)
    }
}

impl FromStr for Replay {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        const INVALID: &str = "invalid generator replay";
        let (seed, index) = text
            .strip_prefix("g1:")
            .and_then(|s| s.split_once(':'))
            .ok_or(INVALID)?;
        let replay = Self {
            seed: u64::from_str_radix(seed, 16).map_err(|_| INVALID)?,
            index: u32::from_str_radix(index, 16).map_err(|_| INVALID)?,
        };
        if replay.to_string() != text {
            return Err(INVALID);
        }
        Ok(replay)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Input {
    pub(crate) slot: u32,
    pub(crate) value: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum State {
    Fresh,
    Reserved,
    Signed,
    Submitted,
}

/// Stimuli for a driver. No step supplies a recovery decision or proof of acceptance.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Step {
    RejectBeforeSend,
    MaybeSent,
    SuppressReply,
    Reopen,
    Unavailable,
    Stale,
    NotFound,
    TryReuse,
    Observed,
    Conflict,
    Retry,
    Reorg,
    Cancel,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Case {
    pub(crate) amount: u64,
    pub(crate) inputs: Vec<Input>,
    pub(crate) state: State,
    pub(crate) steps: Vec<Step>,
}

// SplitMix64 with fixed-width wrapping arithmetic. Draws never depend on pointer size.
struct Stream(u64);

impl Stream {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn pick<T: Copy, const N: usize>(&mut self, values: [T; N]) -> T {
        values[(self.next() % N as u64) as usize]
    }
}

impl Replay {
    /// The fixed prefix covers funding boundaries even in a short run. Later
    /// cases vary independently, so splitting the index range cannot shift it.
    pub(crate) fn generate(self) -> Case {
        use State::*;
        use Step::*;

        let offset = u64::from(self.index).wrapping_mul(0xd134_2543_de82_ef95);
        let mut stream = Stream(self.seed.wrapping_add(offset));
        let amount = 100_000 + (stream.next() & 0xffff);
        let coin = |slot, value| Input { slot, value };
        let single = |value| vec![coin(0, value)];
        let (amount, inputs) = match self.index {
            0..=2 => (amount, vec![coin(0, amount * 2), coin(1, amount * 2)]),
            3 => (0, vec![]),
            4 => (1, single(0)),
            5 => (1, single(1)),
            6 => (amount, single(amount - 1)),
            7 => (amount, single(amount)),
            8 => (amount, single(amount + 1)),
            9 => (u64::MAX, single(u64::MAX)),
            10 => (u64::MAX, vec![coin(0, u64::MAX), coin(1, 1)]),
            11 => (amount * 2, vec![coin(0, amount); 2]),
            12 => (amount, vec![coin(u32::MAX, amount - 1), coin(0, 1)]),
            13 => (i64::MAX as u64, single(i64::MAX as u64 + 1)),
            14 => (i64::MAX as u64 + 1, single(i64::MAX as u64)),
            _ => {
                let count = (stream.next() % 9) as u32;
                let inputs = (0..count).map(|slot| coin(slot, stream.next())).collect();
                (stream.next(), inputs)
            }
        };
        let (state, steps) = match self.index {
            0 => (
                Signed,
                vec![
                    SuppressReply,
                    Reopen,
                    Unavailable,
                    TryReuse,
                    Stale,
                    NotFound,
                    Observed,
                    Reopen,
                ],
            ),
            1 => (Signed, vec![RejectBeforeSend, Reopen, Retry]),
            2 => (Signed, vec![MaybeSent, Reopen, NotFound, Retry, Observed]),
            3 => (Fresh, vec![]),
            _ => {
                let state = stream.pick([Fresh, Reserved, Signed, Submitted]);
                let count = 1 + stream.next() % 16;
                let steps = (0..count)
                    .map(|_| {
                        stream.pick([
                            RejectBeforeSend,
                            MaybeSent,
                            SuppressReply,
                            Reopen,
                            Unavailable,
                            Stale,
                            NotFound,
                            TryReuse,
                            Observed,
                            Conflict,
                            Retry,
                            Reorg,
                            Cancel,
                        ])
                    })
                    .collect();
                (state, steps)
            }
        };
        Case {
            amount,
            inputs,
            state,
            steps,
        }
    }
}
