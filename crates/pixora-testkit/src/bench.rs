//! Benchmark harness scaffold: time measurements, JSON results, baseline comparison.
//!
//! Timing numbers are inherently environment-dependent. This harness records
//! raw nanosecond samples (min/median/p95/mean) as JSON and compares against a
//! stored baseline with a caller-provided tolerance. Actual performance
//! budgets are defined after the first baseline runs (see
//! `18_PERFORMANCE_ARCHITECTURE.md` §10).

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Instant;

use pixora_core::util::{JsonError, JsonValue, ToJson};

use crate::naming::validate_simple_name;

/// Error produced by the benchmark harness.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BenchError {
    /// Human-readable description.
    pub message: String,
}

impl BenchError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for BenchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for BenchError {}

impl From<JsonError> for BenchError {
    fn from(value: JsonError) -> Self {
        BenchError::new(value.to_string())
    }
}

/// Aggregated timing result for one benchmark.
#[derive(Clone, Debug, PartialEq)]
pub struct BenchResult {
    /// Benchmark name.
    pub name: String,
    /// Number of measured iterations.
    pub iterations: u32,
    /// Fastest sample (ns).
    pub min_ns: u64,
    /// Median sample (ns).
    pub median_ns: u64,
    /// 95th percentile (nearest-rank, ns).
    pub p95_ns: u64,
    /// Arithmetic mean (ns).
    pub mean_ns: u64,
}

impl BenchResult {
    /// Converts to JSON.
    pub fn to_json_value(&self) -> JsonValue {
        JsonValue::object([
            ("name", self.name.clone().into()),
            ("iterations", self.iterations.into()),
            ("unit", "ns".into()),
            ("min_ns", self.min_ns.into()),
            ("median_ns", self.median_ns.into()),
            ("p95_ns", self.p95_ns.into()),
            ("mean_ns", self.mean_ns.into()),
        ])
    }

    /// Parses a benchmark result from JSON.
    pub fn from_json(value: &JsonValue) -> Result<Self, BenchError> {
        let name = value
            .get("name")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| BenchError::new("benchmark JSON is missing string field 'name'"))?
            .to_string();
        Ok(Self {
            name,
            iterations: json_u64(value, "iterations")?
                .try_into()
                .map_err(|_| BenchError::new("'iterations' does not fit u32"))?,
            min_ns: json_u64(value, "min_ns")?,
            median_ns: json_u64(value, "median_ns")?,
            p95_ns: json_u64(value, "p95_ns")?,
            mean_ns: json_u64(value, "mean_ns")?,
        })
    }
}

impl ToJson for BenchResult {
    fn to_json(&self) -> JsonValue {
        self.to_json_value()
    }
}

fn json_u64(value: &JsonValue, key: &str) -> Result<u64, BenchError> {
    let raw = value
        .get(key)
        .and_then(JsonValue::as_i64)
        .ok_or_else(|| BenchError::new(format!("benchmark JSON is missing integer field '{key}'")))?;
    u64::try_from(raw).map_err(|_| BenchError::new(format!("'{key}' must be non-negative")))
}

/// Comparison of the current run with a stored baseline.
#[derive(Clone, Debug, PartialEq)]
pub enum BaselineVerdict {
    /// No baseline file existed; nothing to compare.
    NoBaseline,
    /// Baseline was written/overwritten because updates were enabled.
    BaselineUpdated,
    /// Current run is within the requested tolerance.
    WithinTolerance {
        /// Percentage change of median relative to baseline.
        median_delta_pct: f64,
        /// Percentage change of p95 relative to baseline.
        p95_delta_pct: f64,
    },
    /// Current run exceeded the tolerance (for median or p95).
    Regression {
        /// Percentage change of median relative to baseline.
        median_delta_pct: f64,
        /// Percentage change of p95 relative to baseline.
        p95_delta_pct: f64,
    },
}

impl BaselineVerdict {
    /// Converts the verdict to JSON (`kind` plus delta percentages when present).
    pub fn to_json_value(&self) -> JsonValue {
        let mut obj = JsonValue::object([("kind", self.kind().into())]);
        match self {
            BaselineVerdict::WithinTolerance {
                median_delta_pct,
                p95_delta_pct,
            }
            | BaselineVerdict::Regression {
                median_delta_pct,
                p95_delta_pct,
            } => {
                obj.insert("median_delta_pct", *median_delta_pct);
                obj.insert("p95_delta_pct", *p95_delta_pct);
            }
            BaselineVerdict::NoBaseline | BaselineVerdict::BaselineUpdated => {}
        }
        obj
    }

