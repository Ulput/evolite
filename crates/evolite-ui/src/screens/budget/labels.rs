//! Budget labels shared by the list, verification sheet and vote forms.

pub(super) const DAO: &str = tr!("DAO");
pub(super) const BUDGET: &str = tr!("Budget");
pub(super) const PASSING: &str = tr!("Vote threshold reached");
pub(super) const BOTH_SAME: &str = tr!("Both nodes will vote the same way");
pub(super) const MISSING_DEPOSIT: &str =
    tr!("Not verified: the proposal's fee transaction was not found. Voting is off.");
pub(super) const BOTH_COUNTED: &str = tr!("Both votes counted");
pub(super) const COUNTED: &str = tr!("Vote counted");
pub(super) const BACK: &str = tr!("Back to budget");
pub(super) const ONE_COUNTED: &str = tr!("One vote counted");
pub(super) const WAITING: &str = tr!("Waiting for confirmation");
pub(super) const NO_RESEND: &str =
    tr!("We won't send it again. Only verified votes appear in the budget.");
pub(super) const UNCONFIRMED: &str = tr!("No confirmation yet");
pub(super) const ONLY_VERIFIED: &str =
    tr!("The vote hasn't been saved yet. Only verified votes appear in the budget.");
pub(super) const CHAIN_CHECK: &str =
    tr!("We check the verified chain and count confirmations by block height.");
pub(super) const WAITING_UNKNOWN: &str = tr!("Waiting for confirmations (6 needed)");
pub(super) const CHECKING_DEPOSIT: &str =
    tr!("Checking the deposit. We need 6 confirmations. Syncing.");
pub(super) const AFTER_SYNC: &str = tr!("The confirmation count will appear after sync.");
pub(super) const NOT_LOCATED: &str = tr!(
    "The deposit transaction has not been found in verified blocks yet. This is not a final rejection. We'll check again and expand the search window."
);
pub(super) const SEARCH_AGAIN: &str = tr!(
    "This is a preliminary check, not network consensus. Retrying continues from the first unchecked section."
);
pub(super) const UNAVAILABLE: &str = tr!("Unavailable");
pub(super) const SOURCE_DOWN: &str = tr!(
    "Could not check the deposit. The data source is temporarily unavailable. Try again later. This is not a final rejection."
);
pub(super) const SAFE_RETRY: &str =
    tr!("Verification is temporarily unavailable. “Check again” does not sign or send anything.");
pub(super) const PROOF_FAILED: &str = tr!(
    "The deposit could not be verified. The header or proof check failed. The data was not accepted as confirmed."
);
pub(super) const NO_ACTIONS: &str =
    tr!("The verified chain has not confirmed the deposit. Voting and the link are unavailable.");
pub(super) const INCOMPLETE: &str = tr!("Preliminary · Count is incomplete");
pub(super) const INCOMPLETE_HINT: &str = tr!(
    "Some votes are still being checked. The preliminary count uses a threshold based on active votes. The full count will appear after verification."
);
pub(super) const TECHNICAL: &str = tr!("Technical details");
pub(super) const REVIEW: &str = tr!("Review your choice");
pub(super) const INACTIVE: &str = tr!("The node is no longer active");
pub(super) const CHANGED: &str = tr!("The node list and voting weight have changed.");
pub(super) const NO_VOTES_SENT: &str = tr!("No votes were sent.");
pub(super) const AVAILABLE: &str = tr!("Available weight now");
pub(super) const CHECK_NODES: &str = tr!("Check the available nodes again before signing.");
pub(super) const NEXT: &str = tr!("What next");
pub(super) const RETURN: &str = tr!(
    "Return to your choice. The available weight has been recalculated and the old plan was not signed."
);
pub(super) const RECONSIDER: &str = tr!("Review selection");
pub(super) const CHANGE: &str = tr!("Change answer");
pub(super) const NEW_ANSWER: &str = tr!("New answer");
pub(super) const OLD_COUNTS: &str = tr!("The previous vote still counts");
pub(super) const TOO_EARLY: &str = tr!("You can't change your answer yet");
pub(super) const REJECTED_CHANGE: &str = tr!(
    "The network rejected the change because it was too early. Your new answer was not sent. The previous vote still counts."
);
pub(super) const RETRY_LATER: &str = tr!("Retry later");
pub(super) const NO_PEERS: &str = tr!("Not enough peers to sign");
pub(super) const RETRY_SAFE: &str =
    tr!("Check your connection and network. It is safe to check again.");
