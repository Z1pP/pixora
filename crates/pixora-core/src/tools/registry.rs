//! Tool descriptors and the built-in v1.0 tool registry.

use crate::color::ColorMode;
use crate::util::{CoreError, CoreResult, ErrorCode, JsonValue};

/// Static metadata of one tool (shared by UI option panels and MCP schemas).
#[derive(Clone, Debug, PartialEq)]
pub struct ToolDescriptor {
    /// Stable tool identifier (`pencil`, `eraser`, ...).
    pub id: String,
    /// Human-readable title.
    pub title: String,
    /// Human-readable description.
    pub description: String,
    /// JSON Schema (2020-12 subset) of the tool parameters.
    pub parameter_schema: JsonValue,
    /// Whether the tool mutates the document (pixel content or selection).
    pub mutates_document: bool,
    /// Whether the tool reads colours from the document (eyedropper, bucket).
    pub reads_color: bool,
    /// Whether the tool accepts a pointer stream.
    pub supports_pointer_stream: bool,
    /// Supported document colour modes.
    pub supported_color_modes: Vec<ColorMode>,
    /// Tool-specific limits (`max_brush_size`, ...).
    pub limits: JsonValue,
}

impl ToolDescriptor {
    /// Serializes the descriptor to JSON.
    pub fn to_json(&self) -> JsonValue {
        JsonValue::object([
            ("tool_id", self.id.clone().into()),
            ("title", self.title.clone().into()),
            ("description", self.description.clone().into()),
            ("parameter_schema", self.parameter_schema.clone()),
            ("mutates_document", self.mutates_document.into()),
            ("reads_color", self.reads_color.into()),
            ("supports_pointer_stream", self.supports_pointer_stream.into()),
            (
                "supported_color_modes",
                JsonValue::array(
                    self.supported_color_modes
                        .iter()
                        .map(|mode| JsonValue::String(mode.as_str().to_string())),
                ),
            ),
            ("limits", self.limits.clone()),
        ])
    }
}

fn schema_object(properties: &[(&str, &str)], required: &[&str]) -> JsonValue {
    let mut props = JsonValue::empty_object();
    for (name, kind) in properties {
        props.insert((*name).to_string(), JsonValue::object([("type", (*kind).into())]));
    }
    JsonValue::object([
        ("type", "object".into()),
        ("properties", props),
        (
            "required",
            JsonValue::array(required.iter().map(|name| JsonValue::String((*name).to_string()))),
        ),
        ("additionalProperties", false.into()),
    ])
}

fn limits(max_brush: u32) -> JsonValue {
    JsonValue::object([
        ("max_brush_size", max_brush.into()),
        ("opacity_range", JsonValue::array([0.into(), 255.into()])),
        ("ink_modes", JsonValue::array(["normal".into(), "copy".into()])),
    ])
}

fn common_paint_props() -> Vec<(&'static str, &'static str)> {
    vec![
        ("color", "object"),
        ("opacity", "integer"),
        ("ink", "string"),
        ("layer_id", "string"),
        ("frame_id", "string"),
        ("frame_index", "integer"),
        ("clip_to_selection", "boolean"),
        ("brush", "object"),
        ("size", "integer"),
        ("shape", "string"),
        ("modifiers", "object"),
    ]
}

/// Built-in tool registry (versioned catalog for UI/MCP).
#[derive(Clone, Debug)]
pub struct ToolRegistry {
    tools: Vec<ToolDescriptor>,
    catalog_version: String,
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::builtin()
    }
}