    /// Returns `true` for [`BaselineVerdict::Regression`].
    pub fn is_regression(&self) -> bool {
        matches!(self, BaselineVerdict::Regression { .. })
    }

    fn kind(&self) -> &'static str {
        match self {
            BaselineVerdict::NoBaseline => "no_baseline",
            BaselineVerdict::BaselineUpdated => "baseline_updated",
            BaselineVerdict::WithinTolerance { .. } => "within_tolerance",
            BaselineVerdict::Regression { .. } => "regression",
        }
    }
}

impl ToJson for BaselineVerdict {
    fn to_json(&self) -> JsonValue {
        self.to_json_value()
    }
}

/// Complete outcome of recording a benchmark run.
#[derive(Clone, Debug, PartialEq)]
pub struct BenchReport {
    /// Measured result.
    pub result: BenchResult,
    /// Baseline comparison verdict.
    pub verdict: BaselineVerdict,
    /// Path of the written result JSON.
    pub output_path: PathBuf,
    /// Baseline path if it existed or was written.
    pub baseline_path: Option<PathBuf>,
}

impl BenchReport {
    /// Converts the report to JSON.
    pub fn to_json_value(&self) -> JsonValue {
        let mut obj = JsonValue::object([
            ("result", self.result.to_json()),
            ("verdict", self.verdict.to_json()),
            (
                "output_path",
                self.output_path.to_string_lossy().into_owned().into(),
            ),
        ]);
        if let Some(path) = &self.baseline_path {
            obj.insert("baseline_path", path.to_string_lossy().into_owned());
        }
        obj
    }
}

impl ToJson for BenchReport {
    fn to_json(&self) -> JsonValue {
        self.to_json_value()
    }
}

/// Records benchmark measurements under a directory.
#[derive(Clone, Debug)]
pub struct BenchHarness {
    dir: PathBuf,
    update_baselines: Option<bool>,
}

