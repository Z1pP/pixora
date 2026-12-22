//! Policy configuration: limits, TTLs, quotas and defaults.
//!
//! Numeric values in this module are **policies**, not performance promises.
//! They are documented defaults from the architecture (`Documentation/Architecture/16_MCP_SECURITY.md`
//! §6, `18_PERFORMANCE_ARCHITECTURE.md`, `13_MCP_ARCHITECTURE.md`) and are
//! expected to be tuned after benchmarks and operational feedback. Services
//! receive `Policy` by value/reference and must never hard-code limits.

use crate::util::{CoreError, CoreResult, JsonValue};

/// MCP confirmation policy modes (see `16_MCP_SECURITY.md` §4.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConfirmationPolicy {
    /// Destructive operations require MRTR/elicitation confirmation.
    Elicitation,
    /// Trusted local profiles may confirm via explicit tool arguments.
    ExplicitArg,
    /// Trusted headless profiles skip confirmations (must be explicit).
    Disabled,
    /// Destructive operations are forbidden.
    Deny,
}

impl ConfirmationPolicy {
    /// Wire name used in configuration and audit records.
    pub const fn as_str(self) -> &'static str {
        match self {
            ConfirmationPolicy::Elicitation => "elicitation",
            ConfirmationPolicy::ExplicitArg => "explicit_arg",
            ConfirmationPolicy::Disabled => "disabled",
            ConfirmationPolicy::Deny => "deny",
        }
    }
}

/// Document, canvas, pagination and I/O size limits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitsPolicy {
    /// Maximum canvas width or height in pixels.
    pub max_canvas_side: u32,
    /// Maximum canvas area in pixels.
    pub max_canvas_pixels: u64,
    /// Maximum number of layers and groups per document.
    pub max_layers: u32,
    /// Maximum number of frames per document.
    pub max_frames: u32,
    /// Maximum number of animation tags per document.
    pub max_tags: u32,
    /// Maximum number of points in a polygon/polyline.
    pub max_polygon_points: u32,
    /// Maximum palette entries (indexed palettes are always <= 256).
    pub max_palette_entries: u32,
    /// Maximum operations in one `apply_operations` plan.
    pub max_plan_operations: u32,
    /// Maximum page size accepted by paginated queries.
    pub max_page_size: u32,
    /// Default page size when the caller does not specify one.
    pub default_page_size: u32,
    /// Maximum length of generic strings accepted from API/MCP.
    pub max_string_len: u32,
    /// Maximum document title length.
    pub max_title_len: u32,
    /// Maximum layer/tag/palette name length.
    pub max_name_len: u32,
    /// Maximum input file size for import (bytes).
    pub max_file_bytes: u64,
    /// Maximum total uncompressed size produced while decoding a file.
    pub max_uncompressed_bytes: u64,
    /// Maximum sprite sheet area in pixels.
    pub max_sprite_sheet_pixels: u64,
    /// Maximum number of frames in animated GIF export.
    pub max_gif_frames: u32,
    /// Maximum size of a resource body served via MCP `resources/read` (bytes).
    pub max_resource_bytes: u64,
    /// Maximum layers included in one MCP layers resource.
    pub max_resource_layers: u32,
    /// Maximum frames included in one MCP timeline resource.
    pub max_resource_frames: u32,
    /// Maximum history entries included in the MCP history resource.
    pub max_resource_history_entries: u32,
}

impl Default for LimitsPolicy {
    fn default() -> Self {
        Self {
            max_canvas_side: 4096,
            max_canvas_pixels: 16_777_216,
            max_layers: 1000,
            max_frames: 2000,
            max_tags: 1000,
            max_polygon_points: 1024,
            max_palette_entries: 256,
            max_plan_operations: 2000,
            max_page_size: 200,
            default_page_size: 50,
            max_string_len: 1024,
            max_title_len: 256,
            max_name_len: 128,
            max_file_bytes: 256 * 1024 * 1024,
            max_uncompressed_bytes: 512 * 1024 * 1024,
            max_sprite_sheet_pixels: 64_000_000,
            max_gif_frames: 2000,
            max_resource_bytes: 4 * 1024 * 1024,
            max_resource_layers: 500,
            max_resource_frames: 500,
            max_resource_history_entries: 20,
        }
    }
}

/// Explicit transaction lease TTL bounds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransactionPolicy {
    /// Minimum TTL a client may request.
    pub min_ttl_ms: u64,
    /// Default TTL when the caller does not specify one.
    pub default_ttl_ms: u64,
    /// Maximum TTL a client may request.
    pub max_ttl_ms: u64,
    /// Maximum total lifetime of a transaction regardless of renewals.
    pub max_lifetime_ms: u64,
    /// Whether each operation in a transaction extends its TTL.
    pub renew_on_use: bool,
    /// Maximum estimated staging bytes allowed in one open transaction.
    pub max_staging_bytes: u64,
    /// Maximum number of recorded mutations allowed in one open transaction.
    pub max_staging_commands: u32,
}

