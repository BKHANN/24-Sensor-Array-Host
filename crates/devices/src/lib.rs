//! Instrument definitions and codecs. No serial I/O, UI, clock or persistence.
mod array;
mod binary;
mod profile;

pub mod heating;
pub mod mfc;

pub use array::array24;
pub use binary::binary_demo;
pub use profile::{Device, Field, Number, Query, Sample, load_csv_device};

/// Only compiled adapters can supply wire commands. Extra CSV profiles are
/// loaded separately; their id must not shadow an adapter in this registry.
pub fn builtin(id: &str) -> Option<Device> {
    let factory: fn() -> Device = match id {
        array::ID => array24,
        binary::ID => binary_demo,
        _ => return None,
    };
    Some(factory())
}

/// Maximum bytes in a reply, including its terminator.
pub const MAX_FRAME: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framing {
    Line,
    Fixed(usize),
    /// One unsigned payload length at a fixed header offset. The total
    /// includes the header, payload, terminator and checksum.
    LengthByte {
        index: usize,
        overhead: usize,
    },
}

/// Split one complete reply. Only a single comma at the very end is optional.
fn csv_tokens(frame: &[u8], count: usize) -> Result<Vec<&str>, String> {
    if frame.len() > MAX_FRAME {
        return Err("回复超过长度上限".into());
    }
    let line = std::str::from_utf8(frame)
        .map_err(|_| "回复包含非法字节")?
        .strip_suffix('\n')
        .ok_or("未收到完整行")?;
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.contains(['\r', '\n']) {
        return Err("回复包含多行".into());
    }
    let cells = line
        .strip_suffix(',')
        .unwrap_or(line)
        .split(',')
        .map(str::trim_ascii)
        .collect::<Vec<_>>();
    if cells.len() != count {
        return Err(format!("期望 {count} 项，收到 {} 项", cells.len()));
    }
    if let Some(pos) = cells.iter().position(|cell| cell.is_empty()) {
        return Err(format!("第 {} 项为空", pos + 1));
    }
    Ok(cells)
}
