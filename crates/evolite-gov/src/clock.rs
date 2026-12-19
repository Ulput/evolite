use crate::{Error, GovernanceParams};

pub const FIRST_PAYMENT_CHOICES: usize = 12;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Superblocks {
    pub last: u32,
    pub next: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProposalWindow {
    pub start_epoch: i64,
    pub end_epoch: i64,
}

fn height(value: u32) -> Result<u32, Error> {
    i32::try_from(value).map_err(|_| Error::Arithmetic)?;
    Ok(value)
}

/// Core governance/superblock.cpp GetNearestSuperblocksHeights rounds the
/// activation height up to a cycle boundary before computing the pair.
pub fn nearest_superblocks(params: &GovernanceParams, tip: u32) -> Result<Superblocks, Error> {
    let cycle = params.superblock_cycle;
    if cycle == 0 {
        return Err(Error::Arithmetic);
    }
    let first = params
        .superblock_start_height
        .checked_next_multiple_of(cycle)
        .ok_or(Error::Arithmetic)?;
    height(first)?;
    if tip < first {
        return Ok(Superblocks {
            last: 0,
            next: first,
        });
    }
    let last = tip - tip % cycle;
    let next = height(last.checked_add(cycle).ok_or(Error::Arithmetic)?)?;
    Ok(Superblocks { last, next })
}

pub fn voting_cutoff(params: &GovernanceParams, next: u32) -> Result<u32, Error> {
    next.checked_sub(params.maturity_window)
        .ok_or(Error::Arithmetic)
}

pub fn in_maturity_window(params: &GovernanceParams, tip: u32) -> Result<bool, Error> {
    let next = nearest_superblocks(params, tip)?.next;
    Ok(tip >= voting_cutoff(params, next)?)
}

pub fn first_payment_choices(
    params: &GovernanceParams,
    tip: u32,
) -> Result<[u32; FIRST_PAYMENT_CHOICES], Error> {
    let next = nearest_superblocks(params, tip)?.next;
    let skip = u32::from(tip >= voting_cutoff(params, next)?);
    let mut choices = [0; FIRST_PAYMENT_CHOICES];
    for (i, choice) in choices.iter_mut().enumerate() {
        let offset = params
            .superblock_cycle
            .checked_mul(i as u32 + skip)
            .ok_or(Error::Arithmetic)?;
        *choice = height(next.checked_add(offset).ok_or(Error::Arithmetic)?)?;
    }
    Ok(choices)
}

pub fn validate_first_payment(
    params: &GovernanceParams,
    tip: u32,
    first: u32,
) -> Result<(), Error> {
    if !first_payment_choices(params, tip)?.contains(&first) || tip >= voting_cutoff(params, first)?
    {
        return Err(Error::FirstPayment);
    }
    Ok(())
}

/// Keep the operation order and truncation of Core's EstimateBlockTime.
/// This is an ETA only. Amounts never use floating point.
pub fn estimate_block_time(block: u32, ref_height: u32, ref_time: i64) -> Result<i64, Error> {
    let delta = f64::from(height(block)?) - f64::from(height(ref_height)?);
    let estimate = ref_time as f64 + delta * 2.62 * 60.0;
    if estimate < i64::MIN as f64 || estimate >= -(i64::MIN as f64) {
        return Err(Error::Arithmetic);
    }
    Ok(estimate as i64)
}

pub fn estimate_proposal_window(
    first: u32,
    payments: u32,
    cycle: u32,
    ref_height: u32,
    ref_time: i64,
) -> Result<ProposalWindow, Error> {
    if cycle == 0 || payments == 0 {
        return Err(Error::Arithmetic);
    }
    let half = cycle / 2;
    let start = first.checked_sub(half).ok_or(Error::Arithmetic)?;
    let end = (payments - 1)
        .checked_mul(cycle)
        .and_then(|offset| first.checked_add(offset))
        .and_then(|last| last.checked_add(half))
        .ok_or(Error::Arithmetic)?;
    Ok(ProposalWindow {
        start_epoch: estimate_block_time(start, ref_height, ref_time)?,
        end_epoch: estimate_block_time(end, ref_height, ref_time)?,
    })
}

/// Core Qt proposalmodel.cpp reports requested payments using target spacing,
/// distinct from the 2.62 minute estimate used to construct the proposal.
pub fn payments_requested(start_epoch: i64, end_epoch: i64, cycle: u32) -> Result<u32, Error> {
    if cycle == 0 || end_epoch <= start_epoch {
        return Err(Error::Arithmetic);
    }
    let span = end_epoch.abs_diff(start_epoch);
    u32::try_from(span.div_ceil(u64::from(cycle) * 150)).map_err(|_| Error::Arithmetic)
}

pub fn is_expired(end_epoch: i64, now: i64) -> bool {
    end_epoch <= now
}
