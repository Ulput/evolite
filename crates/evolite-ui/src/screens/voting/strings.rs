//! The words of the names voting screens in one place: one viewer's proposal list is edited here.

use evolite_api::Timestamp;
use evolite_api::voting::{Choice, Contest, NotSent, Readiness};

/// A text put together here: translated, and marked so that the widgets which translate on
/// drawing leave it as it is.
fn done(text: &str) -> String {
    let translated = crate::i18n::t_in(crate::i18n::current(), text);
    crate::i18n::own(&translated)
}

fn say(text: &str) -> String {
    crate::i18n::t_in(crate::i18n::current(), text).into_owned()
}

// Place names and common buttons.

pub(super) fn place_masternodes() -> &'static str {
    tr!("Masternodes")
}
pub(super) fn all() -> &'static str {
    tr!("All")
}
pub(super) fn close() -> &'static str {
    tr!("Close")
}
pub(super) fn cancel() -> &'static str {
    tr!("Cancel")
}
pub(super) fn done_button() -> &'static str {
    tr!("Done")
}
pub(super) fn check_again() -> &'static str {
    tr!("Check again")
}
pub(super) fn wallet_password() -> &'static str {
    tr!("Wallet password")
}
pub(super) fn wrong_password() -> &'static str {
    tr!("Wrong password")
}
pub(super) fn evonode() -> &'static str {
    tr!("Evonode")
}
pub(super) fn masternode() -> &'static str {
    tr!("Masternode")
}

pub(super) fn name_title(name: &str) -> String {
    done(&format!(tr!("Name {}"), crate::i18n::own(name)))
}

// N6–N9: the list of contested names.

pub(super) fn title() -> &'static str {
    tr!("Voting for names")
}
pub(super) fn lead() -> &'static str {
    tr!("Names in dispute are decided by masternode votes. Voting is free. Soonest first.")
}
pub(super) fn where_not_all_voted() -> &'static str {
    tr!("Where not everyone voted")
}
pub(super) fn all_pill(total: usize) -> String {
    done(&format!("{} · {total}", say(all())))
}
pub(super) fn not_all_pill(needs: usize) -> String {
    done(&format!("{} · {needs}", say(where_not_all_voted())))
}
pub(super) fn shown_line(shown: usize, total: usize) -> String {
    done(&format!(tr!("Shown {} of {}"), shown, total))
}
/// «20 hours», «8 days», «45 minutes»: the time left before a contest's vote ends.
pub(super) fn left_time(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = secs / 3_600;
    if days >= 1 {
        crate::text::plural(days as u32, tr!("day"), tr!("days"))
    } else if hours >= 1 {
        crate::text::plural(hours as u32, tr!("hour"), tr!("hours"))
    } else {
        crate::text::plural((secs / 60).max(1) as u32, tr!("minute"), tr!("minutes"))
    }
}

/// «20 hours left» / «ещё 20 часов» from a contest deadline.
pub(super) fn time_left(ends_at: Timestamp, now: Timestamp) -> String {
    let span = left_time((ends_at - now).max(60) as u64);
    done(&format!(tr!("{left} left"), left = span))
}

/// «result ≈ 26 December 2026» / «итог ≈ 26 декабря 2026» from a contest deadline.
pub(super) fn result_date(ends_at: Timestamp) -> String {
    let date = crate::i18n::own(&crate::text::date_long(ends_at));
    done(&format!(tr!("result ≈ {date}"), date = date))
}

/// The line under the vote window's title: time left, contenders and the result date.
pub(super) fn contest_under(contest: &Contest, now: Timestamp) -> String {
    let contenders = contender_count(contest.contenders.len());
    let Some(ends_at) = contest.ends_at else {
        return contenders;
    };
    let left = time_left(ends_at, now);
    let result = result_date(ends_at);
    format!("{left} · {contenders} · {result}")
}