impl BenchHarness {
    /// Creates a harness storing JSON in `dir`.
    ///
    /// Baseline updates are controlled by `PIXORA_UPDATE_BASELINES=1`.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            update_baselines: None,
        }
    }

    /// Creates a harness with explicit baseline update mode.
    pub fn with_update_baselines(dir: impl Into<PathBuf>, update_baselines: bool) -> Self {
        Self {
            dir: dir.into(),
            update_baselines: Some(update_baselines),
        }
    }

    /// Directory used by the harness.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn should_update(&self) -> bool {
        match self.update_baselines {
            Some(value) => value,
            None => std::env::var("PIXORA_UPDATE_BASELINES")
                .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
                .unwrap_or(false),
        }
    }

    /// Path of the latest result JSON for `name`.
    pub fn output_path(&self, name: &str) -> Result<PathBuf, BenchError> {
        validate_simple_name("benchmark", name).map_err(BenchError::new)?;
        Ok(self.dir.join(format!("{name}.json")))
    }

    /// Path of the baseline JSON for `name`.
    pub fn baseline_path(&self, name: &str) -> Result<PathBuf, BenchError> {
        validate_simple_name("benchmark", name).map_err(BenchError::new)?;
        Ok(self.dir.join("baseline").join(format!("{name}.json")))
    }

    /// Measures `f` and aggregates timings. `warmup` iterations are not recorded.
    ///
    /// # Panics
    /// Panics if `iterations == 0`.
    pub fn measure<F: FnMut()>(&self, name: &str, iterations: u32, warmup: u32, mut f: F) -> BenchResult {
        assert!(iterations > 0, "benchmark iterations must be > 0");
        for _ in 0..warmup {
            f();
        }
        let mut samples = Vec::with_capacity(iterations as usize);
        for _ in 0..iterations {
            let start = Instant::now();
            f();
            let nanos = start.elapsed().as_nanos();
            samples.push(u64::try_from(nanos).unwrap_or(u64::MAX));
        }
        samples.sort_unstable();
        let count = samples.len();
        let min_ns = samples[0];
        let median_ns = samples[count / 2];
        let rank = ((count as f64 * 0.95).ceil() as usize).max(1);
        let p95_ns = samples[(rank - 1).min(count - 1)];
        let sum: u128 = samples.iter().map(|&v| u128::from(v)).sum();
        let mean_ns = u64::try_from(sum / count as u128).unwrap_or(u64::MAX);
        BenchResult {
            name: name.to_string(),
            iterations,
            min_ns,
            median_ns,
            p95_ns,
            mean_ns,
        }
    }

    /// Measures `f`, writes `<dir>/<name>.json`, and compares with the baseline.
    ///
    /// `tolerance_pct` is the maximum allowed percentage increase of median or
    /// p95 relative to the baseline before the verdict becomes
    /// [`BaselineVerdict::Regression`].
    pub fn record<F: FnMut()>(
        &self,
        name: &str,
        iterations: u32,
        warmup: u32,
        tolerance_pct: f64,
        f: F,
    ) -> Result<BenchReport, BenchError> {
        if iterations == 0 {
            return Err(BenchError::new("benchmark iterations must be > 0"));
        }
        if !tolerance_pct.is_finite() || tolerance_pct < 0.0 {
            return Err(BenchError::new(
                "tolerance_pct must be a finite non-negative number",
            ));
        }
        let output_path = self.output_path(name)?;
        let baseline_path = self.baseline_path(name)?;
        let result = self.measure(name, iterations, warmup, f);
        self.write_json(&output_path, &result.to_json_value())?;

        let mut report = BenchReport {
            result,
            verdict: BaselineVerdict::NoBaseline,
            output_path,
            baseline_path: None,
        };

        if self.should_update() {
            self.write_json(&baseline_path, &report.result.to_json_value())?;
            report.verdict = BaselineVerdict::BaselineUpdated;
            report.baseline_path = Some(baseline_path);
            return Ok(report);
        }

        if baseline_path.exists() {
            let text = std::fs::read_to_string(&baseline_path).map_err(|e| {
                BenchError::new(format!("cannot read baseline {}: {e}", baseline_path.display()))
            })?;
            let json = JsonValue::parse(&text)?;
            let baseline = BenchResult::from_json(&json)?;
            let median_delta_pct = percent_delta(report.result.median_ns, baseline.median_ns);
            let p95_delta_pct = percent_delta(report.result.p95_ns, baseline.p95_ns);
            report.verdict = if median_delta_pct > tolerance_pct || p95_delta_pct > tolerance_pct {
                BaselineVerdict::Regression {
                    median_delta_pct,
                    p95_delta_pct,
                }
            } else {
                BaselineVerdict::WithinTolerance {
                    median_delta_pct,
                    p95_delta_pct,
                }
            };
            report.baseline_path = Some(baseline_path);
        }
        Ok(report)
    }

    fn write_json(&self, path: &Path, value: &JsonValue) -> Result<(), BenchError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| BenchError::new(format!("cannot create {}: {e}", parent.display())))?;
        }
        std::fs::write(path, value.to_json_string())
            .map_err(|e| BenchError::new(format!("cannot write {}: {e}", path.display())))
    }
}

