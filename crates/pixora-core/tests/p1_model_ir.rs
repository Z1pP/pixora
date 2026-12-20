//! P1-01/P1-07 tests: ModelIr canonical JSON, strict parsing, round-trip and goldens.

mod support;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use pixora_core::color::{ColorMode, Palette, PaletteEntry, PixelFormat, Rgba8};
use pixora_core::model::{ContentDescriptor, ModelIr, DOCUMENT_FORMAT_VERSION};
use pixora_core::pixel::{CelContent, ContentStore, PixelBuffer, TileArena};
use pixora_core::util::{CoreError, CoreResult, ErrorCode, JsonValue};
use support::*;

fn obj_mut(value: &mut JsonValue) -> &mut BTreeMap<String, JsonValue> {
    match value {
        JsonValue::Object(map) => map,
        _ => panic!("expected JSON object"),
    }
}

fn obj_at<'a>(root: &'a mut JsonValue, path: &[&str]) -> &'a mut BTreeMap<String, JsonValue> {
    let mut current = root;
    for key in path {
        current = match current {
            JsonValue::Object(map) => map
                .get_mut(*key)
                .unwrap_or_else(|| panic!("missing object field {key}")),
            _ => panic!("expected JSON object while walking to {key}"),
        };
    }
    obj_mut(current)
}

fn parse_mutated(base: &JsonValue, mutate: impl FnOnce(&mut JsonValue)) -> CoreResult<ModelIr> {
    let mut value = base.clone();
    mutate(&mut value);
    ModelIr::from_json(&value)
}

fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("goldens")
        .join(name)
}

fn assert_path(error: &CoreError, code: ErrorCode, expected_path: &str) {
    assert_eq!(error.code, code, "unexpected code: {error:?}");
    assert_eq!(
        error_path(error).as_deref(),
        Some(expected_path),
        "unexpected path: {error:?}"
    );
}

#[test]
fn ir_roundtrip_for_all_color_modes() {
    for mode in [ColorMode::Rgba, ColorMode::Indexed, ColorMode::Grayscale] {
        let (doc, policy) = fixture(mode);
        let ir = doc.to_ir();
        assert_eq!(ir.document_format, DOCUMENT_FORMAT_VERSION);
        let json = ir.to_json();
        let text = json.to_json_string();
        assert_eq!(ir.to_json_string(), text);
        assert!(!text.contains('\n'));
        assert_eq!(JsonValue::parse(&text).unwrap(), json);

        let parsed = ModelIr::from_json_with_policy(&json, &policy).unwrap();
        assert_eq!(parsed, ir);
        assert_eq!(parsed.to_json(), json);
        assert_eq!(parsed.to_json_string(), text);
        let parsed_again = ModelIr::from_json_with_policy(&parsed.to_json(), &policy).unwrap();
        assert_eq!(parsed_again, parsed);

        let rebuilt = parsed
            .clone()
            .into_document_with_policy(
                doc.id.clone(),
                doc.revision,
                doc.contents.clone(),
                Arc::clone(&doc.tile_arena),
                &policy,
            )
            .unwrap();
        assert_eq!(rebuilt, doc, "round-trip mismatch for {mode:?}");
        rebuilt.validate(&policy).unwrap();
        assert_eq!(rebuilt.to_ir().to_json_string(), text);

        let from_json = ModelIr::from_json_str(&text).unwrap();
        assert_eq!(from_json, parsed);
    }
}

