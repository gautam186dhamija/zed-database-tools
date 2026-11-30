//! The Database tasks in Zed's own `tasks.json`, so they work in every file.
//!
//! The extension ships the same tasks, but Zed shows those only for files it
//! treats as PostgreSQL, MySQL or Oracle SQL. This adds them to the user's
//! tasks, keeping everything already in that file, comments included.

use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use jsonc_parser::{CollectOptions, ParseOptions, ast::Value, common::Ranged as _};

/// One source of truth: the file the extension ships.
const SHIPPED: &str = include_str!("../../../extension/languages/postgresql/tasks.json");

/// `ZED_DB_USER_TASKS`, or `tasks.json` next to Zed's user settings.
pub fn user_tasks_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("ZED_DB_USER_TASKS") {
        return Some(path.into());
    }
    Some(crate::settings::user_settings_path()?.with_file_name("tasks.json"))
}

/// What adding the tasks to a file would do.
#[derive(Debug)]
pub struct Plan {
    /// The whole file as it would be written.
    pub text: String,
    /// Labels that would be added.
    pub added: Vec<String>,
    /// Labels already in the file, which are left as they are.
    pub present: Vec<String>,
}

/// The tasks to add, without `tags`: those exist for the editor's ▶ button,
/// which the extension already provides.
fn wanted() -> Vec<(String, String)> {
    let tasks: Vec<serde_json::Value> = serde_json::from_str(SHIPPED).expect("shipped tasks");
    tasks
        .into_iter()
        .map(|mut task| {
            task.as_object_mut().expect("task").remove("tags");
            let label = task["label"].as_str().expect("label").to_owned();
            let text = serde_json::to_string_pretty(&task).expect("json");
            let indented = text.replace('\n', "\n  ");
            (label, format!("  {indented}"))
        })
        .collect()
}

/// Add the tasks missing from `existing` (the file's text, if it exists).
/// A task with the same label is never changed.
pub fn plan(existing: Option<&str>) -> Result<Plan> {
    let wanted = wanted();
    let text = existing.unwrap_or("");
    let parsed =
        jsonc_parser::parse_to_ast(text, &CollectOptions::default(), &ParseOptions::default())
            .context("tasks.json is not valid JSON")?;
    let (labels, open) = match parsed.value {
        None => (Vec::new(), None),
        Some(Value::Array(array)) => {
            let labels = array
                .elements
                .iter()
                .filter_map(|task| match task {
                    Value::Object(task) => task.get_string("label").map(|l| l.value.to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            (
                labels,
                Some((array.range().start + 1, array.elements.is_empty())),
            )
        }
        Some(_) => bail!("tasks.json must hold a list of tasks, `[ … ]`"),
    };
    let (present, missing): (Vec<_>, Vec<_>) = wanted
        .into_iter()
        .partition(|(label, _)| labels.contains(label));
    let added: Vec<String> = missing.iter().map(|(label, _)| label.clone()).collect();
    let present = present.into_iter().map(|(label, _)| label).collect();
    let block = missing
        .iter()
        .map(|(_, task)| task.as_str())
        .collect::<Vec<_>>()
        .join(",\n");
    let text = if missing.is_empty() {
        text.to_owned()
    } else if let Some((at, empty)) = open {
        // Right after the `[`, so a trailing comma or comment later cannot matter.
        let tail = if empty { "\n" } else { ",\n" };
        format!(
            "{}\n{block}{tail}{}",
            &text[..at],
            text[at..].trim_start_matches(['\n'])
        )
    } else {
        format!("[\n{block}\n]\n")
    };
    Ok(Plan {
        text,
        added,
        present,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> Vec<serde_json::Value> {
        jsonc_parser::parse_to_serde_value::<Option<Vec<serde_json::Value>>>(
            text,
            &ParseOptions::default(),
        )
        .unwrap()
        .unwrap()
    }

    #[test]
    fn creates_the_file() {
        let plan = plan(None).unwrap();
        assert_eq!(plan.added.len(), 4);
        let tasks = parsed(&plan.text);
        assert_eq!(tasks.len(), 4);
        assert!(tasks.iter().all(|task| task.get("tags").is_none()));
    }

    #[test]
    fn keeps_comments_and_other_tasks() {
        let before =
            "// mine\n[\n  // build\n  { \"label\": \"build\", \"command\": \"make\" },\n]\n";
        let plan = plan(Some(before)).unwrap();
        assert!(plan.text.contains("// mine") && plan.text.contains("// build"));
        let tasks = parsed(&plan.text);
        assert_eq!(tasks.len(), 5);
        assert!(tasks.iter().any(|task| task["label"] == "build"));
    }

    #[test]
    fn leaves_an_existing_label_alone_and_is_idempotent() {
        let before = r#"[{ "label": "Database: run statement", "command": "mine" }]"#;
        let first = plan(Some(before)).unwrap();
        assert_eq!(first.present, ["Database: run statement"]);
        assert_eq!(first.added.len(), 3);
        assert!(first.text.contains(r#""command": "mine""#));
        let second = plan(Some(&first.text)).unwrap();
        assert!(second.added.is_empty());
        assert_eq!(second.text, first.text);
    }

    #[test]
    fn handles_empty_list_and_empty_file() {
        assert_eq!(parsed(&plan(Some("[]")).unwrap().text).len(), 4);
        assert_eq!(parsed(&plan(Some("  \n")).unwrap().text).len(), 4);
        assert_eq!(
            parsed(&plan(Some("// only a comment\n")).unwrap().text).len(),
            4
        );
    }

    #[test]
    fn refuses_a_file_that_is_not_a_list() {
        assert!(plan(Some("{}")).is_err());
        assert!(plan(Some("[ {")).is_err());
    }
}