pub(super) const CLOCK: &str = tr!("Check the time on your device");
pub(super) const CLOCK_HINT: &str = tr!(
    "Signing is unavailable until your clock is synchronized to protect against voting at the wrong time."
);
pub(super) const NOT_SENT: &str =
    tr!("The vote was not signed or sent. The previous vote still counts.");
pub(super) const VOTING: &str = tr!("Budget voting");
pub(super) const NO_KEY: &str = tr!("Voting is unavailable: no active node or voting key");
pub(super) const NO_KEY_HINT: &str = tr!(
    "No active masternode with an available voting key was found. You can read proposals, but no vote will be signed or sent."
);
pub(super) const SYNCING: &str = tr!("Checking the masternode list…");
pub(super) const CHECKING_NODES: &str = tr!(
    "Checking active nodes and voting weights. Voting is unavailable until the list and keys have been checked."
);
pub(super) const AFTER_CHECK: &str = tr!("Data will update after verification.");
pub(super) const MAINNET: &str = tr!("Core budget is not yet available on mainnet");
pub(super) const NEXT_TESTNET: &str =
    tr!("Next: switch to testnet — the Core budget can be read and voted on there.");
pub(super) const NEXT_VOTING_KEY: &str =
    tr!("Next: add a voting key for your node — reading the budget is already available.");
pub(super) const NEXT_CREATION_OFF: &str =
    tr!("Next: read and vote — creating proposals is off for now.");
pub(super) const NEXT_CONNECTION: &str = tr!("Next: check your connection and press “Retry”.");
pub(super) const NEXT_ACTIVE_NODE: &str =
    tr!("Next: check that your masternode or evonode is active and its voting key is available.");
pub(super) const CREATION_OFF_CODE: &str = tr!("FeatureOff · Feature::BudgetProposal = false");
pub(super) const MAINNET_HINT: &str = tr!(
    "Reading, voting and creating proposals are disabled. The budget is available on testnet: reading and creating proposals are available without your own node or voting key; voting requires an active node or voting key."
);
pub(super) const CREATION_DISABLED: &str = tr!("Creating proposals is disabled");
pub(super) const CREATION_DISABLED_HINT: &str = tr!(
    "Creating budget proposals is currently disabled. You can view and vote on proposals if enabled."
);
pub(super) const READ_ONLY: &str = tr!("Read only: voting unavailable");
pub(super) const READ_ONLY_HINT: &str = tr!(
    "You have no active masternode or voting key. Reading is available. Creating proposals has a separate entry point."
);
pub(super) const READ_FAILURE: &str = tr!("Could not load the Core budget");
pub(super) const READ_HINT: &str = tr!(
    "Could not load the budget. Check your connection and retry. This is not a final rejection."
);
pub(super) const NO_NODES: &str = tr!("No active nodes for voting");
pub(super) const NO_NODES_HINT: &str = tr!(
    "To vote you need an active masternode or EvoNode with an available key. You have 0 available nodes and 0 weight."
);
pub(super) const NO_NODES_NEXT: &str =
    tr!("You can read the budget. No vote will be signed or sent.");