#[test]
fn ir_canonicalizes_layer_cel_palette_and_content_order() {
    let (doc, _policy) = fixture(ColorMode::Rgba);
    let expected_ir = doc.to_ir();
    let expected_json = expected_ir.to_json_string();
    let expected_layers: Vec<String> = expected_ir
        .layers
        .iter()
        .map(|layer| layer.id.as_str().to_string())
        .collect();
    assert_eq!(
        expected_layers,
        vec!["lyr_bg", "lyr_a", "lyr_group", "lyr_child", "lyr_clip"]
    );
    let expected_cels: Vec<(String, String)> = expected_ir
        .cels
        .iter()
        .map(|cel| {
            (
                cel.layer_id.as_str().to_string(),
                cel.frame_id.as_str().to_string(),
            )
        })
        .collect();
    assert_eq!(
        expected_cels,
        vec![
            ("lyr_a".into(), "frm_1".into()),
            ("lyr_child".into(), "frm_1".into()),
            ("lyr_clip".into(), "frm_1".into()),
            ("lyr_a".into(), "frm_2".into()),
            ("lyr_child".into(), "frm_2".into()),
        ]
    );

    // Shuffle vector orders that carry no semantic meaning; serialization is identical.
    let (mut shuffled, _policy) = fixture(ColorMode::Rgba);
    shuffled.sprite.layers.reverse();
    shuffled.sprite.cels.reverse();
    let shuffled_ir = shuffled.to_ir();
    assert_eq!(shuffled_ir, expected_ir);
    assert_eq!(shuffled_ir.to_json_string(), expected_json);

    // Palettes are sorted by frame position by canonicalization even if given reversed.
    let (mut doc, _policy) = fixture(ColorMode::Rgba);
    let second = Palette {
        id: pid("pal_frame2"),
        frame_id: fid("frm_2"),
        entries: vec![PaletteEntry::new(Rgba8::opaque(9, 9, 9))],
        name: None,
        source: None,
        transparent_index: None,
    };
    doc.sprite.palette_set.palettes = vec![second, doc.sprite.palette_set.palettes[0].clone()];
    let ir = doc.to_ir();
    let ids: Vec<&str> = ir.palettes.iter().map(|palette| palette.id.as_str()).collect();
    assert_eq!(ids, vec!["pal_ref", "pal_frame2"]);
    let json = ir.to_json();
    let json_palettes = json.get("palettes").unwrap().as_array().unwrap();
    assert_eq!(
        json_palettes[0].get("id").and_then(JsonValue::as_str),
        Some("pal_ref")
    );
    assert_eq!(
        json_palettes[1].get("id").and_then(JsonValue::as_str),
        Some("pal_frame2")
    );
}

