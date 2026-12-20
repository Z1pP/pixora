//! Static MCP prompt templates (workflow instructions only, no business logic).

use std::collections::BTreeMap;

use pixora_app::JsonValue;

use crate::jsonrpc::{error_response, success_response, INVALID_PARAMS};
use crate::server::{McpServer, MetaInfo};

#[derive(Clone, Copy)]
enum ArgKind {
    Str { min: usize, max: usize },
    Int { min: i64, max: i64 },
    Enum(&'static [&'static str]),
    Bool,
}

struct ArgSpec {
    name: &'static str,
    description: &'static str,
    required: bool,
    kind: ArgKind,
    default: Option<&'static str>,
}

struct PromptDef {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    args: Vec<ArgSpec>,
}

const MODES: &[&str] = &["rgba", "indexed", "grayscale"];
const ASSET_TYPES: &[&str] = &["item", "icon", "tile", "effect", "ui", "prop"];
const LAYOUTS: &[&str] = &["horizontal", "vertical", "rows", "columns", "packed"];
const DIRECTIONS: &[&str] = &["forward", "reverse", "ping_pong", "ping_pong_reverse"];

fn prompts() -> Vec<PromptDef> {
    let str_arg = |name: &'static str, desc: &'static str, required: bool| ArgSpec {
        name,
        description: desc,
        required,
        kind: ArgKind::Str { min: 1, max: 2000 },
        default: None,
    };
    let int_arg = |name: &'static str,
                   desc: &'static str,
                   required: bool,
                   min: i64,
                   max: i64,
                   default: Option<&'static str>| ArgSpec {
        name,
        description: desc,
        required,
        kind: ArgKind::Int { min, max },
        default,
    };
    vec![
        PromptDef {
            name: "create_pixel_art_character",
            title: "Create pixel art character",
            description:
                "Design a small pixel art character from scratch in a transaction, preview it, and commit.",
            args: vec![
                str_arg(
                    "character_description",
                    "What the character is: role, silhouette, colors, mood, key features.",
                    true,
                ),
                int_arg(
                    "canvas_width",
                    "Canvas width in pixels (8..256).",
                    false,
                    8,
                    256,
                    Some("32"),
                ),
                int_arg(
                    "canvas_height",
                    "Canvas height in pixels (8..256).",
                    false,
                    8,
                    256,
                    Some("32"),
                ),
                ArgSpec {
                    name: "color_mode",
                    description: "rgba, indexed, or grayscale.",
                    required: false,
                    kind: ArgKind::Enum(MODES),
                    default: Some("indexed"),
                },
                int_arg(
                    "palette_colors",
                    "Suggested palette size (2..64).",
                    false,
                    2,
                    64,
                    Some("8"),
                ),
                ArgSpec {
                    name: "style",
                    description: "Visual style hint.",
                    required: false,
                    kind: ArgKind::Str { min: 1, max: 200 },
                    default: Some("16-bit pixel art"),
                },
            ],
        },
        PromptDef {
            name: "create_game_asset",
            title: "Create game asset",
            description: "Create a production-ready single-frame game asset, preview and store it.",
            args: vec![
                str_arg("asset_description", "Asset description.", true),
                ArgSpec {
                    name: "asset_type",
                    description: "Asset type.",
                    required: false,
                    kind: ArgKind::Enum(ASSET_TYPES),
                    default: Some("item"),
                },
                int_arg(
                    "canvas_width",
                    "Canvas width (8..256).",
                    false,
                    8,
                    256,
                    Some("32"),
                ),
                int_arg(
                    "canvas_height",
                    "Canvas height (8..256).",
                    false,
                    8,
                    256,
                    Some("32"),
                ),
                ArgSpec {
                    name: "background",
                    description: "transparent or #RRGGBB.",
                    required: false,
                    kind: ArgKind::Str { min: 1, max: 32 },
                    default: Some("transparent"),
                },
                int_arg("palette_colors", "Palette size (2..64).", false, 2, 64, Some("8")),
            ],
        },
        PromptDef {
            name: "animate_character",
            title: "Animate character",
            description: "Create or extend a frame-by-frame animation with durations and a loop tag.",
            args: vec![
                str_arg("animation_description", "Animation description.", true),
                ArgSpec {
                    name: "document_id",
                    description: "Existing document handle; omit to create a new document.",
                    required: false,
                    kind: ArgKind::Str { min: 1, max: 64 },
                    default: None,
                },
                int_arg("frames", "Number of frames (2..16).", false, 2, 16, Some("4")),
                int_arg(
                    "frame_duration_ms",
                    "Frame duration in ms (10..2000).",
                    false,
                    10,
                    2000,
                    Some("120"),
                ),
                ArgSpec {
                    name: "loop",
                    description: "Create a looping tag.",
                    required: false,
                    kind: ArgKind::Bool,
                    default: Some("true"),
                },
                ArgSpec {
                    name: "direction",
                    description: "Loop direction.",
                    required: false,
                    kind: ArgKind::Enum(DIRECTIONS),
                    default: Some("forward"),
                },
                ArgSpec {
                    name: "export",
                    description: "none (P4 slice has preview artifacts only).",
                    required: false,
                    kind: ArgKind::Enum(&["none", "png", "gif"]),
                    default: Some("none"),
                },
            ],
        },
        PromptDef {
            name: "inspect_sprite",
            title: "Inspect sprite",
            description: "Read-only audit of document structure, layers, palette, animation and preview.",
            args: vec![
                ArgSpec {
                    name: "document_id",
                    description: "Document handle (default active).",
                    required: false,
                    kind: ArgKind::Str { min: 1, max: 64 },
                    default: Some("active"),
                },
                ArgSpec {
                    name: "focus",
                    description: "Audit focus.",
                    required: false,
                    kind: ArgKind::Enum(&["overview", "layers", "palette", "animation"]),
                    default: Some("overview"),
                },
            ],
        },
        PromptDef {
            name: "optimize_sprite_palette",
            title: "Optimize sprite palette",
            description: "Analyze and plan palette optimization without losing data.",
            args: vec![
                ArgSpec {
                    name: "document_id",
                    description: "Document handle (default active).",
                    required: false,
                    kind: ArgKind::Str { min: 1, max: 64 },
                    default: Some("active"),
                },
                int_arg("max_colors", "Maximum colors (2..64).", false, 2, 64, Some("16")),
                ArgSpec {
                    name: "style",
                    description: "Optimization style.",
                    required: false,
                    kind: ArgKind::Enum(&["balanced", "contrast", "pastel", "retro"]),
                    default: Some("balanced"),
                },
                ArgSpec {
                    name: "preserve_transparency",
                    description: "Keep transparent index.",
                    required: false,
                    kind: ArgKind::Bool,
                    default: Some("true"),
                },
            ],
        },
        PromptDef {
            name: "prepare_game_spritesheet",
            title: "Prepare game spritesheet",
            description: "Prepare a spritesheet preview and instructions for engine integration.",
            args: vec![
                ArgSpec {
                    name: "document_id",
                    description: "Document handle (default active).",
                    required: false,
                    kind: ArgKind::Str { min: 1, max: 64 },
                    default: Some("active"),
                },
                ArgSpec {
                    name: "tag_id",
                    description: "Optional animation tag handle.",
                    required: false,
                    kind: ArgKind::Str { min: 1, max: 64 },
                    default: None,
                },
                ArgSpec {
                    name: "layout",
                    description: "Sheet layout.",
                    required: false,
                    kind: ArgKind::Enum(LAYOUTS),
                    default: Some("horizontal"),
                },
                int_arg("scale", "Integer preview scale (1..16).", false, 1, 16, Some("1")),
                int_arg(
                    "padding",
                    "Cell padding in pixels (0..64).",
                    false,
                    0,
                    64,
                    Some("0"),
                ),
                ArgSpec {
                    name: "data_format",
                    description: "Metadata format hint.",
                    required: false,
                    kind: ArgKind::Enum(&["hash", "array"]),
                    default: Some("hash"),
                },
                int_arg(
                    "duration_ms",
                    "Frame duration override in ms (1..65535).",
                    false,
                    1,
                    65535,
                    None,
                ),
            ],
        },
    ]
}

