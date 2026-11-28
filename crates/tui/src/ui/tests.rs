use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};
use zed_db_proto::{Column, ResultInfo, RowPage};

use crate::app::{App, Effect};

fn info(exec_id: u64, path: &str, rows: u64) -> ResultInfo {
    let column = |name: &str, type_name: &str| Column {
        name: name.into(),
        type_name: type_name.into(),
    };
    ResultInfo {
        exec_id,
        source: "local".into(),
        path: path.into(),
        statement: "select * from orders".into(),
        columns: vec![
            column("id", "int4"),
            column("status", "text"),
            column("data", "jsonb"),
        ],
        held_rows: rows,
        total_rows: rows,
        elapsed_ms: 4,
        cut_values: 0,
    }
}

fn row(id: u32, status: Option<&str>) -> Vec<Option<String>> {
    vec![
        Some(id.to_string()),
        status.map(str::to_owned),
        Some(r#"{"a":[1,2],"b":"x:{y}"}"#.into()),
    ]
}

/// Opens one result and delivers its rows.
fn app_with(rows: Vec<Vec<Option<String>>>) -> App {
    let mut app = App::default();
    app.connected = true;
    app.sync(1, vec![info(1, "/p/a.pgsql", rows.len() as u64)]);
    let wanted = app.next_page().unwrap();
    app.add_page(wanted, Some(RowPage { offset: 0, rows }));
    app
}

fn orders() -> App {
    app_with(vec![
        row(9, Some("paid")),
        row(10, None),
        row(2, Some("\u{1b}[31mnew\nline")),
    ])
}

fn screen_of(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| super::draw(frame, app)).unwrap();
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| {
            let text: String = (0..width).map(|x| buffer[(x, y)].symbol()).collect();
            text.trim_end().to_owned() + "\n"
        })
        .collect()
}

fn screen(app: &mut App) -> String {
    screen_of(app, 80, 20)
}

