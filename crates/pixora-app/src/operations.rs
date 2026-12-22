//! Unified Application API operation/permission registry.
//!
//! Every reachable `PixoraApp::execute` operation is declared exactly once here
//! with its required scopes, read-only/destructive classification and
//! confirmation category. The Application API enforces the registry at the
//! entry point (fail-closed), the MCP catalog derives scope visibility/call
//! authorization from it, and the adapter's confirmation policy uses the same
//! classification.

use pixora_core::util::JsonValue;

use crate::types::scope;

/// Confirmation classification for an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmationKind {
    /// No user confirmation is required.
    None,
    /// Always requires confirmation (static destructive operations).
    Static,
    /// Requires confirmation only for destructive arguments (e.g. overwrite/discard).
    Conditional,
}

/// Declarative permission and behavior metadata for one API operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OperationSpec {
    /// Canonical operation name (also the MCP tool name when exposed).
    pub name: &'static str,
    /// Scopes that must all be granted before the operation may execute.
    pub required_scopes: &'static [&'static str],
    /// Whether the operation only reads state (no document/artifact mutation).
    pub read_only: bool,
    /// Whether the operation is destructive (`destructiveHint` for MCP tools).
    pub destructive: bool,
    /// Confirmation classification shared by adapter policies and audit.
    pub confirmation: ConfirmationKind,
}

const READ: &[&str] = &[scope::DOCUMENTS_READ];
const WRITE: &[&str] = &[scope::DOCUMENTS_WRITE];
const CREATE: &[&str] = &[scope::DOCUMENTS_CREATE];
const CREATE_READ: &[&str] = &[scope::DOCUMENTS_CREATE, scope::DOCUMENTS_READ];
const EXPORT: &[&str] = &[scope::EXPORT];
const LEASE: &[&str] = &[scope::LEASE_REVOKE];
const AUDIT: &[&str] = &[scope::AUDIT_READ];

const fn spec(
    name: &'static str,
    required_scopes: &'static [&'static str],
    read_only: bool,
    destructive: bool,
    confirmation: ConfirmationKind,
) -> OperationSpec {
    OperationSpec {
        name,
        required_scopes,
        read_only,
        destructive,
        confirmation,
    }
}

const fn read(name: &'static str) -> OperationSpec {
    spec(name, READ, true, false, ConfirmationKind::None)
}

const fn read_mut(name: &'static str) -> OperationSpec {
    spec(name, READ, false, false, ConfirmationKind::None)
}

const fn write(name: &'static str) -> OperationSpec {
    spec(name, WRITE, false, false, ConfirmationKind::None)
}

const fn create(name: &'static str) -> OperationSpec {
    spec(name, CREATE, false, false, ConfirmationKind::None)
}

const fn create_read(name: &'static str) -> OperationSpec {
    spec(name, CREATE_READ, false, false, ConfirmationKind::None)
}

const fn export(name: &'static str) -> OperationSpec {
    spec(name, EXPORT, false, false, ConfirmationKind::None)
}

const fn lease(name: &'static str) -> OperationSpec {
    spec(name, LEASE, false, true, ConfirmationKind::None)
}

const fn audit(name: &'static str) -> OperationSpec {
    spec(name, AUDIT, true, false, ConfirmationKind::None)
}

const fn static_destructive(name: &'static str) -> OperationSpec {
    spec(name, WRITE, false, true, ConfirmationKind::Static)
}

const fn conditional(
    name: &'static str,
    required_scopes: &'static [&'static str],
    destructive: bool,
) -> OperationSpec {
    spec(
        name,
        required_scopes,
        false,
        destructive,
        ConfirmationKind::Conditional,
    )
}

const fn conditional_destructive(
    name: &'static str,
    required_scopes: &'static [&'static str],
) -> OperationSpec {
    spec(name, required_scopes, false, true, ConfirmationKind::Conditional)
}

