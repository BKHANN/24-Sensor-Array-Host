//! The window can be hidden for hours. A slow display must never pause the
//! device clock or CSV. Keep an ordered, bounded stream for display data and
//! separate capacity for control replies and final errors.
use crate::Event;
use std::collections::VecDeque;

const MAX_DISPLAY_EVENTS: usize = 500_000;
const DISPLAY_BUDGET: usize = 64 * 1024 * 1024;
const CONTROL_PRESSURE: usize = 128;

struct Entry {
    order: u64,
    event: Event,
}

impl Entry {
    fn display_bytes(&self) -> usize {
        // Account for VecDeque's geometric spare capacity and heap payload.
        let payload = match &self.event {
            Event::Sample { values, warning } => {
                values.capacity() * size_of::<f64>() + warning.as_ref().map_or(0, String::capacity)
            }
            Event::Warning(text) => text.capacity(),
            Event::Saved { path, .. } => path.capacity(),
            _ => 0,
        };
        size_of::<Self>() * 2 + payload
    }
}

#[derive(Default)]
pub(crate) struct Mailbox {
    control: VecDeque<Entry>,
    display: VecDeque<Entry>,
    display_bytes: usize,
    order: u64,
}

impl Mailbox {
    /// Admission is checked while enqueueing the command under this lock.
    /// At the threshold only the active and 16 queued commands, plus the
    /// current session's final reports, can still produce control replies.
    pub fn backpressure(&self) -> bool {
        self.control.len() >= CONTROL_PRESSURE
    }

    pub fn push(&mut self, event: Event) {
        self.push_with_limits(event, MAX_DISPLAY_EVENTS, DISPLAY_BUDGET);
    }

    fn push_with_limits(&mut self, event: Event, max_count: usize, max_bytes: usize) {
        self.order += 1;
        let entry = Entry {
            order: self.order,
            event,
        };
        match &entry.event {
            Event::Warning(_) => {
                // Before a valid header, unanswered requests can repeat for
                // days. Keep the latest consecutive warning while hidden.
                if let Some(last) = self.display.back()
                    && last.order + 1 == entry.order
                    && matches!(last.event, Event::Warning(_))
                {
                    self.display_bytes -= last.display_bytes();
                    self.display.pop_back();
                }
            }
            Event::Sample { .. } | Event::Saved { .. } => {}
            _ => {
                self.control.push_back(entry);
                return;
            }
        }
        self.display_bytes += entry.display_bytes();
        self.display.push_back(entry);
        // A partially drained queue may still have storage sized for the
        // previous backlog. Reclaim it if wider frames would exceed budget.
        let extra_slots = self
            .display
            .capacity()
            .saturating_sub(2 * self.display.len());
        if extra_slots > 0 && self.display_bytes + extra_slots * size_of::<Entry>() > max_bytes {
            self.display.shrink_to_fit();
        }
        while self.display.len() > max_count || self.display_bytes > max_bytes {
            let old = self.display.pop_front().unwrap();
            self.display_bytes -= old.display_bytes();
            if matches!(old.event, Event::Sample { .. }) {
                self.omitted_sample(old.order);
            }
        }
    }

    fn omitted_sample(&mut self, order: u64) {
        // Insert at the first omitted sample, preserving command replies
        // and keeping a separate count on each side of a session boundary.
        let pos = self.control.partition_point(|entry| entry.order < order);
        if pos > 0
            && let Event::DisplayGap { rows } = &mut self.control[pos - 1].event
        {
            *rows += 1;
        } else {
            self.control.insert(
                pos,
                Entry {
                    order,
                    event: Event::DisplayGap { rows: 1 },
                },
            );
        }
    }

