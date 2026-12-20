//! History tree, entries, origins and branch bookkeeping.

use std::collections::BTreeMap;

use crate::util::{CoreResult, DocumentId, HistoryEntryId, TransactionId};

use super::change::{Change, ChangeSummary, DirtySummary};

/// Origin kind of a committed change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HistoryOriginKind {
    /// Local user interface.
    Ui,
    /// MCP agent / automation.
    Mcp,
    /// File import.
    Import,
    /// Internal system operation.
    #[default]
    System,
    /// Crash recovery.
    Recovery,
}

impl HistoryOriginKind {
    /// Canonical wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            HistoryOriginKind::Ui => "ui",
            HistoryOriginKind::Mcp => "mcp",
            HistoryOriginKind::Import => "import",
            HistoryOriginKind::System => "system",
            HistoryOriginKind::Recovery => "recovery",
        }
    }
}

/// Author/source metadata of a history entry.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct HistoryOrigin {
    /// Origin kind (defaults to system).
    pub kind: HistoryOriginKind,
    /// Principal identifier, if known.
    pub principal_id: Option<String>,
    /// Agent display/name, if known.
    pub agent: Option<String>,
    /// Background task id, if any.
    pub task_id: Option<String>,
    /// Transaction id, if any.
    pub transaction_id: Option<TransactionId>,
    /// Correlation id, if any.
    pub correlation_id: Option<String>,
}

impl HistoryOrigin {
    /// System origin.
    pub fn system() -> Self {
        Self::default()
    }

    /// UI origin.
    pub fn ui() -> Self {
        Self {
            kind: HistoryOriginKind::Ui,
            ..Self::default()
        }
    }

    /// MCP origin.
    pub fn mcp() -> Self {
        Self {
            kind: HistoryOriginKind::Mcp,
            ..Self::default()
        }
    }

    /// Sets the principal id.
    pub fn with_principal(mut self, principal_id: impl Into<String>) -> Self {
        self.principal_id = Some(principal_id.into());
        self
    }

    /// Sets the agent name.
    pub fn with_agent(mut self, agent: impl Into<String>) -> Self {
        self.agent = Some(agent.into());
        self
    }

    /// Sets the task id.
    pub fn with_task(mut self, task_id: impl Into<String>) -> Self {
        self.task_id = Some(task_id.into());
        self
    }

    /// Sets the transaction id.
    pub fn with_transaction(mut self, transaction_id: TransactionId) -> Self {
        self.transaction_id = Some(transaction_id);
        self
    }

    /// Compares identity fields relevant for history coalescing (origin kind + principal).
    pub fn coalesces_with(&self, other: &HistoryOrigin) -> bool {
        self.kind == other.kind && self.principal_id == other.principal_id
    }
}

/// One immutable node in the history tree.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryEntry {
    /// Entry identifier (`undo_<n>`).
    pub id: HistoryEntryId,
    /// Parent entry (`None` = child of the initial state).
    pub parent_id: Option<HistoryEntryId>,
    /// Document identifier.
    pub document_id: DocumentId,
    /// Revision produced by this commit.
    pub revision_after: u64,
    /// Creation timestamp (ms since Unix epoch via `Clock`).
    pub created_at_ms: u64,
    /// Last update timestamp (ms; changes on coalescing).
    pub updated_at_ms: u64,
    /// Human-readable label.
    pub label: String,
    /// Origin metadata.
    pub origin: HistoryOrigin,
    /// Net changes relative to the parent state.
    pub changes: Vec<Change>,
    /// Dirty summary.
    pub dirty: DirtySummary,
    /// `false` only for selection-only entries.
    pub affects_content: bool,
    /// Whether any pixel content changed.
    pub contains_pixel_changes: bool,
    /// Conservative memory estimate in bytes.
    pub memory_bytes: u64,
    /// Optional coalescing key (property/animation slider series).
    pub coalesce_key: Option<String>,
    /// Pinned by `savedState` / checkpoint boundary (cannot be coalesced/evicted first).
    pub pinned_saved: bool,
    /// Short summary.
    pub summary: ChangeSummary,
}

