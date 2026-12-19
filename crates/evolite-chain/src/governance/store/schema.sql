CREATE TABLE meta (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    network TEXT NOT NULL,
    tip_height INTEGER,
    anchor BLOB,
    last_sync_time INTEGER,
    vote_bytes INTEGER NOT NULL DEFAULT 0 CHECK (vote_bytes >= 0),
    vote_count INTEGER NOT NULL DEFAULT 0 CHECK (vote_count >= 0)
) STRICT;

-- The inventory hash alone cannot identify a fee transaction or a signature.
CREATE TABLE objects (
    hash BLOB NOT NULL CHECK (length(hash) = 32),
    digest BLOB PRIMARY KEY CHECK (length(digest) = 32),
    collateral BLOB NOT NULL CHECK (length(collateral) = 32),
    raw BLOB NOT NULL,
    first_seen INTEGER NOT NULL,
    last_seen INTEGER NOT NULL,
    end_epoch INTEGER NOT NULL
) STRICT;
CREATE INDEX objects_by_hash ON objects(hash, collateral);
CREATE INDEX object_expiry ON objects(end_epoch);

CREATE TABLE proofs (
    hash BLOB PRIMARY KEY,
    digest BLOB NOT NULL REFERENCES objects(digest) ON DELETE CASCADE,
    txid BLOB NOT NULL,
    block_hash BLOB NOT NULL,
    height INTEGER NOT NULL,
    vout INTEGER NOT NULL,
    amount INTEGER NOT NULL,
    anchor BLOB NOT NULL,
    checked_at INTEGER NOT NULL
) STRICT;

CREATE TABLE vote_outpoints (
    outpoint BLOB PRIMARY KEY,
    pro_tx_hash BLOB NOT NULL UNIQUE,
    voting_key_id BLOB NOT NULL,
    operator_key BLOB NOT NULL,
    is_evonode INTEGER NOT NULL,
    active INTEGER NOT NULL,
    checked_height INTEGER NOT NULL
) STRICT;

CREATE TABLE votes (
    hash BLOB NOT NULL,
    outpoint BLOB NOT NULL,
    vote_hash BLOB UNIQUE NOT NULL,
    raw BLOB NOT NULL,
    time INTEGER NOT NULL,
    outcome INTEGER NOT NULL CHECK(outcome BETWEEN 0 AND 3),
    state INTEGER NOT NULL,
    received_at INTEGER NOT NULL,
    PRIMARY KEY (hash, outpoint)
) STRICT;
CREATE TRIGGER vote_insert AFTER INSERT ON votes BEGIN
    UPDATE meta SET vote_count = vote_count + 1, vote_bytes = vote_bytes + length(NEW.raw);
END;
CREATE TRIGGER vote_delete AFTER DELETE ON votes BEGIN
    UPDATE meta SET vote_count = vote_count - 1, vote_bytes = vote_bytes - length(OLD.raw);
END;
CREATE TRIGGER vote_update AFTER UPDATE OF raw ON votes BEGIN
    UPDATE meta SET vote_bytes = vote_bytes - length(OLD.raw) + length(NEW.raw);
END;

CREATE TABLE own_votes (
    wallet TEXT NOT NULL,
    hash BLOB NOT NULL,
    outpoint BLOB NOT NULL,
    vote_hash BLOB NOT NULL UNIQUE,
    wire_digest BLOB NOT NULL,
    time INTEGER NOT NULL,
    outcome INTEGER NOT NULL CHECK(outcome BETWEEN 1 AND 3),
    sent_at INTEGER NOT NULL,
    accepted INTEGER NOT NULL DEFAULT 0 CHECK (accepted BETWEEN 0 AND 3),
    confirmed INTEGER NOT NULL DEFAULT 0 CHECK (confirmed BETWEEN 0 AND 2),
    observed INTEGER NOT NULL DEFAULT 0 CHECK (observed IN (0,1)),
    announced BLOB NOT NULL CHECK (length(announced) = 96),
    PRIMARY KEY (wallet, hash, outpoint, sent_at)
) STRICT;
CREATE INDEX own_by_object ON own_votes(hash, outpoint, sent_at);

CREATE TABLE orphans (
    digest BLOB PRIMARY KEY,
    hash BLOB NOT NULL,
    raw BLOB NOT NULL,
    expires_at INTEGER NOT NULL
) STRICT;
CREATE INDEX orphan_expiry ON orphans(expires_at);
CREATE INDEX orphan_parent ON orphans(hash);
CREATE TABLE rejected (digest BLOB PRIMARY KEY, seen_at INTEGER NOT NULL) STRICT;
CREATE INDEX rejected_age ON rejected(seen_at);

CREATE TABLE proposal_drafts (
    wallet TEXT PRIMARY KEY,
    draft_id TEXT NOT NULL,
    fields BLOB NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;
CREATE TABLE own_proposals (
    wallet TEXT NOT NULL,
    hash BLOB NOT NULL,
    name TEXT NOT NULL COLLATE NOCASE,
    fee_txid BLOB NOT NULL UNIQUE,
    object_raw BLOB NOT NULL,
    fee_tx BLOB NOT NULL,
    plan BLOB NOT NULL,
    facts BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    end_epoch INTEGER NOT NULL,
    active INTEGER NOT NULL CHECK (active IN (0,1)),
    disputed INTEGER NOT NULL DEFAULT 0 CHECK (disputed IN (0,1) AND (disputed=0 OR active=0)),
    PRIMARY KEY(wallet, hash)
) STRICT;
CREATE UNIQUE INDEX active_proposal_name ON own_proposals(wallet, name) WHERE active = 1;
CREATE INDEX own_hash ON own_proposals(hash);
CREATE INDEX own_fee ON own_proposals(wallet, fee_txid);
