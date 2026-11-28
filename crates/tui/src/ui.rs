//! Drawing. Only the terminal's own 16 colours are used, so the grid follows
//! Zed's theme.

use std::time::{SystemTime, UNIX_EPOCH};

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Clear, Paragraph, Wrap},
};
use unicode_width::{UnicodeWidthChar as _, UnicodeWidthStr as _};
use zed_db_client_core::safe_text::{block, line};
use zed_db_proto::ResultInfo;
use zed_db_proto::is_numeric_type;

use crate::{
    EXPLORER_PATH,
    app::{App, Overlay, Tab, View},
    explorer::{Explorer, Target},
    export::Format,
    grid::{Grid, prefix},
    history::{History, summary as history_summary},
};

const SEPARATOR: &str = " │ ";

fn dim() -> Style {
    Style::new().fg(Color::DarkGray)
}

fn accent() -> Style {
    Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD)
}

/// Cuts or pads `text` to exactly `width` columns.
fn cell(text: &str, width: usize, right: bool) -> String {
    let mut fitted = text.to_owned();
    if text.width() > width {
        let mut used = 0;
        fitted = text
            .chars()
            .take_while(|c| {
                used += c.width().unwrap_or(0);
                used < width
            })
            .collect();
        fitted.push('…');
    }
    let space = " ".repeat(width.saturating_sub(fitted.width()));
    if right {
        space + &fitted
    } else {
        fitted + &space
    }
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let [tabs, header, body, status] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(frame.area());
    app.page_rows = usize::from(body.height).saturating_sub(2).max(1);
    frame.render_widget(Paragraph::new(tab_bar(app)), tabs);
    let page_rows = app.page_rows;
    let shown = match app.view {
        View::Results => app.tabs.get_mut(app.active),
        View::History => {
            let title = Line::styled("History · b returns to results", dim());
            frame.render_widget(Paragraph::new(title), header);
            let lines = history_lines(
                &mut app.history,
                usize::from(body.width),
                usize::from(body.height),
            );
            frame.render_widget(Paragraph::new(lines), body);
            frame.render_widget(Paragraph::new(status_line(app)), status);
            draw_overlay(frame, app, body);
            return;
        }
        View::Explorer => {
            let title = Line::styled("Explorer · b returns to results", dim());
            frame.render_widget(Paragraph::new(title), header);
            let lines = tree(&mut app.explorer, usize::from(body.height));
            frame.render_widget(Paragraph::new(lines), body);
            frame.render_widget(Paragraph::new(status_line(app)), status);
            draw_overlay(frame, app, body);
            return;
        }
    };
    match shown {
        Some(tab) => {
            frame.render_widget(Paragraph::new(summary(tab)), header);
            let lines = table(&mut tab.grid, usize::from(body.width), page_rows);
            frame.render_widget(Paragraph::new(lines), body);
        }
        None => {
            let waiting = if app.connected {
                "No results yet. Run a statement with ▶ and it appears here."
            } else {
                "The database daemon is not running. Run a statement with ▶ to start it."
            };
            frame.render_widget(Paragraph::new(waiting).wrap(Wrap { trim: false }), body);
        }
    }
    frame.render_widget(Paragraph::new(status_line(app)), status);
    draw_overlay(frame, app, body);
}

fn history_lines(history: &mut History, width: usize, height: usize) -> Vec<Line<'static>> {
    let height = height.max(1);
    history.top = history
        .top
        .clamp((history.cursor + 1).saturating_sub(height), history.cursor);
    let entries = history.matching();
    if entries.is_empty() {
        let why = if history.filter.is_empty() {
            "Nothing yet. Statements you run appear here."
        } else {
            "No statement matches the search."
        };
        return vec![Line::styled(why, dim())];
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let shown = entries.iter().enumerate().skip(history.top);
    shown
        .take(height)
        .map(|(index, entry)| {
            let (about, statement) = history_summary(entry, now);
            let style = if index == history.cursor {
                Style::new().add_modifier(Modifier::REVERSED)
            } else {
                Style::new()
            };
            Line::from(vec![
                Span::styled(format!("{about}  "), dim()),
                Span::styled(prefix(&statement, width).to_owned(), style),
            ])
        })
        .collect()
}

