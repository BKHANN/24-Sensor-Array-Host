//! Byte-level protocol. The prefix 06 00 in a read reply contains no device ID.
//! The bus owner must serialize transactions and guard ambiguous late replies.
use super::{TargetError, ZERO_CODE};
use crate::Framing;

pub const FIRST_ADDRESS: u8 = 0x21;
pub const LAST_ADDRESS: u8 = 0x27;
pub const MAX_METERS: usize = (LAST_ADDRESS - FIRST_ADDRESS + 1) as usize;
pub const REPLY_FRAME: Framing = Framing::LengthByte {
    index: 4,
    overhead: 7,
};

fn check_address(address: u8) -> Result<(), TargetError> {
    if (FIRST_ADDRESS..=LAST_ADDRESS).contains(&address) {
        Ok(())
    } else {
        Err(TargetError::InvalidAddress(address))
    }
}

/// Add everything from STX through the 00 terminator. Exclude the address
/// on requests and the 06 00 prefix on replies.
pub fn checksum(body: &[u8]) -> u8 {
    body.iter().copied().fold(0, u8::wrapping_add)
}

pub fn set_flow_frame(address: u8, code: u16) -> Result<[u8; 11], TargetError> {
    check_address(address)?;
    if code < ZERO_CODE {
        return Err(TargetError::InvalidCode(code));
    }
    let [lo, hi] = code.to_le_bytes();
    let mut frame = [address, 2, 0x81, 5, 0x69, 1, 0xa4, lo, hi, 0, 0];
    frame[10] = checksum(&frame[1..10]);
    Ok(frame)
}

const CONFIG: [u8; 3] = [0xa2, 0, 0xa2];
const INFO: [u8; 3] = [0x6a, 1, 0xaa];
const STATUS: [u8; 3] = [0x6a, 1, 0xac];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Query {
    Information,
    Status,
    Range,
}

impl Query {
    pub fn frame(self, address: u8) -> Result<Vec<u8>, String> {
        match self {
            Self::Information => request(address, INFO, &[]),
            Self::Status => request(address, STATUS, &[]),
            Self::Range => request(address, CONFIG, b"RIV"),
        }
    }
}

fn request(address: u8, key: [u8; 3], value: &[u8]) -> Result<Vec<u8>, String> {
    check_address(address).map_err(|_| "流量计地址应为 33–39")?;
    let len = u8::try_from(key.len() + value.len()).map_err(|_| "指令过长")?;
    let mut frame = vec![address, 2, 0x80, len];
    frame.extend_from_slice(&key);
    frame.extend_from_slice(value);
    frame.push(0);
    frame.push(checksum(&frame[1..]));
    Ok(frame)
}

pub fn prepare_range_frame(address: u8) -> Result<Vec<u8>, String> {
    request(address, CONFIG, b"'!+REVERSE")
}

/// Only the user-confirmed AIF dialect. Do not send AFS or repeat a write
/// to guess which format a connected instrument might accept.
pub fn set_range_frame(address: u8, full_scale: u32) -> Result<Vec<u8>, String> {
    if full_scale == 0 {
        return Err("写入量程必须为正整数".into());
    }
    request(address, CONFIG, format!("AIF{full_scale}").as_bytes())
}

fn reply(frame: &[u8], key: [u8; 3]) -> Result<&[u8], String> {
    if frame.len() < 10 || !frame.starts_with(&[6, 0, 2, 0x80]) {
        return Err("流量计回包头无效".into());
    }
    let end = frame.len() - 2;
    if usize::from(frame[4]) + 7 != frame.len() || frame[end] != 0 {
        return Err("流量计回包长度或结束符无效".into());
    }
    if checksum(&frame[2..=end]) != frame[end + 1] {
        return Err("流量计回包校验失败".into());
    }
    if frame[5..8] != key {
        return Err("流量计回包指令不匹配".into());
    }
    Ok(&frame[8..end])
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub percent: f64,
    pub pressure_kpa: f64,
    pub valve_percent: f64,
    pub temperature_c: f64,
}

impl Reading {
    pub fn sccm(self, scale: f64) -> f64 {
        self.percent / 100. * scale
    }
}

pub fn decode_information(frame: &[u8]) -> Result<Reading, String> {
    let &[a, b, c, d, e, f, g, h] = reply(frame, INFO)? else {
        return Err("实时信息应为 4 个小端字".into());
    };
    // Signed difference after removing the bias. Interpreting the wire code
    // as i16 first would turn the 50% and 100% codes into negative flows.
    let diff = i32::from(u16::from_le_bytes([a, b])) - i32::from(ZERO_CODE);
    Ok(Reading {
        percent: f64::from(diff) / 32768. * 100.,
        pressure_kpa: f64::from(u16::from_le_bytes([c, d])) / 14.5037,
        valve_percent: f64::from(u16::from_le_bytes([e, f])) / 32768. * 100.,
        temperature_c: f64::from(i16::from_le_bytes([g, h])) / 100.,
    })
}

/// AC has six words. Their meanings are not specified by the supplied trace.
pub fn decode_status(frame: &[u8]) -> Result<[u16; 6], String> {
    let data = reply(frame, STATUS)?;
    if data.len() != 12 {
        return Err("状态信息应为 6 个小端字".into());
    }
    Ok(std::array::from_fn(|i| {
        u16::from_le_bytes([data[2 * i], data[2 * i + 1]])
    }))
}

#[derive(Debug, Clone, PartialEq)]
pub struct RangeInfo {
    pub raw: String,
    pub value: f64,
}

pub fn decode_range(frame: &[u8]) -> Result<RangeInfo, String> {
    let data = reply(frame, CONFIG)?;
    let text = std::str::from_utf8(data).map_err(|_| "量程回复不是 ASCII")?;
    let mut parts = text.split(',');
    let (Some(first), Some(number), Some(last), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("量程回复应含三个字段".into());
    };
    if first.is_empty()
        || last.is_empty()
        || !data.iter().all(u8::is_ascii_graphic)
        || !number.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    {
        return Err("量程回复字段无效".into());
    }
    let value = number
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n > 0.)
        .ok_or("量程回复数值无效")?;
    Ok(RangeInfo {
        raw: text.into(),
        value,
    })
}

pub fn expect_ok(frame: &[u8]) -> Result<(), String> {
    if reply(frame, CONFIG)? == b"OK" {
        Ok(())
    } else {
        Err("流量计未返回 OK".into())
    }
}