fn press(app: &mut App, code: KeyCode) -> Option<Effect> {
    app.key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn keys(app: &mut App, text: &str) -> Option<Effect> {
    text.chars()
        .map(|c| press(app, KeyCode::Char(c)))
        .last()
        .flatten()
}

/// The first column of the rows on screen.
fn ids(app: &App) -> Vec<String> {
    let grid = &app.tab().unwrap().grid;
    (0..grid.len())
        .map(|i| grid.shown(i).unwrap()[0].clone().unwrap())
        .collect()
}

#[test]
fn shows_a_result_with_safe_text() {
    let screen = screen(&mut orders());
    assert!(screen.contains("a.pgsql"), "{screen}");
    assert!(screen.contains("local · 4 ms  select * from orders"));
    assert!(screen.contains("1 │    9 │ paid"), "{screen}");
    assert!(screen.contains("2 │   10 │ NULL"));
    assert!(screen.contains("\u{fffd}[31mnew⏎line"));
    assert!(!screen.contains('\u{1b}'));
    assert!(screen.contains("row 1 of 3"));
}

#[test]
fn sorts_numbers_as_numbers_and_keeps_nulls_last() {
    let mut app = orders();
    keys(&mut app, "Gs");
    assert_eq!(ids(&app), ["2", "9", "10"]);
    assert_eq!(
        app.tab().unwrap().grid.row,
        0,
        "a sorted result shows its top"
    );
    assert!(screen(&mut app).contains("▲ id"));
    keys(&mut app, "s");
    assert_eq!(ids(&app), ["10", "9", "2"]);
    keys(&mut app, "s");
    assert_eq!(ids(&app), ["9", "10", "2"]);
    keys(&mut app, "lss");
    assert_eq!(
        ids(&app),
        ["9", "2", "10"],
        "NULL stays last when descending"
    );
}

#[test]
fn search_filters_as_typed_and_escape_restores() {
    let mut app = orders();
    keys(&mut app, "/PAI");
    assert_eq!(ids(&app), ["9"]);
    press(&mut app, KeyCode::Esc);
    assert_eq!(ids(&app).len(), 3);
    keys(&mut app, "/zzz");
    press(&mut app, KeyCode::Enter);
    assert!(screen(&mut app).contains("no rows match the search"));
    // Movement and copying cope with an empty grid.
    keys(&mut app, "jlG");
    assert_eq!(keys(&mut app, "y").map(|_| ()), Some(()));
    press(&mut app, KeyCode::Esc);
    assert_eq!(ids(&app).len(), 3);
}

#[test]
fn selects_summarises_and_copies() {
    let mut app = orders();
    keys(&mut app, "JJ");
    assert!(screen(&mut app).contains("3 cells · sum 21 · avg ≈7 · min 2 · max 10"));
    keys(&mut app, "L");
    let Some(Effect::Copy { text, what }) = keys(&mut app, "y") else {
        panic!("expected a copy");
    };
    assert_eq!(what, "3 × 2");
    assert_eq!(text, "9\tpaid\n10\t\n2\t\"\u{1b}[31mnew\nline\"\n");
    keys(&mut app, "Y");
    let Some(Effect::Copy { text, .. }) = keys(&mut app, "m") else {
        panic!("expected a copy");
    };
    assert!(text.starts_with("| id | status |\n"));
    // A single cell is copied exactly.
    press(&mut app, KeyCode::Esc);
    keys(&mut app, "g");
    let Some(Effect::Copy { text, .. }) = keys(&mut app, "y") else {
        panic!("expected a copy");
    };
    assert_eq!(text, "paid");
}

#[test]
fn hides_columns_and_exports_what_is_shown() {
    let mut app = orders();
    keys(&mut app, "l-");
    assert!(screen(&mut app).contains("1 hidden"));
    app.key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
    keys(&mut app, "c");
    assert!(screen(&mut app).contains("save as: result.csv"));
    let Some(Effect::Export { path, content, .. }) = press(&mut app, KeyCode::Enter) else {
        panic!("expected an export");
    };
    assert_eq!(path, "result.csv");
    assert!(content.starts_with("id,data\n9,"), "{content}");
    keys(&mut app, "=");
    assert_eq!(app.tab().unwrap().grid.visible_columns().len(), 3);
}

#[test]
fn views_a_value_and_a_record() {
    let mut app = orders();
    keys(&mut app, "llv");
    let shown = screen(&mut app);
    assert!(shown.contains("data · jsonb · row 1"), "{shown}");
    // JSON is indented; text inside strings is left alone.
    assert!(shown.contains("\"b\": \"x:{y}\""), "{shown}");
    press(&mut app, KeyCode::Esc);
    keys(&mut app, "t");
    keys(&mut app, "l");
    let shown = screen(&mut app);
    assert!(
        shown.contains("Row 2 of 3") && shown.contains("status  NULL"),
        "{shown}"
    );
}

#[test]
fn tabs_follow_new_results_unless_pinned() {
    let mut app = orders();
    app.sync(1, vec![info(2, "/p/a.pgsql", 0)]);
    assert_eq!(app.tabs.len(), 1, "the file's tab is reused");
    keys(&mut app, "p");
    app.sync(1, vec![info(3, "/p/a.pgsql", 0), info(2, "/p/a.pgsql", 0)]);
    assert_eq!(
        (app.tabs.len(), app.active),
        (2, 0),
        "a pinned tab stays in front"
    );
    press(&mut app, KeyCode::Tab);
    assert_eq!(app.tab().unwrap().grid.info.exec_id, 3);
    keys(&mut app, "x");
    app.sync(1, vec![info(3, "/p/a.pgsql", 0)]);
    assert_eq!(app.tabs.len(), 1, "a closed tab stays closed");
    // A restarted daemon numbers from the start again.
    app.sync(2, vec![info(1, "/p/b.pgsql", 5)]);
    assert_eq!(app.tabs.len(), 2);
    for n in 2..30 {
        app.sync(2, vec![info(n, &format!("/p/{n}.pgsql"), 0)]);
    }
    assert_eq!(app.tabs.len(), 10);
    assert!(app.tabs.iter().any(|tab| tab.pinned));
}

#[test]
fn large_results_scroll_in_a_small_window() {
    let mut app = app_with(
        (0..100_000)
            .map(|n| row(n, Some("é😀 wide 世界")))
            .collect(),
    );
    keys(&mut app, "G");
    press(&mut app, KeyCode::End);
    let started = std::time::Instant::now();
    let shown = screen_of(&mut app, 30, 8);
    assert!(started.elapsed().as_millis() < 500);
    assert!(shown.contains("100000"), "{shown}");
    assert!(
        shown.contains("data"),
        "the cursor's column is in view:\n{shown}"
    );
    // Tiny windows draw without panicking, with and without overlays.
    for (width, height) in [(1, 1), (5, 3), (12, 4)] {
        screen_of(&mut app, width, height);
        for key in ["v", "t", "?", "Y"] {
            keys(&mut app, key);
            screen_of(&mut app, width, height);
            press(&mut app, KeyCode::Esc);
        }
    }
}

#[test]
fn numbers_are_not_cut_even_when_they_grow_later() {
    let mut app = app_with((0..1000).map(|n| row(n * 1_000_000, None)).collect());
    keys(&mut app, "G");
    assert!(screen(&mut app).contains("999000000"));
}

#[test]
fn only_theme_colours_are_used() {
    let source = include_str!("../ui.rs");
    assert!(!source.contains("Color::Rgb") && !source.contains("Color::Indexed"));
}
