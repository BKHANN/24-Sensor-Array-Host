use crate::{Device, Field, Framing, Number, Query, Sample, heating};

pub(crate) const ID: &str = "array24";

/// The board interleaves a temperature/humidity pair after every six resistances.
/// Its status reply, in contrast, groups the two sets of 24 ADC codes by quantity.
pub fn array24() -> Device {
    let mut sensors = Vec::with_capacity(32);
    for group in 1..=4 {
        for channel in 6 * (group - 1) + 1..=6 * group {
            sensors.push(Field::new(format!("data{channel}"), "电阻", "kΩ", 3));
        }
        sensors.push(Field::new(format!("t{group}"), "温度", "°C", 2));
        sensors.push(Field::new(format!("h{group}"), "相对湿度", "%RH", 2));
    }
    let mut fields = Vec::with_capacity(120);
    for (prefix, label, unit, decimals) in [
        ("V", "电压", "mV", 1),
        ("I", "电流", "mA", 2),
        ("P", "功率", "mW", 2),
        ("ADC_V", "电压原码", "", 0),
        ("ADC_I", "电流原码", "", 0),
    ] {
        for channel in 1..=24 {
            let mut field = Field::new(format!("{prefix}{channel}"), label, unit, decimals);
            if prefix.starts_with("ADC_") {
                field.number = Number::Signed16;
            }
            fields.push(field);
        }
    }
    Device {
        id: ID.into(),
        revision: 1,
        queries: vec![
            Query::csv(sensors),
            Query {
                id: "status",
                request: heating::QUERY,
                framing: Framing::Line,
                fields,
                decoder: |_, frame| {
                    let reading = heating::decode(frame)?;
                    Ok(Sample {
                        values: reading.values(),
                        csv: reading.csv_values(),
                    })
                },
            },
        ],
    }
}
