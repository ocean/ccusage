use std::{collections::HashMap, path::PathBuf, sync::Arc};

use ccusage_adapter_common::{source::LoadContext, units::read_typed_units_flat};
use ccusage_core::{
    Diagnostics,
    cost::{EntryPricing, PriceTable, UsageGranularity, price_entry},
    pricing::MatchKind,
};

use super::{
    parser::{JunieUsage, SessionMeta, read_events, read_session_index},
    paths::{EventsFile, discover_events_files},
};
use crate::{
    LoadedEntry, Result, cli::CostMode, date_at, stored_cost_for_mode, total_usage_tokens,
};

type SessionIndex = HashMap<String, SessionMeta>;

pub(crate) fn load_entries(cx: &LoadContext<'_>) -> Result<Vec<LoadedEntry>> {
    let files = discover_events_files(cx.diagnostics);
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let indexes = load_session_indexes(&files, cx.diagnostics);
    let pricing = cx.pricing.table(cx.shared.mode);
    let timezone = cx.window.timezone();
    let mode = cx.shared.mode;
    let mut entries = read_typed_units_flat(
        &files,
        cx.shared.single_thread,
        cx.diagnostics,
        |file: &EventsFile| {
            let meta = indexes
                .get(&file.index)
                .and_then(|index| index.get(&file.session_id));
            let usages = read_events(
                &file.path,
                meta.and_then(|meta| meta.created_at),
                cx.diagnostics,
            )?;
            Ok::<_, ccusage_adapter_common::UnitError>(
                usages
                    .into_iter()
                    .map(|usage| loaded_entry(file, meta, usage, mode, pricing, timezone))
                    .collect::<Vec<_>>(),
            )
        },
    );
    entries.sort_by(|left, right| {
        left.timestamp
            .cmp(&right.timestamp)
            .then_with(|| left.session_id.cmp(&right.session_id))
    });
    Ok(entries)
}

/// Reads each root's `sessions/index.jsonl` once. A missing index only costs
/// project paths and legacy timestamps, so the events are still read.
fn load_session_indexes(
    files: &[EventsFile],
    diagnostics: &Diagnostics,
) -> HashMap<PathBuf, SessionIndex> {
    let mut indexes = HashMap::new();
    for file in files {
        if indexes.contains_key(&file.index) {
            continue;
        }
        let index = if file.index.is_file() {
            read_session_index(&file.index, diagnostics).unwrap_or_else(|error| {
                error.record(&file.index, diagnostics);
                SessionIndex::new()
            })
        } else {
            diagnostics.debug_note(&file.index, "Junie session index is missing");
            SessionIndex::new()
        };
        indexes.insert(file.index.clone(), index);
    }
    indexes
}

fn loaded_entry(
    file: &EventsFile,
    meta: Option<&SessionMeta>,
    record: JunieUsage,
    mode: CostMode,
    pricing: PriceTable<'_>,
    timezone: &jiff::tz::TimeZone,
) -> LoadedEntry {
    let JunieUsage {
        timestamp,
        model,
        usage,
        cost: reported_cost,
    } = record;
    let candidates = [(model.as_str(), MatchKind::Fuzzy)];
    let priced = price_entry(
        EntryPricing {
            granularity: UsageGranularity::Request,
            usage,
            reasoning_tokens: 0,
            reported_model: Some(&model),
            candidates: &candidates,
            stored_cost: reported_cost,
            timestamp: Some(timestamp),
        },
        pricing,
    );
    let cost = priced.cost;
    let estimated_pricing = priced.estimated;
    let missing_pricing_model = (mode != CostMode::Display
        && !(mode == CostMode::Auto && reported_cost.is_some())
        && total_usage_tokens(usage) != 0
        && priced.matched.is_none())
    .then(|| model.clone());
    let project_path = meta
        .and_then(|meta| meta.project_dir.as_deref())
        .unwrap_or("Junie");
    LoadedEntry {
        date: date_at(timestamp, timezone),
        timestamp,
        project: Arc::from("junie"),
        session_id: Arc::from(file.session_id.as_str()),
        project_path: Arc::from(project_path),
        cost,
        extra_total_tokens: 0,
        credits: None,
        message_count: None,
        model: Some(model),
        usage,
        message_id: None,
        version: None,
        usage_limit_reset_time: None,
        missing_pricing_model,
        estimated_pricing,
        recorded_cost: reported_cost,
        stored_cost: stored_cost_for_mode(reported_cost, mode),
    }
}