pub(super) const UNSELECTED: &str = tr!("Your answer: not selected");
pub(super) const ANSWER: &str = tr!("Answer");
pub(super) const PUBLIC: &str = tr!("Public votes and keys");
pub(super) const PUBLIC_HINT: &str = tr!(
    "Public votes can link these nodes. You can change your answer no earlier than one hour after the first vote."
);
pub(super) const CHECK: &str = tr!("Check your choice");
pub(super) const PLAN_CHECKED: &str = tr!("Vote plan verified");
pub(super) const CHECKED: &str = tr!(
    "Nothing has been sent yet. We checked the nodes and weights, keys, masternode list, clock and availability of enough peers."
);
pub(super) const PHRASE: &str = tr!("key from the phrase");
pub(super) const TYPED: &str = tr!("key added manually");
pub(super) const AFTER_SIGNING: &str = tr!("After signing");
pub(super) const ENTER_PASSWORD: &str = tr!("Enter the wallet password");
pub(super) const WAITING_VOTES: &str = tr!("Waiting for vote confirmations");
pub(super) const NOT_COUNTED: &str = tr!("Not counted yet");
pub(super) const MY_VOTES: &str = tr!("My votes");
pub(super) const DETAIL: &str = tr!("Check proposal");
pub(super) const WEBSITE: &str = tr!("Website");
pub(super) const VOTES: &str = tr!("Votes");
pub(super) const COMPLETE: &str = tr!("Count complete");
pub(super) const COMPLETE_HINT: &str = tr!(
    "The deposit is confirmed and all votes have been checked. You can vote with an active node or key."
);
pub(super) const THRESHOLD_HINT: &str =
    tr!("Reaching the threshold does not guarantee payment. Payment depends on the budget.");
pub(super) const VOTE: &str = tr!("Cast vote");
pub(super) const WRONG_PASSWORD: &str =
    tr!("Wrong password. Nothing was signed or sent. Your choice has been kept.");
pub(super) const PARTIAL_PAIR: &str = tr!("One vote counted · waiting for the second");
pub(super) const VERIFIED_ONLY: &str = tr!("Only verified votes count");
pub(super) const ACTIVE: &str = tr!("Active votes");
pub(super) const MINE: &str = tr!("My proposals");
pub(super) const CREATE: &str = tr!("Create proposal");
pub(super) const EMPTY_MINE: &str = tr!("You haven't voted yet");
pub(super) const EMPTY_HINT: &str = tr!(
    "Proposals you've voted on will appear here with your answer, confirmation and the time you can change it."
);
pub(super) const MORE_BELOW: &str = tr!("More below");
pub(super) const NOT_PASSING: &str = tr!("Vote threshold not reached");
pub(super) const DISABLED: &str = tr!("Core budget is disabled");
pub(super) const OFFLINE: &str = tr!("Offline");
pub(super) const EMPTY: &str = tr!("No current budget proposals");
pub(super) const ALL_COUNTED: &str = tr!("All votes counted");
pub(super) const PARTIAL: &str = tr!("Some votes counted");
pub(super) const SIGN_FAILED: &str = tr!("Could not sign the vote.");
pub(super) const STORE_FAILED: &str = tr!("Could not save the budget data.");
pub(super) const MALFORMED: &str = tr!("Could not verify the budget data.");
pub(super) const UNPROVEN: &str = tr!("The proposal deposit has not been verified.");
pub(super) const OUTPOINT: &str = tr!("The masternode collateral has not been verified.");
pub(super) const LIST_CHANGED: &str = tr!("The node list has changed");
pub(super) const ENDED: &str = tr!("Voting has ended");
pub(super) const SAME: &str = tr!("The selected nodes will vote the same way.");
pub(super) const AFTER_SIGNING_HINT: &str = tr!(
    "The vote will go to the network and count after confirmation. A sent vote cannot be cancelled. You can change your answer after at least an hour."
);
pub(super) const LINK_FAILED: &str = tr!("Could not open the link.");
pub(super) const HEIGHT: &str = tr!("Block height");
pub(super) const TOTAL: &str = tr!("Total payouts (reference)");
pub(super) const HASH: &str = tr!("Proposal hash");
pub(super) const START: &str = tr!("Start date");
pub(super) const END: &str = tr!("End date");
pub(super) const OPEN_SITE: &str = tr!("Open website");
pub(super) const OPEN_BROWSER: &str = tr!("Open in browser");
pub(super) const CHECKING: &str = tr!("Checking your choice…");
pub(super) const SENDING: &str = tr!("Sending vote…");
pub(super) const JSON: &str = tr!("JSON");
pub(super) const HEX: &str = tr!("Hex");

