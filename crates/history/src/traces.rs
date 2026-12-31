//! Copy-on-write chunks for concurrent export and rendering. Every successful
//! frame supplies the complete query. Missing frames split the valid ranges.
use super::History;
use std::{collections::VecDeque, ops::Range, sync::Arc};

const CHUNK: usize = 4096;
#[derive(Debug)]
struct Block {
    data: History,
    valid: Vec<Range<u64>>,
}
impl Clone for Block {
    fn clone(&self) -> Self {
        let h = &self.data;
        let mut data = History::new(0, h.capacity);
        data.channels = h.channels.clone();
        data.origin = h.origin;
        data.end = h.end;
        Self {
            data,
            valid: self.valid.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Traces {
    width: usize,
    limit: usize,
    begin: u64,
    end: u64,
    blocks: VecDeque<Arc<Block>>,
}
impl Traces {
    pub fn new(width: usize, limit: usize) -> Self {
        Self {
            width,
            limit: limit.max(1),
            begin: 0,
            end: 0,
            blocks: VecDeque::new(),
        }
    }
    pub fn start(&self) -> u64 {
        self.begin
    }
    pub fn end(&self) -> u64 {
        self.end
    }
    /// Stable for an unchanged snapshot. A new recording or a copy-on-write
    /// fork gets a distinct last block even when the sample count is equal.
    pub fn revision(&self) -> (u64, u64) {
        (self.blocks.back().map_or(0, |b| b.data.id()), self.end)
    }
    pub fn len(&self) -> usize {
        (self.end - self.begin) as usize
    }
    pub fn is_empty(&self) -> bool {
        self.end == self.begin
    }
    pub fn channels(&self) -> usize {
        self.width
    }
    pub fn bytes(&self) -> usize {
        self.blocks
            .iter()
            .map(|b| b.data.allocated_bytes() + b.valid.capacity() * size_of::<Range<u64>>())
            .sum()
    }
    pub fn append(&mut self, values: Option<&[f64]>) {
        let index = self.end;
        if self.blocks.back().is_none_or(|b| b.data.len() == CHUNK) {
            let mut h = History::new(self.width, CHUNK);
            h.skip(index);
            self.blocks.push_back(Arc::new(Block {
                data: h,
                valid: vec![],
            }));
        }
        let b = Arc::make_mut(self.blocks.back_mut().unwrap());
        if let Some(v) = values.filter(|v| v.len() == self.width && v.iter().all(|x| x.is_finite()))
        {
            b.data.push(v);
            if let Some(last) = b.valid.last_mut()
                && last.end == index
            {
                last.end += 1
            } else {
                b.valid.push(index..index + 1)
            }
        } else {
            // Only moves the old ring cursor. A missing slot never participates
            // in get, extrema, downsampling, tooltips or exports.
            b.data.push(&vec![0.; self.width])
        }
        self.end += 1;
        self.begin = self.end.saturating_sub(self.limit as u64);
        while self
            .blocks
            .front()
            .is_some_and(|b| b.data.end() <= self.begin)
        {
            self.blocks.pop_front();
        }
    }
    pub fn get(&self, ch: usize, sec: u64) -> Option<f64> {
        if !(self.begin..self.end).contains(&sec) {
            return None;
        }
        let n = (sec - self.blocks.front()?.data.start()) / CHUNK as u64;
        let b = self.blocks.get(n as usize)?;
        let k = b.valid.partition_point(|r| r.end <= sec);
        b.valid
            .get(k)?
            .contains(&sec)
            .then(|| b.data.get(ch, sec))
            .flatten()
    }
    fn ranges(&self, window: Range<u64>, mut visit: impl FnMut(&History, Range<u64>)) {
        let left = window.start.max(self.begin);
        let right = window.end.min(self.end);
        if left >= right {
            return;
        }
        let idx = self.blocks.partition_point(|b| b.data.end() <= left);
        for b in self
            .blocks
            .iter()
            .skip(idx)
            .take_while(|b| b.data.start() < right)
        {
            let i = b.valid.partition_point(|r| r.end <= left);
            for r in b.valid[i..].iter().take_while(|r| r.start < right) {
                visit(&b.data, r.start.max(left)..r.end.min(right))
            }
        }
    }
    pub fn bounds(&self, ch: usize, window: Range<u64>) -> Option<(f64, f64)> {
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        self.ranges(window, |h, r| {
            if let Some((a, b)) = h.extrema(ch, r) {
                lo = lo.min(a);
                hi = hi.max(b)
            }
        });
        (lo <= hi).then_some((lo, hi))
    }
    pub fn lines(&self, ch: usize, window: Range<u64>, columns: usize) -> Vec<Vec<[f64; 2]>> {
        let mut lines: Vec<Vec<[f64; 2]>> = vec![];
        let width = window.end.saturating_sub(window.start).max(1) as f64;
        let mut buf = vec![];
        let mut next = None;
        self.ranges(window, |h, r| {
            let count = r.end - r.start;
            let pixels = (count as f64 * columns as f64 / width).ceil() as usize;
            h.points(ch, r.clone(), pixels.max(1), &mut buf);
            if next != Some(r.start) {
                lines.push(vec![]);
            }
            if let Some(line) = lines.last_mut() {
                line.extend_from_slice(&buf)
            }
            next = Some(r.end)
        });
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn holes_inside_one_pixel_survive_downsampling_and_snapshots() {
        let mut t = Traces::new(1, 10_000);
        for sec in 0..8200 {
            t.append(if sec == 4133 {
                None
            } else if sec == 4117 {
                Some(&[200.])
            } else {
                Some(&[3.])
            });
        }
        let snap = t.clone();
        t.append(Some(&[0.]));
        t.append(None);
        assert_eq!(snap.end(), 8200);
        assert_eq!(snap.get(0, 4133), None);
        assert_eq!(snap.get(0, 4096), Some(3.));
        assert_eq!(snap.bounds(0, 0..9000), Some((3., 200.)));
        let lines = snap.lines(0, 0..8200, 2);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].last().unwrap()[0], 4132.);
        assert_eq!(lines[1][0][0], 4134.);
        assert!(lines[0].contains(&[4117., 200.]));
        assert_eq!(t.bounds(0, 0..9000), Some((0., 200.)));
    }
    #[test]
    fn revision_tracks_forks_replacements_and_gaps() {
        let mut a = Traces::new(1, 3);
        a.append(Some(&[1.]));
        let mut b = a.clone();
        assert_eq!(a.revision(), b.revision());
        let prev = a.revision();
        a.append(None);
        b.append(Some(&[2.]));
        assert_ne!(a.revision(), prev);
        assert_ne!(a.revision(), b.revision());
        let mut c = Traces::new(1, 3);
        c.append(None);
        c.append(None);
        assert_ne!(a.revision(), c.revision());
    }

    #[test]
    fn eviction_keeps_the_absolute_clock() {
        let mut t = Traces::new(1, 100);
        for i in 0..9000 {
            t.append(Some(&[i as f64]));
        }
        assert_eq!(t.len(), 100);
        assert_eq!(t.bounds(0, 0..9000), Some((8900., 8999.)));
        assert_eq!(t.get(0, 8899), None);
        assert_eq!(t.get(0, 8900), Some(8900.));
    }
}