/// Tree of history entries with branching and preferred-child tracking.
#[derive(Clone, Debug, Default)]
pub struct HistoryTree {
    entries: BTreeMap<HistoryEntryId, HistoryEntry>,
    children: BTreeMap<Option<HistoryEntryId>, Vec<HistoryEntryId>>,
    preferred_child: BTreeMap<Option<HistoryEntryId>, HistoryEntryId>,
    current: Option<HistoryEntryId>,
}

impl HistoryTree {
    /// Creates an empty tree at the initial state.
    pub fn new() -> Self {
        Self::default()
    }

    /// All entries in id order.
    pub fn entries(&self) -> &BTreeMap<HistoryEntryId, HistoryEntry> {
        &self.entries
    }

    /// Mutable access to an entry (history engine internal use).
    pub(crate) fn entry_mut(&mut self, id: &HistoryEntryId) -> Option<&mut HistoryEntry> {
        self.entries.get_mut(id)
    }

    /// Entry by id.
    pub fn entry(&self, id: &HistoryEntryId) -> Option<&HistoryEntry> {
        self.entries.get(id)
    }

    /// Current entry (`None` = initial state).
    pub fn current_entry_id(&self) -> Option<&HistoryEntryId> {
        self.current.as_ref()
    }

    /// Current entry.
    pub fn current_entry(&self) -> Option<&HistoryEntry> {
        self.current.as_ref().and_then(|id| self.entries.get(id))
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when the tree has no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Children of `parent` (`None` = entries whose parent is the initial state).
    pub fn children_of(&self, parent: Option<&HistoryEntryId>) -> &[HistoryEntryId] {
        let key = parent.cloned();
        self.children.get(&key).map_or(&[], Vec::as_slice)
    }

    /// Preferred child of `parent`, if any.
    pub fn preferred_child(&self, parent: Option<&HistoryEntryId>) -> Option<&HistoryEntryId> {
        self.preferred_child.get(&parent.cloned())
    }

    /// Latest-created child of `parent` (tie-break by id).
    pub fn latest_child(&self, parent: Option<&HistoryEntryId>) -> Option<&HistoryEntryId> {
        let children = self.children_of(parent);
        children
            .iter()
            .filter_map(|id| self.entries.get(id).map(|entry| (id, entry)))
            .max_by_key(|(id, entry)| (entry.created_at_ms, entry.revision_after, (*id).clone()))
            .map(|(id, _)| id)
    }

    /// Redo target from the current node: preferred child, otherwise latest child.
    pub fn redo_target(&self) -> Option<&HistoryEntryId> {
        let parent = self.current.clone();
        self.preferred_child(parent.as_ref())
            .or_else(|| self.latest_child(parent.as_ref()))
    }

    /// Inserts a new entry as a child of its `parent_id` and makes it current.
    pub(crate) fn insert(&mut self, entry: HistoryEntry) -> CoreResult<()> {
        use crate::util::{CoreError, ErrorCode};
        if self.entries.contains_key(&entry.id) {
            return Err(CoreError::new(
                ErrorCode::Conflict,
                format!("History entry {} already exists", entry.id),
            ));
        }
        let id = entry.id.clone();
        let parent = entry.parent_id.clone();
        if let Some(parent_id) = &parent {
            if !self.entries.contains_key(parent_id) {
                return Err(CoreError::new(
                    ErrorCode::HistoryStateMismatch,
                    format!("Parent history entry {parent_id} does not exist"),
                ));
            }
        }
        self.entries.insert(id.clone(), entry);
        self.children.entry(parent.clone()).or_default().push(id.clone());
        self.preferred_child.insert(parent, id.clone());
        self.current = Some(id);
        Ok(())
    }

    /// Moves the current pointer (no state change by itself).
    pub(crate) fn set_current(&mut self, current: Option<HistoryEntryId>) {
        self.current = current;
    }

    /// Marks `id` as the preferred child of its parent.
    pub(crate) fn prefer(&mut self, parent: Option<HistoryEntryId>, id: HistoryEntryId) {
        self.preferred_child.insert(parent, id);
    }

    /// Returns `true` if `id` is an ancestor of `current` (or equals current).
    pub fn is_on_current_path(&self, id: &HistoryEntryId) -> bool {
        let mut cursor = self.current.as_ref();
        while let Some(entry_id) = cursor {
            if entry_id == id {
                return true;
            }
            cursor = self
                .entries
                .get(entry_id)
                .and_then(|entry| entry.parent_id.as_ref());
        }
        false
    }

    /// Path from root to current (entries do not include the initial state).
    pub fn current_path(&self) -> Vec<HistoryEntryId> {
        let mut path = Vec::new();
        let mut cursor = self.current.clone();
        while let Some(id) = cursor {
            path.push(id.clone());
            cursor = self.entries.get(&id).and_then(|entry| entry.parent_id.clone());
        }
        path.reverse();
        path
    }

    /// Current undo depth (number of entries on the active path).
    pub fn current_depth(&self) -> usize {
        self.current_path().len()
    }

    /// Number of leaf branches (excluding the active path leaf). A tree with no
    /// entries has zero branches; each leaf off the current path counts as one.
    pub fn inactive_branch_count(&self) -> usize {
        let mut leaves = 0usize;
        for id in self.entries.keys() {
            if self.children_of(Some(id)).is_empty() && !self.is_on_current_path(id) {
                leaves += 1;
            }
        }
        leaves
    }

    /// Total number of branch leaves in the tree (excluding empty tree).
    pub fn branch_leaf_count(&self) -> usize {
        self.entries
            .keys()
            .filter(|id| self.children_of(Some(id)).is_empty())
            .count()
    }

    /// Checks tree invariants (used by tests/diagnostics).
    pub fn validate(&self) -> bool {
        if let Some(current) = &self.current {
            if !self.entries.contains_key(current) {
                return false;
            }
        }
        for (parent, children) in &self.children {
            if let Some(parent_id) = parent {
                if !self.entries.contains_key(parent_id) {
                    return false;
                }
            }
            for child in children {
                let Some(entry) = self.entries.get(child) else {
                    return false;
                };
                if &entry.parent_id != parent {
                    return false;
                }
            }
        }
        for (id, entry) in &self.entries {
            let parent_children = self.children_of(entry.parent_id.as_ref());
            if !parent_children.contains(id) {
                return false;
            }
            // Every node must be reachable from a root (no cycles/orphans).
            let mut cursor = Some(id.clone());
            let mut steps = 0usize;
            while let Some(cursor_id) = cursor {
                if steps > self.entries.len() {
                    return false;
                }
                cursor = self
                    .entries
                    .get(&cursor_id)
                    .and_then(|entry| entry.parent_id.clone());
                steps += 1;
            }
        }
        true
    }

    /// Removes a leaf entry. Returns the removed entry, or `None` if absent or not a leaf.
    pub(crate) fn remove_leaf(&mut self, id: &HistoryEntryId) -> Option<HistoryEntry> {
        if !self.children_of(Some(id)).is_empty() {
            return None;
        }
        if self.current.as_ref() == Some(id) {
            return None;
        }
        let entry = self.entries.remove(id)?;
        let parent = entry.parent_id.clone();
        if let Some(children) = self.children.get_mut(&parent) {
            children.retain(|child| child != id);
        }
        if self.preferred_child.get(&parent) == Some(id) {
            self.preferred_child.remove(&parent);
            if let Some(latest) = self.latest_child(parent.as_ref()).cloned() {
                self.preferred_child.insert(parent, latest);
            }
        }
        self.children.remove(&Some(id.clone()));
        Some(entry)
    }

    /// Removes a root entry during compaction; all its children become roots.
    pub(crate) fn remove_root_cut(&mut self, id: &HistoryEntryId) -> Option<HistoryEntry> {
        let entry = self.entries.remove(id)?;
        if entry.parent_id.is_some() {
            self.entries.insert(id.clone(), entry);
            return None;
        }
        if let Some(children) = self.children.get_mut(&None) {
            children.retain(|child| child != id);
        }
        let kids = self.children.remove(&Some(id.clone())).unwrap_or_default();
        for kid in kids {
            if let Some(child) = self.entries.get_mut(&kid) {
                child.parent_id = None;
            }
            self.children.entry(None).or_default().push(kid);
        }
        self.preferred_child.remove(&Some(id.clone()));
        if self.preferred_child.get(&None) == Some(id) {
            self.preferred_child.remove(&None);
            if let Some(latest) = self.latest_child(None).cloned() {
                self.preferred_child.insert(None, latest);
            }
        }
        Some(entry)
    }
}
