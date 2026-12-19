pub(super) const DEPOSIT_PLUS_FEE: &str = tr!("1 DASH + network fee");
pub(super) const DEPOSIT_AMOUNT: &str = tr!("1 DASH deposit");
pub(super) const NAME_IN_PROGRESS: &str = tr!("A proposal with this name is already in progress");
pub(super) const REMOTE_CONSENT_REQUIRED: &str =
    tr!("A remote RPC host requires HTTPS and explicit consent");
pub(super) const REUSE_SIGNED_BYTES: &str = tr!(
    "After signing, the deposit transaction and object are saved. Retries reuse the same bytes."
);
pub(super) const REORG_WARNING: &str = tr!(
    "Announcement requires 6 confirmations. A reorganization can reduce the count. The object is not signed again."
);
pub(super) const AUTHENTICATION: &str = tr!("Authentication");
pub(super) const AUTHENTICATION_FAILED: &str = tr!("Authentication failed");
pub(super) const AUTOMATIC_SELECTION: &str = tr!("Automatic selection");
pub(super) const BACK_TO_BUDGET: &str = tr!("Back to budget");
pub(super) const BEFORE_SIGNING: &str = tr!("Before signing");
pub(super) const FEATURE_OFF_DETAIL: &str = tr!(
    "Budget proposal creation is currently disabled. Viewing and voting are available if enabled."
);
pub(super) const MAINNET_DETAIL: &str = tr!(
    "Budget proposals cannot be created on mainnet yet. Viewing and voting are enabled separately."
);
pub(super) const CANCEL_NEW_DEPOSIT: &str =
    tr!("Cancel returns to the previous proposal status without spending anything.");
pub(super) const CHANGE_ADDRESS: &str = tr!("Change address");
pub(super) const CHANGE_COIN_SELECTION: &str = tr!("Change coin selection");
pub(super) const CHANGE_RULE: &str =
    tr!("Change goes to at most one P2PKH address in your wallet. Dust goes to the fee.");
pub(super) const CHECK_RPC_BEFORE_SENDING: &str = tr!(
    "Check the connection before sending via RPC. Passwords and cookies are hidden after saving."
);
pub(super) const CHECKING_CONNECTION: &str = tr!("Checking connection…");
pub(super) const PAYMENT_COUNT_RANGE: &str = tr!("Choose 1 to 12 payments");
pub(super) const COINS_FOR_THE_DEPOSIT: &str = tr!("Coins for the deposit");
pub(super) const RPC_MISSING_DEPOSIT: &str = tr!("Collateral transaction not found on node");
pub(super) const CONFIGURE_RPC: &str = tr!("Configure RPC");
pub(super) const UNKNOWN_CONFIRMATIONS: &str = tr!("Confirmations unknown. Waiting for sync");
pub(super) const MEMPOOL_CONFIRMATIONS: &str = tr!("Confirmations: 0 of 6 (mempool)");
pub(super) fn confirmations(a: impl std::fmt::Display) -> String {
    format!(tr!("Confirmations: {} of 6"), a)
}
pub(super) const CONFIRMED_BY_THE_NETWORK: &str = tr!("Confirmed by the network");
pub(super) const CONNECT_TO_A_CORE_NODE: &str = tr!("Connect to a Core node");
pub(super) const CONNECTED_CORE_NODE_RPC: &str = tr!("Connected Core node (RPC)");
pub(super) const CONNECTION_TIMED_OUT: &str = tr!("Connection timed out");
pub(super) const CONNECTION_VERIFIED: &str = tr!("Connection verified");
pub(super) const COOKIE_FILE: &str = tr!("Cookie file");
pub(super) const READ_UNAVAILABLE: &str = tr!("Could not read the Core budget");
pub(super) const READ_UNAVAILABLE_DETAIL: &str = tr!(
    "Could not read the budget. Check your connection and try again. This is not a permanent failure."
);
pub(super) const CREATE_NEW_PROPOSAL: &str = tr!("Create new proposal");
pub(super) const CREATE_PROPOSAL: &str = tr!("Create proposal");
pub(super) const DATE_AND_BUDGET_WARNING: &str = tr!(
    "Dates are estimates. Reaching the vote threshold does not guarantee payment. The network pays if funds are available."
);
pub(super) const DEPOSIT_AND_SUBMISSION: &str = tr!("Deposit and submission");
pub(super) const DEPOSIT_FAILED: &str = tr!("Deposit failed");
pub(super) const DEPOSIT_NOT_SENT: &str = tr!("Deposit not sent");
pub(super) const DEPOSIT_TRANSACTION: &str = tr!("Deposit transaction");
pub(super) const ELIGIBLE_COINS: &str = tr!("Eligible coins");
pub(super) const PASSWORD_INSTRUCTIONS: &str = tr!(
    "Enter your password to sign the 1 DASH deposit transaction and proposal object. Your password is not saved."
);
pub(super) const EXPIRED: &str = tr!("Proposal expired");
pub(super) const COOKIE_PRIVACY: &str =
    tr!("File path. The file contents are never stored in the database or displayed.");