impl Default for TransactionPolicy {
    fn default() -> Self {
        Self {
            min_ttl_ms: 1_000,
            default_ttl_ms: 300_000,
            max_ttl_ms: 3_600_000,
            max_lifetime_ms: 3_600_000,
            renew_on_use: true,
            max_staging_bytes: 64 * 1024 * 1024,
            max_staging_commands: 5_000,
        }
    }
}

/// Undo/redo memory budgets and coalescing windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryPolicy {
    /// Soft cap on history entries per document.
    pub max_entries: u32,
    /// Soft memory budget for history per document (bytes).
    pub soft_bytes: u64,
    /// Hard memory budget for history per document (bytes).
    pub hard_bytes: u64,
    /// Create a checkpoint every N entries.
    pub checkpoint_every: u32,
    /// Default window for coalescing UI commits with the same `coalesce_key`.
    pub coalesce_window_ms: u64,
    /// Maximum duration of one coalesced series.
    pub max_coalesce_duration_ms: u64,
    /// Keep the path from current to the saved node during compaction when possible.
    pub retain_saved_path: bool,
    /// Maximum entries retained in inactive (non-current) branches.
    pub max_branch_entries: u32,
}

impl Default for HistoryPolicy {
    fn default() -> Self {
        Self {
            max_entries: 500,
            soft_bytes: 128 * 1024 * 1024,
            hard_bytes: 256 * 1024 * 1024,
            checkpoint_every: 50,
            coalesce_window_ms: 800,
            max_coalesce_duration_ms: 5_000,
            retain_saved_path: true,
            max_branch_entries: 250,
        }
    }
}

/// Render cache byte budgets (separate from pixel/history memory).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachePolicy {
    /// Scene tile cache budget in bytes (LRU).
    pub scene_tile_bytes: u64,
    /// Preview/staged tile cache budget in bytes (ephemeral).
    pub preview_tile_bytes: u64,
}

impl Default for CachePolicy {
    fn default() -> Self {
        Self {
            scene_tile_bytes: 16 * 1024 * 1024,
            preview_tile_bytes: 4 * 1024 * 1024,
        }
    }
}

/// Preview render limits (`get_document_preview` and preview resource).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewPolicy {
    /// Minimum accepted `max_width`/`max_height` request.
    pub min_side: u32,
    /// Default maximum output side in pixels.
    pub default_max_side: u32,
    /// Upper bound for caller-provided `max_width`/`max_height`.
    pub max_side_limit: u32,
    /// Maximum PNG preview size in bytes.
    pub max_bytes: u64,
    /// Maximum total onion-skin ghost frames.
    pub max_onion_ghosts: u32,
    /// Maximum frames in a spritesheet preview.
    pub max_sheet_frames: u32,
    /// Maximum area of a spritesheet preview in pixels.
    pub sheet_max_pixels: u64,
}

impl Default for PreviewPolicy {
    fn default() -> Self {
        Self {
            min_side: 64,
            default_max_side: 1024,
            max_side_limit: 4096,
            max_bytes: 2 * 1024 * 1024,
            max_onion_ghosts: 8,
            max_sheet_frames: 64,
            sheet_max_pixels: 16_777_216,
        }
    }
}

/// AI Context API limits: revision ledger, token budgets, delta and visual caps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiContextPolicy {
    /// Maximum retained committed revision records per history engine.
    pub max_revision_history: u32,
    /// Maximum estimated structural bytes retained in the revision ledger.
    pub max_revision_history_bytes: u64,
    /// Default context snapshot token budget.
    pub default_token_budget: u32,
    /// Minimum accepted context snapshot token budget.
    pub min_token_budget: u32,
    /// Maximum accepted context snapshot token budget.
    pub max_token_budget: u32,
    /// Maximum history entries returned in a context snapshot (`detail=full`).
    pub max_history_entries: u32,
    /// Maximum palette entries returned in a context snapshot (`detail=full`).
    pub max_palette_entries: u32,
    /// Default global change quota for `get_document_changes`.
    pub default_delta_max_changes: u32,
    /// Maximum accepted global change quota for `get_document_changes`.
    pub max_delta_max_changes: u32,
    /// Maximum palette entry changes reported per palette in a delta.
    pub max_palette_entry_changes: u32,
    /// Default maximum colors reported by `inspect_region`.
    pub default_region_colors: u32,
    /// Maximum colors accepted by `inspect_region`.
    pub max_region_colors: u32,
    /// Maximum pixels rendered/analyzed by `inspect_region`.
    pub max_region_pixels: u64,
    /// Maximum pixels rendered/compared by `get_image_diff`.
    pub max_diff_pixels: u64,
    /// Default maximum changed regions reported by `get_image_diff`.
    pub default_max_changed_regions: u32,
    /// Maximum changed regions accepted/reported by `get_image_diff`.
    pub max_changed_regions: u32,
}

