//! Recent result sets, held in memory only, for the results grid.

use std::{collections::VecDeque, sync::Arc, sync::Mutex};

use zed_db_proto::{ResultInfo, RowPage};

use crate::sessions::lock;

/// What is kept of one result.
pub const MAX_ROWS: usize = 100_000;
pub const MAX_BYTES: usize = 64 * 1024 * 1024;
/// What is kept of all results together. The newest is always kept.
const MAX_TOTAL_BYTES: usize = 128 * 1024 * 1024;
const MAX_RESULTS: usize = 10;

/// What one reply may carry, comfortably within a frame.
pub const MAX_PAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_PAGE_ROWS: u32 = 1000;

pub type Rows = Vec<Vec<Option<String>>>;

struct Held {
    info: ResultInfo,
    rows: Rows,
    bytes: usize,
}

#[derive(Default)]
pub struct Results {
    /// Newest first.
    held: Mutex<VecDeque<Arc<Held>>>,
}

fn row_bytes(row: &[Option<String>]) -> usize {
    row.iter()
        .map(|value| value.as_ref().map_or(1, String::len))
        .sum()
}

/// How many leading rows fit within both limits. At least one, if there is one.
pub fn fitting(rows: &[Vec<Option<String>>], max_rows: usize, max_bytes: usize) -> usize {
    let mut bytes = 0;
    rows.iter()
        .take(max_rows)
        .take_while(|row| {
            let fits = bytes == 0 || bytes + row_bytes(row) <= max_bytes;
            bytes += row_bytes(row);
            fits
        })
        .count()
}

impl Results {
    pub fn add(&self, info: ResultInfo, rows: Rows) {
        let bytes = rows.iter().map(|row| row_bytes(row)).sum();
        let mut held = lock(&self.held);
        held.push_front(Arc::new(Held { info, rows, bytes }));
        held.truncate(MAX_RESULTS);
        let mut total = 0;
        let keep = held
            .iter()
            .take_while(|result| {
                total += result.bytes;
                total <= MAX_TOTAL_BYTES
            })
            .count();
        held.truncate(keep.max(1));
    }

    pub fn list(&self) -> Vec<ResultInfo> {
        lock(&self.held)
            .iter()
            .map(|result| result.info.clone())
            .collect()
    }

    pub fn page(&self, exec_id: u64, offset: u64, limit: u32) -> Option<RowPage> {
        let result = lock(&self.held)
            .iter()
            .find(|result| result.info.exec_id == exec_id)
            .cloned()?;
        let start = usize::try_from(offset)
            .unwrap_or(usize::MAX)
            .min(result.rows.len());
        let rest = &result.rows[start..];
        let count = fitting(rest, limit.min(MAX_PAGE_ROWS) as usize, MAX_PAGE_BYTES);
        Some(RowPage {
            offset: start as u64,
            rows: rest[..count].to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(results: &Results, exec_id: u64, rows: Rows) {
        let held_rows = rows.len() as u64;
        let info = ResultInfo {
            dialect: zed_db_proto::Dialect::Postgres,
            exec_id,
            source: "s".into(),
            path: "p".into(),
            statement: "select".into(),
            columns: Vec::new(),
            held_rows,
            total_rows: held_rows,
            cut_values: 0,
            elapsed_ms: 0,
        };
        results.add(info, rows);
    }

    #[test]
    fn keeps_the_newest_and_pages_within_limits() {
        let results = Results::default();
        for exec_id in 1..=12 {
            let rows = (0..2500).map(|n| vec![Some(n.to_string())]).collect();
            add(&results, exec_id, rows);
        }
        let ids: Vec<_> = results.list().iter().map(|info| info.exec_id).collect();
        assert_eq!(ids, [12, 11, 10, 9, 8, 7, 6, 5, 4, 3]);
        assert!(results.page(1, 0, 10).is_none());
        assert_eq!(results.page(12, 0, 5000).unwrap().rows.len(), 1000);
        let end = results.page(12, 2498, 10).unwrap();
        assert_eq!(
            end.rows,
            [[Some("2498".to_owned())], [Some("2499".to_owned())]]
        );
        assert!(results.page(12, u64::MAX, 10).unwrap().rows.is_empty());
    }

    #[test]
    fn a_page_always_makes_progress() {
        let rows = vec![vec![Some("x".repeat(100))]; 3];
        assert_eq!(fitting(&rows, 10, 10), 1);
        assert_eq!(fitting(&rows, 10, 250), 2);
        assert_eq!(fitting(&[], 10, 10), 0);
    }
}