pub(super) const FIRST_PAYMENT: &str = tr!("First payment");
pub(super) fn first_block(a: impl std::fmt::Display, b: impl std::fmt::Display) -> String {
    format!(tr!("First payment: superblock #{}, ≈ {}"), a, b)
}
pub(super) fn found(a: impl std::fmt::Display) -> String {
    format!(tr!("Found {}"), a)
}
pub(super) const REMOTE_CONSENT: &str =
    tr!("I agree to connect to this remote RPC node over HTTPS");
pub(super) const INVALID_NODE_RESPONSE: &str = tr!("Invalid node response");
pub(super) const WRONG_PAYMENT_ADDRESS: &str = tr!("Invalid payment address for testnet");
pub(super) const LINK: &str = tr!("Link");
pub(super) const MY_PROPOSALS: &str = tr!("My proposals");
pub(super) const MY_VOTES: &str = tr!("My votes");
pub(super) fn estimated_fee(a: impl std::fmt::Display) -> String {
    format!(tr!("Network fee ≈ {}"), a)
}
pub(super) const NEW_PROPOSAL: &str = tr!("New proposal");
pub(super) const NEW_DEPOSIT_TITLE: &str = tr!("New proposal with a new 1 DASH deposit");
pub(super) const NO_P2P_PEERS_AVAILABLE: &str = tr!("No P2P peers available");
pub(super) const NO_ELIGIBLE_COINS: &str = tr!("No eligible coins");
pub(super) const NO_OWN_PROPOSALS: &str = tr!("No proposals of your own yet");
pub(super) const INVALID_URL: &str = tr!("No spaces. Start the link with https:// or http://");
pub(super) const NODE_ACCEPTED_THE_OBJECT: &str = tr!("Node accepted the object");
pub(super) const NODE_IS_NOT_SYNCED: &str = tr!("Node is not synced");
pub(super) const NODE_REJECTED_THE_OBJECT: &str = tr!("Node rejected the object");
pub(super) const NODE_UNAVAILABLE: &str = tr!("Node unavailable");
pub(super) const HISTORY_RETAINED: &str =
    tr!("Nothing has been sent or signed. The previous failed attempt stays in your history.");
pub(super) const OBJECT: &str = tr!("Object");
pub(super) const OPEN_EXISTING_PROPOSAL: &str = tr!("Open existing proposal");
pub(super) const P2P: &str = tr!("P2P");
pub(super) const P2P_DEFAULT: &str = tr!("P2P (default)");
pub(super) const AUTO_EXPLAINED: &str =
    tr!("P2P first. Use RPC if peers are unavailable or time out and the node is verified.");
