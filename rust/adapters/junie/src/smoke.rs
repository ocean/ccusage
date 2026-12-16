use std::{collections::BTreeMap, fs};

use ccusage_core::{Diagnostics, PricingMap, cli::CostMode, cli::ReportTimezone, cli::SharedArgs};
use serde::Deserialize;

use crate::paths::{discover_events_files, roots};

#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Totals {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_create: u64,
    cost: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    main_agent: Option<SummaryAgent>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SummaryAgent {
    model_usage: Vec<SummaryUsage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SummaryUsage {
    model: String,
    #[serde(default)]
    cost: f64,
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cache_input_tokens: u64,
    #[serde(default)]
    cache_create_tokens: u64,
}

// NOTE(2026-12-16, #2075): Junie writes per-session model totals to `summary.json` alongside the per-call `events.jsonl`, but on some machines it lags the events or holds no totals. The loaded entries must therefore cover those totals rather than equal them, which still catches lost events, token fields or cost on a real Junie home.
#[test]
#[ignore = "requires a real Junie home with sessions/*/events.jsonl and summary.json"]
fn smoke_real_junie_home_matches_session_summaries() {
    ccusage_test_support::install_pricing_snapshots();
    let shared = SharedArgs {
        timezone: Some(ReportTimezone::UTC),
        mode: CostMode::Display,
        offline: true,
        ..SharedArgs::default()
    };
    let pricing = PricingMap::load_embedded();
    let entries = ccusage_adapter_common::testing::entries(
        &crate::SOURCE,
        &shared,
        Default::default(),
        Some(&pricing),
    )
    .expect("Junie entries should load");
    assert!(
        !entries.is_empty(),
        "no Junie usage found under {:?}",
        roots()
    );

    let mut loaded = BTreeMap::<(String, String), Totals>::new();
    for entry in &entries {
        let model = entry.model.clone().unwrap_or_default();
        let totals = loaded
            .entry((entry.session_id.to_string(), model))
            .or_default();
        totals.input += entry.usage.input_tokens;
        totals.output += entry.usage.output_tokens;
        totals.cache_read += entry.usage.cache_read_input_tokens;
        totals.cache_create += entry.usage.cache_creation_input_tokens;
        totals.cost += entry.cost;
    }

    let mut checked = 0;
    let mut mismatches = Vec::new();
    for file in discover_events_files(&Diagnostics::new("junie")) {
        let path = file.path.with_file_name("summary.json");
        if !path.is_file() {
            continue;
        }
        let text = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
        let summary: Summary = serde_json::from_str(&text)
            .unwrap_or_else(|error| panic!("cannot parse {}: {error}", path.display()));
        let mut expected = BTreeMap::<String, Totals>::new();
        let Some(main_agent) = summary.main_agent else {
            continue;
        };
        for usage in main_agent.model_usage {
            let totals = expected.entry(usage.model).or_default();
            totals.input += usage.input_tokens;
            totals.output += usage.output_tokens;
            totals.cache_read += usage.cache_input_tokens;
            totals.cache_create += usage.cache_create_tokens;
            totals.cost += usage.cost;
        }
        for (model, want) in expected {
            if want.input + want.output + want.cache_read + want.cache_create == 0 {
                continue;
            }
            checked += 1;
            let got = loaded
                .get(&(file.session_id.clone(), model.clone()))
                .copied()
                .unwrap_or_default();
            let covers = got.input >= want.input
                && got.output >= want.output
                && got.cache_read >= want.cache_read
                && got.cache_create >= want.cache_create
                && got.cost >= want.cost - 1e-9;
            if !covers {
                mismatches.push(format!(
                    "{} {model}: loaded {got:?}, summary.json {want:?}",
                    file.session_id
                ));
            }
        }
    }
    assert!(
        checked > 0,
        "no summary.json model totals to compare against"
    );
    assert!(
        mismatches.is_empty(),
        "{} of {checked} session model totals exceed the loaded entries:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
}