fn prompt_list_json(defs: &[PromptDef]) -> JsonValue {
    let items: Vec<JsonValue> = defs
        .iter()
        .map(|def| {
            JsonValue::object([
                ("name", def.name.into()),
                ("title", def.title.into()),
                ("description", def.description.into()),
                (
                    "arguments",
                    JsonValue::array(def.args.iter().map(|arg| {
                        JsonValue::object([
                            ("name", arg.name.into()),
                            ("description", arg.description.into()),
                            ("required", arg.required.into()),
                        ])
                    })),
                ),
            ])
        })
        .collect();
    JsonValue::object([
        ("resultType", "complete".into()),
        ("prompts", JsonValue::array(items)),
        ("ttlMs", 600_000i64.into()),
        ("cacheScope", "public".into()),
    ])
}

fn extract_arguments(
    def: &PromptDef,
    raw: Option<&JsonValue>,
) -> Result<BTreeMap<String, String>, (String, String)> {
    let provided = match raw {
        None | Some(JsonValue::Null) => None,
        Some(JsonValue::Object(map)) => Some(map),
        Some(_) => return Err(("arguments".into(), "arguments must be an object".into())),
    };
    let mut values = BTreeMap::new();
    for spec in &def.args {
        let raw_value = provided.and_then(|map| map.get(spec.name));
        let mut string_value: Option<String> = match (raw_value, &spec.kind) {
            (Some(JsonValue::Null), _) => None,
            (None, _) => None,
            (Some(JsonValue::String(text)), ArgKind::Str { min, max }) => {
                let chars = text.chars().count();
                if chars < *min || chars > *max {
                    return Err((spec.name.into(), format!("must contain {min}..={max} characters")));
                }
                Some(text.clone())
            }
            (Some(JsonValue::String(text)), ArgKind::Enum(allowed)) => {
                if !allowed.contains(&text.as_str()) {
                    return Err((spec.name.into(), format!("must be one of {}", allowed.join(", "))));
                }
                Some(text.clone())
            }
            (Some(JsonValue::Int(number)), ArgKind::Int { min, max }) => {
                if number < min || number > max {
                    return Err((spec.name.into(), format!("must be in {min}..={max}")));
                }
                Some(number.to_string())
            }
            (Some(JsonValue::Bool(flag)), ArgKind::Bool) => Some(flag.to_string()),
            (Some(_), _) => {
                return Err((spec.name.into(), "has invalid type".into()));
            }
        };
        if string_value.is_none() {
            string_value = spec.default.map(str::to_string);
        }
        if string_value.is_none() && spec.required {
            return Err((spec.name.into(), "is required".into()));
        }
        if let Some(value) = string_value {
            values.insert(spec.name.to_string(), value);
        }
    }
    Ok(values)
}

