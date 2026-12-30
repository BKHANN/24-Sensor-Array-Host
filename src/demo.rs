//! Explicit offline modes. Simulation never enumerates or opens physical ports.
use crate::model::{Channels, Model, RETAINED_POINTS};
use capture::{Connection, Transport, format_values};
use std::{io, time::Duration};

pub(crate) struct Simulator;

impl Transport for Simulator {
    fn ports(&mut self) -> io::Result<Vec<String>> {
        Ok(vec!["DEMO".into()])
    }

    fn open(&mut self, name: &str, _baud: u32) -> io::Result<Box<dyn Connection>> {
        if name != "DEMO" {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(Box::new(DemoPort::default()))
    }
}

#[derive(Default)]
struct DemoPort {
    sample: u64,
    data: Vec<u8>,
    cursor: usize,
}

impl Connection for DemoPort {
    fn clear_input(&mut self) -> io::Result<()> {
        self.cursor = 0;
        self.data.clear();
        Ok(())
    }
    fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        if data != b"data\r\n" {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let values: [f64; 12] = std::array::from_fn(|i| {
            let t = self.sample as f64;
            let k = i as f64;
            let value = (t * 0.25 + k * 0.4).sin() * 4.0 + k * 3.0 + 4.5 + (t * 0.7 + k).cos();
            (value * 1000.).round() / 1000.
        });
        self.sample += 1;
        self.data = format!("{}\r\n", format_values(&values)).into_bytes();
        Ok(())
    }
    fn read(&mut self, output: &mut [u8], _timeout: Duration) -> io::Result<usize> {
        let n = output.len().min(self.data.len() - self.cursor);
        output[..n].copy_from_slice(&self.data[self.cursor..self.cursor + n]);
        self.cursor += n;
        Ok(n)
    }
}

/// Use the same history allocation, query and drawing paths as live data.
/// Slow changes, high frequencies and one-sample peaks exercise all levels.
pub(crate) fn stress_frame(index: u64, frame: &mut [f64]) {
    let x = index as f64 * std::f64::consts::TAU / RETAINED_POINTS as f64;
    for (i, value) in frame.iter_mut().enumerate() {
        let k = i as f64;
        let ripple = 0.23 * (x * (21. + k) + k).cos();
        let cycle = (x * (2. + 0.24 * k) + k * 1.4).sin();
        let spike = if (index + 7831 * i as u64).is_multiple_of(151_921) {
            2.7
        } else {
            0.
        };
        let fine = (index as f64 * (0.11 + k * 0.017)).sin() * 0.038;
        *value = (k + 1.) * 2.0 + cycle * 1.1 + ripple + fine + spike;
    }
}

pub(crate) fn seed(model: &mut Model, count: usize) {
    let mut channels = Channels::new(count);
    let mut frame = vec![0.; count];
    let points = channels.capacity();
    for i in 0..points {
        stress_frame(i as u64, &mut frame);
        channels.history.push(&frame);
    }
    channels.show_all();
    model.channels = channels;
    model.status = format!("模拟数据\n{count} 条曲线，每条 {points} 点\n仅在内存中显示");
}