pub(super) const TRANSPORT_EXPLAINED: &str = tr!(
    "P2P is the primary route. RPC is an optional backup via a connected Core node. It does not replace peer delivery or confirm publication on the network."
);
pub(super) const PAYMENT_ADDRESS: &str = tr!("Payment address");
pub(super) const PAYMENT_AMOUNT: &str = tr!("Payment amount");
pub(super) const PAYMENT_WINDOW: &str = tr!("Payment window");
pub(super) const PLAN_EXPIRED: &str = tr!("Plan expired");
pub(super) const PREVIEW_OUT_OF_DATE: &str = tr!("Preview out of date");
pub(super) const FEATURE_OFF: &str = tr!("Proposal creation is disabled");
pub(super) const MAINNET_OFF: &str = tr!("Proposal creation is unavailable on mainnet");
pub(super) const PROPOSAL_DEPOSIT: &str = tr!("Proposal deposit");
pub(super) const OBJECT_DETAILS: &str = tr!("Proposal object and exact JSON / hex");
pub(super) const PROPOSAL_PARAMETERS: &str = tr!("Proposal parameters");
pub(super) const PROPOSAL_PREVIEW: &str = tr!("Proposal preview");
pub(super) const PROPOSAL_STATUS: &str = tr!("Proposal status");
pub(super) const RPC: &str = tr!("RPC");
pub(super) const RPC_URL: &str = tr!("RPC URL");
pub(super) const RPC_IS_NOT_CONFIGURED: &str = tr!("RPC is not configured");
pub(super) const READY_TO_SEND: &str = tr!("Ready to send");
pub(super) const RETRY_SENDING: &str = tr!("Retry sending");
pub(super) const COIN_PICKER: &str = tr!("Select coins for the deposit");
pub(super) const SELECT_COINS_MANUALLY: &str = tr!("Select coins manually");
pub(super) const SELECT_COINS_HELP: &str = tr!(
    "Select your UTXOs for the 1 DASH deposit. Coins are not reserved until signing and sending."
);
pub(super) const SELECTED: &str = tr!("Selected");
pub(super) const INPUT_PRIVACY: &str = tr!(
    "Selected inputs are visible on the network and can link addresses. Protected and ineligible UTXOs are excluded."
);
pub(super) const RPC_EXPLAINED: &str =
    tr!("Send the object through your configured and verified Core node with authentication.");
pub(super) const P2P_EXPLAINED: &str =
    tr!("Send to peers. Independent confirmation and publication use P2P.");
pub(super) const SEND_VIA: &str = tr!("Send via");
pub(super) const SENT_BUT_UNCONFIRMED: &str = tr!("Sent but unconfirmed");
pub(super) const SIGN_AND_SEND_PROPOSAL: &str = tr!("Sign and send proposal");
pub(super) const SUBMISSION: &str = tr!("Submission");
pub(super) const EXPIRED_HELP: &str = tr!("Submission is blocked after expiry");
pub(super) const SUBMISSION_OUTCOME_UNKNOWN: &str = tr!("Submission outcome unknown");
pub(super) fn superblock(a: impl std::fmt::Display) -> String {
    format!(tr!("Next superblock ≈ {}"), a)
}
pub(super) const TEST_CONNECTION: &str = tr!("Test connection");
pub(super) const DEPOSIT_WARNING: &str = tr!(
    "The 1 DASH deposit is not refunded after it is sent and confirmed. Nothing has been sent yet."
);
pub(super) const CONFIRMATION_REQUIRED: &str =
    tr!("The 1 DASH deposit is only spent after you confirm.");
pub(super) const PAID_NOT_CONFIRMED: &str = tr!(
    "The 1 DASH is non-refundable, but the network has not yet confirmed the proposal. Check the status or resend the same object. No new deposit is required."
);
pub(super) const DEPOSIT_PAID: &str =
    tr!("The 1 DASH proposal deposit is confirmed and cannot be refunded.");
pub(super) const EXPIRED_PAID: &str =
    tr!("The confirmed 1 DASH deposit is non-refundable. The object will not be sent.");