pub(super) fn reading_contests() -> &'static str {
    tr!("Reading contests...")
}
pub(super) fn reading_proof() -> &'static str {
    tr!("The network's answers are checked by proof, it takes up to a minute.")
}
pub(super) fn could_not_read() -> &'static str {
    tr!("Could not read contests")
}
pub(super) fn no_answer() -> &'static str {
    tr!("No answer from the network. Your votes have not changed.")
}
pub(super) fn all_voted() -> &'static str {
    tr!("All your nodes have voted")
}
pub(super) fn no_contests_left() -> &'static str {
    tr!("There are no open contests left where your nodes have not voted yet.")
}
pub(super) fn show_all_contests() -> &'static str {
    tr!("Show all contests")
}
pub(super) fn no_contest_matches() -> &'static str {
    tr!("No contests match your search. Clear the search or try another name.")
}
pub(super) fn no_open_contests() -> &'static str {
    tr!("There are no open name contests now")
}
pub(super) fn nodes_loading() -> &'static str {
    tr!("The masternode list is still loading")
}
pub(super) fn partial_contests() -> &'static str {
    tr!("Not all contests were read")
}
pub(super) fn name_hint() -> &'static str {
    tr!("Name")
}
pub(super) fn no_votes_yet() -> String {
    done(tr!("no votes yet"))
}
pub(super) fn nodes_differently() -> String {
    done(tr!("nodes: differently"))
}
pub(super) fn not_voted() -> String {
    done(tr!("not voted"))
}
pub(super) fn contender_count(n: usize) -> String {
    done(&crate::text::plural_in(
        n as u32,
        tr!("{} contender"),
        tr!("{} contenders"),
    ))
}
pub(super) fn leader(n: u32) -> String {
    done(&crate::text::plural_in(
        n,
        tr!("leader: {} vote"),
        tr!("leader: {} votes"),
    ))
}
pub(super) fn tie(n: u32) -> String {
    done(&crate::text::plural_in(
        n,
        tr!("tie: {} vote each"),
        tr!("tie: {} votes each"),
    ))
}
pub(super) fn lock_votes(n: u32) -> String {
    done(&crate::text::plural_in(
        n,
        tr!("lock: {} vote"),
        tr!("lock: {} votes"),
    ))
}
pub(super) fn votes_not_confirmed(n: u32) -> String {
    done(&crate::text::plural_in(
        n,
        tr!("{} vote not confirmed"),
        tr!("{} votes not confirmed"),
    ))
}
pub(super) fn voted_line(voted: usize, total: usize) -> String {
    done(&format!(tr!("voted {} of {}"), voted, total))
}
pub(super) fn abstained_line(n: usize, total: usize) -> String {
    done(&format!(tr!("{} of {}: abstained"), n, total))
}
pub(super) fn updated_line(hhmm: &str) -> String {
    done(&format!(tr!("Votes proved by Platform · updated {}"), hhmm))
}

// N10–N15: the vote window.