    pub fn pop(&mut self) -> Option<Event> {
        let next_control = self.control.front().map_or(u64::MAX, |e| e.order);
        if self
            .display
            .front()
            .is_some_and(|next| next.order < next_control)
        {
            let entry = self.display.pop_front()?;
            self.display_bytes -= entry.display_bytes();
            if self.display.is_empty() && self.display.capacity() > 1024 {
                self.display = VecDeque::new();
            }
            return Some(entry.event);
        }
        self.control.pop_front().map(|e| e.event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(n: i32) -> Event {
        Event::Sample {
            values: vec![f64::from(n)],
            warning: None,
        }
    }

    #[test]
    fn eviction_is_visible_and_control_replies_keep_their_order() {
        let mut queue = Mailbox::default();
        queue.push(Event::Started("output.csv".into()));
        for n in 0..5 {
            queue.push_with_limits(sample(n), 2, usize::MAX);
        }
        queue.push(Event::Error("failure".into()));
        queue.push(Event::Stopped);
        queue.push(Event::Closed);
        assert_eq!(queue.pop(), Some(Event::Started("output.csv".into())));
        assert_eq!(queue.pop(), Some(Event::DisplayGap { rows: 3 }));
        assert_eq!(queue.pop(), Some(sample(3)));
        assert_eq!(queue.pop(), Some(sample(4)));
        assert_eq!(queue.pop(), Some(Event::Error("failure".into())));
        assert_eq!(queue.pop(), Some(Event::Stopped));
        assert_eq!(queue.pop(), Some(Event::Closed));
        assert!(queue.pop().is_none());
        assert_eq!(queue.display_bytes, 0);
    }

    #[test]
    fn payload_budget_and_invalid_first_frame_warnings_stay_bounded() {
        let mut queue = Mailbox::default();
        for n in 0..1000 {
            queue.push(Event::Warning(n.to_string()));
        }
        assert_eq!(queue.pop(), Some(Event::Warning("999".into())));
        assert!(queue.pop().is_none());
        queue.display.reserve(1024);
        queue.push_with_limits(
            Event::Sample {
                values: vec![1.; 1000],
                warning: None,
            },
            100,
            1024,
        );
        queue.push_with_limits(sample(2), 100, 1024);
        assert!(queue.display.capacity() * size_of::<Entry>() + size_of::<f64>() <= 1024);
        assert_eq!(queue.pop(), Some(Event::DisplayGap { rows: 1 }));
        assert_eq!(queue.pop(), Some(sample(2)));
        assert!(queue.pop().is_none());
        assert_eq!(queue.display_bytes, 0);
    }

    #[test]
    fn omitted_samples_never_cross_stop_and_restart() {
        let mut queue = Mailbox::default();
        for name in ["a.csv", "b.csv"] {
            queue.push(Event::Started(name.into()));
            for n in 1..=4 {
                queue.push_with_limits(sample(n), 2, usize::MAX);
            }
            queue.push(Event::Stopped);
        }
        assert_eq!(queue.pop(), Some(Event::Started("a.csv".into())));
        assert_eq!(queue.pop(), Some(Event::DisplayGap { rows: 4 }));
        assert_eq!(queue.pop(), Some(Event::Stopped));
        assert_eq!(queue.pop(), Some(Event::Started("b.csv".into())));
        assert_eq!(queue.pop(), Some(Event::DisplayGap { rows: 2 }));
        assert_eq!(queue.pop(), Some(sample(3)));
        assert_eq!(queue.pop(), Some(sample(4)));
        assert_eq!(queue.pop(), Some(Event::Stopped));
        assert!(queue.pop().is_none());
    }

    #[test]
    fn half_million_ten_channel_samples_stay_within_the_display_budget() {
        let mut queue = Mailbox::default();
        let start = std::time::Instant::now();
        for index in 0..500_000 {
            queue.push(Event::Sample {
                values: vec![f64::from(index); 10],
                warning: None,
            });
        }
        let retained = queue.display.len();
        let allocated =
            queue.display.capacity() * size_of::<Entry>() + retained * 10 * size_of::<f64>();
        assert!(allocated <= DISPLAY_BUDGET && queue.display_bytes <= DISPLAY_BUDGET);
        let Some(Event::DisplayGap { rows }) = queue.pop() else {
            panic!("expected explicit display overflow");
        };
        assert_eq!(rows + retained as u64, 500_000);
        for index in rows..500_000 {
            let Some(Event::Sample { values, .. }) = queue.pop() else {
                panic!("missing sample")
            };
            assert_eq!(values, [index as f64; 10]);
        }
        assert!(queue.pop().is_none());
        assert_eq!(queue.display.capacity(), 0);
        eprintln!(
            "500000 x 10 pending display: retained={retained} reported_gap={rows} queue+payload={allocated} bytes elapsed={:?}",
            start.elapsed()
        );
    }
}