impl ToolRegistry {
    /// Creates a registry with the 12 mandatory v1.0 tools.
    pub fn builtin() -> Self {
        let all_modes = || vec![ColorMode::Rgba, ColorMode::Indexed, ColorMode::Grayscale];
        let paint_limit = || limits(super::ink::MAX_BRUSH_SIZE);
        let mut paint = common_paint_props();
        paint.extend([
            ("width", "integer"),
            ("pixel_perfect", "boolean"),
            ("angle_snap", "boolean"),
            ("pressure_size", "boolean"),
        ]);
        let mut tools = Vec::new();
        tools.push(ToolDescriptor {
            id: "pencil".into(),
            title: "Pencil".into(),
            description: "Freehand pixel drawing along a pointer trajectory.".into(),
            parameter_schema: schema_object(&paint, &["color"]),
            mutates_document: true,
            reads_color: false,
            supports_pointer_stream: true,
            supported_color_modes: all_modes(),
            limits: paint_limit(),
        });
        tools.push(ToolDescriptor {
            id: "eraser".into(),
            title: "Eraser".into(),
            description: "Erases pixels (clears to transparency; fills background colour on background layers).".into(),
            parameter_schema: schema_object(
                &[
                    ("opacity", "integer"),
                    ("width", "integer"),
                    ("layer_id", "string"),
                    ("frame_id", "string"),
                    ("frame_index", "integer"),
                    ("clip_to_selection", "boolean"),
                    ("brush", "object"),
                    ("size", "integer"),
                    ("shape", "string"),
                    ("modifiers", "object"),
                ],
                &[],
            ),
            mutates_document: true,
            reads_color: false,
            supports_pointer_stream: true,
            supported_color_modes: all_modes(),
            limits: paint_limit(),
        });
        tools.push(ToolDescriptor {
            id: "eyedropper".into(),
            title: "Eyedropper".into(),
            description: "Read-only colour picker from the composite or a layer.".into(),
            parameter_schema: schema_object(
                &[
                    ("source", "string"),
                    ("layer_id", "string"),
                    ("frame_id", "string"),
                    ("frame_index", "integer"),
                ],
                &[],
            ),
            mutates_document: false,
            reads_color: true,
            supports_pointer_stream: true,
            supported_color_modes: all_modes(),
            limits: limits(1),
        });
        tools.push(ToolDescriptor {
            id: "paint_bucket".into(),
            title: "Paint Bucket".into(),
            description: "Flood fill by colour with tolerance, connectivity and source selection.".into(),
            parameter_schema: {
                let mut props = common_paint_props();
                props.extend([
                    ("tolerance", "integer"),
                    ("contiguous", "boolean"),
                    ("connectivity", "integer"),
                    ("source", "string"),
                ]);
                schema_object(&props, &["color"])
            },
            mutates_document: true,
            reads_color: true,
            supports_pointer_stream: true,
            supported_color_modes: all_modes(),
            limits: paint_limit(),
        });
        tools.push(ToolDescriptor {
            id: "line".into(),
            title: "Line".into(),
            description: "Straight line drawn with a square brush.".into(),
            parameter_schema: schema_object(&paint, &["from", "to", "color"]),
            mutates_document: true,
            reads_color: false,
            supports_pointer_stream: true,
            supported_color_modes: all_modes(),
            limits: paint_limit(),
        });
        tools.push(ToolDescriptor {
            id: "rectangle".into(),
            title: "Rectangle".into(),
            description: "Rectangle outline (or filled when filled=true).".into(),
            parameter_schema: schema_object(&paint, &["color"]),
            mutates_document: true,
            reads_color: false,
            supports_pointer_stream: true,
            supported_color_modes: all_modes(),
            limits: paint_limit(),
        });
        tools.push(ToolDescriptor {
            id: "filled_rectangle".into(),
            title: "Filled Rectangle".into(),
            description: "Filled rectangle.".into(),
            parameter_schema: schema_object(&paint, &["color"]),
            mutates_document: true,
            reads_color: false,
            supports_pointer_stream: true,
            supported_color_modes: all_modes(),
            limits: paint_limit(),
        });
        tools.push(ToolDescriptor {
            id: "ellipse".into(),
            title: "Ellipse".into(),
            description: "Ellipse outline inscribed into a bounding rectangle.".into(),
            parameter_schema: schema_object(&paint, &["color"]),
            mutates_document: true,
            reads_color: false,
            supports_pointer_stream: true,
            supported_color_modes: all_modes(),
            limits: paint_limit(),
        });
        tools.push(ToolDescriptor {
            id: "filled_ellipse".into(),
            title: "Filled Ellipse".into(),
            description: "Filled ellipse inscribed into a bounding rectangle.".into(),
            parameter_schema: schema_object(&paint, &["color"]),
            mutates_document: true,
            reads_color: false,
            supports_pointer_stream: true,
            supported_color_modes: all_modes(),
            limits: paint_limit(),
        });
        tools.push(ToolDescriptor {
            id: "selection".into(),
            title: "Selection".into(),
            description: "Rectangle, ellipse, polygon, colour-range or full-canvas selection operations."
                .into(),
            parameter_schema: schema_object(
                &[
                    ("operation", "string"),
                    ("shape", "object"),
                    ("layer_id", "string"),
                    ("frame_id", "string"),
                    ("frame_index", "integer"),
                ],
                &[],
            ),
            mutates_document: true,
            reads_color: true,
            supports_pointer_stream: true,
            supported_color_modes: all_modes(),
            limits: limits(1),
        });
        tools.push(ToolDescriptor {
            id: "move".into(),
            title: "Move".into(),
            description: "Moves a cel placement or the selected pixels (explicit modes).".into(),
            parameter_schema: schema_object(
                &[
                    ("dx", "integer"),
                    ("dy", "integer"),
                    ("mode", "string"),
                    ("layer_id", "string"),
                    ("frame_id", "string"),
                    ("frame_index", "integer"),
                ],
                &["dx", "dy"],
            ),
            mutates_document: true,
            reads_color: false,
            supports_pointer_stream: true,
            supported_color_modes: all_modes(),
            limits: limits(1),
        });
        tools.push(ToolDescriptor {
            id: "zoom".into(),
            title: "Zoom".into(),
            description: "View-only zoom/pan gesture returning a ViewIntent (never mutates the document)."
                .into(),
            parameter_schema: schema_object(
                &[
                    ("direction", "string"),
                    ("factor", "number"),
                    ("anchor", "object"),
                    ("fit", "boolean"),
                    ("pan", "object"),
                ],
                &[],
            ),
            mutates_document: false,
            reads_color: false,
            supports_pointer_stream: true,
            supported_color_modes: all_modes(),
            limits: limits(1),
        });
        Self {
            tools,
            catalog_version: "1.0".to_string(),
        }
    }

