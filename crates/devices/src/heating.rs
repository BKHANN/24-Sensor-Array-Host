//! Sensor_Array_24_v0_1 heater readback and whole-board commands.

use std::fmt::Write;

pub const QUERY: &[u8] = b"status\r\n";
pub const MAX_VOLTAGE_MV: u16 = 10_000;
pub const DEFAULT_POWER_LIMIT_MW: u16 = 500;
/// At 10,000 mW the firmware's scaled target would be 2^31.
pub const MAX_POWER_MW: u16 = 9_999;

const CHANNELS: usize = 24;
const ADC_SCALE: i64 = 32_768;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heating {
    pub voltage_adc: [i16; CHANNELS],
    pub current_adc: [i16; CHANNELS],
}

pub fn decode(frame: &[u8]) -> Result<Heating, String> {
    let fields = crate::csv_tokens(frame, 2 * CHANNELS)?;
    let mut reading = Heating {
        voltage_adc: [0; CHANNELS],
        current_adc: [0; CHANNELS],
    };
    let codes = reading
        .voltage_adc
        .iter_mut()
        .chain(&mut reading.current_adc);
    for (index, (code, field)) in codes.zip(fields).enumerate() {
        *code = field
            .parse::<i16>()
            .map_err(|_| format!("加热回读第 {} 项应为 -32768 至 32767 的整数", index + 1))?;
    }
    Ok(reading)
}

impl Heating {
    // Keep the exact fractions for both consumers. Power uses the original
    // paired codes, so display precision never changes a reading.
    fn measurements(&self) -> impl Iterator<Item = (i64, i64)> {
        let mv = self
            .voltage_adc
            .iter()
            .map(|&u| (i64::from(u) * 10_000, ADC_SCALE));
        let ma = self
            .current_adc
            .iter()
            .map(|&i| (i64::from(i) * 500, ADC_SCALE));
        let mw = self
            .voltage_adc
            .iter()
            .zip(&self.current_adc)
            .map(|(&u, &i)| (i64::from(u) * i64::from(i) * 5_000, ADC_SCALE * ADC_SCALE));
        mv.chain(ma).chain(mw)
    }

    fn codes(&self) -> impl Iterator<Item = &i16> {
        self.voltage_adc.iter().chain(&self.current_adc)
    }

    /// Logical channels 1–24 in each group (mV, mA, mW, voltage ADC, current ADC).
    pub fn values(&self) -> Vec<f64> {
        self.measurements()
            .map(|(n, d)| n as f64 / d as f64)
            .chain(self.codes().map(|&code| f64::from(code)))
            .collect()
    }

