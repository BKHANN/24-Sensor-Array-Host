//! 同步多通道采样。所有查询都使用绝对样本序号和左闭右开的区间。
//!
//! 每通道的物理槽位组成容量固定的环，分页按需增长。写满后只覆盖一个槽位。
//! 每写完 16 个值就提交一级极值，每 4 个一级块再合并一次，整页也有摘要。
//! 跨环尾的查询按时间顺序拆开，两端未对齐的部分逐级细化到原始样本。

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

mod traces;
pub use traces::Traces;

/// 每一帧的通道数固定。所有通道共用一个写指针。
#[derive(Debug)]
pub struct History {
    id: u64,
    channels: Vec<Channel>,
    capacity: usize,
    // 最近一次跳过缺失数据后的起点，对应重新分配的第一个物理槽位。
    origin: u64,
    end: u64,
}

impl History {
    /// 仅建立通道表。容量为零时仍累计帧序号，但不保留样本。
    pub fn new(channels: usize, capacity: usize) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            channels: (0..channels).map(|_| Channel::default()).collect(),
            capacity,
            origin: 0,
            end: 0,
        }
    }

    /// 追加同一时刻的全部测量值。非有限值按无效测量处理，替换为 0.0。
    ///
    /// # Panics
    ///
    /// 帧宽与创建时的通道数不符，或累计样本数超出 u64 时拒绝整帧。
    pub fn push(&mut self, frame: &[f64]) {
        assert_eq!(frame.len(), self.channels.len(), "unexpected frame width");
        let next = self.end.checked_add(1).expect("sample index overflow");
        if self.capacity != 0 {
            let pos = self.slot(self.end);
            for (channel, &value) in self.channels.iter_mut().zip(frame) {
                channel.write(pos, self.end, if value.is_finite() { value } else { 0.0 });
            }
        }
        self.end = next;
    }

    /// 跳过未能显示的帧。正数会释放旧历史，避免将缺口两侧的点直接相连。
    /// 下一帧从新的绝对序号开始按需分配。跳过零帧不改变历史。
    ///
    /// # Panics
    ///
    /// 累计序号超出 u64 时拒绝此次跳过，原历史保持不变。
    pub fn skip(&mut self, rows: u64) {
        if rows == 0 {
            return;
        }
        let next = self.end.checked_add(rows).expect("sample index overflow");
        for channel in &mut self.channels {
            channel.pages = Vec::new();
        }
        self.origin = next;
        self.end = next;
    }

    /// 进程内的历史实例标识。可与 end() 一起用于缓存失效判断。
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn channels(&self) -> usize {
        self.channels.len()
    }

    pub fn len(&self) -> usize {
        (self.end - self.start()) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 最老的可读样本序号。空历史时等于 end()。
    pub fn start(&self) -> u64 {
        self.origin
            .max(self.end.saturating_sub(self.capacity as u64))
    }

    /// 下一个样本的序号，包含所有已写入和跳过的帧。
    pub fn end(&self) -> u64 {
        self.end
    }

    /// 实例和所有向量的已分配字节数，包括未用容量，不包含分配器开销。
    pub fn allocated_bytes(&self) -> usize {
        let mut bytes = size_of::<Self>() + self.channels.capacity() * size_of::<Channel>();
        for channel in &self.channels {
            bytes += channel.pages.capacity() * size_of::<Page>();
            for page in &channel.pages {
                bytes += page.values.capacity() * size_of::<f64>();
                bytes += (page.small.capacity() + page.large.capacity()) * size_of::<Extrema>();
            }
        }
        bytes
    }

    /// 过期、尚未收到或通道号无效时返回 None。
    pub fn get(&self, channel: usize, index: u64) -> Option<f64> {
        let channel = self.channels.get(channel)?;
        if !(self.start()..self.end).contains(&index) {
            return None;
        }
        Some(channel.value(self.slot(index)))
    }

    /// 返回保留区间与给定窗口交集的精确极值。空交集和无效通道返回 None。
    pub fn extrema(&self, channel: usize, range: Range<u64>) -> Option<(f64, f64)> {
        let channel = self.channels.get(channel)?;
        let window = self.clip(range)?;
        let pos = self.slot(window.start);
        let count = (window.end - window.start) as usize;
        let bounds = channel.reduce(self.capacity, pos, window.start, count);
        Some((bounds.min, bounds.max))
    }

    /// 清空并复用 out。空窗口、无效通道或零列时不输出点。
    ///
    /// 裁剪后最多输出每列四点。点数在预算内时原样输出。否则每列保留首尾及
    /// 首次出现的最小、最大值，按时间排序，同一序号只输出一次。
    /// 列号为 floor((序号 - 裁剪后起点) × 列数 / 裁剪后长度)。
    /// 横坐标由 u64 转 f64，在 2^53 以内精确。
    pub fn points(
        &self,
        channel: usize,
        range: Range<u64>,
        columns: usize,
        out: &mut Vec<[f64; 2]>,
    ) {
        out.clear();
        if columns == 0 {
            return;
        }
        let Some(channel) = self.channels.get(channel) else {
            return;
        };
        let Some(window) = self.clip(range) else {
            return;
        };
        let mut index = window.start;
        let mut pos = self.slot(index);
        let count = (window.end - index) as usize;
        let budget = columns.saturating_mul(4);
        out.reserve(count.min(budget));
        if count <= budget {
            channel.copy_samples(self.capacity, pos, index, count, out);
            return;
        }

        // 逐列累积余数，等价于 ceil(i * count / columns)，避免大整数乘法溢出。
        // 此路径中 columns < count / 4，累加两个余数不会溢出。
        let width = count / columns;
        let remainder = count % columns;
        let mut carry = columns - 1;
        for _ in 0..columns {
            carry += remainder;
            let n = if carry >= columns {
                carry -= columns;
                width + 1
            } else {
                width
            };
            let bounds = channel.reduce(self.capacity, pos, index, n);
            let last = index + n as u64 - 1;
            let last_pos = advance(pos, n - 1, self.capacity);
            out.push([index as f64, channel.value(pos)]);
            bounds.emit_between(index, last, out);
            out.push([last as f64, channel.value(last_pos)]);
            index = last + 1;
            pos = advance(last_pos, 1, self.capacity);
        }
    }

    fn clip(&self, range: Range<u64>) -> Option<Range<u64>> {
        let left = range.start.max(self.start());
        let right = range.end.min(self.end);
        (left < right).then_some(left..right)
    }

    fn slot(&self, index: u64) -> usize {
        ((index - self.origin) % self.capacity as u64) as usize
    }
}

