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
    /// Default local agent profile: read, create and edit documents.
    Artist,
    /// Batch export profile: read + export, no document mutations.
    Exporter,
}

impl Profile {
    /// Canonical CLI name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Profile::Viewer => "viewer",
            Profile::Artist => "artist",
            Profile::Exporter => "exporter",
        }
    }

    /// Parses a profile name.
    pub fn parse(input: &str) -> Result<Self, String> {
        match input {
            "viewer" => Ok(Profile::Viewer),
            "artist" => Ok(Profile::Artist),
            "exporter" => Ok(Profile::Exporter),
            other => Err(format!(
                "Unknown MCP profile {other:?}; expected viewer, artist or exporter"
            )),
        }
    }

    /// All profiles in deterministic order.
    pub const fn all() -> [Profile; 3] {
        [Profile::Viewer, Profile::Artist, Profile::Exporter]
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
                Profile::Artist => &[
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