pub(super) const DEPOSIT_CONFIRMED: &str = tr!(
    "The deposit is confirmed (6 of 6). The 1 DASH is non-refundable. Sending the proposal. If this fails, we retry the same object without a new deposit."
);
pub(super) const DEPOSIT_FAILED_DETAIL: &str = tr!(
    "The deposit transaction failed. The 1 DASH was neither paid nor burned. Submission is blocked. No new deposit is created automatically."
);
pub(super) fn deposit_confirmations(a: impl std::fmt::Display) -> String {
    format!(
        tr!(
            "The deposit transaction has {} of 6 confirmations. This transaction spent 1 DASH. After 6 confirmations the deposit is final and non-refundable. The proposal has not been sent yet."
        ),
        a
    )
}
pub(super) const DEPOSIT_UNSENT_DETAIL: &str = tr!(
    "The deposit transaction is signed but has not been sent. The 1 DASH has not been spent. Retrying sends the same transaction without a new deposit."
);
pub(super) const DEPOSIT_REPLACED: &str = tr!("The deposit transaction was replaced");
pub(super) const THE_FEE_CHANGED: &str = tr!("The fee changed");
pub(super) const PUBLIC_IN_LIST: &str = tr!(
    "The network confirmed the proposal. It is now in DAO › Budget. The 1 DASH cannot be refunded. Payment depends on the budget and vote. Reaching the threshold does not guarantee payment."
);
pub(super) const CONDITIONAL_PAYMENTS: &str =
    tr!("The network pays if funds are available. The amount is not guaranteed.");
pub(super) const RPC_AWAITING_ECHO: &str = tr!(
    "The node accepted the object. Waiting for network confirmation. The 1 DASH proposal deposit is confirmed and non-refundable. Node acceptance does not confirm publication."
);
pub(super) const RPC_ECHO_REQUIRED: &str = tr!(
    "The node response does not replace peer delivery. Publication requires a P2P session and at least 2 independent confirmations."
);
pub(super) const NEW_DEPOSIT_HELP: &str = tr!(
    "The old proposal is not retried. Its object and deposit transaction are not reused. A new deposit is never created automatically."
);
pub(super) const EXACT_FEE_ON_REVIEW: &str = tr!("The preview shows the exact fee and change.");
pub(super) const PUBLIC_DATA_WARNING: &str =
    tr!("The proposal and its data are public. You connect directly from your IP address.");