impl Default for AiContextPolicy {
    fn default() -> Self {
        Self {
            max_revision_history: 32,
            max_revision_history_bytes: 64 * 1024 * 1024,
            default_token_budget: 2000,
            min_token_budget: 256,
            max_token_budget: 16_000,
            max_history_entries: 20,
            max_palette_entries: 256,
            default_delta_max_changes: 200,
            max_delta_max_changes: 1000,
            max_palette_entry_changes: 32,
            default_region_colors: 64,
            max_region_colors: 256,
            max_region_pixels: 4_194_304,
            max_diff_pixels: 4_194_304,
            default_max_changed_regions: 16,
            max_changed_regions: 64,
        }
    }
}

/// Editing context retention limits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextPolicy {
    /// Time-to-live of an unused editing context.
    pub ttl_ms: u64,
    /// Maximum contexts per principal per document.
    pub max_per_document: u32,
}

impl Default for ContextPolicy {
    fn default() -> Self {
        Self {
            ttl_ms: 86_400_000,
            max_per_document: 16,
        }
    }
}

/// Background task retention and concurrency policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskPolicy {
    /// Time-to-live of a finished task record.
    pub ttl_ms: u64,
    /// Suggested polling interval for MCP Tasks clients.
    pub default_poll_interval_ms: u64,
    /// Maximum active tasks per principal.
    pub max_active_per_principal: u32,
}

impl Default for TaskPolicy {
    fn default() -> Self {
        Self {
            ttl_ms: 3_600_000,
            default_poll_interval_ms: 1_000,
            max_active_per_principal: 4,
        }
    }
}

/// Artifact store limits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactPolicy {
    /// Time-to-live of an artifact.
    pub ttl_ms: u64,
    /// Maximum total artifact storage in bytes.
    pub max_total_bytes: u64,
}

impl Default for ArtifactPolicy {
    fn default() -> Self {
        Self {
            ttl_ms: 86_400_000,
            max_total_bytes: 256 * 1024 * 1024,
        }
    }
}

/// Idempotency key retention policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdempotencyPolicy {
    /// How long a stored result can be replayed for the same key.
    pub window_ms: u64,
    /// Maximum number of stored idempotency records.
    pub max_entries: u32,
}

impl Default for IdempotencyPolicy {
    fn default() -> Self {
        Self {
            window_ms: 3_600_000,
            max_entries: 10_000,
        }
    }
}

/// Rate limit budgets (per principal).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RateLimitPolicy {
    /// General requests per second.
    pub requests_per_second: u32,
    /// Mutating operations per minute.
    pub mutations_per_minute: u32,
    /// Export operations per minute.
    pub exports_per_minute: u32,
    /// Preview requests per minute.
    pub previews_per_minute: u32,
}

impl Default for RateLimitPolicy {
    fn default() -> Self {
        Self {
            requests_per_second: 60,
            mutations_per_minute: 120,
            exports_per_minute: 10,
            previews_per_minute: 60,
        }
    }
}

/// MCP adapter protocol and policy defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpPolicy {
    /// Confirmation mode for destructive operations.
    pub confirmation_policy: ConfirmationPolicy,
    /// Maximum concurrent in-flight MCP requests per client.
    pub max_inflight_requests: u32,
    /// Maximum concurrent `subscriptions/listen` streams per client.
    pub max_subscriptions: u32,
    /// Maximum resource URIs in one subscription filter.
    pub max_subscription_uris: u32,
    /// Coalescing window for resource-update notifications (ms).
    pub notification_coalesce_ms: u64,
    /// Default page size for `tools/list`.
    pub default_tools_page_size: u32,
    /// Maximum page size for `tools/list`.
    pub max_tools_page_size: u32,
    /// Whether the optional legacy `2025-11-25` compatibility layer is enabled.
    pub legacy_compat_enabled: bool,
}

impl Default for McpPolicy {
    fn default() -> Self {
        Self {
            confirmation_policy: ConfirmationPolicy::Elicitation,
            max_inflight_requests: 16,
            max_subscriptions: 8,
            max_subscription_uris: 64,
            notification_coalesce_ms: 100,
            default_tools_page_size: 50,
            max_tools_page_size: 100,
            legacy_compat_enabled: false,
        }
    }
}

