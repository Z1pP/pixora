//! Opaque prefixed identifiers used across the public API, MCP and storage.
//!
//! IDs are strings of the form `<prefix><suffix>` (for example `doc_01J...`).
//! Suffixes are opaque to clients; the prefix identifies the entity kind.
//! Callers must treat IDs as opaque and must not parse the suffix.

use std::fmt;
use std::str::FromStr;

use super::json::{JsonValue, ToJson};

const MAX_SUFFIX_LEN: usize = 64;

/// Kinds of prefixed identifiers defined by the architecture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum IdKind {
    /// Document (`doc_`).
    Document,
    /// Layer or group (`lyr_`).
    Layer,
    /// Animation frame (`frm_`).
    Frame,
    /// Immutable cel content (`cnt_`).
    Content,
    /// Animation tag (`tag_`).
    Tag,
    /// Palette (`pal_`).
    Palette,
    /// Explicit write transaction (`tx_`).
    Transaction,
    /// Background task (`task_`).
    Task,
    /// Editing context (`ctx_`).
    Context,
    /// Export/preview artifact (`art_`).
    Artifact,
    /// Event subscription (`sub_`).
    Subscription,
    /// Interactive UI tool session (`sess_`).
    Session,
    /// History checkpoint (`chk_`).
    Checkpoint,
    /// Undo/redo history entry (`undo_`).
    HistoryEntry,
    /// Request correlation id (`req_`).
    Request,
    /// History generation / revision epoch (`ep_`).
    HistoryEpoch,
}

impl IdKind {
    /// All identifier kinds.
    pub const ALL: [IdKind; 16] = [
        IdKind::Document,
        IdKind::Layer,
        IdKind::Frame,
        IdKind::Content,
        IdKind::Tag,
        IdKind::Palette,
        IdKind::Transaction,
        IdKind::Task,
        IdKind::Context,
        IdKind::Artifact,
        IdKind::Subscription,
        IdKind::Session,
        IdKind::Checkpoint,
        IdKind::HistoryEntry,
        IdKind::Request,
        IdKind::HistoryEpoch,
    ];

    /// Canonical prefix, including the trailing underscore.
    pub const fn prefix(self) -> &'static str {
        match self {
            IdKind::Document => "doc_",
            IdKind::Layer => "lyr_",
            IdKind::Frame => "frm_",
            IdKind::Content => "cnt_",
            IdKind::Tag => "tag_",
            IdKind::Palette => "pal_",
            IdKind::Transaction => "tx_",
            IdKind::Task => "task_",
            IdKind::Context => "ctx_",
            IdKind::Artifact => "art_",
            IdKind::Subscription => "sub_",
            IdKind::Session => "sess_",
            IdKind::Checkpoint => "chk_",
            IdKind::HistoryEntry => "undo_",
            IdKind::Request => "req_",
            IdKind::HistoryEpoch => "ep_",
        }
    }

    /// Short human-readable kind name for diagnostics.
    pub const fn name(self) -> &'static str {
        match self {
            IdKind::Document => "document",
            IdKind::Layer => "layer",
            IdKind::Frame => "frame",
            IdKind::Content => "content",
            IdKind::Tag => "tag",
            IdKind::Palette => "palette",
            IdKind::Transaction => "transaction",
            IdKind::Task => "task",
            IdKind::Context => "context",
            IdKind::Artifact => "artifact",
            IdKind::Subscription => "subscription",
            IdKind::Session => "session",
            IdKind::Checkpoint => "checkpoint",
            IdKind::HistoryEntry => "history entry",
            IdKind::Request => "request",
            IdKind::HistoryEpoch => "history epoch",
        }
    }
}

/// Returns true when `suffix` is a valid non-empty ID suffix.
fn is_valid_suffix(suffix: &str) -> bool {
    !suffix.is_empty()
        && suffix.len() <= MAX_SUFFIX_LEN
        && suffix.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Error returned when parsing a malformed identifier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdParseError {
    /// The rejected input.
    pub value: String,
    /// Expected identifier kind.
    pub kind: IdKind,
}

impl IdParseError {
    fn new(value: &str, kind: IdKind) -> Self {
        Self {
            value: value.to_string(),
            kind,
        }
    }
}

impl fmt::Display for IdParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "invalid {} id {:?}: expected prefix '{}' followed by 1..={} ASCII alphanumeric or '-' characters",
            self.kind.name(),
            self.value,
            self.kind.prefix(),
            MAX_SUFFIX_LEN
        )
    }
}

impl std::error::Error for IdParseError {}