fn tree(explorer: &mut Explorer, height: usize) -> Vec<Line<'static>> {
    let height = height.max(1);
    explorer.top = explorer.top.clamp(
        (explorer.cursor + 1).saturating_sub(height),
        explorer.cursor,
    );
    if explorer.nodes.is_empty() {
        let why = if explorer.filter.is_empty() {
            "No data sources. Add them under lsp.database-tools.settings.data_sources."
        } else {
            "Nothing loaded matches the search."
        };
        return vec![Line::styled(why, dim())];
    }
    let shown = explorer.nodes.iter().enumerate().skip(explorer.top);
    shown
        .take(height)
        .map(|(index, node)| {
            let marker = match (node.expandable, node.expanded) {
                (true, true) => "▾ ",
                (true, false) => "▸ ",
                _ => "  ",
            };
            let mut style = match node.target {
                Target::Source(_) => Style::new().add_modifier(Modifier::BOLD),
                Target::Folder | Target::Group => dim(),
                _ => Style::new(),
            };
            if index == explorer.cursor {
                style = style.add_modifier(Modifier::REVERSED);
            }
            Line::from(vec![
                Span::raw("  ".repeat(node.depth)),
                Span::styled(marker, dim()),
                Span::styled(line(&node.label), style),
                Span::styled(format!("  {}", line(prefix(&node.detail, 300))), dim()),
            ])
        })
        .collect()
}

fn tab_bar(app: &App) -> Line<'static> {
    let mut spans = Vec::new();
    for (index, tab) in app.tabs.iter().enumerate() {
        let file = tab_name(&tab.grid.info);
        let pin = if tab.pinned { "● " } else { "" };
        let label = format!(" {pin}{} ", line(&file));
        let style = if index == app.active && app.view == View::Results {
            accent().add_modifier(Modifier::UNDERLINED)
        } else {
            dim()
        };
        spans.push(Span::styled(label, style));
    }
    // Keep the active tab on screen when there are many.
    let first = app.active.saturating_sub(3).min(spans.len());
    Line::from(spans.split_off(first))
}

/// A file's name, or for a table opened from the explorer, the table's.
fn tab_name(info: &ResultInfo) -> String {
    if info.path == EXPLORER_PATH {
        let table = info
            .statement
            .strip_prefix("SELECT * FROM ")
            .and_then(|rest| rest.rsplit_once(" LIMIT "));
        if let Some((table, _)) = table {
            return table.to_owned();
        }
    }
    std::path::Path::new(&info.path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn summary(tab: &Tab) -> Line<'static> {
    let info = &tab.grid.info;
    let statement = line(prefix(&info.statement, 400));
    Line::from(vec![
        Span::styled(
            format!("{} · {} ms  ", line(&info.source), info.elapsed_ms),
            dim(),
        ),
        Span::raw(statement),
    ])
}

/// The header, a rule and the rows in view. Only those are built, so the cost
/// does not grow with the result.
fn table(grid: &mut Grid, width: usize, height: usize) -> Vec<Line<'static>> {
    let visible = grid.visible_columns();
    let number_width = grid.len().max(1).to_string().len();
    let room = width.saturating_sub(number_width + SEPARATOR.width());

    grid.row = grid.row.min(grid.len().saturating_sub(1));
    grid.top = grid
        .top
        .clamp((grid.row + 1).saturating_sub(height), grid.row);
    grid.left = grid.left.min(grid.column);
    // Scroll right until the cursor's column fits.
    let widths: Vec<usize> = visible.iter().map(|c| grid.widths[*c]).collect();
    let span = |from: usize, to: usize| -> usize {
        widths[from..=to].iter().sum::<usize>() + (to - from) * SEPARATOR.width()
    };
    while grid.left < grid.column && span(grid.left, grid.column) > room {
        grid.left += 1;
    }

    // The columns in view; the last may be cut off.
    let mut shown = Vec::new();
    let mut used = 0;
    for (position, column) in visible.iter().enumerate().skip(grid.left) {
        if used >= room {
            break;
        }
        let wanted = grid.widths[*column].min(room - used).max(1);
        shown.push((position, *column, wanted));
        used += wanted + SEPARATOR.width();
    }

    let separator = || Span::styled(SEPARATOR, dim());
    let mut header = vec![Span::raw(" ".repeat(number_width)), separator()];
    let mut rule = "─".repeat(number_width) + "─┼─";
    for (index, (position, column, width)) in shown.iter().enumerate() {
        if index > 0 {
            header.push(separator());
            rule.push_str("─┼─");
        }
        let mut name = line(&grid.info.columns[*column].name);
        if let Some(sort) = grid.sort.filter(|sort| sort.column == *column) {
            let arrow = if sort.descending { "▼" } else { "▲" };
            name = format!("{arrow} {name}");
        }
        let style = if *position == grid.column {
            accent()
        } else {
            Style::new().add_modifier(Modifier::BOLD)
        };
        header.push(Span::styled(cell(&name, *width, false), style));
        rule.push_str(&"─".repeat(*width));
    }
    let mut lines = vec![Line::from(header), Line::styled(rule, dim())];

    for position in grid.top..grid.len().min(grid.top + height) {
        let Some(row) = grid.shown(position) else {
            break;
        };
        let number = format!("{:>number_width$}", position + 1);
        let mut spans = vec![Span::styled(number, dim()), separator()];
        for (index, (at, column, width)) in shown.iter().enumerate() {
            if index > 0 {
                spans.push(separator());
            }
            let (text, mut style) = match row.get(*column).and_then(Option::as_deref) {
                Some(value) => {
                    let numeric = is_numeric_type(&grid.info.columns[*column].type_name);
                    let text = line(prefix(value, *width * 4 + 8));
                    (cell(&text, *width, numeric), Style::new())
                }
                None => (
                    cell("NULL", *width, false),
                    dim().add_modifier(Modifier::ITALIC),
                ),
            };
            if grid.is_selected(position, *at) {
                style = style.add_modifier(Modifier::REVERSED);
            }
            spans.push(Span::styled(text, style));
        }
        lines.push(Line::from(spans));
    }
    if grid.len() == 0 {
        let why = if grid.search.is_empty() {
            "no rows"
        } else {
            "no rows match the search"
        };
        lines.push(Line::styled(why, dim()));
    }
    lines
}