#[test]
fn ir_json_shape_and_field_names() {
    let (doc, _policy) = fixture(ColorMode::Rgba);
    let value = doc.to_ir().to_json();

    // Canonical top-level keys (lexicographic).
    let keys: Vec<&str> = value.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        vec![
            "activePaletteId",
            "canvas",
            "cels",
            "colorMode",
            "colorSpace",
            "contents",
            "documentFormat",
            "frames",
            "layers",
            "metadata",
            "palettes",
            "settings",
            "tags",
        ]
    );
    assert_eq!(value.get("documentFormat").and_then(JsonValue::as_i64), Some(1));
    assert_eq!(value.get("colorMode").and_then(JsonValue::as_str), Some("rgba"));
    assert_eq!(value.get("colorSpace").and_then(JsonValue::as_str), Some("sRGB"));
    assert_eq!(
        value.get("activePaletteId").and_then(JsonValue::as_str),
        Some("pal_ref")
    );

    let canvas = value.get("canvas").unwrap();
    let ratio = canvas.get("pixelRatio").unwrap();
    assert_eq!(ratio.get("w").and_then(JsonValue::as_i64), Some(1));
    assert_eq!(ratio.get("h").and_then(JsonValue::as_i64), Some(1));

    let contents = value.get("contents").unwrap().as_array().unwrap();
    assert_eq!(contents.len(), 1);
    let descriptor_keys: Vec<&str> = contents[0]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(descriptor_keys, vec!["contentId", "format", "height", "width"]);
    assert_eq!(
        contents[0].get("contentId").and_then(JsonValue::as_str),
        Some("cnt_1")
    );
    assert_eq!(
        contents[0].get("format").and_then(JsonValue::as_str),
        Some("rgba8")
    );
    assert_eq!(contents[0].get("width").and_then(JsonValue::as_i64), Some(4));
    assert_eq!(contents[0].get("height").and_then(JsonValue::as_i64), Some(4));

    let layers = value.get("layers").unwrap().as_array().unwrap();
    let layer_keys: Vec<&str> = layers[0]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        layer_keys,
        vec![
            "blendMode",
            "clipping",
            "flags",
            "id",
            "kind",
            "name",
            "opacity",
            "order",
            "parentId",
        ]
    );
    assert_eq!(layers[0].get("parentId"), Some(&JsonValue::Null));
    assert_eq!(
        layers[0].get("blendMode").and_then(JsonValue::as_str),
        Some("normal")
    );
    assert!(layers[0].get("userData").is_none());
    assert_eq!(
        layers[1]
            .get("userData")
            .and_then(|v| v.get("role"))
            .and_then(JsonValue::as_str),
        Some("hero")
    );
    let flags = layers[0].get("flags").unwrap();
    assert_eq!(flags.get("visible").and_then(JsonValue::as_bool), Some(true));
    assert_eq!(flags.get("locked").and_then(JsonValue::as_bool), Some(true));
    assert_eq!(flags.get("background").and_then(JsonValue::as_bool), Some(true));

    let cels = value.get("cels").unwrap().as_array().unwrap();
    let cel0 = &cels[0];
    assert_eq!(cel0.get("layerId").and_then(JsonValue::as_str), Some("lyr_a"));
    assert_eq!(cel0.get("frameId").and_then(JsonValue::as_str), Some("frm_1"));
    assert_eq!(cel0.get("contentId").and_then(JsonValue::as_str), Some("cnt_1"));
    assert_eq!(cel0.get("x").and_then(JsonValue::as_i64), Some(-2));
    assert_eq!(cel0.get("y").and_then(JsonValue::as_i64), Some(1));
    assert_eq!(cel0.get("opacity").and_then(JsonValue::as_i64), Some(255));
    assert_eq!(cel0.get("zIndex").and_then(JsonValue::as_i64), Some(0));

    let tags = value.get("tags").unwrap().as_array().unwrap();
    assert_eq!(
        tags[0].get("direction").and_then(JsonValue::as_str),
        Some("forward")
    );
    assert_eq!(tags[0].get("color").and_then(JsonValue::as_str), Some("#FF8800"));
    assert_eq!(tags[0].get("repeat").and_then(JsonValue::as_i64), Some(0));

    let palettes = value.get("palettes").unwrap().as_array().unwrap();
    let palette0 = &palettes[0];
    assert_eq!(palette0.get("id").and_then(JsonValue::as_str), Some("pal_ref"));
    assert!(palette0.get("transparentIndex").is_none());
    let entries = palette0.get("entries").unwrap().as_array().unwrap();
    assert_eq!(
        entries[0].get("color").and_then(JsonValue::as_str),
        Some("#FF0000")
    );
    assert_eq!(entries[0].get("name").and_then(JsonValue::as_str), Some("Red"));

    let settings = value.get("settings").unwrap();
    let grid = settings.get("grid").unwrap();
    assert_eq!(grid.get("originX").and_then(JsonValue::as_i64), Some(0));
    assert_eq!(
        settings.get("snapToGrid").and_then(JsonValue::as_bool),
        Some(true)
    );
    assert_eq!(
        settings
            .get("backgroundColorPreference")
            .and_then(JsonValue::as_str),
        Some("checker")
    );
    assert!(settings.get("userData").is_some());

    let metadata = value.get("metadata").unwrap();
    assert_eq!(metadata.get("title").and_then(JsonValue::as_str), Some("Hero"));
    assert_eq!(
        metadata.get("appVersion").and_then(JsonValue::as_str),
        Some("1.0.0")
    );
    assert_eq!(
        metadata
            .get("custom")
            .and_then(|v| v.get("author"))
            .and_then(JsonValue::as_str),
        Some("pixel-artist")
    );
    assert!(metadata.get("extensions").is_none());
}

#[test]
fn ir_indexed_golden_shape() {
    let (doc, _policy) = fixture(ColorMode::Indexed);
    let value = doc.to_ir().to_json();
    assert_eq!(
        value.get("colorMode").and_then(JsonValue::as_str),
        Some("indexed")
    );
    assert_eq!(
        value.get("activePaletteId").and_then(JsonValue::as_str),
        Some("pal_1")
    );
    let contents = value.get("contents").unwrap().as_array().unwrap();
    assert_eq!(
        contents[0].get("format").and_then(JsonValue::as_str),
        Some("indexed8")
    );
    let palette = &value.get("palettes").unwrap().as_array().unwrap()[0];
    assert_eq!(
        palette.get("transparentIndex").and_then(JsonValue::as_i64),
        Some(0)
    );
    let entries = palette.get("entries").unwrap().as_array().unwrap();
    assert_eq!(entries.len(), 4);
    assert_eq!(
        entries[0].get("color").and_then(JsonValue::as_str),
        Some("#00000000")
    );
    assert_eq!(
        entries[1].get("color").and_then(JsonValue::as_str),
        Some("#FF0000")
    );
    assert_eq!(entries[1].get("name").and_then(JsonValue::as_str), Some("Red"));
}