/// Deterministic registry of every reachable Application API operation.
pub const OPERATIONS: &[OperationSpec] = &[
    create("create_document"),
    conditional_destructive("close_document", WRITE),
    read("recovery_list"),
    create_read("recovery_restore"),
    write("recovery_discard"),
    read("get_document_info"),
    read("get_document_structure"),
    read("get_canvas_info"),
    read("get_workspace_state"),
    read_mut("set_active_document"),
    read_mut("create_context"),
    read("get_context"),
    read_mut("update_context"),
    read("list_roots"),
    conditional("open_document", CREATE_READ, false),
    conditional("save_document", WRITE, false),
    conditional("save_document_as", WRITE, false),
    conditional("export_png", EXPORT, false),
    conditional("export_gif", EXPORT, false),
    conditional("export_spritesheet", EXPORT, false),
    conditional("export_json_metadata", EXPORT, false),
    conditional("export_ase", EXPORT, false),
    conditional("export_palette", EXPORT, false),
    write("import_palette"),
    read("get_capabilities"),
    audit("get_audit_log"),
    write("begin_transaction"),
    write("commit_transaction"),
    write("rollback_transaction"),
    write("renew_transaction"),
    read("get_transaction_status"),
    lease("revoke_write_lease"),
    write("undo"),
    write("redo"),
    write("apply_operations"),
    read("plan_operations"),
    read("get_history"),
    read("get_undo_redo_state"),
    read("get_task_status"),
    write("cancel_task"),
    read("list_tasks"),
    write("create_layer"),
    static_destructive("delete_layer"),
    write("rename_layer"),
    write("move_layer"),
    write("set_layer_visibility"),
    write("set_layer_opacity"),
    write("set_layer_blend_mode"),
    write("set_layer_properties"),
    read("get_layers"),
    read("get_layer_info"),
    write("draw_pixel"),
    write("draw_line"),
    write("draw_rectangle"),
    write("draw_ellipse"),
    write("draw_polygon"),
    write("draw_polyline"),
    write("fill_area"),
    static_destructive("erase_area"),
    write("erase_stroke"),
    read("sample_color"),
    read("get_pixel"),
    write("move_layer_content"),
    write("create_selection"),
    write("clear_selection"),
    write("invert_selection"),
    write("move_selection"),
    static_destructive("delete_selection_content"),
    read("get_selection"),
    write("create_frame"),
    write("duplicate_frame"),
    static_destructive("delete_frame"),
    write("reorder_frames"),
    write("set_frame_duration"),
    write("set_frame_durations"),
    write("create_animation_tag"),
    write("update_animation_tag"),
    write("delete_animation_tag"),
    read("get_timeline"),
    read("get_animation_info"),
    read("get_frame_info"),
    write("create_palette"),
    write("add_palette_color"),
    static_destructive("remove_palette_color"),
    write("set_palette_color"),
    write("set_palette"),
    write("set_palette_transparent_index"),
    read("get_palette"),
    read("get_palettes"),
    write("set_foreground_color"),
    write("set_background_color"),
    read("get_document_preview"),
    read("get_document_context"),
    read("get_document_changes"),
    read("get_image_diff"),
    read("inspect_region"),
    read("get_render_tiles"),
    read_mut("playback_play"),
    read_mut("playback_pause"),
    read_mut("playback_stop"),
    read_mut("playback_step"),
    read_mut("playback_set_speed"),
    read_mut("playback_set_loop_mode"),
    read("get_playback_state"),
    read_mut("apply_view_intent"),
    read_mut("subscribe"),
    read_mut("unsubscribe"),
    read("poll_events"),
    read("get_artifact"),
    read("list_artifacts"),
    export("delete_artifact"),
    read_mut("begin_tool_session"),
    read_mut("tool_pointer"),
    read_mut("tool_end"),
    read_mut("tool_cancel"),
    write("copy_region"),
    write("draw_pixels"),
    write("duplicate_layer"),
    write("flip_frame"),
    write("flip_layer"),
    write("import_image"),
    write("outline_region"),
    write("replace_color"),
    write("rotate_frame"),
    write("rotate_layer"),
    write("transform_region"),
];

/// All registered Application API operations in deterministic order.
pub fn all_operations() -> &'static [OperationSpec] {
    OPERATIONS
}

