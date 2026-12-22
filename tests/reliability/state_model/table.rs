//! Journal contract. No database, transport or product transition calls.
use super::facts::Fee;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Event {
    Draft,
    Cancel,
    Save,
    Begin,
    TooSoon,
    Retry,
    Refused,
    Reopen,
    CrashInRecovery,
    InspectInChild,
    AbortRecovery,
    Mempool,
    InvalidProof,
    Six,
    ReorgToFive,
    Submit,
    Echo,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reply {
    Ok,
    Absent,
    Cooldown,
    Conflict,
    Invalid,
    Unavailable,
    Duplicate,
    Unexpected,
}

#[derive(Clone, Copy)]
pub(crate) struct State {
    pub draft: bool,
    pub fee: Option<Fee>,
    pub attempts: u32,
    pub submissions: u32,
    pub public: bool,
    pub reply: Reply,
}

pub(crate) const EMPTY: State = State {
    draft: false,
    fee: None,
    attempts: 0,
    submissions: 0,
    public: false,
    reply: Reply::Ok,
};

// None excludes impossible stimulus sequences during reduction. Refusals
// reachable via the API are explicit transitions and must be compared.
pub(crate) fn next(mut s: State, event: Event) -> Option<State> {
    use Event::*;
    use Fee::*;
    s.reply = Reply::Ok;
    match (s.fee, event) {
        (None, Draft) => s.draft = true,
        (_, Cancel) if s.draft => s.draft = false,
        (_, Cancel) => s.reply = Reply::Absent,
        (None, Save) if s.draft => {
            s.draft = false;
            s.fee = Some(Unsent);
        }
        (None, Save) => s.reply = Reply::Conflict,
        (Some(_), Save) => s.reply = Reply::Duplicate,
        (Some(Unsent), Begin) if s.attempts == 0 => {
            s.fee = Some(Unknown);
            s.attempts = 1;
        }
        (Some(Unknown), TooSoon) if s.attempts == 1 => s.reply = Reply::Cooldown,
        (Some(Unknown), Retry) if s.attempts == 1 => s.attempts = 2,
        (Some(Pool | Partial(_) | Paid), Retry) => s.reply = Reply::Conflict,
        (Some(Unknown), Refused) if s.attempts == 1 => s.fee = Some(Unsent),
        (Some(Unknown), Refused) if s.attempts == 2 => {}
        (_, Reopen) => {}
        (Some(Unknown), CrashInRecovery | InspectInChild) => {}
        (Some(Unknown), AbortRecovery) => s.reply = Reply::Unavailable,
        (Some(Unknown | Pool), Mempool) => s.fee = Some(Fee::at_depth(0)),
        (Some(Unknown | Pool), InvalidProof) => s.reply = Reply::Invalid,
        (Some(Unknown | Pool | Partial(_) | Paid), Six) => s.fee = Some(Fee::at_depth(6)),
        (Some(Paid), ReorgToFive) => {
            s.fee = Some(Fee::at_depth(5));
            s.public = false;
        }
        (Some(Paid), Submit) if !s.public => s.submissions += 1,
        (Some(_), Submit) => s.reply = Reply::Conflict,
        (Some(Paid), Echo) if s.submissions > 0 && !s.public => s.public = true,
        (Some(_), Echo) if s.submissions > 0 => s.reply = Reply::Conflict,
        _ => return None,
    }
    Some(s)
}
