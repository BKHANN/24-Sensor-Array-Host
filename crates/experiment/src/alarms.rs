//! Numeric alerts never write devices or change experiment progress.
use crate::Event;
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub enabled: bool,
    pub low: f64,
    pub high: f64,
    pub consecutive: u16,
}
impl Rule {
    pub fn new(high: f64) -> Self {
        Self {
            enabled: false,
            low: 0.,
            high,
            consecutive: 3,
        }
    }
    pub fn valid(self) -> bool {
        self.low.is_finite()
            && self.high.is_finite()
            && self.low <= self.high
            && self.consecutive > 0
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Rules(pub Vec<[Rule; 2]>);
impl Default for Rules {
    fn default() -> Self {
        Self(vec![[Rule::new(10000.), Rule::new(500.)]; 24])
    }
}
#[derive(Debug, Default)]
pub(crate) struct Monitor {
    rules: Rules,
    counts: [[u16; 2]; 24],
}
impl Monitor {
    pub fn replace(&mut self, rules: Rules) -> Result<(), String> {
        if rules.0.len() != 24 || rules.0.iter().flatten().any(|r| !r.valid()) {
            return Err("请检查告警范围及连续次数".into());
        }
        for (i, row) in rules.0.iter().enumerate() {
            for (j, r) in row.iter().enumerate() {
                if *r != self.rules.0[i][j] {
                    self.counts[i][j] = 0
                }
            }
        }
        self.rules = rules;
        Ok(())
    }
    pub fn reset(&mut self) {
        self.counts = [[0; 2]; 24]
    }
    pub fn check(&mut self, values: Option<&[f64]>, sec: Option<u64>) -> (Vec<Event>, [u8; 24]) {
        let mut levels = [0; 24];
        let mut events = vec![];
        for (i, rules) in self.rules.0.iter().enumerate() {
            for (j, r) in rules.iter().enumerate() {
                let counter = &mut self.counts[i][j];
                let value = values.and_then(|v| v.get(j * 48 + i)).copied();
                if !r.enabled || value.is_none_or(|v| (r.low..=r.high).contains(&v)) {
                    *counter = 0;
                    continue;
                }
                let v = value.unwrap();
                let unit = ["mV", "mW"][j];
                let name = ["电压", "功耗"][j];
                let crossed = *counter < r.consecutive;
                *counter = counter.saturating_add(1);
                let red = *counter >= r.consecutive;
                levels[i] = levels[i].max(if red { 2 } else { 1 });
                if red && crossed {
                    let desc = format!(
                        "{:02} 路{name}连续 {} 次越界 · {v:.2} {unit} · 范围 {}–{} {unit}",
                        i + 1,
                        r.consecutive,
                        r.low,
                        r.high
                    );
                    events.push(Event::new(sec, "加热告警", desc).detail(serde_json::json!(
                        {"channel":i+1,"unit":unit,"value":v,"rule":r}
                    )))
                }
            }
        }
        (events, levels)
    }
}
#[test]
fn zero_is_a_measurement_and_missing_resets_counts() {
    let mut a = Monitor::default();
    let mut r = Rules::default();
    r.0[12][1] = Rule {
        enabled: true,
        low: 1.,
        high: 500.,
        consecutive: 2,
    };
    a.replace(r).unwrap();
    let x = Some(&[0.; 120][..]);
    assert_eq!(a.check(x, None).1[12], 1);
    assert_eq!(a.check(None, None).1[12], 0);
    assert_eq!(a.check(x, None).1[12], 1);
    assert_eq!(a.check(x, None).0.len(), 1);
    assert!(a.check(x, None).0.is_empty());
}