    /// Catalog version string.
    pub fn catalog_version(&self) -> &str {
        &self.catalog_version
    }

    /// All descriptors in catalog order.
    pub fn list(&self) -> &[ToolDescriptor] {
        &self.tools
    }

    /// Looks up a tool descriptor by id.
    pub fn get(&self, id: &str) -> Option<&ToolDescriptor> {
        self.tools.iter().find(|tool| tool.id == id)
    }

    /// Returns `true` when the id is registered.
    pub fn contains(&self, id: &str) -> bool {
        self.get(id).is_some()
    }

    /// Registers a custom/additional descriptor (additive extensibility hook).
    pub fn register(&mut self, descriptor: ToolDescriptor) -> CoreResult<()> {
        if self.tools.iter().any(|tool| tool.id == descriptor.id) {
            return Err(CoreError::new(
                ErrorCode::Conflict,
                format!("Tool {} is already registered", descriptor.id),
            )
            .with_details(JsonValue::object([("tool_id", descriptor.id.into())])));
        }
        self.tools.push(descriptor);
        Ok(())
    }

    /// Serializes the catalog to JSON (`tools/list` ready).
    pub fn to_json(&self) -> JsonValue {
        JsonValue::object([
            ("catalog_version", self.catalog_version.clone().into()),
            (
                "tools",
                JsonValue::array(self.tools.iter().map(ToolDescriptor::to_json)),
            ),
        ])
    }
}