/// Complete application policy snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Policy {
    /// Document and input size limits.
    pub limits: LimitsPolicy,
    /// Transaction lease TTL policy.
    pub transactions: TransactionPolicy,
    /// Undo/redo memory and coalescing policy.
    pub history: HistoryPolicy,
    /// Render cache byte budgets.
    pub cache: CachePolicy,
    /// Preview render limits.
    pub preview: PreviewPolicy,
    /// AI Context API limits.
    pub ai_context: AiContextPolicy,
    /// Editing context policy.
    pub context: ContextPolicy,
    /// Background task policy.
    pub tasks: TaskPolicy,
    /// Artifact store policy.
    pub artifacts: ArtifactPolicy,
    /// Idempotency retention policy.
    pub idempotency: IdempotencyPolicy,
    /// Rate limits.
    pub rate_limit: RateLimitPolicy,
    /// MCP adapter policy.
    pub mcp: McpPolicy,
}

impl Policy {
    /// Returns the production-oriented defaults (documented as policies).
    pub fn production_defaults() -> Self {
        Self::default()
    }

    /// Returns a small, fast policy preset for tests.
    ///
    /// Limits are low enough to exercise rejection paths and keep tests quick,
    /// while rate limits stay high so ordinary tests never hit them accidentally.
    pub fn for_tests() -> Self {
        Self {
            limits: LimitsPolicy {
                max_canvas_side: 256,
                max_canvas_pixels: 65_536,
                max_layers: 32,
                max_frames: 32,
                max_tags: 32,
                max_polygon_points: 64,
                max_palette_entries: 256,
                max_plan_operations: 64,
                max_page_size: 50,
                default_page_size: 10,
                max_string_len: 256,
                max_title_len: 128,
                max_name_len: 64,
                max_file_bytes: 1024 * 1024,
                max_uncompressed_bytes: 4 * 1024 * 1024,
                max_sprite_sheet_pixels: 1_000_000,
                max_gif_frames: 32,
                max_resource_bytes: 256 * 1024,
                max_resource_layers: 32,
                max_resource_frames: 32,
                max_resource_history_entries: 5,
            },
            transactions: TransactionPolicy {
                min_ttl_ms: 100,
                default_ttl_ms: 5_000,
                max_ttl_ms: 60_000,
                max_lifetime_ms: 120_000,
                renew_on_use: true,
                max_staging_bytes: 1024 * 1024,
                max_staging_commands: 256,
            },
            history: HistoryPolicy {
                max_entries: 20,
                soft_bytes: 1024 * 1024,
                hard_bytes: 2 * 1024 * 1024,
                checkpoint_every: 5,
                coalesce_window_ms: 50,
                max_coalesce_duration_ms: 500,
                retain_saved_path: true,
                max_branch_entries: 10,
            },
            cache: CachePolicy {
                scene_tile_bytes: 1024 * 1024,
                preview_tile_bytes: 256 * 1024,
            },
            preview: PreviewPolicy {
                min_side: 16,
                default_max_side: 256,
                max_side_limit: 1024,
                max_bytes: 256 * 1024,
                max_onion_ghosts: 4,
                max_sheet_frames: 16,
                sheet_max_pixels: 262_144,
            },
            ai_context: AiContextPolicy {
                max_revision_history: 8,
                max_revision_history_bytes: 4 * 1024 * 1024,
                default_token_budget: 800,
                min_token_budget: 128,
                max_token_budget: 4000,
                max_history_entries: 10,
                max_palette_entries: 64,
                default_delta_max_changes: 50,
                max_delta_max_changes: 200,
                max_palette_entry_changes: 16,
                default_region_colors: 32,
                max_region_colors: 64,
                max_region_pixels: 262_144,
                max_diff_pixels: 262_144,
                default_max_changed_regions: 8,
                max_changed_regions: 16,
            },
            context: ContextPolicy {
                ttl_ms: 60_000,
                max_per_document: 4,
            },
            tasks: TaskPolicy {
                ttl_ms: 60_000,
                default_poll_interval_ms: 10,
                max_active_per_principal: 2,
            },
            artifacts: ArtifactPolicy {
                ttl_ms: 60_000,
                max_total_bytes: 1024 * 1024,
            },
            idempotency: IdempotencyPolicy {
                window_ms: 60_000,
                max_entries: 100,
            },
            rate_limit: RateLimitPolicy {
                requests_per_second: 1000,
                mutations_per_minute: 10_000,
                exports_per_minute: 100,
                previews_per_minute: 1000,
            },
            mcp: McpPolicy {
                confirmation_policy: ConfirmationPolicy::Elicitation,
                max_inflight_requests: 4,
                max_subscriptions: 2,
                max_subscription_uris: 8,
                notification_coalesce_ms: 10,
                default_tools_page_size: 10,
                max_tools_page_size: 20,
                legacy_compat_enabled: false,
            },
        }
    }