pub(super) fn give_to_contender_id() -> &'static str {
    tr!("Give the name to a contender (identity id)")
}
pub(super) fn give_to_contender_spelling() -> &'static str {
    tr!("Give the name to a contender (spelling · identity id)")
}
pub(super) fn votes_header() -> &'static str {
    tr!("votes")
}
pub(super) fn block_name() -> &'static str {
    tr!("Block the name")
}
pub(super) fn abstain() -> &'static str {
    tr!("Abstain")
}
pub(super) fn choose_hint() -> &'static str {
    tr!("Choose an option — evolite will count and mark all ready nodes.")
}
pub(super) fn all_ready_line(n: usize, weight: u32) -> String {
    let nodes = crate::i18n::own(&say(&crate::text::plural_in(
        n as u32,
        tr!("All ready: {} node"),
        tr!("All ready: {} nodes"),
    )));
    let weight = crate::i18n::own(&say(&format!(tr!("weight {}"), weight)));
    crate::i18n::own(&format!("{nodes} · {weight}"))
}
pub(super) fn choose_nodes() -> &'static str {
    tr!("Choose nodes")
}
pub(super) fn not_marked_line(n: usize) -> String {
    done(&crate::text::plural_in(
        n as u32,
        tr!("{} not marked: its last vote"),
        tr!("{} not marked: their last vote"),
    ))
}
pub(super) fn unavailable_summary(count: usize, reasons: &[(Readiness, usize)]) -> String {
    let parts: Vec<String> = reasons
        .iter()
        .map(|(why, n)| {
            format!(
                "{}: {}",
                say(readiness_reason(*why)),
                crate::format::count(*n as u64)
            )
        })
        .collect();
    let joined = crate::i18n::own(&parts.join(" · "));
    done(&format!(
        tr!("Unavailable {}: {}"),
        crate::format::count(count as u64),
        joined
    ))
}
pub(super) fn weight_hint() -> &'static str {
    tr!("Weight: an evonode gives 4 votes, a masternode — 1.")
}
pub(super) fn several_nodes_warning() -> &'static str {
    tr!("A vote by several nodes at once shows that one person owns them.")
}
pub(super) fn cast_vote() -> &'static str {
    tr!("Cast vote")
}
pub(super) fn cast_vote_nodes(n: usize) -> String {
    done(&crate::text::plural_in(
        n as u32,
        tr!("Cast vote · {} node"),
        tr!("Cast vote · {} nodes"),
    ))
}
pub(super) fn no_node_can_vote() -> &'static str {
    tr!("No node can vote")
}
pub(super) fn all_nodes_unavailable(n: usize) -> String {
    done(&crate::text::plural_in(
        n as u32,
        tr!("All {} node is unavailable:"),
        tr!("All {} nodes are unavailable:"),
    ))
}
pub(super) fn reason_line(label: &str, count: usize) -> String {
    done(&format!(
        "· {}: {}",
        say(label),
        crate::format::count(count as u64)
    ))
}
pub(super) fn reason_same_choice() -> &'static str {
    tr!("already votes so")
}
pub(super) fn reason_already_voting_so() -> &'static str {
    tr!("already voting so")
}
pub(super) fn reason_unclear() -> &'static str {
    tr!("previous vote not confirmed")
}
pub(super) fn reason_key_refused() -> &'static str {
    tr!("key refused by the network, possibly changed")
}
pub(super) fn reason_unread() -> &'static str {
    tr!("previous vote was not read")
}
pub(super) fn reason_no_votes() -> &'static str {
    tr!("no votes left")
}
pub(super) fn reason_no_key() -> &'static str {
    tr!("no voting key")
}
pub(super) fn reason_not_ready() -> &'static str {
    tr!("not ready")
}
pub(super) fn reason_last_confirmation() -> &'static str {
    tr!("last vote not confirmed")
}
pub(super) fn reason_locked() -> &'static str {
    tr!("wallet was locked")
}
pub(super) fn reason_missing_node() -> &'static str {
    tr!("node not found in the masternode list")
}
pub(super) fn reason_invalid_choice() -> &'static str {
    tr!("option is no longer available")
}
pub(super) fn reason_storage() -> &'static str {
    tr!("the vote could not be saved")
}
pub(super) fn reason_preparation() -> &'static str {
    tr!("the vote could not be prepared")
}
pub(super) fn reason_busy() -> &'static str {
    tr!("another vote batch is already being sent")
}
pub(super) fn reason_wrong_password() -> &'static str {
    tr!("wrong password")
}
pub(super) fn readiness_reason(why: Readiness) -> &'static str {
    match why {
        Readiness::Ready => reason_not_ready(),
        Readiness::Last => reason_last_confirmation(),
        Readiness::SameChoice => reason_same_choice(),
        Readiness::Unclear => reason_unclear(),
        Readiness::Unread => reason_unread(),
        Readiness::NoVotesLeft => reason_no_votes(),
        Readiness::KeyRefused => reason_key_refused(),
        Readiness::NoKey => reason_no_key(),
    }
}
pub(super) fn no_node_reason(why: Readiness) -> &'static str {
    match why {
        Readiness::SameChoice => reason_already_voting_so(),
        why => readiness_reason(why),
    }
}
pub(super) fn not_sent_reason(why: &NotSent) -> String {
    let label = match why {
        NotSent::Readiness(why) => readiness_reason(*why),
        NotSent::LastConfirmation => reason_last_confirmation(),
        NotSent::Locked => reason_locked(),
        NotSent::Password(_) => reason_wrong_password(),
        NotSent::MissingNode => reason_missing_node(),
        NotSent::InvalidChoice => reason_invalid_choice(),
        NotSent::Storage => reason_storage(),
        NotSent::Preparation => reason_preparation(),
        NotSent::Busy => reason_busy(),
    };
    done(label)
}
pub(super) fn unsent_line(count: usize, reasons: &str) -> String {
    let template = crate::text::plural_in(
        count as u32,
        tr!(
            "{} node did not reach the network: {}. The vote was not spent. To try again, reopen voting for this contest."
        ),
        tr!(
            "{} nodes did not reach the network: {}. The vote was not spent. To try again, reopen voting for this contest."
        ),
    );
    let filled = template.replacen("{}", &crate::i18n::own(reasons), 1);
    done(&filled)
}

// N12: choosing nodes.