pub(super) const EXPIRED_UNSENT: &str = tr!(
    "The proposal expired before submission. The deposit was not sent and the 1 DASH was not spent."
);
pub(super) const STALE_COIN: &str = tr!("The selected input is no longer available");
pub(super) const TO_SIGN: &str = tr!("To sign");
pub(super) const TRANSPORT_AND_RPC: &str = tr!("Transport and RPC");
pub(super) const UNKNOWN_MAY_HAVE_BEEN_SPENT: &str = tr!("Unknown: may have been spent");
pub(super) const UNSUPPORTED_CORE_VERSION: &str = tr!("Unsupported Core version");
pub(super) const UP_TO_40_CHARACTERS: &str = tr!("Up to 40 characters");
pub(super) const WAITING_FOR_CONFIRMATIONS: &str = tr!("Waiting for confirmations");
pub(super) const WALLET_IS_NOT_SYNCED: &str = tr!("Wallet is not synced");
pub(super) const WRONG_NETWORK: &str = tr!("Wrong network");
pub(super) const NO_ELIGIBLE_COINS_HELP: &str = tr!(
    "You need mature UTXOs of your own, excluding protected collateral, CoinJoin and reserved coins. Fund the wallet or use automatic selection."
);
pub(super) fn need_funds(a: impl std::fmt::Display, b: impl std::fmt::Display) -> String {
    format!(
        tr!(
            "You need {} (1 DASH deposit + network fee). Available: {}. Signing and sending are unavailable."
        ),
        a, b
    )
}
pub(super) fn need_selected(a: impl std::fmt::Display, b: impl std::fmt::Display) -> String {
    format!(
        tr!("You need {} (1 DASH deposit + network fee). Selected: {}. Select more inputs."),
        a, b
    )
}
pub(super) const NO_OWN_PROPOSALS_HELP: &str = tr!(
    "Your proposals will appear here with their 1 DASH deposit, submission, confirmation and history."
);
pub(super) const RPCUSER_PASSWORD: &str = tr!("rpcuser / password");
pub(super) const REFRESH_PREVIEW: &str = tr!("Refresh preview");
pub(super) const RETURN_TO_FORM: &str = tr!("Return to form");
pub(super) const EXPIRED_HELP_TEXT: &str = tr!(
    "The chain height or first payment window changed. Return to the form to check dates and payment count before signing."
);
pub(super) const STALE_HELP_TEXT: &str = tr!(
    "The chain height, wallet, plan, payment window or selected coins changed. Refresh the preview before signing."
);
pub(super) fn payment_window(start: &str, end: &str) -> String {
    format!(
        tr!("Payment window: ≈ {} — ≈ {} · estimate of 157.2 s/block"),
        start, end
    )
}
pub(super) const DRAFT_NOTICE: &str = tr!("The draft is saved until signing");
pub(super) const NODE_RESPONSE_HELP: &str = tr!(
    "The node rejected the credentials (401/403). Check your cookie file or RPC username and password. Secrets are never shown or logged."
);
pub(super) const RPC_TIMEOUT_HELP: &str = tr!(
    "The object may have been accepted. Wait between retries and reuse the saved object without rebuilding it. No new signature or deposit is needed."
);
pub(super) const STALE_COIN_HELP: &str = tr!(
    "A selected input changed or was spent. Select coins again. Inputs are never replaced automatically."
);
pub(super) const NEW_DEPOSIT_REQUIRED: &str = tr!(
    "A new proposal requires a new 1 DASH deposit. The old deposit is not reused; if confirmed, the 1 DASH is not refunded."
);
pub(super) const DEPOSIT_CONFLICTED_DETAIL: &str = tr!(
    "Another confirmed transaction spends the same coins. The 1 DASH deposit was not paid or burned by this proposal."
);
pub(super) const CURRENT_PAYMENT: &str = tr!("Current payment status");
pub(super) const PAYMENT_CONFLICT: &str = tr!("Deposit: conflicting facts");
pub(super) const HISTORY_CONFLICT_DETAIL: &str =
    tr!("Earlier the deposit was marked as failed. That record stays in history.");
pub(super) const PREVIOUS_FAILURE: &str = tr!("Previous failure");
pub(super) const CONFLICT_READ_ONLY: &str = tr!(
    "Retry, signing and sending are unavailable for this proposal. It stays closed and is not activated or sent automatically; counters and the budget do not change."
);
pub(super) const RECONCILIATION_CONFLICT: &str = tr!(
    "Sending is unavailable: the earlier deposit failure conflicts with the verified chain. Create a new proposal with a new 1 DASH deposit."
);
pub(super) const DEPOSIT_INVALID_DETAIL: &str = tr!(
    "The deposit check failed: the transaction does not match the 1 DASH proposal deposit. The 1 DASH deposit was not paid or burned by this proposal."
);
pub(super) const DEPOSIT_CONFLICTED: &str = tr!("The deposit transaction conflicts");
pub(super) const DEPOSIT_INVALID: &str = tr!("The deposit transaction is invalid");
pub(super) const REMOTE_WARNING: &str = tr!(
    "Remote hosts require HTTPS and explicit consent. Credentials are never sent to a remote host over plain HTTP or without your permission."
);

pub(super) fn block_height(height: u32) -> String {
    format!(
        tr!("Previous failure recorded at height {}"),
        crate::format::count(u64::from(height))
    )
}
pub(super) fn input_count(n: u32) -> String {
    crate::text::plural_in(n, tr!("{} input"), tr!("{} inputs"))
}
pub(super) fn coin_confirmations(n: u32) -> String {
    crate::text::plural_in(n, tr!("{} confirmation"), tr!("{} confirmations"))
}
pub(super) fn breadcrumb() -> String {
    use super::super::strings::say;
    crate::i18n::own(&format!("{} › {}", say(tr!("DAO")), say(tr!("Budget"))))
}