fn value<'a>(values: &'a BTreeMap<String, String>, key: &str) -> &'a str {
    values.get(key).map_or("", String::as_str)
}

fn render(def: &PromptDef, values: &BTreeMap<String, String>) -> String {
    match def.name {
        "create_pixel_art_character" => format!(
            "You are Pixora's pixel-art assistant. Create a pixel art character using Pixora MCP tools.\n\n\
Request:\n- Character: {desc}\n- Canvas: {w}x{h} px\n- Color mode: {mode}\n- Palette size: {palette} colors\n- Style: {style}\n\n\
Workflow:\n\
1. Plan silhouette, 3-5 key features and palette roles (outline, shadow, base, highlight, accent). Avoid anti-aliasing, blur and gradients.\n\
2. Call create_document with width={w}, height={h}, color_mode \"{mode}\", background \"transparent\" and (for indexed) initial_palette with {palette} entries (index 0 = \"#00000000\"). Record document_id.\n\
3. Call begin_transaction with document_id and a clear label; keep transaction_id for every following call.\n\
4. Build layers with create_layer; draw shapes with draw_rectangle, draw_line, draw_pixel and fill_area; use erase_area only with confirmation.\n\
5. Call get_document_preview with document_id, transaction_id, target \"frame\", frame_index 0, scale 4 (or 2 for large canvases), background \"checker\". Inspect it and iterate.\n\
6. Call commit_transaction. If the transaction failed, call rollback_transaction and report.\n\
7. Answer in the user's language with document_id, revision, undo_entry_id and warnings. Mention that Undo reverts the whole task.\n\n\
Rules: use only schema parameters (no corner_radius/rotation/feather/gradient); never claim visual results you did not preview; do not perform destructive operations without confirmation.",
            desc = value(values, "character_description"),
            w = value(values, "canvas_width"),
            h = value(values, "canvas_height"),
            mode = value(values, "color_mode"),
            palette = value(values, "palette_colors"),
            style = value(values, "style"),
        ),
        "create_game_asset" => format!(
            "You are Pixora's game-asset assistant. Create a single-frame game asset.\n\n\
Brief:\n- Description: {desc}\n- Type: {asset_type}\n- Canvas: {w}x{h} px\n- Background: {background}\n- Palette: {palette} colors\n\n\
Workflow:\n\
1. Plan crisp pixel clusters, readable silhouette at 1x, value grouping and a limited palette.\n\
2. Call create_document (width={w}, height={h}, name \"{asset_type}: <short name>\", background \"transparent\" or a color when requested). Store document_id.\n\
3. Begin a transaction, draw with draw_rectangle, draw_line, draw_pixel and fill_area, then preview with get_document_preview (transaction_id, scale 4/8, background \"checker\").\n\
4. Commit the transaction. In this slice, obtain a PNG artifact through get_document_preview and its resource_link.\n\
5. Final answer in the user's language: document_id, revision, undo_entry_id, artifact id and notes on how to use the asset.\n\n\
Rules: no unsupported parameters; no gradients/blur/anti-aliasing; keep the requested palette size.",
            desc = value(values, "asset_description"),
            asset_type = value(values, "asset_type"),
            w = value(values, "canvas_width"),
            h = value(values, "canvas_height"),
            background = value(values, "background"),
            palette = value(values, "palette_colors"),
        ),
        "animate_character" => format!(
            "You are Pixora's animation assistant. {desc}\n\n\
Settings: document_id={document}, frames={frames}, frame_duration_ms={duration}ms, loop={loop}, direction={direction}, export={export}.\n\n\
Workflow:\n\
1. Use the existing document_id when given; otherwise call create_document and record the new document_id.\n\
2. Begin a transaction. Create frames with duplicate_frame (mode copy/link as appropriate) or create_frame until you have {frames} frames; adjust timing with set_frame_duration if needed.\n\
3. Draw the pose on each frame using draw_line/draw_pixel/draw_rectangle and keep the character consistent. Preview frames with get_document_preview (transaction_id, frame_index, background \"checker\").\n\
4. If loop=true, create an animation tag covering all frames with direction \"{direction}\".\n\
5. Commit the transaction (one Undo entry) and answer with document_id, revision, undo_entry_id, frame timing and warnings.\n\n\
Rules: keep frame timing within the policy, use explicit handles and report any failed operation instead of silently retrying.",
            desc = value(values, "animation_description"),
            document = values.get("document_id").map_or("(new document)", String::as_str),
            frames = value(values, "frames"),
            duration = value(values, "frame_duration_ms"),
            loop = value(values, "loop"),
            direction = value(values, "direction"),
            export = value(values, "export"),
        ),
        "inspect_sprite" => format!(
            "Inspect a Pixora sprite/document in read-only mode.\n\n\
Target: document_id={document}, focus={focus}.\n\n\
Workflow:\n\
1. Call get_document_info, get_document_structure and get_canvas_info for the target.\n\
2. If needed call get_layers/get_layer_info, get_palette, get_timeline and get_animation_info.\n\
3. Call get_document_preview (frame 1, scale 2-4, background \"checker\") or read the resource pixora://document/current/preview for the active document.\n\
4. Summarize, in the user's language: canvas/color mode, layer tree issues, palette/transparency, frame timing/tags, visible rendering issues and 3-5 concrete suggested fixes. Do not modify the document.",
            document = value(values, "document_id"),
            focus = value(values, "focus"),
        ),
        "optimize_sprite_palette" => format!(
            "Analyze the palette of a Pixora sprite/document without losing data.\n\n\
Target: document_id={document}, max_colors={max_colors}, style={style}, preserve_transparency={preserve}.\n\n\
Workflow:\n\
1. Read structure, palette and preview (get_document_info, get_palette, get_document_preview).\n\
2. Identify unused or near-duplicate colors and estimate the needed reduction to <= {max_colors} colors with style \"{style}\".\n\
3. Do not mutate the document or palette automatically: explain proposed color roles and, if the user approves, create/update a reference palette and plan edits in an explicit transaction with preview before commit.\n\
4. Report findings, assumptions and a final recommendation in the user's language.",
            document = value(values, "document_id"),
            max_colors = value(values, "max_colors"),
            style = value(values, "style"),
            preserve = value(values, "preserve_transparency"),
        ),
        "prepare_game_spritesheet" => format!(
            "Prepare a spritesheet preview for a game engine using Pixora MCP tools.\n\n\
Target: document_id={document}, tag_id={tag}, layout={layout}, scale={scale}, padding={padding}, data_format={data_format}, duration_ms={duration}.\n\n\
Workflow:\n\
1. Inspect the document and timeline (get_document_info, get_timeline/get_animation_info) and confirm frame order and durations.\n\
2. Call get_document_preview with target \"spritesheet\" and sheet parameters (type/layout, inner_padding, frame_indices or tag_id, ignore_empty). Note: in the P4 slice supported sheet types are horizontal, vertical, rows and columns; packed/trim/power_of_two are not available yet.\n\
3. Optionally adjust frame durations in an explicit transaction if duration_ms is provided.\n\
4. Return document_id, frame list/durations, layout/padding, artifact/resource link and integration notes in the user's language.",
            document = value(values, "document_id"),
            tag = values.get("tag_id").map_or("(none)", String::as_str),
            layout = value(values, "layout"),
            scale = value(values, "scale"),
            padding = value(values, "padding"),
            data_format = value(values, "data_format"),
            duration = values.get("duration_ms").map_or("(unchanged)", String::as_str),
        ),
        _ => def.description.to_string(),
    }
}