#[cfg(test)]
mod tests {
    use super::super::paths::JUNIE_HOME_ENV;
    use ccusage_core::{LoadedEntry, PricingMap, cli::CostMode, cli::SharedArgs};
    use ccusage_test_support::{Environment, fs_fixture};

    const EVENT: &str = r#"{"kind":"SessionA2uxEvent","event":{"agentEvent":{"kind":"LlmResponseMetadataEvent","modelUsage":[{"model":"gpt-4.1-2025-04-14","cost":0.00225,"inputTokens":1121,"outputTokens":1}]}},"timestampMs":1785470253773}"#;
    const LEGACY_EVENT: &str = r#"{"kind":"SessionA2uxEvent","event":{"agentEvent":{"kind":"LlmResponseMetadataEvent","modelUsage":[{"model":"gpt-4.1-2025-04-14","cost":0.00225,"inputTokens":1121,"outputTokens":1}]}}}"#;

    fn load(root: &std::path::Path, mode: CostMode) -> Vec<LoadedEntry> {
        ccusage_test_support::install_pricing_snapshots();
        Environment::with_var(JUNIE_HOME_ENV, root).run(|| {
            let shared = SharedArgs {
                timezone: Some(ccusage_core::cli::ReportTimezone::UTC),
                mode,
                offline: true,
                ..SharedArgs::default()
            };
            ccusage_adapter_common::testing::entries(
                &crate::SOURCE,
                &shared,
                Default::default(),
                Some(&PricingMap::load_embedded()),
            )
            .unwrap()
        })
    }

    #[test]
    fn attaches_index_metadata_to_each_session() {
        let fixture = fs_fixture!({
            "sessions/index.jsonl": r#"{"sessionId":"session-a","createdAt":1779231600000,"projectDir":"/work/app"}"#,
            "sessions/session-a/events.jsonl": [EVENT, LEGACY_EVENT].join("\n"),
            "sessions/session-b/events.jsonl": EVENT,
        });

        let entries = load(fixture.root(), CostMode::Auto);

        let rows = entries
            .iter()
            .map(|entry| {
                (
                    entry.date.to_string(),
                    entry.session_id.to_string(),
                    entry.project_path.to_string(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            [
                ("2026-05-19".into(), "session-a".into(), "/work/app".into()),
                ("2026-07-31".into(), "session-a".into(), "/work/app".into()),
                ("2026-07-31".into(), "session-b".into(), "Junie".into()),
            ]
        );
    }

    #[test]
    fn loads_events_without_an_index() {
        let fixture = fs_fixture!({
            "sessions/session-a/events.jsonl": [EVENT, LEGACY_EVENT].join("\n"),
        });

        let entries = load(fixture.root(), CostMode::Auto);

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].date.to_string(), "2026-07-31");
    }

    #[test]
    fn cost_modes_choose_between_recorded_and_calculated_cost() {
        let fixture = fs_fixture!({
            "sessions/session-a/events.jsonl": r#"{"event":{"agentEvent":{"kind":"LlmResponseMetadataEvent","modelUsage":[{"model":"gpt-4.1-2025-04-14","cost":0.5,"inputTokens":1121,"outputTokens":1}]}},"timestampMs":1785470253773}"#,
        });
        let cost = |mode| load(fixture.root(), mode)[0].cost;

        assert_eq!(cost(CostMode::Auto), 0.5);
        assert_eq!(cost(CostMode::Display), 0.5);
        let calculated = cost(CostMode::Calculate);
        assert!(
            (calculated - 0.00225).abs() < 1e-9,
            "calculate mode prices gpt-4.1 tokens: {calculated}"
        );
    }

    #[test]
    fn flags_unpriced_models_without_a_recorded_cost() {
        let fixture = fs_fixture!({
            "sessions/session-a/events.jsonl": r#"{"event":{"agentEvent":{"kind":"LlmResponseMetadataEvent","modelUsage":[{"model":"vendor/unknown-model","inputTokens":10,"outputTokens":1}]}},"timestampMs":1785470253773}"#,
        });

        let entries = load(fixture.root(), CostMode::Auto);

        assert_eq!(
            entries[0].missing_pricing_model.as_deref(),
            Some("vendor/unknown-model")
        );
    }
}