macro_rules! define_id {
    ($(#[$meta:meta])* $name:ident, $kind:expr) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);

        impl $name {
            /// Identifier kind.
            pub const KIND: IdKind = $kind;
            /// Canonical prefix.
            pub const PREFIX: &'static str = $kind.prefix();

            /// Parses and validates an identifier string.
            pub fn parse(value: &str) -> Result<Self, IdParseError> {
                let Some(suffix) = value.strip_prefix(Self::PREFIX) else {
                    return Err(IdParseError::new(value, Self::KIND));
                };
                if !is_valid_suffix(suffix) {
                    return Err(IdParseError::new(value, Self::KIND));
                }
                Ok(Self(value.to_string()))
            }

            /// Builds an identifier from a suffix.
            pub fn from_suffix(suffix: &str) -> Result<Self, IdParseError> {
                if !is_valid_suffix(suffix) {
                    return Err(IdParseError::new(suffix, Self::KIND));
                }
                let mut value = String::with_capacity(Self::PREFIX.len() + suffix.len());
                value.push_str(Self::PREFIX);
                value.push_str(suffix);
                Ok(Self(value))
            }

            /// Builds an identifier from a suffix produced by an [`IdGenerator`].
            ///
            /// [`IdGenerator`]: crate::ports::IdGenerator
            pub fn from_generated_suffix(suffix: &str) -> Self {
                Self::from_suffix(suffix).unwrap_or_else(|_| {
                    // Never expose an invalid identifier to callers: fall back to a safe suffix.
                    let mut safe: String = suffix
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
                        .take(MAX_SUFFIX_LEN)
                        .collect();
                    if safe.is_empty() {
                        safe.push('0');
                    }
                    let mut value = String::with_capacity(Self::PREFIX.len() + safe.len());
                    value.push_str(Self::PREFIX);
                    value.push_str(&safe);
                    Self(value)
                })
            }

            /// Returns the full identifier string.
            pub fn as_str(&self) -> &str {
                &self.0
            }

            /// Returns the suffix without the kind prefix.
            pub fn suffix(&self) -> &str {
                &self.0[Self::PREFIX.len()..]
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl FromStr for $name {
            type Err = IdParseError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::parse(s)
            }
        }

        impl ToJson for $name {
            fn to_json(&self) -> JsonValue {
                JsonValue::String(self.0.clone())
            }
        }
    };
}

define_id!(
    /// Document identifier (`doc_...`).
    DocumentId,
    IdKind::Document
);
define_id!(
    /// Layer identifier (`lyr_...`).
    LayerId,
    IdKind::Layer
);
define_id!(
    /// Frame identifier (`frm_...`).
    FrameId,
    IdKind::Frame
);
define_id!(
    /// Immutable content identifier (`cnt_...`).
    ContentId,
    IdKind::Content
);
define_id!(
    /// Animation tag identifier (`tag_...`).
    TagId,
    IdKind::Tag
);
define_id!(
    /// Palette identifier (`pal_...`).
    PaletteId,
    IdKind::Palette
);
define_id!(
    /// Explicit transaction identifier (`tx_...`).
    TransactionId,
    IdKind::Transaction
);
define_id!(
    /// Background task identifier (`task_...`).
    TaskId,
    IdKind::Task
);
define_id!(
    /// Editing context identifier (`ctx_...`).
    ContextId,
    IdKind::Context
);
define_id!(
    /// Artifact identifier (`art_...`).
    ArtifactId,
    IdKind::Artifact
);
define_id!(
    /// Subscription identifier (`sub_...`).
    SubscriptionId,
    IdKind::Subscription
);
define_id!(
    /// Interactive UI session identifier (`sess_...`).
    SessionId,
    IdKind::Session
);
define_id!(
    /// History checkpoint identifier (`chk_...`).
    CheckpointId,
    IdKind::Checkpoint
);
define_id!(
    /// History entry identifier (`undo_...`).
    HistoryEntryId,
    IdKind::HistoryEntry
);
define_id!(
    /// Request correlation identifier (`req_...`).
    RequestId,
    IdKind::Request
);
define_id!(
    /// History generation / revision epoch identifier (`ep_...`).
    HistoryEpochId,
    IdKind::HistoryEpoch
);

/// Document selector accepted by API/MCP operations: an explicit ID or the
/// `"active"` alias (resolved by the host and always returned as a real ID).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DocumentSelector {
    /// Convenience alias `"active"`.
    Active,
    /// Explicit document identifier.
    Id(DocumentId),
}

impl DocumentSelector {
    /// Parses `"active"` or a `doc_...` identifier.
    pub fn parse(value: &str) -> Result<Self, IdParseError> {
        if value == "active" {
            Ok(DocumentSelector::Active)
        } else {
            DocumentId::parse(value).map(DocumentSelector::Id)
        }
    }

    /// Resolves the selector against the caller's active document.
    pub fn resolve<'a>(&'a self, active: Option<&'a DocumentId>) -> Option<&'a DocumentId> {
        match self {
            DocumentSelector::Active => active,
            DocumentSelector::Id(id) => Some(id),
        }
    }

    /// Returns the explicit document ID, if this selector is not an alias.
    pub fn as_explicit(&self) -> Option<&DocumentId> {
        match self {
            DocumentSelector::Active => None,
            DocumentSelector::Id(id) => Some(id),
        }
    }
}

impl fmt::Display for DocumentSelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DocumentSelector::Active => f.write_str("active"),
            DocumentSelector::Id(id) => f.write_str(id.as_str()),
        }
    }
}

