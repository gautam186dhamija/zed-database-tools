//! One result set and how it is being looked at: order, search, hidden
//! columns, cursor and selection. No drawing happens here.

use std::{cmp::Ordering, ops::RangeInclusive};

use unicode_width::UnicodeWidthStr as _;
use zed_db_client_core::safe_text::line;
use zed_db_proto::ResultInfo;

pub const MIN_WIDTH: usize = 4;
pub const MAX_WIDTH: usize = 60;
/// Rows looked at when sizing columns.
const WIDTH_SAMPLE: usize = 200;

pub type Row = Vec<Option<String>>;

pub fn is_numeric(type_name: &str) -> bool {
    matches!(
        type_name,
        "int2" | "int4" | "int8" | "numeric" | "float4" | "float8" | "oid"
            // MySQL and MariaDB.
            | "tinyint" | "smallint" | "mediumint" | "int" | "bigint" | "decimal" | "float"
            | "double"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sort {
    pub column: usize,
    pub descending: bool,
}

pub struct Grid {
    pub info: ResultInfo,
    pub rows: Vec<Row>,
    /// Indices into `rows`, after the search and sort.
    order: Vec<usize>,
    hidden: Vec<bool>,
    pub widths: Vec<usize>,
    /// Whether widths have been sized from data.
    sized: bool,
    pub sort: Option<Sort>,
    pub search: String,
    /// Position in `order`.
    pub row: usize,
    /// Position among the visible columns.
    pub column: usize,
    /// The corner of the selection opposite the cursor.
    pub anchor: Option<(usize, usize)>,
    /// First row and visible column on screen.
    pub top: usize,
    pub left: usize,
}

impl Grid {
    pub fn new(info: ResultInfo) -> Self {
        let columns = info.columns.len();
        let widths = info
            .columns
            .iter()
            .map(|c| line(&c.name).width().clamp(MIN_WIDTH, MAX_WIDTH))
            .collect();
        Self {
            info,
            rows: Vec::new(),
            order: Vec::new(),
            hidden: vec![false; columns],
            widths,
            sized: false,
            sort: None,
            search: String::new(),
            row: 0,
            column: 0,
            anchor: None,
            top: 0,
            left: 0,
        }
    }

    pub fn add_rows(&mut self, rows: Vec<Row>) {
        let from = self.rows.len();
        self.rows.extend(rows);
        if !self.sized && !self.rows.is_empty() {
            self.sized = true;
            for (column, width) in self.widths.iter_mut().enumerate() {
                let data = self.rows.iter().take(WIDTH_SAMPLE).map(|row| {
                    match row.get(column).and_then(Option::as_deref) {
                        // Enough of a long value to reach the maximum.
                        Some(value) => line(prefix(value, MAX_WIDTH * 4)).width(),
                        None => 4,
                    }
                });
                *width = data.chain([*width]).max().unwrap_or(0).min(MAX_WIDTH);
            }
        }
        // A cut-off number reads as a different number, so these columns
        // grow to fit every row.
        for (column, width) in self.widths.iter_mut().enumerate() {
            if is_numeric(&self.info.columns[column].type_name) {
                let longest = self.rows[from..]
                    .iter()
                    .filter_map(|row| row.get(column)?.as_ref())
                    .map(String::len)
                    .max();
                *width = (*width).max(longest.unwrap_or(0).min(MAX_WIDTH));
            }
        }
        if self.search.is_empty() && self.sort.is_none() {
            self.order.extend(from..self.rows.len());
        } else {
            self.reorder();
        }
    }

    /// Number of rows shown.
    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// The row at a position on screen.
    pub fn shown(&self, position: usize) -> Option<&Row> {
        self.rows.get(*self.order.get(position)?)
    }

    pub fn visible_columns(&self) -> Vec<usize> {
        (0..self.hidden.len())
            .filter(|column| !self.hidden[*column])
            .collect()
    }

    /// The column under the cursor.
    pub fn current_column(&self) -> Option<usize> {
        self.visible_columns().get(self.column).copied()
    }

    pub fn current_value(&self) -> Option<Option<&str>> {
        let column = self.current_column()?;
        Some(self.shown(self.row)?.get(column)?.as_deref())
    }

    /// Moves the cursor, staying inside the grid.
    pub fn move_to(&mut self, row: usize, column: usize, extend: bool) {
        if extend {
            self.anchor.get_or_insert((self.row, self.column));
        } else {
            self.anchor = None;
        }
        self.row = row.min(self.len().saturating_sub(1));
        self.column = column.min(self.visible_columns().len().saturating_sub(1));
    }

    /// The selected rows and visible columns: at least the cursor's cell.
    pub fn selection(&self) -> (RangeInclusive<usize>, RangeInclusive<usize>) {
        let (row, column) = self.anchor.unwrap_or((self.row, self.column));
        (
            row.min(self.row)..=row.max(self.row),
            column.min(self.column)..=column.max(self.column),
        )
    }

    pub fn is_selected(&self, row: usize, column: usize) -> bool {
        let (rows, columns) = self.selection();
        rows.contains(&row) && columns.contains(&column)
    }

    /// The selection as column indices and rows.
    pub fn selected(&self) -> (Vec<usize>, Vec<&Row>) {
        let (rows, columns) = self.selection();
        let visible = self.visible_columns();
        (
            columns.filter_map(|c| visible.get(c).copied()).collect(),
            rows.filter_map(|r| self.shown(r)).collect(),
        )
    }

    /// Every row shown, with every visible column.
    pub fn all(&self) -> (Vec<usize>, Vec<&Row>) {
        (
            self.visible_columns(),
            (0..self.len()).filter_map(|r| self.shown(r)).collect(),
        )
    }

    /// Ascending, then descending, then the server's order.
    pub fn cycle_sort(&mut self) {
        let Some(column) = self.current_column() else {
            return;
        };
        self.sort = match self.sort {
            Some(sort) if sort.column == column && sort.descending => None,
            Some(sort) if sort.column == column => Some(Sort {
                column,
                descending: true,
            }),
            _ => Some(Sort {
                column,
                descending: false,
            }),
        };
        self.reorder();
        // A new order is read from the top.
        self.row = 0;
    }

    pub fn set_search(&mut self, search: String) {
        self.search = search;
        self.reorder();
    }

    /// Rebuilds `order`, keeping the cursor on its row if that is still shown.
    fn reorder(&mut self) {
        let current = self.order.get(self.row).copied();
        let wanted = self.search.to_lowercase();
        let visible = self.visible_columns();
        self.order = (0..self.rows.len())
            .filter(|index| {
                wanted.is_empty()
                    || visible.iter().any(|column| {
                        self.rows[*index]
                            .get(*column)
                            .and_then(Option::as_deref)
                            .is_some_and(|value| value.to_lowercase().contains(&wanted))
                    })
            })
            .collect();
        if let Some(sort) = self.sort {
            let numeric = self
                .info
                .columns
                .get(sort.column)
                .is_some_and(|c| is_numeric(&c.type_name));
            let rows = &self.rows;
            self.order.sort_by(|a, b| {
                let value =
                    |index: &usize| rows[*index].get(sort.column).and_then(Option::as_deref);
                // NULLs stay last in both directions.
                match (value(a), value(b)) {
                    (None, None) => Ordering::Equal,
                    (None, _) => Ordering::Greater,
                    (_, None) => Ordering::Less,
                    (Some(a), Some(b)) => {
                        let order = compare(a, b, numeric);
                        if sort.descending {
                            order.reverse()
                        } else {
                            order
                        }
                    }
                }
            });
        }
        self.row = current
            .and_then(|index| self.order.iter().position(|i| *i == index))
            .unwrap_or(0);
        self.anchor = None;
    }

    /// Hides the cursor's column, unless it is the only one left.
    pub fn hide_column(&mut self) {
        let visible = self.visible_columns();
        if visible.len() > 1
            && let Some(column) = visible.get(self.column)
        {
            self.hidden[*column] = true;
            self.anchor = None;
            self.column = self.column.min(visible.len() - 2);
            self.reorder();
        }
    }

    pub fn show_columns(&mut self) {
        let current = self.current_column();
        self.hidden.fill(false);
        self.column = current.unwrap_or(0);
        self.reorder();
    }

    pub fn hidden_count(&self) -> usize {
        self.hidden.iter().filter(|hidden| **hidden).count()
    }

    pub fn resize_column(&mut self, wider: bool) {
        if let Some(column) = self.current_column() {
            let width = &mut self.widths[column];
            *width = if wider {
                (*width + 4).min(MAX_WIDTH * 4)
            } else {
                width.saturating_sub(4).max(MIN_WIDTH)
            };
        }
    }

    /// Count, and for numbers the sum, average, minimum and maximum.
    pub fn aggregates(&self) -> Option<String> {
        let (columns, rows) = self.selected();
        if columns.len() * rows.len() < 2 {
            return None;
        }
        let cells = || {
            rows.iter()
                .flat_map(|row| columns.iter().filter_map(|c| row.get(*c)))
        };
        let count = cells().count();
        let values: Vec<&str> = cells().filter_map(Option::as_deref).collect();
        let mut summary = format!("{count} cells");
        if values.len() < count {
            summary.push_str(&format!(" · {} NULL", count - values.len()));
        }
        let numeric = columns.iter().all(|c| {
            self.info
                .columns
                .get(*c)
                .is_some_and(|c| is_numeric(&c.type_name))
        });
        if !numeric || values.is_empty() {
            return Some(summary);
        }
        let Some(numbers) = values
            .iter()
            .map(|v| v.parse::<f64>().ok().filter(|n| n.is_finite()))
            .collect::<Option<Vec<f64>>>()
        else {
            return Some(summary);
        };
        // Whole numbers add exactly; anything else is approximate.
        let exact: Option<i128> = values
            .iter()
            .try_fold(0_i128, |sum, v| sum.checked_add(v.parse().ok()?));
        let total: f64 = numbers.iter().sum();
        let sum = match exact {
            Some(sum) => format!("sum {sum}"),
            None => format!("sum ≈{total}"),
        };
        let min = values
            .iter()
            .min_by(|a, b| compare(a, b, true))
            .unwrap_or(&"");
        let max = values
            .iter()
            .max_by(|a, b| compare(a, b, true))
            .unwrap_or(&"");
        summary.push_str(&format!(
            " · {sum} · avg ≈{} · min {min} · max {max}",
            total / numbers.len() as f64
        ));
        Some(summary)
    }
}

fn compare(a: &str, b: &str, numeric: bool) -> Ordering {
    if numeric {
        // Integers first, since large ones lose precision as floats.
        if let (Ok(a), Ok(b)) = (a.parse::<i128>(), b.parse::<i128>()) {
            return a.cmp(&b);
        }
        if let (Ok(a), Ok(b)) = (a.parse::<f64>(), b.parse::<f64>()) {
            return a.total_cmp(&b);
        }
    }
    a.cmp(b)
}

/// At most `limit` bytes of `text`.
pub fn prefix(text: &str, limit: usize) -> &str {
    let mut end = limit.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}
