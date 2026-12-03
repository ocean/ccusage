use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use ccusage_adapter_common::{
    dir_entries,
    roots::{self, RootsEnv},
};
use ccusage_core::{Diagnostics, Skip, SkipKind};

pub(super) const JUNIE_HOME_ENV: &str = "JUNIE_HOME";
const JUNIE_HOME_DIR_NAME: &str = ".junie";
const SESSIONS_DIR_NAME: &str = "sessions";
const INDEX_FILE_NAME: &str = "index.jsonl";
const EVENTS_FILE_NAME: &str = "events.jsonl";

/// One session's usage stream plus the `sessions/index.jsonl` that describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct EventsFile {
    pub(super) path: PathBuf,
    pub(super) index: PathBuf,
    pub(super) session_id: String,
}

impl AsRef<Path> for EventsFile {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

fn roots() -> Vec<PathBuf> {
    roots::resolve(RootsEnv::Single(JUNIE_HOME_ENV), || {
        crate::cli::home::home_dir()
            .map(|home| home.join(JUNIE_HOME_DIR_NAME))
            .into_iter()
            .collect()
    })
}

/// Discovers `sessions/<session-id>/events.jsonl` files.
///
/// Only direct children of `sessions/` are sessions: an `events.jsonl` deeper
/// in the tree belongs to some other run and must not be counted here.
/// Entries are judged by `file_type()`/`symlink_metadata`, as the shared
/// collectors do, so a symlink to another session is not counted twice.
pub(super) fn discover_events_files(diagnostics: &Diagnostics) -> Vec<EventsFile> {
    let mut files = Vec::new();
    for root in roots() {
        let sessions = root.join(SESSIONS_DIR_NAME);
        let index = sessions.join(INDEX_FILE_NAME);
        for (session_dir, file_type) in dir_entries(&sessions, diagnostics) {
            if !file_type.is_dir() {
                continue;
            }
            let Some(session_id) = session_dir
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_string)
            else {
                continue;
            };
            let events = session_dir.join(EVENTS_FILE_NAME);
            match fs::symlink_metadata(&events) {
                Ok(metadata) if metadata.file_type().is_file() => files.push(EventsFile {
                    path: events,
                    index: index.clone(),
                    session_id,
                }),
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(_) => diagnostics.record(Skip::unit(
                    &events,
                    SkipKind::Unreadable,
                    "cannot inspect Junie events file",
                )),
            }
        }
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    use ccusage_test_support::{Environment, fs_fixture};

    fn discovered(diagnostics: &Diagnostics) -> Vec<PathBuf> {
        discover_events_files(diagnostics)
            .into_iter()
            .map(|file| file.path)
            .collect()
    }

    #[test]
    fn discovers_events_in_direct_session_directories_only() {
        let fixture = fs_fixture!({
            "sessions/session-b/events.jsonl": "{}\n",
            "sessions/session-a/events.jsonl": "{}\n",
            "sessions/session-c/nested/events.jsonl": "{}\n",
            "sessions/session-d/state.json": "{}\n",
            "sessions/index.jsonl": "{}\n",
        });
        Environment::with_var(JUNIE_HOME_ENV, fixture.root()).run(|| {
            let files = discover_events_files(&Diagnostics::new("junie"));
            assert_eq!(
                files
                    .iter()
                    .map(|file| (file.path.clone(), file.session_id.as_str()))
                    .collect::<Vec<_>>(),
                vec![
                    (fixture.path("sessions/session-a/events.jsonl"), "session-a"),
                    (fixture.path("sessions/session-b/events.jsonl"), "session-b"),
                ]
            );
            assert_eq!(files[0].index, fixture.path("sessions/index.jsonl"));
        });
    }

    #[test]
    fn defaults_to_dot_junie_under_home() {
        let fixture = fs_fixture!({
            "home/.junie/sessions/session-a/events.jsonl": "{}\n",
        });
        for junie_home in [None, Some("".into())] {
            Environment::with_vars([
                (JUNIE_HOME_ENV, junie_home),
                ("HOME", Some(fixture.path("home").into())),
                ("USERPROFILE", None),
                ("HOMEDRIVE", None),
                ("HOMEPATH", None),
            ])
            .run(|| {
                assert_eq!(
                    discovered(&Diagnostics::new("junie")),
                    vec![fixture.path("home/.junie/sessions/session-a/events.jsonl")]
                );
            });
        }
    }

    #[test]
    fn missing_sessions_directory_yields_no_files() {
        let fixture = fs_fixture!({});
        Environment::with_var(JUNIE_HOME_ENV, fixture.root()).run(|| {
            assert!(discovered(&Diagnostics::new("junie")).is_empty());
        });
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_sessions_and_event_files_are_not_counted() {
        let fixture = fs_fixture!({
            "sessions/session-a/events.jsonl": "{}\n",
            "sessions/session-b/state.json": "{}\n",
            "elsewhere/events.jsonl": "{}\n",
        });
        std::os::unix::fs::symlink(
            fixture.path("sessions/session-a"),
            fixture.path("sessions/session-a-link"),
        )
        .unwrap();
        std::os::unix::fs::symlink(
            fixture.path("elsewhere/events.jsonl"),
            fixture.path("sessions/session-b/events.jsonl"),
        )
        .unwrap();
        Environment::with_var(JUNIE_HOME_ENV, fixture.root()).run(|| {
            assert_eq!(
                discovered(&Diagnostics::new("junie")),
                vec![fixture.path("sessions/session-a/events.jsonl")]
            );
        });
    }
}
