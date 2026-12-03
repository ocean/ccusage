#[cfg(test)]
mod tests {
    use crate::*;
    use crate::{cli::SharedArgs, paths::JUNIE_HOME_ENV};
    use ccusage_core::PricingMap;
    use ccusage_core::cli::{AgentReportKind, WeekDay};
    use ccusage_test_support::{Environment, fs_fixture};

    #[test]
    fn snapshots_focused_reports_from_fixture_sessions() {
        ccusage_test_support::install_pricing_snapshots();
        let fixture = fs_fixture!({
            "sessions/index.jsonl": include_str!("../tests/fixtures/sessions/index.jsonl"),
            "sessions/session-261031-115900-a1b2/events.jsonl":
                include_str!("../tests/fixtures/sessions/session-261031-115900-a1b2/events.jsonl"),
            "sessions/session-261101-170000-c3d4/events.jsonl":
                include_str!("../tests/fixtures/sessions/session-261101-170000-c3d4/events.jsonl"),
            "sessions/session-261102-091500-e5f6/events.jsonl":
                include_str!("../tests/fixtures/sessions/session-261102-091500-e5f6/events.jsonl"),
        });
        Environment::with_var(JUNIE_HOME_ENV, fixture.root()).run(|| {
            let shared = SharedArgs {
                timezone: Some(ccusage_core::cli::ReportTimezone::UTC),
                offline: true,
                ..SharedArgs::default()
            };
            let (entries, _) = ccusage_adapter_common::testing::load_entries(
                &crate::SOURCE,
                &shared,
                Default::default(),
                Some(&PricingMap::load_embedded()),
            )
            .unwrap();

            for kind in [
                AgentReportKind::Daily,
                AgentReportKind::Weekly,
                AgentReportKind::Monthly,
                AgentReportKind::Session,
            ] {
                let rows = SOURCE
                    .summarize(
                        &entries,
                        ccusage_adapter_common::source::SummaryKind::for_report(
                            kind,
                            WeekDay::Monday,
                        ),
                    )
                    .unwrap();
                insta::assert_json_snapshot!(
                    format!("focused_junie_{kind:?}_json").to_lowercase(),
                    ccusage_adapter_common::source::EntrySource::report_json(
                        &crate::SOURCE,
                        &rows,
                        kind
                    )
                );
            }
        })
    }
}
