//! Adapter configuration, MCP launch profiles and principal derivation.
//!
//! Profiles only ever narrow the Application API's coarse scope set: no MCP
//! profile may receive `lease:revoke` (takeover stays a user/UI action).

use std::collections::BTreeSet;

use pixora_app::{scope, Policy, Principal, PrincipalKind};

/// Launch profile exposed by the `pixora-mcp` CLI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    /// Read-only observer: document queries, previews and resources.
    Viewer,
    /// Legacy default local agent profile name (maps to the `editor` capability).
    Artist,
    /// Editor profile: read, create and edit documents.
    Editor,
    /// Batch export profile: read + export, no document mutations.
    Exporter,
    /// Administrator profile: full editor-scope capability token, kept distinct
    /// from normal profiles for future instance-management operations.
    Admin,
}

impl Profile {
    /// Canonical CLI name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Profile::Viewer => "viewer",
            Profile::Artist => "artist",
            Profile::Editor => "editor",
            Profile::Exporter => "exporter",
            Profile::Admin => "admin",
        }
    }

    /// Attached capability profile name (`artist` is a legacy alias for `editor`).
    pub const fn capability_name(self) -> &'static str {
        match self {
            Profile::Viewer => "viewer",
            Profile::Artist | Profile::Editor => "editor",
            Profile::Exporter => "exporter",
            Profile::Admin => "admin",
        }
    }

    /// Parses a profile name.
    pub fn parse(input: &str) -> Result<Self, String> {
        match input {
            "viewer" => Ok(Profile::Viewer),
            "artist" => Ok(Profile::Artist),
            "editor" => Ok(Profile::Editor),
            "exporter" => Ok(Profile::Exporter),
            "admin" => Ok(Profile::Admin),
            other => Err(format!(
                "Unknown MCP profile {other:?}; expected viewer, editor, exporter or admin (artist is a legacy alias)"
            )),
        }
    }

    /// All canonical profiles in deterministic order.
    pub const fn all() -> [Profile; 4] {
        [
            Profile::Viewer,
            Profile::Editor,
            Profile::Exporter,
            Profile::Admin,
        ]
    }
}

/// Runtime configuration for one embedded MCP server instance.
#[derive(Clone, Debug)]
pub struct ServerConfig {
    /// Selected launch profile.
    pub profile: Profile,
    /// When `true`, scopes are additionally narrowed to read-only.
    pub read_only: bool,
    /// Application policy used for limits, TTLs and confirmation mode.
    pub policy: Policy,
    /// Optional configured workspace root (accepted for CLI compatibility;
    /// file operations arrive in P6).
    pub workspace_root: Option<String>,
    /// Lifetime of an MRTR `requestState` token in milliseconds.
    pub confirmation_state_ttl_ms: u64,
    /// Maximum accepted JSON-RPC line size in bytes (stdio transport).
    pub max_line_bytes: usize,
    /// Maximum number of `resources/list` entries per page.
    pub resource_page_size: usize,
}

/// Default MRTR `requestState` lifetime (two minutes).
pub const DEFAULT_CONFIRMATION_STATE_TTL_MS: u64 = 120_000;
/// Default maximum JSON-RPC line length (1 MiB).
pub const DEFAULT_MAX_LINE_BYTES: usize = 1024 * 1024;

impl ServerConfig {
    /// Creates a default `artist` profile configuration for `policy`.
    pub fn new(policy: Policy) -> Self {
        Self {
            profile: Profile::Artist,
            read_only: false,
            policy,
            workspace_root: None,
            confirmation_state_ttl_ms: DEFAULT_CONFIRMATION_STATE_TTL_MS,
            max_line_bytes: DEFAULT_MAX_LINE_BYTES,
            resource_page_size: 50,
        }
    }

    /// Selects a profile.
    #[must_use]
    pub fn with_profile(mut self, profile: Profile) -> Self {
        self.profile = profile;
        self
    }

    /// Applies the read-only narrowing flag.
    #[must_use]
    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// Sets the configured workspace root label.
    #[must_use]
    pub fn with_workspace_root(mut self, root: Option<String>) -> Self {
        self.workspace_root = root;
        self
    }

    /// Sets the MRTR state TTL (primarily for tests).
    #[must_use]
    pub fn with_confirmation_state_ttl_ms(mut self, ttl_ms: u64) -> Self {
        self.confirmation_state_ttl_ms = ttl_ms;
        self
    }