    /// Validates internal consistency of the policy values.
    pub fn validate(&self) -> CoreResult<()> {
        let l = &self.limits;
        require(l.max_canvas_side > 0, "limits.max_canvas_side")?;
        require(l.max_canvas_pixels > 0, "limits.max_canvas_pixels")?;
        require(l.max_layers > 0, "limits.max_layers")?;
        require(l.max_frames > 0, "limits.max_frames")?;
        require(l.max_tags > 0, "limits.max_tags")?;
        require(l.max_polygon_points >= 3, "limits.max_polygon_points")?;
        require(
            (1..=256).contains(&l.max_palette_entries),
            "limits.max_palette_entries",
        )?;
        require(l.max_plan_operations > 0, "limits.max_plan_operations")?;
        require(l.max_page_size > 0, "limits.max_page_size")?;
        require(
            (1..=l.max_page_size).contains(&l.default_page_size),
            "limits.default_page_size",
        )?;
        require(l.max_string_len > 0, "limits.max_string_len")?;
        require(l.max_title_len > 0, "limits.max_title_len")?;
        require(l.max_name_len > 0, "limits.max_name_len")?;
        require(l.max_file_bytes > 0, "limits.max_file_bytes")?;
        require(l.max_uncompressed_bytes > 0, "limits.max_uncompressed_bytes")?;
        require(l.max_sprite_sheet_pixels > 0, "limits.max_sprite_sheet_pixels")?;
        require(l.max_gif_frames > 0, "limits.max_gif_frames")?;
        require(l.max_resource_bytes > 0, "limits.max_resource_bytes")?;
        require(l.max_resource_layers > 0, "limits.max_resource_layers")?;
        require(l.max_resource_frames > 0, "limits.max_resource_frames")?;
        require(
            l.max_resource_history_entries > 0,
            "limits.max_resource_history_entries",
        )?;

        let t = &self.transactions;
        require(t.min_ttl_ms > 0, "transactions.min_ttl_ms")?;
        require(t.min_ttl_ms <= t.default_ttl_ms, "transactions.default_ttl_ms")?;
        require(t.default_ttl_ms <= t.max_ttl_ms, "transactions.default_ttl_ms")?;
        require(t.max_ttl_ms <= t.max_lifetime_ms, "transactions.max_ttl_ms")?;
        require(t.max_staging_bytes > 0, "transactions.max_staging_bytes")?;
        require(t.max_staging_commands > 0, "transactions.max_staging_commands")?;

        let h = &self.history;
        require(h.max_entries > 0, "history.max_entries")?;
        require(h.soft_bytes > 0, "history.soft_bytes")?;
        require(h.soft_bytes <= h.hard_bytes, "history.hard_bytes")?;
        require(h.checkpoint_every > 0, "history.checkpoint_every")?;
        require(h.coalesce_window_ms > 0, "history.coalesce_window_ms")?;
        require(
            h.coalesce_window_ms <= h.max_coalesce_duration_ms,
            "history.max_coalesce_duration_ms",
        )?;
        require(h.max_branch_entries > 0, "history.max_branch_entries")?;

        require(self.cache.scene_tile_bytes > 0, "cache.scene_tile_bytes")?;
        require(self.cache.preview_tile_bytes > 0, "cache.preview_tile_bytes")?;

        let p = &self.preview;
        require(p.min_side > 0, "preview.min_side")?;
        require(p.min_side <= p.default_max_side, "preview.default_max_side")?;
        require(p.default_max_side <= p.max_side_limit, "preview.max_side_limit")?;
        require(p.max_bytes > 0, "preview.max_bytes")?;
        require(p.max_onion_ghosts > 0, "preview.max_onion_ghosts")?;
        require(p.max_sheet_frames > 0, "preview.max_sheet_frames")?;
        require(p.sheet_max_pixels > 0, "preview.sheet_max_pixels")?;

        let a = &self.ai_context;
        require(a.max_revision_history > 0, "ai_context.max_revision_history")?;
        require(
            a.max_revision_history_bytes > 0,
            "ai_context.max_revision_history_bytes",
        )?;
        require(a.min_token_budget > 0, "ai_context.min_token_budget")?;
        require(
            a.min_token_budget <= a.default_token_budget,
            "ai_context.default_token_budget",
        )?;
        require(
            a.default_token_budget <= a.max_token_budget,
            "ai_context.max_token_budget",
        )?;
        require(a.max_history_entries > 0, "ai_context.max_history_entries")?;
        require(a.max_palette_entries > 0, "ai_context.max_palette_entries")?;
        require(
            a.default_delta_max_changes > 0,
            "ai_context.default_delta_max_changes",
        )?;
        require(
            a.default_delta_max_changes <= a.max_delta_max_changes,
            "ai_context.max_delta_max_changes",
        )?;
        require(
            a.max_palette_entry_changes > 0 && a.max_palette_entry_changes <= a.max_palette_entries,
            "ai_context.max_palette_entry_changes",
        )?;
        require(a.default_region_colors > 0, "ai_context.default_region_colors")?;
        require(
            a.default_region_colors <= a.max_region_colors,
            "ai_context.max_region_colors",
        )?;
        require(
            a.max_region_pixels > 0 && a.max_region_pixels.checked_mul(4).is_some(),
            "ai_context.max_region_pixels",
        )?;
        require(
            a.max_diff_pixels > 0 && a.max_diff_pixels.checked_mul(4).is_some(),
            "ai_context.max_diff_pixels",
        )?;
        require(
            a.default_max_changed_regions > 0,
            "ai_context.default_max_changed_regions",
        )?;
        require(
            a.default_max_changed_regions <= a.max_changed_regions,
            "ai_context.max_changed_regions",
        )?;

        require(self.context.ttl_ms > 0, "context.ttl_ms")?;
        require(self.context.max_per_document > 0, "context.max_per_document")?;

        require(self.tasks.ttl_ms > 0, "tasks.ttl_ms")?;
        require(
            self.tasks.default_poll_interval_ms > 0,
            "tasks.default_poll_interval_ms",
        )?;
        require(
            self.tasks.max_active_per_principal > 0,
            "tasks.max_active_per_principal",
        )?;

        require(self.artifacts.ttl_ms > 0, "artifacts.ttl_ms")?;
        require(self.artifacts.max_total_bytes > 0, "artifacts.max_total_bytes")?;

        require(self.idempotency.window_ms > 0, "idempotency.window_ms")?;
        require(self.idempotency.max_entries > 0, "idempotency.max_entries")?;

        let r = &self.rate_limit;
        require(r.requests_per_second > 0, "rate_limit.requests_per_second")?;
        require(r.mutations_per_minute > 0, "rate_limit.mutations_per_minute")?;
        require(r.exports_per_minute > 0, "rate_limit.exports_per_minute")?;
        require(r.previews_per_minute > 0, "rate_limit.previews_per_minute")?;

        let m = &self.mcp;
        require(m.max_inflight_requests > 0, "mcp.max_inflight_requests")?;
        require(m.max_subscriptions > 0, "mcp.max_subscriptions")?;
        require(m.max_subscription_uris > 0, "mcp.max_subscription_uris")?;
        require(m.default_tools_page_size > 0, "mcp.default_tools_page_size")?;
        require(
            m.default_tools_page_size <= m.max_tools_page_size,
            "mcp.max_tools_page_size",
        )?;
        Ok(())
    }