/// Looks up one operation in the unified registry.
pub fn operation_spec(name: &str) -> Option<&'static OperationSpec> {
    OPERATIONS.iter().find(|spec| spec.name == name)
}

/// Returns `true` when the operation always requires user confirmation.
pub fn is_statically_destructive(operation: &str) -> bool {
    operation_spec(operation).is_some_and(|spec| spec.confirmation == ConfirmationKind::Static)
}

fn bool_arg(args: &JsonValue, key: &str) -> bool {
    args.get(key).and_then(JsonValue::as_bool).unwrap_or(false)
}

/// Returns `true` when the operation requires user confirmation for `args`.
pub fn requires_confirmation(operation: &str, args: &JsonValue) -> bool {
    let Some(spec) = operation_spec(operation) else {
        return false;
    };
    match spec.confirmation {
        ConfirmationKind::None => false,
        ConfirmationKind::Static => true,
        ConfirmationKind::Conditional => match operation {
            "close_document" => bool_arg(args, "discard"),
            "save_document"
            | "save_document_as"
            | "export_png"
            | "export_gif"
            | "export_spritesheet"
            | "export_json_metadata"
            | "export_ase"
            | "export_palette" => bool_arg(args, "overwrite"),
            "open_document" => args.get("options").is_some_and(|options| {
                bool_arg(options, "allow_partial") || bool_arg(options, "recover_partial")
            }),
            _ => false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_is_complete_unique_and_uses_known_scopes() {
        assert_eq!(all_operations().len(), 126);
        let mut names = std::collections::BTreeSet::new();
        for spec in all_operations() {
            assert!(names.insert(spec.name), "duplicate operation {}", spec.name);
            assert!(!spec.required_scopes.is_empty(), "{} has no scopes", spec.name);
            for required in spec.required_scopes {
                assert!(
                    scope::ALL.contains(required),
                    "{} references unknown scope {required}",
                    spec.name
                );
            }
            if spec.required_scopes.contains(&scope::LEASE_REVOKE) {
                assert_eq!(spec.name, "revoke_write_lease");
            }
            if spec.required_scopes.contains(&scope::AUDIT_READ) {
                assert_eq!(spec.name, "get_audit_log");
            }
            if spec.read_only {
                assert!(
                    *spec.required_scopes == *READ || *spec.required_scopes == *AUDIT,
                    "read-only operation {} uses mutating scopes",
                    spec.name
                );
            }
        }
        // Post-1.0 mutations must be present in capabilities as well.
        for name in [
            "draw_pixels",
            "import_image",
            "outline_region",
            "transform_region",
            "flip_layer",
            "copy_region",
            "duplicate_layer",
        ] {
            assert!(operation_spec(name).is_some(), "missing {name}");
        }
    }

    #[test]
    fn confirmation_classification_is_shared() {
        for name in [
            "delete_layer",
            "delete_frame",
            "delete_selection_content",
            "erase_area",
            "remove_palette_color",
        ] {
            assert!(is_statically_destructive(name));
            assert!(requires_confirmation(name, &JsonValue::empty_object()));
        }
        assert!(!requires_confirmation(
            "close_document",
            &JsonValue::empty_object()
        ));
        assert!(requires_confirmation(
            "close_document",
            &JsonValue::object([("discard", true.into())])
        ));
        assert!(!requires_confirmation(
            "save_document",
            &JsonValue::object([("overwrite", false.into())])
        ));
        assert!(requires_confirmation(
            "save_document",
            &JsonValue::object([("overwrite", true.into())])
        ));
        assert!(!requires_confirmation(
            "open_document",
            &JsonValue::empty_object()
        ));
        assert!(requires_confirmation(
            "open_document",
            &JsonValue::object([("options", JsonValue::object([("allow_partial", true.into())]))])
        ));
        assert!(requires_confirmation(
            "export_png",
            &JsonValue::object([("overwrite", true.into())])
        ));
        assert!(!requires_confirmation("draw_pixel", &JsonValue::empty_object()));
        assert!(!is_statically_destructive("close_document"));
    }
}