pub(super) fn superblock(date: &str) -> String {
    format!(tr!("Next superblock ≈ {}"), date)
}

pub(super) fn threshold(votes: u32) -> String {
    format!(
        tr!("A Yes margin of at least {} is needed. Payment depends on the budget."),
        votes
    )
}

pub(super) fn both(weight: u32) -> String {
    format!(tr!("Weight of both nodes — {}"), weight)
}

pub(super) fn selected_weight(weight: u32) -> String {
    format!(tr!("Weight of selected nodes — {}"), weight)
}

pub(super) fn answer(choice: &str) -> String {
    format!(tr!("Answer — {}"), choice)
}

pub(super) fn change(time: &str) -> String {
    format!(tr!("You can change your answer at {}"), time)
}

pub(super) fn waiting(n: u32) -> String {
    format!(tr!("Waiting for confirmations: {n} of 6"), n = n)
}

pub(super) fn confirming(confirmations: u32) -> String {
    format!(
        tr!(
            "The deposit is not confirmed yet: {} of 6. The link and voting will be available after 6 confirmations. This is not a final rejection."
        ),
        confirmations
    )
}

pub(super) fn unresolved(votes: u32) -> String {
    format!(tr!("Votes still being checked: {}"), votes)
}

pub(super) fn inactive(votes: u32) -> String {
    format!(tr!("Inactive votes already counted: {}"), votes)
}

pub(super) fn previous(answer: &str) -> String {
    format!(tr!("Previous answer: {}"), answer)
}

pub(super) fn old_counts(answer: &str) -> String {
    format!(
        tr!(
            "Until the new answer is confirmed, your previous vote “{}” still counts. Public votes can link these nodes."
        ),
        answer
    )
}

pub(super) fn wait_to_change(answer: &str) -> String {
    format!(
        tr!(
            "Your previous answer “{}” still counts. Wait until you can change it. The new choice was not sent."
        ),
        answer
    )
}

pub(super) fn peers_required(announce: u8, echo: u8) -> String {
    format!(
        tr!(
            "Signing requires at least 3 announcement peers and 2 confirmation peers. Currently available: {} and {}. The vote was not signed or sent."
        ),
        announce, echo
    )
}

pub(super) fn weights(first: u32, second: u32, total: u32) -> String {
    format!(
        tr!("Both nodes will vote the same way. Their weights add up: {} + {} = {}."),
        first, second, total
    )
}

pub(super) fn after_signing(answer: &str) -> String {
    format!(
        tr!(
            "The vote will go to the network. Both nodes will vote “{}”. The vote counts after confirmation. A sent vote cannot be cancelled. You can change your answer after at least an hour."
        ),
        answer
    )
}

pub(super) fn your_answer(choice: &str) -> String {
    format!(tr!("Your answer — {}"), choice)
}

pub(super) fn confirmed(confirmations: u32) -> String {
    let count = crate::text::plural_in(
        confirmations,
        tr!("{} confirmation"),
        tr!("{} confirmations"),
    );
    format!(tr!("Confirmed · {} (6 needed)"), count)
}

pub(super) fn last_update(date: &str) -> String {
    format!(tr!("Last updated: {}"), date)
}

pub(super) fn change_short(time: &str) -> String {
    format!(tr!("You can change it at {}"), time)
}