    /// Serializes the policy as JSON (useful for diagnostics and test snapshots).
    pub fn to_json(&self) -> JsonValue {
        JsonValue::object([
            (
                "limits",
                JsonValue::object([
                    ("max_canvas_side", self.limits.max_canvas_side.into()),
                    ("max_canvas_pixels", self.limits.max_canvas_pixels.into()),
                    ("max_layers", self.limits.max_layers.into()),
                    ("max_frames", self.limits.max_frames.into()),
                    ("max_tags", self.limits.max_tags.into()),
                    ("max_polygon_points", self.limits.max_polygon_points.into()),
                    ("max_palette_entries", self.limits.max_palette_entries.into()),
                    ("max_plan_operations", self.limits.max_plan_operations.into()),
                    ("max_page_size", self.limits.max_page_size.into()),
                    ("default_page_size", self.limits.default_page_size.into()),
                    ("max_string_len", self.limits.max_string_len.into()),
                    ("max_title_len", self.limits.max_title_len.into()),
                    ("max_name_len", self.limits.max_name_len.into()),
                    ("max_file_bytes", self.limits.max_file_bytes.into()),
                    (
                        "max_uncompressed_bytes",
                        self.limits.max_uncompressed_bytes.into(),
                    ),
                    (
                        "max_sprite_sheet_pixels",
                        self.limits.max_sprite_sheet_pixels.into(),
                    ),
                    ("max_gif_frames", self.limits.max_gif_frames.into()),
                    ("max_resource_bytes", self.limits.max_resource_bytes.into()),
                    ("max_resource_layers", self.limits.max_resource_layers.into()),
                    ("max_resource_frames", self.limits.max_resource_frames.into()),
                    (
                        "max_resource_history_entries",
                        self.limits.max_resource_history_entries.into(),
                    ),
                ]),
            ),
            (
                "transactions",
                JsonValue::object([
                    ("min_ttl_ms", self.transactions.min_ttl_ms.into()),
                    ("default_ttl_ms", self.transactions.default_ttl_ms.into()),
                    ("max_ttl_ms", self.transactions.max_ttl_ms.into()),
                    ("max_lifetime_ms", self.transactions.max_lifetime_ms.into()),
                    ("renew_on_use", self.transactions.renew_on_use.into()),
                    ("max_staging_bytes", self.transactions.max_staging_bytes.into()),
                    (
                        "max_staging_commands",
                        self.transactions.max_staging_commands.into(),
                    ),
                ]),
            ),
            (
                "history",
                JsonValue::object([
                    ("max_entries", self.history.max_entries.into()),
                    ("soft_bytes", self.history.soft_bytes.into()),
                    ("hard_bytes", self.history.hard_bytes.into()),
                    ("checkpoint_every", self.history.checkpoint_every.into()),
                    ("coalesce_window_ms", self.history.coalesce_window_ms.into()),
                    (
                        "max_coalesce_duration_ms",
                        self.history.max_coalesce_duration_ms.into(),
                    ),
                    ("retain_saved_path", self.history.retain_saved_path.into()),
                    ("max_branch_entries", self.history.max_branch_entries.into()),
                ]),
            ),
            (
                "cache",
                JsonValue::object([
                    ("scene_tile_bytes", self.cache.scene_tile_bytes.into()),
                    ("preview_tile_bytes", self.cache.preview_tile_bytes.into()),
                ]),
            ),
            (
                "preview",
                JsonValue::object([
                    ("min_side", self.preview.min_side.into()),
                    ("default_max_side", self.preview.default_max_side.into()),
                    ("max_side_limit", self.preview.max_side_limit.into()),
                    ("max_bytes", self.preview.max_bytes.into()),
                    ("max_onion_ghosts", self.preview.max_onion_ghosts.into()),
                    ("max_sheet_frames", self.preview.max_sheet_frames.into()),
                    ("sheet_max_pixels", self.preview.sheet_max_pixels.into()),
                ]),
            ),
            (
                "ai_context",
                JsonValue::object([
                    (
                        "max_revision_history",
                        self.ai_context.max_revision_history.into(),
                    ),
                    (
                        "max_revision_history_bytes",
                        self.ai_context.max_revision_history_bytes.into(),
                    ),
                    (
                        "default_token_budget",
                        self.ai_context.default_token_budget.into(),
                    ),
                    ("min_token_budget", self.ai_context.min_token_budget.into()),
                    ("max_token_budget", self.ai_context.max_token_budget.into()),
                    ("max_history_entries", self.ai_context.max_history_entries.into()),
                    ("max_palette_entries", self.ai_context.max_palette_entries.into()),
                    (
                        "default_delta_max_changes",
                        self.ai_context.default_delta_max_changes.into(),
                    ),
                    (
                        "max_delta_max_changes",
                        self.ai_context.max_delta_max_changes.into(),
                    ),
                    (
                        "max_palette_entry_changes",
                        self.ai_context.max_palette_entry_changes.into(),
                    ),
                    (
                        "default_region_colors",
                        self.ai_context.default_region_colors.into(),
                    ),
                    ("max_region_colors", self.ai_context.max_region_colors.into()),
                    ("max_region_pixels", self.ai_context.max_region_pixels.into()),
                    ("max_diff_pixels", self.ai_context.max_diff_pixels.into()),
                    (
                        "default_max_changed_regions",
                        self.ai_context.default_max_changed_regions.into(),
                    ),
                    ("max_changed_regions", self.ai_context.max_changed_regions.into()),
                ]),
            ),
            (
                "context",
                JsonValue::object([
                    ("ttl_ms", self.context.ttl_ms.into()),
                    ("max_per_document", self.context.max_per_document.into()),
                ]),
            ),
            (
                "tasks",
                JsonValue::object([
                    ("ttl_ms", self.tasks.ttl_ms.into()),
                    (
                        "default_poll_interval_ms",
                        self.tasks.default_poll_interval_ms.into(),
                    ),
                    (
                        "max_active_per_principal",
                        self.tasks.max_active_per_principal.into(),
                    ),
                ]),
            ),
            (
                "artifacts",
                JsonValue::object([
                    ("ttl_ms", self.artifacts.ttl_ms.into()),
                    ("max_total_bytes", self.artifacts.max_total_bytes.into()),
                ]),
            ),
            (
                "idempotency",
                JsonValue::object([
                    ("window_ms", self.idempotency.window_ms.into()),
                    ("max_entries", self.idempotency.max_entries.into()),
                ]),
            ),
            (
                "rate_limit",
                JsonValue::object([
                    ("requests_per_second", self.rate_limit.requests_per_second.into()),
                    (
                        "mutations_per_minute",
                        self.rate_limit.mutations_per_minute.into(),
                    ),
                    ("exports_per_minute", self.rate_limit.exports_per_minute.into()),
                    ("previews_per_minute", self.rate_limit.previews_per_minute.into()),
                ]),
            ),
            (
                "mcp",
                JsonValue::object([
                    (
                        "confirmation_policy",
                        self.mcp.confirmation_policy.as_str().into(),
                    ),
                    ("max_inflight_requests", self.mcp.max_inflight_requests.into()),
                    ("max_subscriptions", self.mcp.max_subscriptions.into()),
                    ("max_subscription_uris", self.mcp.max_subscription_uris.into()),
                    (
                        "notification_coalesce_ms",
                        self.mcp.notification_coalesce_ms.into(),
                    ),
                    ("default_tools_page_size", self.mcp.default_tools_page_size.into()),
                    ("max_tools_page_size", self.mcp.max_tools_page_size.into()),
                    ("legacy_compat_enabled", self.mcp.legacy_compat_enabled.into()),
                ]),
            ),
        ])
    }
}