impl FromStr for DocumentSelector {
    type Err = IdParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl ToJson for DocumentSelector {
    fn to_json(&self) -> JsonValue {
        JsonValue::String(self.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_prefixes_are_unique_and_well_formed() {
        let mut prefixes = std::collections::BTreeSet::new();
        for kind in IdKind::ALL {
            let prefix = kind.prefix();
            assert!(prefix.ends_with('_'), "{prefix}");
            assert!(!prefix.is_empty());
            assert!(prefix.chars().all(|c| c.is_ascii_lowercase() || c == '_'));
            assert!(prefixes.insert(prefix), "duplicate prefix {prefix}");
            assert!(!kind.name().is_empty());
        }
    }

    #[test]
    fn parse_and_display_ids() {
        let doc = DocumentId::parse("doc_01J9Z3K7").unwrap();
        assert_eq!(doc.as_str(), "doc_01J9Z3K7");
        assert_eq!(doc.suffix(), "01J9Z3K7");
        assert_eq!(doc.to_string(), "doc_01J9Z3K7");
        assert_eq!("doc_01J9Z3K7".parse::<DocumentId>().unwrap(), doc);
        assert_eq!(doc.to_json(), JsonValue::String("doc_01J9Z3K7".into()));
        assert_eq!(doc.as_ref(), "doc_01J9Z3K7");

        assert_eq!(LayerId::parse("lyr_ab-1").unwrap().as_str(), "lyr_ab-1");
        assert_eq!(HistoryEntryId::from_suffix("17").unwrap().as_str(), "undo_17");
        assert_eq!(LayerId::PREFIX, "lyr_");
    }

    #[test]
    fn reject_malformed_ids() {
        for bad in [
            "",
            "doc_",
            "doc_ abc",
            "doc_abc def",
            "doc_абв",
            "document_1",
            "DOC_1",
            "lyr_1",
            "doc_1?",
        ] {
            assert!(DocumentId::parse(bad).is_err(), "expected error for {bad:?}");
        }
        let too_long = format!("doc_{}", "a".repeat(MAX_SUFFIX_LEN + 1));
        assert!(DocumentId::parse(&too_long).is_err());
        let max = format!("doc_{}", "a".repeat(MAX_SUFFIX_LEN));
        assert!(DocumentId::parse(&max).is_ok());
        assert_eq!(DocumentId::from_suffix("").unwrap_err().kind, IdKind::Document);
        assert!(DocumentId::parse("lyr_1")
            .unwrap_err()
            .to_string()
            .contains("document"));
    }

    #[test]
    fn generated_suffix_is_sanitized_when_invalid() {
        let id = DocumentId::from_generated_suffix("a b/c");
        assert_eq!(id.as_str(), "doc_abc");
        let empty = DocumentId::from_generated_suffix("");
        assert_eq!(empty.as_str(), "doc_0");
    }

    #[test]
    fn document_selector_alias_and_explicit_ids() {
        let active = DocumentId::parse("doc_active1").unwrap();
        let alias: DocumentSelector = "active".parse().unwrap();
        assert_eq!(alias, DocumentSelector::Active);
        assert_eq!(alias.to_string(), "active");
        assert_eq!(alias.resolve(Some(&active)), Some(&active));
        assert_eq!(alias.resolve(None), None);
        assert_eq!(alias.as_explicit(), None);

        let explicit: DocumentSelector = "doc_01J9Z3K7".parse().unwrap();
        assert_eq!(
            explicit.resolve(None),
            Some(&DocumentId::parse("doc_01J9Z3K7").unwrap())
        );
        assert_eq!(explicit.to_json(), JsonValue::String("doc_01J9Z3K7".into()));
        assert!("active1".parse::<DocumentSelector>().is_err());
        assert!("".parse::<DocumentSelector>().is_err());
    }
}