/// 在环内至多前进一圈，避免热循环中的除法。
#[inline]
fn advance(pos: usize, step: usize, capacity: usize) -> usize {
    let tail = capacity - pos;
    if step >= tail {
        step - tail
    } else {
        pos + step
    }
}

const SMALL: usize = 16;
const LARGE: usize = 64;
const PAGE: usize = 4096;

#[derive(Default, Debug, Clone)]
struct Channel {
    pages: Vec<Page>,
}

impl Channel {
    #[inline]
    fn value(&self, pos: usize) -> f64 {
        self.pages[pos / PAGE].values[pos % PAGE]
    }

    fn write(&mut self, pos: usize, index: u64, value: f64) {
        let page = pos / PAGE;
        if page == self.pages.len() {
            self.pages.push(Page::default());
        }
        self.pages[page].write(pos % PAGE, index, value);
    }

    fn copy_samples(
        &self,
        capacity: usize,
        mut pos: usize,
        mut index: u64,
        mut count: usize,
        out: &mut Vec<[f64; 2]>,
    ) {
        while count != 0 {
            let page = &self.pages[pos / PAGE];
            let offset = pos % PAGE;
            let n = count.min(page.values.len() - offset);
            for &value in &page.values[offset..offset + n] {
                out.push([index as f64, value]);
                index += 1;
            }
            pos = advance(pos, n, capacity);
            count -= n;
        }
    }

    /// 每次只访问同一页内的连续物理区间，自动在末页末尾回绕。
    fn reduce(&self, capacity: usize, mut pos: usize, mut index: u64, mut count: usize) -> Extrema {
        let mut result = Extrema::EMPTY;
        while count != 0 {
            let page = &self.pages[pos / PAGE];
            let offset = pos % PAGE;
            let n = count.min(page.values.len() - offset);
            page.reduce(offset, offset + n, index, &mut result);
            pos = advance(pos, n, capacity);
            index += n as u64;
            count -= n;
        }
        result
    }
}

#[derive(Default, Debug, Clone)]
struct Page {
    values: Vec<f64>,
    small: Vec<Extrema>,
    large: Vec<Extrema>,
    all: Extrema,
}

impl Page {
    /// 仅完整块可使用摘要。覆盖进行中的块横跨新旧数据的分界，必然在查询
    /// 的端部被切开，查询只会读取它的子块或原值，直到写满重建摘要为止。
    fn write(&mut self, offset: usize, index: u64, value: f64) {
        put(&mut self.values, offset, value);
        let end = offset + 1;
        if !end.is_multiple_of(SMALL) {
            return;
        }
        let mut bounds = Extrema::EMPTY;
        bounds.add_values(&self.values[end - SMALL..end], index + 1 - SMALL as u64);
        let blocks = end / SMALL;
        put(&mut self.small, blocks - 1, bounds);
        if end.is_multiple_of(LARGE) {
            let mut bounds = Extrema::EMPTY;
            bounds.add_blocks(&self.small[blocks - LARGE / SMALL..blocks]);
            put(&mut self.large, end / LARGE - 1, bounds);
            if end == PAGE {
                self.all = Extrema::EMPTY;
                self.all.add_blocks(&self.large);
            }
        }
    }

