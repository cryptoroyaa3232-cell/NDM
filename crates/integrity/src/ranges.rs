use serde::{Deserialize, Serialize};

/// Half-open byte range `[start, end)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByteRange {
    pub start: u64,
    pub end: u64,
}

impl ByteRange {
    pub fn new(start: u64, end: u64) -> Self {
        Self { start, end }
    }
    pub fn len(&self) -> u64 {
        self.end.saturating_sub(self.start)
    }
    pub fn is_empty(&self) -> bool {
        self.end <= self.start
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RangeError {
    #[error("range {start}..{end} is outside the file size {total}")]
    OutOfBounds { start: u64, end: u64, total: u64 },
    #[error("range {start}..{end} is invalid")]
    Invalid { start: u64, end: u64 },
}

/// Set of completed ranges for a file of known size. Ranges are kept sorted
/// and merged, so completeness is a single comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RangeSet {
    total: u64,
    done: Vec<ByteRange>,
}

impl RangeSet {
    pub fn new(total: u64) -> Self {
        Self { total, done: Vec::new() }
    }

    pub fn total(&self) -> u64 {
        self.total
    }

    /// Rebuilds a set from persisted state, rejecting anything inconsistent.
    pub fn from_persisted(total: u64, ranges: Vec<ByteRange>) -> Result<Self, RangeError> {
        let mut set = Self::new(total);
        for r in ranges {
            set.insert(r.start, r.end)?;
        }
        Ok(set)
    }

    pub fn ranges(&self) -> &[ByteRange] {
        &self.done
    }

    pub fn completed_bytes(&self) -> u64 {
        self.done.iter().map(ByteRange::len).sum()
    }

    pub fn is_complete(&self) -> bool {
        self.done.len() == 1 && self.done[0].start == 0 && self.done[0].end == self.total || self.total == 0
    }

    /// Marks `[start, end)` as durably written.
    pub fn insert(&mut self, start: u64, end: u64) -> Result<(), RangeError> {
        if end < start {
            return Err(RangeError::Invalid { start, end });
        }
        if end > self.total {
            return Err(RangeError::OutOfBounds { start, end, total: self.total });
        }
        if start == end {
            return Ok(());
        }
        let (mut s, mut e) = (start, end);
        let mut merged = Vec::with_capacity(self.done.len() + 1);
        let mut placed = false;
        for r in self.done.drain(..) {
            if r.end < s {
                merged.push(r);
            } else if r.start > e {
                if !placed {
                    merged.push(ByteRange::new(s, e));
                    placed = true;
                }
                merged.push(r);
            } else {
                s = s.min(r.start);
                e = e.max(r.end);
            }
        }
        if !placed {
            merged.push(ByteRange::new(s, e));
        }
        self.done = merged;
        Ok(())
    }

    /// Ranges still to download, in ascending order.
    pub fn missing(&self) -> Vec<ByteRange> {
        let mut out = Vec::new();
        let mut cursor = 0;
        for r in &self.done {
            if r.start > cursor {
                out.push(ByteRange::new(cursor, r.start));
            }
            cursor = r.end;
        }
        if cursor < self.total {
            out.push(ByteRange::new(cursor, self.total));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_adjacent_and_overlapping() {
        let mut s = RangeSet::new(100);
        s.insert(0, 10).unwrap();
        s.insert(20, 30).unwrap();
        s.insert(10, 20).unwrap();
        assert_eq!(s.ranges(), &[ByteRange::new(0, 30)]);
        s.insert(25, 60).unwrap();
        assert_eq!(s.ranges(), &[ByteRange::new(0, 60)]);
    }

    #[test]
    fn missing_lists_gaps() {
        let mut s = RangeSet::new(100);
        s.insert(10, 20).unwrap();
        s.insert(50, 60).unwrap();
        assert_eq!(s.missing(), vec![ByteRange::new(0, 10), ByteRange::new(20, 50), ByteRange::new(60, 100)]);
        assert!(!s.is_complete());
    }

    #[test]
    fn complete_only_when_fully_covered() {
        let mut s = RangeSet::new(10);
        s.insert(0, 9).unwrap();
        assert!(!s.is_complete());
        s.insert(9, 10).unwrap();
        assert!(s.is_complete());
        assert!(s.missing().is_empty());
    }

    #[test]
    fn rejects_out_of_bounds_and_inverted() {
        let mut s = RangeSet::new(10);
        assert_eq!(s.insert(5, 11), Err(RangeError::OutOfBounds { start: 5, end: 11, total: 10 }));
        assert_eq!(s.insert(6, 5), Err(RangeError::Invalid { start: 6, end: 5 }));
    }

    #[test]
    fn persisted_state_is_revalidated() {
        let bad = vec![ByteRange::new(0, 50)];
        assert!(RangeSet::from_persisted(10, bad).is_err());
        let ok = RangeSet::from_persisted(10, vec![ByteRange::new(0, 4), ByteRange::new(4, 10)]).unwrap();
        assert!(ok.is_complete());
    }
}