/// Percentage increase of `current` relative to `baseline`.
///
/// A zero baseline yields `0.0` when `current == 0` and `100 * current`
/// otherwise (reported as a huge relative change without using infinity).
fn percent_delta(current: u64, baseline: u64) -> f64 {
    if baseline == 0 {
        if current == 0 {
            0.0
        } else {
            100.0 * current as f64
        }
    } else {
        (current as f64 - baseline as f64) / baseline as f64 * 100.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::TempWorkspace;
    use std::hint::black_box;

    fn work() {
        let mut acc = 0u64;
        for i in 0..64u64 {
            acc = acc.wrapping_add(black_box(i).wrapping_mul(2654435761));
        }
        black_box(acc);
    }

    #[test]
    fn measure_aggregates_samples() {
        let ws = TempWorkspace::new("bench-measure");
        let harness = BenchHarness::new(ws.path("bench"));
        let result = harness.measure("noop", 11, 2, || {
            black_box(1);
        });
        assert_eq!(result.name, "noop");
        assert_eq!(result.iterations, 11);
        assert!(result.min_ns <= result.median_ns);
        assert!(result.median_ns <= result.p95_ns);
        assert!(result.mean_ns >= result.min_ns);
    }

    #[test]
    #[should_panic(expected = "iterations must be > 0")]
    fn measure_rejects_zero_iterations() {
        let ws = TempWorkspace::new("bench-zero");
        let harness = BenchHarness::new(ws.path("bench"));
        let _ = harness.measure("bad", 0, 0, || {});
    }

    #[test]
    fn record_writes_json_updates_baseline_and_compares() {
        let ws = TempWorkspace::new("bench-record");
        let harness = BenchHarness::with_update_baselines(ws.path("bench"), true);
        let report = harness.record("work_v1", 5, 1, 10.0, work).unwrap();
        assert_eq!(report.verdict, BaselineVerdict::BaselineUpdated);
        assert!(report.output_path.exists());
        assert!(report.baseline_path.as_ref().unwrap().exists());

        let written = JsonValue::parse(&std::fs::read_to_string(&report.output_path).unwrap()).unwrap();
        assert_eq!(written.get("name").and_then(JsonValue::as_str), Some("work_v1"));
        assert_eq!(written.get("unit").and_then(JsonValue::as_str), Some("ns"));
        assert_eq!(BenchResult::from_json(&written).unwrap(), report.result);

        // Recording without updates compares with the baseline.
        let stable = BenchHarness::with_update_baselines(ws.path("bench"), false);
        let report = stable.record("work_v1", 5, 1, 1_000_000.0, work).unwrap();
        assert!(matches!(report.verdict, BaselineVerdict::WithinTolerance { .. }));
        assert!(!report.verdict.is_regression());
        assert!(report.baseline_path.is_some());
    }

    #[test]
    fn missing_baseline_yields_no_baseline() {
        let ws = TempWorkspace::new("bench-nobase");
        let harness = BenchHarness::with_update_baselines(ws.path("bench"), false);
        let report = harness.record("cold", 3, 0, 5.0, work).unwrap();
        assert_eq!(report.verdict, BaselineVerdict::NoBaseline);
        assert!(report.baseline_path.is_none());
        assert!(report.output_path.exists());
    }

    #[test]
    fn detects_regression_against_stored_baseline() {
        let ws = TempWorkspace::new("bench-regress");
        let harness = BenchHarness::with_update_baselines(ws.path("bench"), false);
        // Write a baseline with optimistic-zero timings directly.
        let baseline = BenchResult {
            name: "work_v1".into(),
            iterations: 5,
            min_ns: 0,
            median_ns: 0,
            p95_ns: 0,
            mean_ns: 0,
        };
        let baseline_path = harness.baseline_path("work_v1").unwrap();
        std::fs::create_dir_all(baseline_path.parent().unwrap()).unwrap();
        std::fs::write(&baseline_path, baseline.to_json().to_json_string()).unwrap();

        let report = harness.record("work_v1", 3, 0, 0.0, work).unwrap();
        match report.verdict {
            BaselineVerdict::Regression {
                median_delta_pct,
                p95_delta_pct,
            } => {
                assert!(median_delta_pct > 0.0);
                assert!(p95_delta_pct > 0.0);
            }
            other => panic!("expected regression, got {other:?}"),
        }
    }

    #[test]
    fn invalid_inputs_are_rejected() {
        let ws = TempWorkspace::new("bench-invalid");
        let harness = BenchHarness::new(ws.path("bench"));
        assert!(harness.record("x", 0, 0, 5.0, || {}).is_err());
        assert!(harness.record("x", 2, 0, -1.0, || {}).is_err());
        assert!(harness.record("x", 2, 0, f64::NAN, || {}).is_err());
        assert!(harness.output_path("../escape").is_err());
        assert!(harness.record("bad name", 2, 0, 5.0, || {}).is_err());
    }

    #[test]
    fn percent_delta_handles_zero_baseline() {
        assert_eq!(percent_delta(0, 0), 0.0);
        assert_eq!(percent_delta(5, 0), 500.0);
        assert_eq!(percent_delta(150, 100), 50.0);
        assert_eq!(percent_delta(50, 100), -50.0);
    }

    #[test]
    fn verdicts_serialize_with_kind() {
        let v = BaselineVerdict::Regression {
            median_delta_pct: 12.5,
            p95_delta_pct: 20.0,
        };
        let json = v.to_json_value();
        assert_eq!(json.get("kind").and_then(JsonValue::as_str), Some("regression"));
        assert_eq!(json.get("median_delta_pct").and_then(JsonValue::as_str), None);
        assert!(v.is_regression());
        let no = BaselineVerdict::NoBaseline.to_json_value();
        assert_eq!(no.get("kind").and_then(JsonValue::as_str), Some("no_baseline"));
        assert!(no.get("median_delta_pct").is_none());
    }
}