fn require(condition: bool, field: &'static str) -> CoreResult<()> {
    if condition {
        Ok(())
    } else {
        Err(
            CoreError::invalid_argument(format!("Invalid policy value: {field}"))
                .with_details(JsonValue::object([("field", field.into())])),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::ErrorCode;

    #[test]
    fn default_policy_is_valid() {
        let policy = Policy::production_defaults();
        policy.validate().unwrap();
        assert_eq!(policy, Policy::default());
        assert_eq!(policy.mcp.confirmation_policy, ConfirmationPolicy::Elicitation);
        assert!(!policy.mcp.legacy_compat_enabled);
        assert_eq!(policy.limits.max_palette_entries, 256);
        assert_eq!(policy.transactions.default_ttl_ms, 300_000);
    }

    #[test]
    fn test_policy_is_valid_and_smaller() {
        let policy = Policy::for_tests();
        policy.validate().unwrap();
        let default = Policy::default();
        assert!(policy.limits.max_canvas_side < default.limits.max_canvas_side);
        assert!(policy.limits.max_plan_operations < default.limits.max_plan_operations);
        assert!(policy.preview.default_max_side < default.preview.default_max_side);
        assert!(policy.transactions.default_ttl_ms < default.transactions.default_ttl_ms);
        assert!(policy.history.soft_bytes < default.history.soft_bytes);
        assert!(policy.rate_limit.requests_per_second > default.rate_limit.requests_per_second);
    }

    #[test]
    fn policy_fields_can_be_overridden() {
        let mut policy = Policy::for_tests();
        policy.limits.max_layers = 3;
        policy.transactions.default_ttl_ms = 1_000;
        policy.mcp.confirmation_policy = ConfirmationPolicy::ExplicitArg;
        policy.validate().unwrap();
        assert_eq!(policy.limits.max_layers, 3);
        assert_eq!(policy.mcp.confirmation_policy.as_str(), "explicit_arg");
    }

    #[test]
    fn invalid_policy_is_rejected_with_field() {
        let mut policy = Policy::default();
        policy.transactions.default_ttl_ms = policy.transactions.max_ttl_ms + 1;
        let err = policy.validate().unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
        assert_eq!(
            err.details
                .as_ref()
                .unwrap()
                .get("field")
                .and_then(JsonValue::as_str),
            Some("transactions.default_ttl_ms")
        );

        let mut policy = Policy::default();
        policy.limits.default_page_size = 0;
        assert!(policy.validate().is_err());

        let mut policy = Policy::default();
        policy.preview.default_max_side = policy.preview.max_side_limit + 1;
        assert!(policy.validate().is_err());

        let mut policy = Policy::default();
        policy.history.soft_bytes = policy.history.hard_bytes + 1;
        assert!(policy.validate().is_err());

        let mut policy = Policy::default();
        policy.mcp.default_tools_page_size = policy.mcp.max_tools_page_size + 1;
        assert!(policy.validate().is_err());
    }

    #[test]
    fn policy_serializes_to_canonical_json() {
        let json = Policy::for_tests().to_json();
        let lim = json.get("limits").unwrap();
        assert_eq!(lim.get("max_layers").and_then(JsonValue::as_i64), Some(32));
        assert_eq!(
            json.get("mcp")
                .unwrap()
                .get("confirmation_policy")
                .and_then(JsonValue::as_str),
            Some("elicitation")
        );
        // Canonical representation is deterministic and parseable.
        let text = json.to_json_string();
        assert_eq!(JsonValue::parse(&text).unwrap(), json);
    }
}