    /// Sets the maximum accepted line size (primarily for tests).
    #[must_use]
    pub fn with_max_line_bytes(mut self, bytes: usize) -> Self {
        self.max_line_bytes = bytes;
        self
    }

    /// Sets the resource list page size.
    #[must_use]
    pub fn with_resource_page_size(mut self, size: usize) -> Self {
        self.resource_page_size = size.max(1);
        self
    }

    /// Scope set granted to the configured profile (`lease:revoke` is never granted).
    pub fn scopes(&self) -> BTreeSet<String> {
        let names: &[&str] = if self.read_only || self.profile == Profile::Viewer {
            &[scope::DOCUMENTS_READ]
        } else {
            match self.profile {
                Profile::Viewer => &[scope::DOCUMENTS_READ],
                Profile::Artist | Profile::Editor | Profile::Admin => &[
                    scope::DOCUMENTS_READ,
                    scope::DOCUMENTS_CREATE,
                    scope::DOCUMENTS_WRITE,
                    scope::EXPORT,
                ],
                Profile::Exporter => &[scope::DOCUMENTS_READ, scope::EXPORT],
            }
        };
        names.iter().map(|s| (*s).to_string()).collect()
    }

    /// Builds the authenticated MCP principal for this profile.
    pub fn principal(&self) -> Principal {
        let display_suffix = if self.read_only { " (read-only)" } else { "" };
        Principal {
            id: format!("mcp_{}", self.profile.as_str()),
            kind: PrincipalKind::Mcp,
            display_name: Some(format!(
                "pixora-mcp (profile: {}{})",
                self.profile.as_str(),
                display_suffix
            )),
            scopes: self.scopes(),
        }
    }

    /// Effective `tools/list` page size from policy (clamped to `max_tools_page_size`).
    pub fn tools_page_size(&self) -> usize {
        let default = self.policy.mcp.default_tools_page_size as usize;
        let max = self.policy.mcp.max_tools_page_size.max(1) as usize;
        default.clamp(1, max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_map_to_server_side_capabilities_and_minimal_scopes() {
        assert_eq!(Profile::parse("viewer"), Ok(Profile::Viewer));
        assert_eq!(Profile::parse("editor"), Ok(Profile::Editor));
        assert_eq!(Profile::parse("exporter"), Ok(Profile::Exporter));
        assert_eq!(Profile::parse("admin"), Ok(Profile::Admin));
        assert_eq!(Profile::parse("artist"), Ok(Profile::Artist));
        assert!(Profile::parse("wizard").is_err());
        assert_eq!(Profile::Artist.capability_name(), "editor");
        assert_eq!(Profile::Editor.capability_name(), "editor");

        let viewer = ServerConfig::new(Policy::for_tests()).with_profile(Profile::Viewer);
        assert!(viewer.principal().has_scope(scope::DOCUMENTS_READ));
        assert!(!viewer.principal().has_scope(scope::DOCUMENTS_WRITE));
        assert!(!viewer.principal().has_scope(scope::DOCUMENTS_CREATE));

        let editor = ServerConfig::new(Policy::for_tests()).with_profile(Profile::Editor);
        assert!(editor.principal().has_scope(scope::DOCUMENTS_WRITE));
        assert!(editor.principal().has_scope(scope::DOCUMENTS_CREATE));
        assert!(!editor.principal().has_scope(scope::LEASE_REVOKE));
        assert_eq!(editor.principal().id, "mcp_editor");

        let exporter = ServerConfig::new(Policy::for_tests()).with_profile(Profile::Exporter);
        assert!(exporter.principal().has_scope(scope::EXPORT));
        assert!(!exporter.principal().has_scope(scope::DOCUMENTS_WRITE));

        let admin = ServerConfig::new(Policy::for_tests()).with_profile(Profile::Admin);
        assert!(admin.principal().has_scope(scope::DOCUMENTS_WRITE));
        assert!(!admin.principal().has_scope(scope::LEASE_REVOKE));
        assert_eq!(admin.principal().id, "mcp_admin");

        let read_only = ServerConfig::new(Policy::for_tests())
            .with_profile(Profile::Editor)
            .with_read_only(true);
        assert_eq!(
            read_only.scopes(),
            [scope::DOCUMENTS_READ.to_string()].into_iter().collect()
        );
    }
}