    #[inline]
    fn reduce(&self, left: usize, right: usize, index: u64, result: &mut Extrema) {
        if left == 0 && right == PAGE {
            result.merge(self.all);
            return;
        }
        // 按时间从左到右处理，等值时保留最早的序号。
        let first = left.next_multiple_of(SMALL).min(right);
        result.add_values(&self.values[left..first], index);
        if first == right {
            return;
        }
        let last = right / SMALL * SMALL;
        let a = first.next_multiple_of(LARGE).min(last);
        let b = (last / LARGE * LARGE).max(a);
        result.add_blocks(&self.small[first / SMALL..a / SMALL]);
        result.add_blocks(&self.large[a / LARGE..b / LARGE]);
        result.add_blocks(&self.small[b / SMALL..last / SMALL]);
        result.add_values(&self.values[last..right], index + (last - left) as u64);
    }
}

/// 顺序增长至页满，以后均为原地覆盖。
#[inline]
fn put<T>(values: &mut Vec<T>, slot: usize, value: T) {
    if slot == values.len() {
        values.push(value);
    } else {
        values[slot] = value;
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Extrema {
    min: f64,
    max: f64,
    min_index: u64,
    max_index: u64,
}

impl Extrema {
    const EMPTY: Self = Self {
        min: f64::INFINITY,
        max: f64::NEG_INFINITY,
        min_index: 0,
        max_index: 0,
    };

    #[inline]
    fn add_values(&mut self, values: &[f64], index: u64) {
        for (i, &value) in values.iter().enumerate() {
            let pos = index + i as u64;
            if value < self.min {
                self.min = value;
                self.min_index = pos;
            }
            if value > self.max {
                self.max = value;
                self.max_index = pos;
            }
        }
    }

    #[inline]
    fn add_blocks(&mut self, blocks: &[Self]) {
        for &bounds in blocks {
            self.merge(bounds);
        }
    }

    #[inline]
    fn merge(&mut self, bounds: Self) {
        if bounds.min < self.min {
            self.min = bounds.min;
            self.min_index = bounds.min_index;
        }
        if bounds.max > self.max {
            self.max = bounds.max;
            self.max_index = bounds.max_index;
        }
    }

    #[inline]
    fn emit_between(self, first: u64, last: u64, out: &mut Vec<[f64; 2]>) {
        let min = (self.min_index, self.min);
        let max = (self.max_index, self.max);
        let (a, b) = if min.0 < max.0 {
            (min, max)
        } else {
            (max, min)
        };
        if a.0 > first && a.0 < last {
            out.push([a.0 as f64, a.1]);
        }
        if b.0 > a.0 && b.0 > first && b.0 < last {
            out.push([b.0 as f64, b.1]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_session_uses_absolute_indices_through_f64_exact_limit() {
        // 跳过整圈，重新填满所有槽位后再读，等效于从零写到这一时刻。
        let mut history = History::new(1, PAGE);
        let limit = 1_u64 << 53;
        history.end = limit - 2 * PAGE as u64;
        for t in 0..=2 * PAGE {
            history.push(&[match t {
                4103 => 88.,
                5111 => -11.,
                _ => 4.,
            }]);
        }
        let mut out = Vec::new();
        history.points(0, 0..u64::MAX, 1, &mut out);
        assert_eq!(
            out,
            [
                [(limit - 4095) as f64, 4.],
                [(limit - 4089) as f64, 88.],
                [(limit - 3081) as f64, -11.],
                [limit as f64, 4.],
            ]
        );
    }

    #[test]
    fn windows_at_u64_upper_bound_do_not_wrap_around() {
        let mut history = History::new(1, PAGE);
        history.end = u64::MAX - (2 * PAGE - 1) as u64;
        for t in 1..2 * PAGE {
            history.push(&[t as f64]);
        }
        assert_eq!(history.end(), u64::MAX);
        assert_eq!(history.get(0, u64::MAX), None);
        let range = history.start()..u64::MAX;
        assert_eq!(history.extrema(0, range.clone()), Some((4096., 8191.)));
        let mut out = Vec::new();
        history.points(0, range, 1, &mut out);
        assert_eq!([out[0][1], out[1][1]], [4096., 8191.]);
    }
}