#[test]
fn ir_golden_json_is_stable() {
    for (mode, file) in [
        (ColorMode::Rgba, "p1_model_rgba.json"),
        (ColorMode::Indexed, "p1_model_indexed.json"),
    ] {
        let (doc, policy) = fixture(mode);
        let actual = doc.to_ir().to_json_string();
        let expected_path = golden_path(file);
        let expected = std::fs::read_to_string(&expected_path)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", expected_path.display()));
        assert_eq!(actual, expected.trim_end(), "golden mismatch for {file}");
        let parsed = ModelIr::from_json_with_policy(&JsonValue::parse(&expected).unwrap(), &policy).unwrap();
        assert_eq!(parsed.to_json_string(), expected.trim_end());
    }
}

#[test]
#[ignore = "helper: run with PIXORA_WRITE_P1_GOLDENS=1 to regenerate P1 ModelIr goldens"]
fn write_p1_goldens() {
    if std::env::var("PIXORA_WRITE_P1_GOLDENS").ok().as_deref() != Some("1") {
        panic!("set PIXORA_WRITE_P1_GOLDENS=1 to rewrite golden files");
    }
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("goldens");
    std::fs::create_dir_all(&dir).unwrap();
    for (mode, file) in [
        (ColorMode::Rgba, "p1_model_rgba.json"),
        (ColorMode::Indexed, "p1_model_indexed.json"),
    ] {
        let (doc, _policy) = fixture(mode);
        let mut text = doc.to_ir().to_json_string();
        text.push('\n');
        std::fs::write(dir.join(file), text).unwrap();
    }
}

