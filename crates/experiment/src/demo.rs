//! Isolated byte-level simulator. It never opens a system port.
use capture::{Connection, Transport};
use devices::{Device, mfc};
use std::{io, sync::Arc, time::Duration};

pub const BOARD: &str = "SIM · ARRAY";
pub const GAS: &str = "SIM · MFC";
/// Embedded only in the isolated demo and package self-check. No connection
/// opens as a side effect of selecting the example.
pub const EXAMPLE: &str = "MFC_number, 2\r\n\
0, 模拟阶段一\r\nTime(s),10\r\nMFC1,012.00\r\nMFC6,025.00\r\n\
1, 模拟阶段二\r\nTime(s),10\r\nMFC1,025.00\r\nMFC6,012.00\r\n\
end, Finish\r\nTime(s),3\r\nMFC1,000.00\r\nMFC6,000.00\r\n";

pub struct Demo(pub Arc<Device>);
impl Transport for Demo {
    fn ports(&mut self) -> io::Result<Vec<String>> {
        Ok(vec![BOARD.into(), GAS.into()])
    }
    fn open(&mut self, name: &str, _: u32) -> io::Result<Box<dyn Connection>> {
        if ![BOARD, GAS].contains(&name) {
            return Err(io::Error::other("模拟端口不存在"));
        }
        Ok(Box::new(Port {
            device: self.0.clone(),
            gas: name == GAS,
            meters: Default::default(),
            replies: vec![],
            tick: 0,
            heat: [2480.; 24],
        }))
    }
}
struct Port {
    device: Arc<Device>,
    gas: bool,
    meters: [SimMeter; mfc::MAX_METERS],
    replies: Vec<u8>,
    tick: u64,
    heat: [f64; 24],
}

struct SimMeter {
    code: u16,
    scale: u32,
    prepared: bool,
}
impl Default for SimMeter {
    fn default() -> Self {
        Self {
            code: 0x4000,
            scale: 200,
            prepared: false,
        }
    }
}
impl SimMeter {
    fn reply(&mut self, frame: &[u8]) -> io::Result<Vec<u8>> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "模拟总线收到错误指令");
        if frame.len() < 9
            || frame[1] != 2
            || frame[3] as usize + 6 != frame.len()
            || frame[frame.len() - 2] != 0
            || mfc::checksum(&frame[1..frame.len() - 1]) != frame[frame.len() - 1]
        {
            return Err(invalid());
        }
        let payload = &frame[4..frame.len() - 2];
        if let [0x69, 1, 0xa4, lo, hi] = *payload
            && frame[2] == 0x81
        {
            self.code = u16::from_le_bytes([lo, hi]);
            if self.code < 0x4000 {
                return Err(invalid());
            }
            self.prepared = false;
            return Ok(vec![6, 6]);
        }
        if frame[2] != 0x80 {
            return Err(invalid());
        }
        let mut result = payload[..3].to_vec();
        let armed = std::mem::take(&mut self.prepared);
        match payload {
            [0x6a, 1, 0xaa] => {
                // Independent raw sensor words, never a textual echo of the request.
                let flow = self.code.saturating_sub(3).max(0x4000);
                for word in [flow, 4428, self.code - 0x4000, 2863] {
                    result.extend(word.to_le_bytes());
                }
            }
            [0x6a, 1, 0xac] => result.extend([
                0x37, 0x40, 0x54, 0x11, 0x73, 5, 0x72, 5, 0xf9, 0x1c, 0xbc, 10,
            ]),
            [0xa2, 0, 0xa2, rest @ ..] => match rest {
                b"RIV" => result.extend(format!("1,{},B", self.scale).bytes()),
                b"'!+REVERSE" => {
                    self.prepared = true;
                    result.extend(b"OK");
                }
                _ if armed && rest.starts_with(b"AIF") => {
                    self.scale = std::str::from_utf8(&rest[3..])
                        .ok()
                        .and_then(|v| v.parse().ok())
                        .filter(|n| *n > 0)
                        .ok_or_else(invalid)?;
                    result.extend(b"OK");
                }
                _ => return Err(invalid()),
            },
            _ => return Err(invalid()),
        }
        let mut response = vec![6, 0, 2, 0x80, result.len() as u8];
        response.extend(result);
        response.push(0);
        response.push(mfc::checksum(&response[2..]));
        Ok(response)
    }
}

impl Port {
    fn reply(&mut self, request: &[u8]) -> io::Result<Vec<u8>> {
        if self.gas {
            let meter = request
                .first()
                .and_then(|a| a.checked_sub(mfc::FIRST_ADDRESS))
                .and_then(|i| self.meters.get_mut(i as usize))
                .ok_or(io::ErrorKind::InvalidInput)?;
            return meter.reply(request);
        }
        let sec = self.tick as f64;
        if self.device.id == "binary-demo" && request.len() == 2 {
            let op = request[1];
            let [a, b] = (100 + (20. * (sec / 16.).cos()) as i16).to_le_bytes();
            self.tick += 1;
            return Ok(vec![165, op, a, b, 165 ^ op ^ a ^ b]);
        }
        let mut cells = vec![];
        if request == b"data\r\n" {
            for (i, f) in self.device.queries()[0].fields.iter().enumerate() {
                let k = i as f64;
                let u = sec * 0.043 + k * 0.36;
                let value = match f.unit.as_str() {
                    "kΩ" => {
                        33. + k * 1.12
                            + 4.3 * u.sin()
                            + 1.8 * (u * 2.73).cos()
                            + 0.45 * (u * 11.2).sin()
                    }
                    "%RH" => 44. + k * 0.19 + 1.6 * u.cos() + 0.5 * (u * 2.02).sin(),
                    _ => 23.8 + k * 0.042 + 0.55 * u.sin() + 0.2 * (u * 2.28).cos(),
                };
                cells.push(format!("{:.*}", f.decimals as usize, value / f.scale));
            }
            self.tick += 1;
        } else if request == b"status\r\n" {
            for i in 0..48 {
                let k = i % 24;
                let v = self.heat[k] + 8. * (k as f64 + sec / 5.).sin();
                let adc = if i < 24 {
                    v * 32768. / 10000.
                } else {
                    v / (170. + k as f64 * 2.) * 32768. / 500.
                };
                cells.push((adc.round() as i16).to_string());
            }
        } else {
            let text = std::str::from_utf8(request).map_err(io::Error::other)?;
            for (i, num) in text.split(',').take(24).enumerate() {
                let n = num.parse::<f64>().map_err(io::Error::other)?;
                let mv = if text.ends_with("power\r\n") {
                    (n * (170. + i as f64 * 2.) * 1000.).sqrt()
                } else {
                    n
                };
                self.heat[i] = mv.clamp(1000., 9990.);
            }
            return Ok(vec![]);
        }
        Ok(format!("{},\r\n", cells.join(",")).into_bytes())
    }
}
impl Connection for Port {
    fn clear_input(&mut self) -> io::Result<()> {
        self.replies.clear();
        Ok(())
    }
    fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        self.replies = self.reply(data)?;
        Ok(())
    }
    fn read(&mut self, buf: &mut [u8], _: Duration) -> io::Result<usize> {
        if self.replies.is_empty() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let n = buf.len().min(self.replies.len()).min(63);
        buf[..n].copy_from_slice(&self.replies[..n]);
        self.replies.drain(..n);
        Ok(n)
    }
}
