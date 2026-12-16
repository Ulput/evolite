//! The backup file — what the interface and the core say of it. The file itself and
//! its rules are `evolite_local::backup`'s.

/// What a backup file's name ends with.
pub const EXTENSION: &str = "evbackup";

/// The sections a restore merges, in the order it merges them (R-10: the order a «restored in
/// part» names).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Notes,
    AddressBook,
    ContactNames,
    HiddenRequests,
    ConnectedApps,
    /// The journals: Platform's history, top-ups, name claims, the pool's, contacts' addresses.
    Journals,
    Tokens,
    /// The collections added by id and the issuers whose pictures are shown.
    Collections,
}

/// What a restore took from the file, by section: counts only (UC-2).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Restored {
    /// Notes the wallet did not have.
    pub notes: usize,
    /// Notes the file had changed later than here.
    pub notes_newer: usize,
    /// Notes both had, kept as they are here.
    pub notes_kept: usize,
    pub addresses: usize,
    pub contact_names: usize,
    pub hidden_requests: usize,
    pub apps: usize,
    /// Lines of the journals the wallet did not have (history, top-ups, name claims, the pool's
    /// operations, contacts' paid addresses).
    pub records: usize,
    /// Tokens added by hand.
    pub tokens: usize,
    /// Collections added by id and issuers whose pictures are shown, new here.
    pub collections: usize,
    /// The wallet's settings the file holds, as the interface gave them when it was saved
    /// (JSON): the interface applies them. `None`: the file has none.
    pub settings: Option<String>,
}

/// The wallet's automatic copies, while they are on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoBackup {
    /// The folder they go to, as the system writes it.
    pub folder: String,
    /// When the last one was written (unix seconds).
    pub last_at: Option<crate::Timestamp>,
    /// Why the last try did not write one (UC-5); `None` once one is written.
    pub failed: Option<AutoFailed>,
}

/// Why an automatic copy was not written (UC-5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoFailed {
    /// «the folder is not found» (a removed drive, say).
    FolderNotFound,
    /// «not enough space».
    NoSpace,
    /// «no access to the folder».
    NoAccess,
    /// Anything else: said as the file not written.
    Other,
}

/// Why a backup was not saved or not restored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackupError {
    /// Backup files cannot cross the training profile boundary.
    TrainingUnavailable,
    /// The wallet is locked: the file's key comes from its seed.
    Locked,
    /// «This file is from another wallet» (or the same phrase with another BIP-39 password).
    OtherWallet,
    /// «This file is for {}»: the network it was made on.
    OtherNetwork(String),
    /// «The file was made by a newer evolite. Update the app».
    Newer,
    /// «The file is damaged or changed».
    Damaged,
    /// The file could not be read or written: the io error's kind.
    Io(String),
    /// The sections before `failed` were merged (`done`), `failed` and the rest were not.
    /// A repeat duplicates nothing.
    Partial { done: Restored, failed: Section },
}