#[test]
fn ir_parse_errors_are_strict_and_structured() {
    let (doc, _policy) = fixture(ColorMode::Rgba);
    let base = doc.to_ir().to_json();

    // Root type, missing fields, unknown fields.
    let err = ModelIr::from_json(&JsonValue::Array(vec![])).unwrap_err();
    assert_path(&err, ErrorCode::InvalidArgument, "");

    let err = parse_mutated(&base, |v| {
        obj_mut(v).remove("canvas");
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::InvalidArgument, "canvas");

    let err = parse_mutated(&base, |v| {
        obj_mut(v).remove("metadata");
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::InvalidArgument, "metadata");

    let err = parse_mutated(&base, |v| {
        obj_mut(v).insert("extra".into(), JsonValue::Bool(true));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::FormatUnsupported, "extra");

    let err = parse_mutated(&base, |v| {
        let layers = match v {
            JsonValue::Object(map) => match map.get_mut("layers").unwrap() {
                JsonValue::Array(items) => items,
                _ => panic!("layers must be an array"),
            },
            _ => panic!("root must be an object"),
        };
        obj_mut(&mut layers[0]).insert("extra".into(), JsonValue::Bool(true));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::FormatUnsupported, "layers[0].extra");

    let err = parse_mutated(&base, |v| {
        let layers = match v {
            JsonValue::Object(map) => match map.get_mut("layers").unwrap() {
                JsonValue::Array(items) => items,
                _ => panic!("layers must be an array"),
            },
            _ => panic!("root must be an object"),
        };
        let flags = match obj_mut(&mut layers[0]).get_mut("flags").unwrap() {
            JsonValue::Object(map) => map,
            _ => panic!("flags must be an object"),
        };
        flags.insert("oops".into(), JsonValue::Bool(false));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::FormatUnsupported, "layers[0].flags.oops");

    // Wrong types and numeric ranges.
    let err = parse_mutated(&base, |v| {
        obj_at(v, &["canvas"]).insert("width".into(), JsonValue::String("8".into()));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::InvalidArgument, "canvas.width");
    assert_eq!(
        err.details
            .as_ref()
            .unwrap()
            .get("expected")
            .and_then(JsonValue::as_str),
        Some("integer")
    );

    let err = parse_mutated(&base, |v| {
        let layers = match v {
            JsonValue::Object(map) => match map.get_mut("layers").unwrap() {
                JsonValue::Array(items) => items,
                _ => panic!("layers must be an array"),
            },
            _ => panic!("root must be an object"),
        };
        obj_mut(&mut layers[0]).insert("opacity".into(), JsonValue::Int(300));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::ValueOutOfRange, "layers[0].opacity");

    let err = parse_mutated(&base, |v| {
        let layers = match v {
            JsonValue::Object(map) => match map.get_mut("layers").unwrap() {
                JsonValue::Array(items) => items,
                _ => panic!("layers must be an array"),
            },
            _ => panic!("root must be an object"),
        };
        obj_mut(&mut layers[0]).insert("order".into(), JsonValue::Int(-1));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::ValueOutOfRange, "layers[0].order");

    // documentFormat version handling.
    let err = parse_mutated(&base, |v| {
        obj_mut(v).insert("documentFormat".into(), JsonValue::Int(2));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::FormatUnsupported, "documentFormat");
    assert_eq!(
        err.details
            .as_ref()
            .unwrap()
            .get("actualDocumentFormat")
            .and_then(JsonValue::as_i64),
        Some(2)
    );
    assert_eq!(
        err.details
            .as_ref()
            .unwrap()
            .get("supportedDocumentFormat")
            .and_then(JsonValue::as_i64),
        Some(1)
    );

    let err = parse_mutated(&base, |v| {
        obj_mut(v).insert("documentFormat".into(), JsonValue::Int(0));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::InvalidArgument, "documentFormat");

    let err = parse_mutated(&base, |v| {
        obj_mut(v).insert("documentFormat".into(), JsonValue::String("1".into()));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::InvalidArgument, "documentFormat");

    // Enum values.
    let err = parse_mutated(&base, |v| {
        obj_mut(v).insert("colorMode".into(), JsonValue::String("cmyk".into()));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::InvalidArgument, "colorMode");

    let err = parse_mutated(&base, |v| {
        obj_mut(v).insert("colorSpace".into(), JsonValue::String("SRGB".into()));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::InvalidArgument, "colorSpace");

    let err = parse_mutated(&base, |v| {
        let layers = match v {
            JsonValue::Object(map) => match map.get_mut("layers").unwrap() {
                JsonValue::Array(items) => items,
                _ => panic!("layers must be an array"),
            },
            _ => panic!("root must be an object"),
        };
        obj_mut(&mut layers[0]).insert("blendMode".into(), JsonValue::String("vivid_light".into()));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::InvalidArgument, "layers[0].blendMode");

    let err = parse_mutated(&base, |v| {
        let tags = match v {
            JsonValue::Object(map) => match map.get_mut("tags").unwrap() {
                JsonValue::Array(items) => items,
                _ => panic!("tags must be an array"),
            },
            _ => panic!("root must be an object"),
        };
        obj_mut(&mut tags[0]).insert("direction".into(), JsonValue::String("sideways".into()));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::InvalidArgument, "tags[0].direction");

    // Colors.
    let err = parse_mutated(&base, |v| {
        let tags = match v {
            JsonValue::Object(map) => match map.get_mut("tags").unwrap() {
                JsonValue::Array(items) => items,
                _ => panic!("tags must be an array"),
            },
            _ => panic!("root must be an object"),
        };
        obj_mut(&mut tags[0]).insert("color".into(), JsonValue::String("#FFF".into()));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::InvalidArgument, "tags[0].color");

    let err = parse_mutated(&base, |v| {
        let palettes = match v {
            JsonValue::Object(map) => match map.get_mut("palettes").unwrap() {
                JsonValue::Array(items) => items,
                _ => panic!("palettes must be an array"),
            },
            _ => panic!("root must be an object"),
        };
        let entries = match obj_mut(&mut palettes[0]).get_mut("entries").unwrap() {
            JsonValue::Array(items) => items,
            _ => panic!("entries must be an array"),
        };
        obj_mut(&mut entries[0]).insert("color".into(), JsonValue::String("#123".into()));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::InvalidColor, "palettes[0].entries[0].color");

    // Malformed and unknown references.
    let err = parse_mutated(&base, |v| {
        let cels = match v {
            JsonValue::Object(map) => match map.get_mut("cels").unwrap() {
                JsonValue::Array(items) => items,
                _ => panic!("cels must be an array"),
            },
            _ => panic!("root must be an object"),
        };
        obj_mut(&mut cels[0]).insert("frameId".into(), JsonValue::String("bad".into()));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::InvalidArgument, "cels[0].frameId");

    let err = parse_mutated(&base, |v| {
        let cels = match v {
            JsonValue::Object(map) => match map.get_mut("cels").unwrap() {
                JsonValue::Array(items) => items,
                _ => panic!("cels must be an array"),
            },
            _ => panic!("root must be an object"),
        };
        obj_mut(&mut cels[0]).insert("frameId".into(), JsonValue::String("frm_missing".into()));
    })
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::FrameNotFound);
    let path = error_path(&err).unwrap();
    assert!(path.starts_with("cels[") && path.ends_with("].frameId"), "{path}");

    let err = parse_mutated(&base, |v| {
        let cels = match v {
            JsonValue::Object(map) => match map.get_mut("cels").unwrap() {
                JsonValue::Array(items) => items,
                _ => panic!("cels must be an array"),
            },
            _ => panic!("root must be an object"),
        };
        obj_mut(&mut cels[0]).insert("layerId".into(), JsonValue::String("lyr_missing".into()));
    })
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::LayerNotFound);
    let path = error_path(&err).unwrap();
    assert!(path.starts_with("layers[") || path.starts_with("cels["), "{path}");

    // userData / custom must be JSON objects.
    let err = parse_mutated(&base, |v| {
        obj_at(v, &["metadata"]).insert("custom".into(), JsonValue::Int(5));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::InvalidArgument, "metadata.custom");

    let err = parse_mutated(&base, |v| {
        obj_at(v, &["settings"]).insert("userData".into(), JsonValue::Array(vec![]));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::InvalidArgument, "settings.userData");

    // Content descriptors: wrong format, duplicates, zero size.
    let err = parse_mutated(&base, |v| {
        let contents = match v {
            JsonValue::Object(map) => match map.get_mut("contents").unwrap() {
                JsonValue::Array(items) => items,
                _ => panic!("contents must be an array"),
            },
            _ => panic!("root must be an object"),
        };
        obj_mut(&mut contents[0]).insert("format".into(), JsonValue::String("indexed8".into()));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::UnsupportedColorMode, "contents[0].format");

    let err = parse_mutated(&base, |v| {
        let contents = match v {
            JsonValue::Object(map) => match map.get_mut("contents").unwrap() {
                JsonValue::Array(items) => items,
                _ => panic!("contents must be an array"),
            },
            _ => panic!("root must be an object"),
        };
        let duplicate = contents[0].clone();
        contents.push(duplicate);
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::InvalidArgument, "contents[1].contentId");

    let err = parse_mutated(&base, |v| {
        let contents = match v {
            JsonValue::Object(map) => match map.get_mut("contents").unwrap() {
                JsonValue::Array(items) => items,
                _ => panic!("contents must be an array"),
            },
            _ => panic!("root must be an object"),
        };
        obj_mut(&mut contents[0]).insert("width".into(), JsonValue::Int(0));
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::ValueOutOfRange, "contents[0].width");

    // Missing descriptor for a cel content.
    let err = parse_mutated(&base, |v| {
        obj_mut(v).insert("contents".into(), JsonValue::Array(vec![]));
    })
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
    let path = error_path(&err).unwrap();
    assert!(
        path.starts_with("cels[") && path.ends_with("].contentId"),
        "{path}"
    );

    // Invalid JSON text and array instead of object for a list field.
    let err = ModelIr::from_json_str("{").unwrap_err();
    assert_path(&err, ErrorCode::InvalidArgument, "");

    let err = parse_mutated(&base, |v| {
        obj_mut(v).insert("layers".into(), JsonValue::empty_object());
    })
    .unwrap_err();
    assert_path(&err, ErrorCode::InvalidArgument, "layers");
}

#[test]
fn into_document_validates_content_descriptors_and_store() {
    let (doc, policy) = fixture(ColorMode::Rgba);
    let ir = doc.to_ir();

    // Missing actual content in the store.
    let empty_store = ContentStore::new();
    let err = ir
        .clone()
        .into_document_with_policy(
            doc.id.clone(),
            doc.revision,
            empty_store,
            Arc::clone(&doc.tile_arena),
            &policy,
        )
        .unwrap_err();
    assert_path(&err, ErrorCode::NotFound, "contents[0].contentId");

    // Stored content disagrees with descriptor dimensions.
    let other_arena = Arc::new(TileArena::new());
    let mut store = ContentStore::new();
    let small =
        PixelBuffer::from_raw(PixelFormat::Rgba8, 2, 2, 0, &[0u8; 16], Arc::clone(&other_arena)).unwrap();
    store.insert(CelContent::new(cid("cnt_1"), small));
    let err = ir
        .clone()
        .into_document_with_policy(
            doc.id.clone(),
            doc.revision,
            store,
            Arc::clone(&doc.tile_arena),
            &policy,
        )
        .unwrap_err();
    assert_path(&err, ErrorCode::InvalidArgument, "contents[0]");
    assert_eq!(
        err.details
            .as_ref()
            .unwrap()
            .get("expectedWidth")
            .and_then(JsonValue::as_i64),
        Some(4)
    );
    assert_eq!(
        err.details
            .as_ref()
            .unwrap()
            .get("actualWidth")
            .and_then(JsonValue::as_i64),
        Some(2)
    );

    // Format mismatch in descriptor fails earlier during IR validation.
    let mut bad_descriptor = ir.clone();
    bad_descriptor.contents[0].format = PixelFormat::Indexed8;
    let err = bad_descriptor
        .into_document_with_policy(
            doc.id.clone(),
            doc.revision,
            doc.contents.clone(),
            Arc::clone(&doc.tile_arena),
            &policy,
        )
        .unwrap_err();
    assert_path(&err, ErrorCode::UnsupportedColorMode, "contents[0].format");

    // Revision 0 is rejected by document validation after reconstruction checks.
    let err = ir
        .clone()
        .into_document_with_policy(
            doc.id.clone(),
            0,
            doc.contents.clone(),
            Arc::clone(&doc.tile_arena),
            &policy,
        )
        .unwrap_err();
    assert_path(&err, ErrorCode::InvalidArgument, "revision");

    // descriptor documentFormat must be supported.
    let mut future = ir.clone();
    future.document_format = DOCUMENT_FORMAT_VERSION + 1;
    let err = future
        .into_document_with_policy(
            doc.id.clone(),
            doc.revision,
            doc.contents.clone(),
            Arc::clone(&doc.tile_arena),
            &policy,
        )
        .unwrap_err();
    assert_path(&err, ErrorCode::FormatUnsupported, "documentFormat");

    // Unreferenced content in the store is allowed, but Document::to_ir emits only referenced descriptors.
    let (mut doc_with_extra, _policy) = fixture(ColorMode::Rgba);
    let extra_buf = PixelBuffer::from_raw(
        PixelFormat::Rgba8,
        1,
        1,
        0,
        &[1, 2, 3, 255],
        Arc::clone(&doc_with_extra.tile_arena),
    )
    .unwrap();
    doc_with_extra
        .contents
        .insert(CelContent::new(cid("cnt_unused"), extra_buf));
    let extra_ir = doc_with_extra.to_ir();
    assert_eq!(extra_ir.contents.len(), 1);
    assert_eq!(extra_ir.contents[0].content_id, cid("cnt_1"));
    let rebuilt = extra_ir
        .clone()
        .into_document_with_policy(
            doc_with_extra.id.clone(),
            doc_with_extra.revision,
            doc_with_extra.contents.clone(),
            Arc::clone(&doc_with_extra.tile_arena),
            &policy,
        )
        .unwrap();
    assert_eq!(rebuilt, doc_with_extra);
    assert_eq!(rebuilt.contents.len(), 2);
}

#[test]
fn content_descriptor_from_content_and_ir_validate() {
    let (doc, policy) = fixture(ColorMode::Rgba);
    let content = doc.contents.get(&cid("cnt_1")).unwrap();
    let descriptor = ContentDescriptor::from_content(content);
    assert_eq!(
        descriptor,
        ContentDescriptor {
            content_id: cid("cnt_1"),
            format: PixelFormat::Rgba8,
            width: 4,
            height: 4,
        }
    );
    let ir = doc.to_ir();
    ir.validate(&policy).unwrap();
    let (indexed_doc, indexed_policy) = fixture(ColorMode::Indexed);
    indexed_doc.to_ir().validate(&indexed_policy).unwrap();
}