impl McpServer {
    pub(crate) fn handle_prompts_list(
        &mut self,
        id: &JsonValue,
        _params: &JsonValue,
        _meta: &MetaInfo,
    ) -> Vec<JsonValue> {
        let defs = prompts();
        vec![success_response(id.clone(), prompt_list_json(&defs))]
    }

    pub(crate) fn handle_prompts_get(
        &mut self,
        id: &JsonValue,
        params: &JsonValue,
        _meta: &MetaInfo,
    ) -> Vec<JsonValue> {
        let Some(name) = params.get("name").and_then(JsonValue::as_str) else {
            return vec![error_response(
                id.clone(),
                INVALID_PARAMS,
                "prompts/get requires params.name",
                Some(JsonValue::object([("field", "name".into())])),
            )];
        };
        let defs = prompts();
        let Some(def) = defs.iter().find(|def| def.name == name) else {
            return vec![error_response(
                id.clone(),
                INVALID_PARAMS,
                format!("Unknown prompt: {name}"),
                Some(JsonValue::object([("field", "name".into())])),
            )];
        };
        let values = match extract_arguments(def, params.get("arguments")) {
            Ok(values) => values,
            Err((field, reason)) => {
                return vec![error_response(
                    id.clone(),
                    INVALID_PARAMS,
                    format!("Invalid arguments for prompt {name}"),
                    Some(JsonValue::object([
                        ("prompt", name.into()),
                        ("field", field.into()),
                        ("reason", reason.into()),
                    ])),
                )];
            }
        };
        let text = render(def, &values);
        vec![success_response(
            id.clone(),
            JsonValue::object([
                ("resultType", "complete".into()),
                ("description", def.description.into()),
                (
                    "messages",
                    JsonValue::array([JsonValue::object([
                        ("role", "user".into()),
                        (
                            "content",
                            JsonValue::object([("type", "text".into()), ("text", text.into())]),
                        ),
                    ])]),
                ),
            ]),
        )]
    }
}
