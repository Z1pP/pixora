//! Stage 9: compressed preview/export/save outputs through the Application API.

mod common;

use common::*;
use pixora_app::base64_decode;
use pixora_core::formats::pixora::PIXORA_MAGIC;
use pixora_core::formats::png::decode_png;
use pixora_core::util::JsonValue;
use pixora_testkit::TempWorkspace;

fn call_ok(t: &mut common::TestApp, op: &str, params: JsonValue) -> JsonValue {
    let response = call(&mut t.app, op, params, &ui());
    assert_ok(&response).clone()
}

#[test]
fn preview_export_and_save_use_compressed_deflate_and_roundtrip() {
    let mut t = test_app();
    let ws = TempWorkspace::new("stage9-compression");
    t.app
        .set_workspace_root(ws.root().to_path_buf())
        .expect("workspace root");
    let created = call_ok(
        &mut t,
        "create_document",
        obj(vec![
            ("width", 64.into()),
            ("height", 64.into()),
            ("color_mode", "rgba".into()),
        ]),
    );
    let doc = s(&created, "document_id").to_string();
    let layer = s(&created, "layer_id").to_string();
    call_ok(
        &mut t,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 8.into()),
                    ("y", 8.into()),
                    ("width", 48.into()),
                    ("height", 48.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#336699")),
        ]),
    );
    let raw_pixels = 64 * 64 * 4;

    // Preview PNG (app support encoder) compresses repetitive pixel rows.
    let preview = call_ok(
        &mut t,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "frame".into()),
            ("frame_index", 0.into()),
            ("scale", 1.into()),
            ("background", "transparent".into()),
        ]),
    );
    let preview_b64 = s(&preview, "preview.bytes_base64").to_string();
    let preview_bytes = base64_decode(&preview_b64).expect("preview base64");
    assert_eq!(
        &preview_bytes[..8],
        &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]
    );
    assert!(
        preview_bytes.len() < raw_pixels / 4,
        "preview PNG should be compressed, got {} bytes",
        preview_bytes.len()
    );
    let decoded_preview = decode_png(&preview_bytes, 1_000_000).unwrap();
    assert_eq!((decoded_preview.width, decoded_preview.height), (64, 64));
    // Deterministic preview encoding.
    let preview_again = call_ok(
        &mut t,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "frame".into()),
            ("frame_index", 0.into()),
            ("scale", 1.into()),
            ("background", "transparent".into()),
        ]),
    );
    assert_eq!(s(&preview_again, "preview.bytes_base64"), preview_b64);

    // export_png uses the core PNG encoder with the same compression path.
    let exported = call_ok(
        &mut t,
        "export_png",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "stage9/out.png".into()),
        ]),
    );
    let export_bytes = ws.read("stage9/out.png");
    assert_eq!(export_bytes.len() as i64, n(&exported, "output.bytes"));
    assert!(export_bytes.len() < raw_pixels / 4);
    let decoded_export = decode_png(&export_bytes, 1_000_000).unwrap();
    assert_eq!(decoded_export.rgba, decoded_preview.rgba);
    // Export is deterministic and independent from preview chunk layout.
    let artifact = call_ok(
        &mut t,
        "export_png",
        obj(vec![("document_id", doc.clone().into())]),
    );
    let artifact_id = s(&artifact, "output.artifact_id").to_string();
    let fetched = call_ok(
        &mut t,
        "get_artifact",
        obj(vec![
            ("artifact_id", artifact_id.into()),
            ("include_bytes", true.into()),
        ]),
    );
    let artifact_bytes = base64_decode(s(&fetched, "bytes_base64")).expect("artifact base64");
    assert_eq!(artifact_bytes, export_bytes);

    // Saved .pixora compresses META/DOCM/PIXL/EXTN via real DEFLATE and reopens
    // to the identical rendered preview.
    let saved = call_ok(
        &mut t,
        "save_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "stage9/compressed.pixora".into()),
        ]),
    );
    let file_bytes = ws.read("stage9/compressed.pixora");
    assert_eq!(file_bytes.len() as i64, n(&saved, "bytes_written"));
    assert_eq!(&file_bytes[..8], &PIXORA_MAGIC);
    assert!(
        file_bytes.len() < raw_pixels,
        "saved .pixora should be smaller than raw pixel payload, got {} bytes",
        file_bytes.len()
    );
    call_ok(
        &mut t,
        "close_document",
        obj(vec![("document_id", doc.clone().into())]),
    );
    let opened = call_ok(
        &mut t,
        "open_document",
        obj(vec![("path", "stage9/compressed.pixora".into())]),
    );
    let reopened = s(&opened, "document_id").to_string();
    assert_ne!(reopened, doc);
    let reopened_preview = call_ok(
        &mut t,
        "get_document_preview",
        obj(vec![
            ("document_id", reopened.into()),
            ("target", "frame".into()),
            ("frame_index", 0.into()),
            ("scale", 1.into()),
            ("background", "transparent".into()),
        ]),
    );
    assert_eq!(
        s(&reopened_preview, "preview.bytes_base64"),
        preview_b64,
        "reopened document must render identically"
    );
}
