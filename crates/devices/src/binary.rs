//! Simulated protocol only. Requests are [start, opcode]; replies contain
//! [start, echoed opcode, signed low, signed high, XOR of the first four bytes].
//! Neither the adapter nor the byte transport treats 0x0A as an end marker here.
use crate::{Device, Field, Framing, Number, Query, Sample};

pub(crate) const ID: &str = "binary-demo";

fn decode(frame: &[u8], opcode: u8) -> Result<Sample, String> {
    let &[0xA5, echo, lo, hi, checksum] = frame else {
        return Err("二进制回复长度或帧头无效".into());
    };
    if echo != opcode || checksum != (0xA5 ^ echo ^ lo ^ hi) {
        return Err("二进制回复操作码或校验不匹配".into());
    }
    let value = i16::from_le_bytes([lo, hi]);
    Ok(Sample {
        values: vec![f64::from(value)],
        csv: vec![value.to_string()],
    })
}

pub fn binary_demo() -> Device {
    let field = |name: &str, label: &str, unit: &str| Field {
        number: Number::Signed16,
        ..Field::new(name.into(), label, unit, 0)
    };
    Device {
        id: ID.into(),
        revision: 1,
        queries: vec![
            Query {
                id: "probe",
                request: &[0xA5, 1],
                framing: Framing::Fixed(5),
                fields: vec![field("probe", "探头", "mV")],
                decoder: |_, frame| decode(frame, 1),
            },
            Query {
                id: "diagnose",
                request: &[0xA5, 2],
                framing: Framing::Fixed(5),
                fields: vec![field("health", "诊断", "")],
                decoder: |_, frame| decode(frame, 2),
            },
        ],
    }
}