pub(super) fn which_nodes() -> &'static str {
    tr!("Which nodes")
}
pub(super) fn ip_hint() -> &'static str {
    tr!("IP")
}
pub(super) fn all_ready() -> &'static str {
    tr!("All ready")
}
pub(super) fn clear_all() -> &'static str {
    tr!("Clear all")
}
pub(super) fn remaining_line(n: u16) -> String {
    done(&format!(tr!("remaining votes: {}"), n))
}
pub(super) fn last_vote_line() -> String {
    done(tr!("last vote"))
}
pub(super) fn choice_block() -> &'static str {
    tr!("block")
}
pub(super) fn choice_abstain() -> &'static str {
    tr!("abstain")
}
pub(super) fn choice_for(id: &str) -> String {
    done(&format!(tr!("for {}"), crate::i18n::own(id)))
}
pub(super) fn currently_line(choice: &Choice) -> String {
    let inner = match choice {
        Choice::For(id) => choice_for(id),
        Choice::Lock => crate::i18n::own(&say(choice_block())),
        Choice::Abstain => crate::i18n::own(&say(choice_abstain())),
    };
    done(&format!(tr!("currently: {}"), inner))
}
pub(super) fn unavailable_line(why: Readiness) -> String {
    done(&format!(
        tr!("Unavailable: {}"),
        crate::i18n::own(&say(readiness_reason(why)))
    ))
}
pub(super) fn last_vote_hint() -> &'static str {
    tr!(
        "Checking a node with its last vote spends it: after that the node cannot vote in this contest."
    )
}
pub(super) fn marked_line(selected: usize, total: usize, weight: u32) -> String {
    done(&format!(
        tr!("Marked {} of {} · weight {}"),
        selected, total, weight
    ))
}

// N13–N14: sending and the result.

pub(super) fn vote_for_contender() -> &'static str {
    tr!("Vote for the contender")
}
pub(super) fn vote_for_blocking() -> &'static str {
    tr!("Vote for blocking")
}
pub(super) fn vote_for_abstaining() -> &'static str {
    tr!("Vote for abstaining")
}
pub(super) fn processed_line(processed: usize, total: usize) -> String {
    done(&format!(tr!("Processed {} of {}"), processed, total))
}
pub(super) fn sending_unclear_note() -> &'static str {
    tr!(
        "The vote could have passed. The check runs after a restart and by “Check again” on the result screen."
    )
}
pub(super) fn locked_note() -> &'static str {
    tr!("If the wallet locks, these votes will not be sent.")
}
pub(super) fn background_note() -> &'static str {
    tr!("Sending continues if you close the window.")
}
pub(super) fn counted() -> &'static str {
    tr!("Counted")
}
pub(super) fn unclear() -> &'static str {
    tr!("Unclear")
}
pub(super) fn unsent() -> &'static str {
    tr!("Unsent")
}
pub(super) fn rejected() -> &'static str {
    tr!("Rejected")
}
pub(super) fn queued() -> &'static str {
    tr!("Queued")
}
pub(super) fn counter(label: &str, n: usize) -> String {
    done(&format!(
        "{} {}",
        say(label),
        crate::format::count(n as u64)
    ))
}
pub(super) fn result_unclear_note() -> &'static str {
    tr!(
        "Votes could have passed. evolite will check the network after a restart and by “Check again”; for now these nodes cannot vote in this contest."
    )
}
pub(super) fn rejected_existing() -> &'static str {
    tr!("The network rejected the vote: such a vote already exists (code 40304).")
}
pub(super) fn rejected_code(code: u32) -> String {
    done(&format!(
        tr!("The network rejected the vote (code {})."),
        code
    ))
}
pub(super) fn outcome_line(outcome: &evolite_api::voting::Outcome) -> String {
    use evolite_api::voting::Outcome;
    match outcome {
        Outcome::Counted => done(counted()),
        Outcome::Unclear => done(unclear()),
        Outcome::NotSent(why) => not_sent_reason(why),
        Outcome::Rejected { code } if *code == 40304 => done(rejected_existing()),
        Outcome::Rejected { code } => rejected_code(*code),
    }
}
pub(super) fn show_nodes() -> &'static str {
    tr!("Show nodes")
}
pub(super) fn hide_nodes() -> &'static str {
    tr!("Hide nodes")
}

// The contest that ended while the window was open.

pub(super) fn contest_ended() -> &'static str {
    tr!("The contest ended")
}
pub(super) fn contest_ended_body() -> &'static str {
    tr!(
        "This contest ended while the window was open. No vote was sent; your votes have not changed."
    )
}
pub(super) fn choose_another() -> &'static str {
    tr!("Choose another contest in the list.")
}
