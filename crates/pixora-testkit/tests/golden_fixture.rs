//! Verifies the checked-in golden fixture used to demonstrate the golden-image workflow.
//!
//! Regenerate after an intentional image change:
//! `PIXORA_UPDATE_GOLDENS=1 cargo test -p pixora-testkit --test golden_fixture`
//! and commit `tests/goldens/checker_8x8.png`.

use std::path::PathBuf;

use pixora_testkit::{GoldenStatus, GoldenStore, RgbaImage};

fn checker() -> RgbaImage {
    RgbaImage::from_fn(8, 8, |x, y| {
        if (x / 2 + y / 2) % 2 == 0 {
            [26, 28, 44, 255]
        } else {
            [93, 39, 93, 255]
        }
    })
    .expect("valid image")
}

#[test]
fn golden_fixture_matches_checked_in_png() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("goldens");
    let store = GoldenStore::new(dir);
    let actual = checker();
    let updating = std::env::var("PIXORA_UPDATE_GOLDENS")
        .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let report = match store.compare("checker_8x8", &actual) {
        Ok(report) => report,
        Err(error) => panic!("checked-in golden mismatch (or invalid PNG): {error}"),
    };
    if updating {
        assert!(
            matches!(report.status, GoldenStatus::Created | GoldenStatus::Updated),
            "update mode expected the fixture to be (re)written, got {:?}",
            report.status
        );
    } else {
        assert_eq!(
            report.status,
            GoldenStatus::Matched,
            "golden fixture was missing (created) or updated; commit tests/goldens/checker_8x8.png"
        );
    }

    // Encoding is deterministic: decoding and re-encoding the golden yields identical bytes.
    let bytes = std::fs::read(&report.path).expect("read golden");
    let decoded = RgbaImage::decode_png(&bytes).expect("decode golden");
    assert_eq!(decoded, actual);
    assert_eq!(decoded.encode_png(), bytes);
}