fn status_line(app: &App) -> Line<'static> {
    if let Some(Overlay::ExplorerSearch { .. }) = app.overlay {
        let search = line(&app.explorer.filter);
        return Line::from(format!("search: {search}▏  enter keeps · esc cancels"));
    }
    if let Some(Overlay::Search { .. }) = app.overlay {
        let search = app.tab().map_or("", |tab| &tab.grid.search);
        return Line::from(format!(
            "search: {}▏  enter keeps · esc cancels",
            line(search)
        ));
    }
    if let Some(Overlay::ExportPath { input, .. }) = &app.overlay {
        return Line::from(format!(
            "save as: {}▏  enter saves · esc cancels",
            line(input)
        ));
    }
    if let Some(message) = &app.message {
        return Line::styled(line(message), accent());
    }
    if let Some(Overlay::HistorySearch { .. }) = app.overlay {
        return Line::from(format!(
            "search: {}▏  enter keeps · esc cancels",
            line(&app.history.filter)
        ));
    }
    if app.view == View::History {
        return Line::styled("enter view · y copy · / search · b results · ? help", dim());
    }
    if app.view == View::Explorer {
        let mut hint = "enter open · space expand · r load · / search · y copy name · \
                        S I U copy SQL · . system schemas · ? help"
            .to_owned();
        if app.explorer.truncated {
            hint = format!("too many to list: search to narrow down · {hint}");
        }
        return Line::styled(hint, dim());
    }
    let Some(tab) = app.tab() else {
        return Line::styled("? help · q quit", dim());
    };
    let grid = &tab.grid;
    let mut parts = Vec::new();
    if let Some(aggregates) = grid.aggregates() {
        parts.push(aggregates);
    } else if grid.len() > 0 {
        parts.push(format!("row {} of {}", grid.row + 1, grid.len()));
    }
    if grid.info.held_rows < grid.info.total_rows {
        parts.push(format!(
            "kept {} of {} rows",
            grid.info.held_rows, grid.info.total_rows
        ));
    }
    if tab.is_loading() {
        parts.push(format!(
            "loading {}/{}",
            grid.rows.len(),
            grid.info.held_rows
        ));
    }
    if tab.partial {
        parts.push("some rows are no longer available".into());
    }
    if !grid.search.is_empty() {
        parts.push(format!("search “{}”", line(&grid.search)));
    }
    if grid.hidden_count() > 0 {
        parts.push(format!("{} hidden", grid.hidden_count()));
    }
    if grid.info.cut_values > 0 {
        parts.push(format!("{} long values cut", grid.info.cut_values));
    }
    parts.push("? help".into());
    Line::styled(parts.join(" · "), dim())
}

const HELP: &str = "\
arrows, hjkl      move (g/G first and last row, Home/End columns)
shift+move        select (ctrl-a everything, esc clears)
tab / shift-tab   next / previous result
p                 pin the result · x close it
s                 sort by this column (up, down, off)
/                 search the rows (esc clears)
- / =             hide this column / show all
< / >             narrower / wider
v or enter        view the whole value
t                 view the row as a record
y / Y             copy / copy as…
ctrl-e            export the rows shown to a file
b                 explorer / results
R                 history
q                 quit";

const EXPLORER_HELP: &str = "\
arrows, hjkl      move, open and close
enter             open a table's rows (read-only), or open a node
r                 load or reload the source's schema
/                 search names (esc clears)
.                 show or hide system schemas
y                 copy the qualified name
S / I / U         copy a SELECT, INSERT or UPDATE for the table
b                 back to results
R                 history
q                 quit";