    /// The 120 measurement fields of heating.csv in the same order as values().
    pub fn csv_values(&self) -> Vec<String> {
        self.measurements()
            .map(|(n, d)| {
                // Round exact halves away from zero. The largest scaled
                // numerator is 32768² × 5000 × 10⁶, which fits in i64.
                let units = (n.abs() * 1_000_000 + d / 2) / d;
                let sign = if n < 0 { "-" } else { "" };
                format!("{sign}{}.{:06}", units / 1_000_000, units % 1_000_000)
            })
            .chain(self.codes().map(i16::to_string))
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Voltage,
    Power { limit_mw: u16 },
}

/// Validate every target in logical channel order before returning any bytes.
/// A zero target is valid in both modes and implies nothing about actual output.
pub fn encode_settings(mode: Mode, targets: &[&str]) -> Result<Vec<u8>, String> {
    if targets.len() != CHANNELS {
        return Err(format!(
            "整板加热设置需要 {CHANNELS} 路，实际 {} 路",
            targets.len()
        ));
    }
    let (keyword, limit, unit) = match mode {
        Mode::Voltage => ("voltage", MAX_VOLTAGE_MV, "mV"),
        Mode::Power { limit_mw } if limit_mw > MAX_POWER_MW => {
            return Err(format!("功率上限不能超过固件可表示的 {MAX_POWER_MW} mW"));
        }
        Mode::Power { limit_mw } => ("power", limit_mw, "mW"),
    };
    let mut frame = String::new();
    for (index, target) in targets.iter().enumerate() {
        let channel = index + 1;
        if target.is_empty() || !target.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("第 {channel} 路加热目标必须为非负十进制整数"));
        }
        let value = target
            .parse::<u16>()
            .ok()
            .filter(|&v| v <= limit)
            .ok_or_else(|| format!("第 {channel} 路加热目标超过上限 {limit} {unit}"))?;
        // The firmware commits each channel on a comma, including channel 24.
        write!(frame, "{value},").unwrap();
    }
    write!(frame, "{keyword}\r\n").unwrap();
    Ok(frame.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_uses_signed_codes_in_logical_channel_order() {
        assert_eq!(QUERY, b"status\r\n");
        let mut fields = ["0"; 48];
        fields[0] = "-32768";
        fields[5] = " 8192 ";
        fields[23] = "32767";
        fields[24] = "-32768";
        fields[29] = "4096";
        fields[47] = "-1";
        let body = fields.join(",");
        let reading = decode(format!("{body},\r\n").as_bytes()).unwrap();
        assert_eq!(reading, decode(format!("{body}\n").as_bytes()).unwrap());
        assert_eq!(reading.voltage_adc[23], i16::MAX);
        assert_eq!(reading.current_adc[23], -1);
        let values = reading.values();
        assert_eq!(values.len(), 120);
        assert_eq!([0, 24, 48].map(|k| values[k]), [-10_000., -500., 5_000.]);
        assert_eq!(
            [5, 29, 53, 77, 101].map(|k| values[k]),
            [2500., 62.5, 156.25, 8192., 4096.]
        );
        assert!(values[71] < 0.);
        let csv = reading.csv_values();
        assert_eq!(csv[48], "5000.000000");
        assert_eq!(csv[49], "0.000000");
        assert_eq!(csv[119], "-1");
    }

    #[test]
    fn status_rejects_wrong_width_partial_lines_and_non_i16_fields() {
        for count in [32, 47, 49] {
            assert!(decode(format!("{}\n", "0,".repeat(count)).as_bytes()).is_err());
        }
        let mut fields = ["0"; 48];
        assert!(decode(fields.join(",").as_bytes()).is_err());
        for invalid in ["", "1.0", "1e2", "NaN", "0x1", "-32769", "32768"] {
            fields[36] = invalid;
            assert!(
                decode(format!("{}\r\n", fields.join(",")).as_bytes()).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn both_synthetic_readings_match_every_csv_field() {
        let sample = include_str!("../tests/fixtures/heating-synthetic.txt");
        let mut checked = 0;
        for row in sample.lines().skip(1) {
            let fields: Vec<_> = row.split(',').collect();
            assert_eq!(fields.len(), 122);
            if fields[1] == "1" {
                assert!(fields[2..].iter().all(|s| s.is_empty()));
                continue;
            }
            let frame = format!("{}\r\n", fields[74..].join(","));
            let csv = decode(frame.as_bytes()).unwrap().csv_values();
            assert_eq!(csv.len(), 120);
            for (idx, field) in csv.iter().enumerate() {
                assert_eq!(
                    field,
                    fields[idx + 2],
                    "second {}, column {}",
                    fields[1],
                    idx + 3
                );
            }
            checked += 1;
        }
        assert_eq!(checked, 2);
    }

    #[test]
    fn csv_rounds_signed_ties_and_near_ties_from_the_exact_codes() {
        let mut reading = Heating {
            voltage_adc: [0; 24],
            current_adc: [0; 24],
        };
        reading.current_adc[0] = -4160;
        reading.voltage_adc[1] = 31695;
        reading.current_adc[1] = 32409;
        let csv = reading.csv_values();
        assert_eq!(csv[24], "-63.476563");
        assert_eq!(csv[48], "0.000000");
        // Multiplying f64 mW by 1e6 first would produce 4783287900.5.
        assert_eq!(csv[49], "4783.287900");
    }

    #[test]
    fn board_settings_preserve_zero_order_and_final_comma() {
        let targets = std::array::from_fn::<_, 24, _>(|i| i.to_string());
        let inputs = targets.each_ref().map(String::as_str);
        assert_eq!(
            encode_settings(Mode::Voltage, &inputs).unwrap(),
            b"0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,voltage\r\n"
        );
        let zero = encode_settings(Mode::Power { limit_mw: 0 }, &["0"; 24]).unwrap();
        assert_eq!(zero, format!("{}power\r\n", "0,".repeat(24)).as_bytes());
        assert_eq!(
            encode_settings(Mode::Voltage, &["10000"; 24])
                .unwrap()
                .len(),
            153
        );
    }

    #[test]
    fn invalid_channel_or_limit_rejects_the_whole_command() {
        let power = Mode::Power {
            limit_mw: DEFAULT_POWER_LIMIT_MW,
        };
        assert!(encode_settings(power, &["500"; 24]).is_ok());
        assert!(
            encode_settings(power, &["501"; 24])
                .unwrap_err()
                .contains("500 mW")
        );
        assert!(encode_settings(Mode::Power { limit_mw: 9999 }, &["9999"; 24]).is_ok());
        assert!(encode_settings(Mode::Power { limit_mw: 10000 }, &["0"; 24]).is_err());
        assert!(encode_settings(power, &["0"; 23]).is_err());
        assert!(encode_settings(power, &["0"; 25]).is_err());
        let mut inputs = ["0"; 24];
        for invalid in [
            "", " ", " 1", "+1", "-1", "1.5", "10mV", "1e2", "10001", "65536",
        ] {
            inputs[23] = invalid;
            let error = encode_settings(Mode::Voltage, &inputs).unwrap_err();
            assert!(error.contains("24"), "{invalid}");
        }
    }
}
