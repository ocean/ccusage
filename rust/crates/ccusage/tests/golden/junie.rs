use std::ffi::OsString;
use std::path::Path;

use ccusage_test_support::instant;

const GPT: &str = "gpt-4.1-2025-04-14";
const MINI: &str = "gpt-4.1-mini-2025-04-14";
const SONNET: &str = "claude-sonnet-4-20250514";
const UNPRICED: &str = "junie-mystery-1";

fn usage_entry(model: &str, input: u64, output: u64, cache_read: u64, cache_create: u64) -> String {
    format!(
        r#"{{"model":"{model}","inputTokens":{input},"outputTokens":{output},"cacheInputTokens":{cache_read},"cacheCreateTokens":{cache_create},"time":0}}"#
    )
}

fn with_cost(entry: &str, cost: f64) -> String {
    entry.replacen('{', &format!(r#"{{"cost":{cost},"#), 1)
}

fn usage_event(timestamp: Option<&str>, entries: &[String]) -> String {
    let timestamp = timestamp
        .map(|at| format!(r#","timestampMs":{}"#, instant(at).millis()))
        .unwrap_or_default();
    format!(
        r#"{{"kind":"SessionA2uxEvent","event":{{"state":"IN_PROGRESS","agentEvent":{{"kind":"LlmResponseMetadataEvent","agent":{{"kind":"MainAgent","id":"main","name":"main","type":"LINEAR"}},"modelUsage":[{}]}}}},"taskId":"task-1"{timestamp}}}"#,
        entries.join(",")
    )
}

fn other_event(at: &str) -> String {
    format!(
        r#"{{"kind":"SessionA2uxEvent","event":{{"state":"IN_PROGRESS","agentEvent":{{"kind":"AgentCurrentStatusUpdatedEvent","status":"LlmResponseMetadataEvent mentioned in prose"}}}},"taskId":"task-1","timestampMs":{}}}"#,
        instant(at).millis()
    )
}

fn index_line(session: &str, created_at: &str, project_dir: &str) -> String {
    format!(
        r#"{{"sessionId":"{session}","createdAt":{},"updatedAt":{},"projectDir":"{project_dir}","taskName":"Fixture task"}}"#,
        instant(created_at).millis(),
        instant(created_at).millis() + 60_000
    )
}

fn lines(lines: &[String]) -> String {
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

pub(crate) fn seed(root: &Path) -> Vec<(&'static str, Vec<OsString>)> {
    let home = root.join("junie");
    let write = |relative: &str, contents: &str| {
        let path = home.join("sessions").join(relative);
        std::fs::create_dir_all(path.parent().expect("fixture file has a parent"))
            .expect("failed to create Junie fixture directory");
        std::fs::write(path, contents).expect("failed to write Junie fixture file");
    };

    const ALPHA: &str = "session-251230-095800-aaaa";
    const BRAVO: &str = "session-251231-153000-bbbb";
    const CHARLIE: &str = "session-251227-220000-cccc";

    // Junie appends a fresh index line as a session changes; the later line wins.
    write(
        "index.jsonl",
        &lines(&[
            index_line(ALPHA, "2025-12-30T09:58:00Z", "/work/alpha"),
            index_line(BRAVO, "2025-12-31T15:30:00Z", "/work/bravo-old"),
            index_line(BRAVO, "2025-12-31T15:30:00Z", "/work/bravo"),
            "not json".to_string(),
        ]),
    );

    write(
        &format!("{ALPHA}/events.jsonl"),
        &lines(&[
            other_event("2025-12-30T09:58:10Z"),
            // One call can bill several models; each entry is its own record.
            usage_event(
                Some("2025-12-30T10:00:00Z"),
                &[
                    with_cost(&usage_entry(GPT, 1000, 200, 0, 0), 0.0036),
                    with_cost(&usage_entry(SONNET, 800, 40, 4000, 300), 0.005),
                ],
            ),
            // Builds before timestampMs fall back to the index createdAt.
            usage_event(
                None,
                &[with_cost(&usage_entry(MINI, 500, 20, 0, 0), 0.000232)],
            ),
        ]),
    );

    write(
        &format!("{BRAVO}/events.jsonl"),
        &lines(&[
            // Junie bills some models below list price, so auto and calculate modes differ.
            usage_event(
                Some("2025-12-31T23:50:00Z"),
                &[with_cost(&usage_entry(GPT, 700, 150, 2500, 0), 0.00265)],
            ),
            // A torn line in the middle of the stream is counted, not silently dropped.
            r#"{"kind":"SessionA2uxEvent","event":{"agentEvent":{"kind":"LlmResponseMetadataEvent","modelUsage":[{"model":"gpt-4.1"#.to_string(),
            usage_event(
                Some("2026-01-01T00:10:00Z"),
                &[
                    with_cost(&usage_entry(MINI, 600, 100, 3000, 0), 0.0006),
                    with_cost(&usage_entry(GPT, 0, 0, 0, 0), 0.1),
                ],
            ),
            usage_event(
                Some("2026-01-01T12:00:00Z"),
                &[usage_entry(UNPRICED, 300, 70, 0, 0)],
            ),
            usage_event(Some("2026-01-02T10:00:00Z"), &[with_cost(&usage_entry(SONNET, 900, 400, 7000, 200), 0.0123)])
                .replace("LlmResponseMetadataEvent", "LlmResponseMetadata\\u0045vent"),
        ]),
    );

    // Not in the index: a legacy event has nothing to date it by, so it is skipped.
    write(
        &format!("{CHARLIE}/events.jsonl"),
        &lines(&[
            usage_event(
                Some("2025-12-27T22:00:00Z"),
                &[with_cost(&usage_entry(GPT, 100, 50, 0, 0), 0.0006)],
            ),
            usage_event(
                None,
                &[with_cost(&usage_entry(GPT, 8888, 8888, 0, 0), 9.99)],
            ),
        ]),
    );

    // Only direct `sessions/<id>/events.jsonl` files carry usage.
    write("session-260101-120000-dddd/transcript.md", "# Transcript\n");
    write(
        "session-260101-130000-eeee/nested/events.jsonl",
        &lines(&[usage_event(
            Some("2026-01-01T13:00:00Z"),
            &[with_cost(&usage_entry(GPT, 5555, 5555, 0, 0), 5.55)],
        )]),
    );
    write(
        "session-260101-130000-eeee/summary.json",
        &format!(
            r#"{{"sessionId":"session-260101-130000-eeee","mainAgent":{{"modelUsage":[{}]}}}}"#,
            usage_entry(GPT, 7777, 7777, 0, 0)
        ),
    );

    vec![("JUNIE_HOME", vec![home.into_os_string()])]
}