const HISTORY_HELP: &str = "\
arrows, jk        move (g/G newest and oldest)
v or enter        view the whole statement
y                 copy it
/                 search source, who and text (esc clears)
b or R            back to results
q                 quit";

fn centred(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

fn popup(frame: &mut Frame, area: Rect, title: String, text: String, scroll: u16) {
    frame.render_widget(Clear, area);
    let widget = Paragraph::new(text)
        .block(Block::bordered().title(title).border_style(dim()))
        .wrap(Wrap { trim: false })
        .scroll((scroll, 0));
    frame.render_widget(widget, area);
}

fn draw_overlay(frame: &mut Frame, app: &App, body: Rect) {
    let large = centred(body, body.width.saturating_sub(4).max(20), body.height);
    match &app.overlay {
        Some(Overlay::Help) => {
            let help = match app.view {
                View::Results => HELP,
                View::Explorer => EXPLORER_HELP,
                View::History => HISTORY_HELP,
            };
            popup(
                frame,
                centred(body, 70, 18),
                " Keys ".into(),
                help.into(),
                0,
            );
        }
        Some(Overlay::Password { job, input }) => {
            let masked = "•".repeat(input.chars().count());
            let text =
                format!("{masked}▏\n\nenter connects · esc cancels\nKept only while this runs.");
            let title = format!(" Password for {} ", line(&job.source));
            popup(frame, centred(body, 50, 6), title, text, 0);
        }
        Some(Overlay::Text {
            title,
            text,
            scroll,
        }) => {
            let title = format!(" {} · y copies ", line(title));
            popup(frame, large, title, block(text), *scroll);
        }
        Some(Overlay::CopyAs | Overlay::ExportAs) => {
            let title = if app.overlay == Some(Overlay::CopyAs) {
                " Copy selection as "
            } else {
                " Export rows as "
            };
            let choices: Vec<String> = Format::ALL
                .iter()
                .map(|(letter, _, name)| format!("{letter}  {name}"))
                .collect();
            popup(
                frame,
                centred(body, 30, 8),
                title.into(),
                choices.join("\n"),
                0,
            );
        }
        Some(Overlay::Value { scroll }) => {
            let Some(tab) = app.tab() else { return };
            let grid = &tab.grid;
            let Some(column) = grid.current_column().map(|c| &grid.info.columns[c]) else {
                return;
            };
            let text = match grid.current_value() {
                Some(Some(value)) => block(&pretty(&column.type_name, value)),
                _ => "NULL".into(),
            };
            let title = format!(
                " {} · {} · row {} · y copies ",
                line(&column.name),
                line(&column.type_name),
                grid.row + 1
            );
            popup(frame, large, title, text, *scroll);
        }
        Some(Overlay::Record { scroll }) => {
            let Some(tab) = app.tab() else { return };
            let grid = &tab.grid;
            let Some(row) = grid.shown(grid.row) else {
                return;
            };
            let columns = grid.visible_columns();
            let name_width = columns
                .iter()
                .map(|c| line(&grid.info.columns[*c].name).width())
                .max()
                .unwrap_or(0)
                .min(40);
            let text: Vec<String> = columns
                .iter()
                .map(|c| {
                    let value = row.get(*c).and_then(Option::as_deref);
                    let value = value.map_or_else(|| "NULL".into(), |v| line(prefix(v, 2000)));
                    let name = cell(&line(&grid.info.columns[*c].name), name_width, false);
                    format!("{name}  {value}")
                })
                .collect();
            let title = format!(" Row {} of {} · ←/→ other rows ", grid.row + 1, grid.len());
            popup(frame, large, title, text.join("\n"), *scroll);
        }
        _ => {}
    }
}

/// JSON is indented for reading. Its numbers are not rewritten.
fn pretty(type_name: &str, value: &str) -> String {
    if !matches!(type_name, "json" | "jsonb") {
        return value.to_owned();
    }
    let mut out = String::new();
    let mut depth = 0_usize;
    let mut in_string = false;
    let mut escaped = false;
    for c in value.chars() {
        if in_string {
            out.push(c);
            in_string = escaped || c != '"';
            escaped = !escaped && c == '\\';
            continue;
        }
        let newline = |out: &mut String, depth: usize| {
            out.push('\n');
            out.push_str(&"  ".repeat(depth.min(40)));
        };
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '{' | '[' => {
                out.push(c);
                depth += 1;
                newline(&mut out, depth);
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                newline(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(c);
                newline(&mut out, depth);
            }
            ':' => out.push_str(": "),
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests;
