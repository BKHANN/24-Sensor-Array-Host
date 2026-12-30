//! Offline MFC address resolution, requested flow, reference encoding and ACK attribution.

use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddressMap(BTreeMap<u32, u8>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapError {
    ZeroChannel,
    MissingChannel(u32),
    DuplicateChannel(u32),
    AddressOverflow(u32),
    Conflict {
        address: u8,
        first: u32,
        second: u32,
    },
}

impl AddressMap {
    /// Each pair contains the original MFC number and its optional address override.
    pub fn new(first_address: u8, channels: &[(u32, Option<u8>)]) -> Result<Self, MapError> {
        let mut addresses = BTreeMap::new();
        let mut owners = BTreeMap::new();
        for &(channel, override_address) in channels {
            let offset = channel.checked_sub(1).ok_or(MapError::ZeroChannel)?;
            let address = override_address
                .or_else(|| first_address.checked_add(u8::try_from(offset).ok()?))
                .ok_or(MapError::AddressOverflow(channel))?;
            if addresses.insert(channel, address).is_some() {
                return Err(MapError::DuplicateChannel(channel));
            }
            if let Some(first) = owners.insert(address, channel) {
                return Err(MapError::Conflict {
                    address,
                    first,
                    second: channel,
                });
            }
        }
        Ok(Self(addresses))
    }

    pub fn address(&self, channel: u32) -> Result<u8, MapError> {
        self.0
            .get(&channel)
            .copied()
            .ok_or(MapError::MissingChannel(channel))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub full_scale_sccm: f64,
    pub max_percent: f64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            full_scale_sccm: 200.0,
            max_percent: 100.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Input {
    #[default]
    Missing,
    Percent(f64),
    Sccm(f64),
}

/// Preserve the requested target independently of display and device precision.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    pub percent: f64,
    pub sccm: f64,
    pub code: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetError {
    InvalidFullScale,
    InvalidLimit,
    Missing,
    InvalidTarget,
    AboveLimit,
    InvalidCode(u16),
}

const ZERO_CODE: u16 = 16_384;

// Use the shortest round-tripping decimals for the configured values. Each f64
// contributes at most 17 digits, so the product fits in u128. Round only once,
// after dividing by 100, without tolerating an extra ULP above the limit.
fn target_sccm(scale: f64, percent: f64) -> Option<f64> {
    fn decimal(value: f64) -> Option<(u128, i32)> {
        let text = format!("{value:e}");
        let (mantissa, exponent) = text.split_once('e')?;
        let digits = mantissa.replace('.', "");
        let power = exponent.parse::<i32>().ok()? + 1 - digits.len() as i32;
        Some((digits.parse().ok()?, power))
    }

    if percent == 0.0 {
        return Some(0.0);
    }
    if percent == 100.0 {
        return Some(scale);
    }
    let (a, x) = decimal(scale)?;
    let (b, y) = decimal(percent)?;
    format!("{}e{}", a * b, x + y - 2).parse().ok()
}

impl Limits {
    pub fn encode(self, input: Input) -> Result<Target, TargetError> {
        let scale = self.full_scale_sccm;
        if !scale.is_finite() || scale <= 0.0 {
            return Err(TargetError::InvalidFullScale);
        }
        if !(100.0..=150.0).contains(&self.max_percent) {
            return Err(TargetError::InvalidLimit);
        }
        let flow = |p| target_sccm(scale, p).ok_or(TargetError::InvalidTarget);
        let (percent, sccm) = match input {
            Input::Missing => return Err(TargetError::Missing),
            Input::Percent(p) => (p, flow(p)?),
            Input::Sccm(s) => {
                // Compare in the input unit. At a decimal endpoint such as 8.55 / 5.7
                // the reverse conversion can land one ULP above the allowed percentage.
                let max_sccm = flow(self.max_percent)?;
                if s.is_finite() && s > max_sccm {
                    return Err(TargetError::AboveLimit);
                }
                let percent = if s == max_sccm {
                    self.max_percent
                } else {
                    s * 100.0 / scale
                };
                (percent, s)
            }
        };
        if !percent.is_finite() || !sccm.is_finite() || percent < 0.0 || sccm < 0.0 {
            return Err(TargetError::InvalidTarget);
        }
        if percent > self.max_percent {
            return Err(TargetError::AboveLimit);
        }
        // Python round uses ties to even. The upper endpoint would round to 65536.
        let rounded = (32_768.0 * (percent / 100.0) + f64::from(ZERO_CODE)).round_ties_even();
        let code = rounded.min(f64::from(u16::MAX)) as u16;
        Ok(Target {
            percent,
            sccm,
            code,
        })
    }
}

/// Offline reproduction of MFC_script.py. Its only example used address 38.
/// The reference checksum is unchanged for other addresses. Multi-address operation
/// and the response to the maximum code have not been verified on hardware.
pub fn reference_frame(address: u8, code: u16) -> Result<[u8; 9], TargetError> {
    let delta = code
        .checked_sub(ZERO_CODE)
        .ok_or(TargetError::InvalidCode(code))?;
    let checksum = ((214 + delta + delta / 256) % 256) as u8;
    let [low, high] = code.to_le_bytes();
    Ok([address, 0x02, 0x80, 0x03, 0x6a, low, high, 0, checksum])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ack {
    Confirmed(u8),
    Unattributed,
    Invalid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Busy {
    pub address: u8,
}

/// One tracker per bus. Only start a fresh tracker when earlier replies can
/// be ruled out independently. A local timeout or a retry cannot establish this.
#[derive(Clone, Debug, Default)]
pub struct AckTracker {
    pending: Option<u8>,
    possible_late_reply: bool,
}

impl AckTracker {
    pub fn begin(&mut self, address: u8) -> Result<(), Busy> {
        if let Some(address) = self.pending {
            return Err(Busy { address });
        }
        self.pending = Some(address);
        Ok(())
    }

    pub fn timeout(&mut self) -> Option<u8> {
        let address = self.pending.take()?;
        self.possible_late_reply = true;
        Some(address)
    }

    /// Expects a complete reply. A valid but ambiguous ACK leaves the request pending.
    pub fn receive(&mut self, reply: &[u8]) -> Ack {
        if reply != [0x06, 0x06] {
            return Ack::Invalid;
        }
        if self.possible_late_reply {
            return Ack::Unattributed;
        }
        self.pending
            .take()
            .map_or(Ack::Unattributed, Ack::Confirmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_follow_original_numbers_and_explicit_overrides() {
        let map = AddressMap::new(38, &[(6, None), (1, None)]).unwrap();
        assert_eq!(map.address(1), Ok(38));
        assert_eq!(map.address(6), Ok(43));
        assert_eq!(map.address(2), Err(MapError::MissingChannel(2)));
        let map = AddressMap::new(38, &[(1, None), (6, Some(51))]).unwrap();
        assert_eq!(map.address(6), Ok(51));
    }

    #[test]
    fn invalid_mappings_do_not_wrap_or_replace_another_device() {
        assert_eq!(
            AddressMap::new(38, &[(0, Some(42))]),
            Err(MapError::ZeroChannel)
        );
        assert_eq!(
            AddressMap::new(255, &[(2, None)]),
            Err(MapError::AddressOverflow(2))
        );
        assert_eq!(
            AddressMap::new(38, &[(6, None), (6, Some(51))]),
            Err(MapError::DuplicateChannel(6))
        );
        assert_eq!(
            AddressMap::new(38, &[(1, Some(43)), (6, None)]),
            Err(MapError::Conflict {
                address: 43,
                first: 1,
                second: 6
            })
        );
    }

    #[test]
    fn units_share_limits_and_the_upper_endpoint_never_wraps() {
        let limits = Limits::default();
        assert_eq!(limits.encode(Input::Missing), Err(TargetError::Missing));
        assert_eq!(limits.encode(Input::Percent(0.0)).unwrap().code, 16_384);
        assert_eq!(
            limits.encode(Input::Sccm(24.0)),
            Ok(Target {
                percent: 12.0,
                sccm: 24.0,
                code: 20_316
            })
        );
        assert_eq!(limits.encode(Input::Percent(100.0)).unwrap().code, 49_152);
        assert_eq!(
            limits.encode(Input::Sccm(300.0)),
            Err(TargetError::AboveLimit)
        );
        let raised = Limits {
            max_percent: 150.0,
            ..limits
        };
        let max = Target {
            percent: 150.0,
            sccm: 300.0,
            code: 65_535,
        };
        assert_eq!(raised.encode(Input::Percent(150.0)), Ok(max));
        assert_eq!(raised.encode(Input::Sccm(300.0)), Ok(max));
        assert_eq!(
            raised.encode(Input::Percent(150.01)),
            Err(TargetError::AboveLimit)
        );
    }

    #[test]
    fn a_fractional_full_scale_does_not_move_the_limit() {
        for (full_scale_sccm, max_percent, endpoint) in
            [(5.7, 150.0, 8.55), (4.1, 120.0, 4.92), (1.13, 150.0, 1.695)]
        {
            let limits = Limits {
                full_scale_sccm,
                max_percent,
            };
            let target = limits.encode(Input::Percent(max_percent)).unwrap();
            assert_eq!(target.sccm, endpoint);
            assert_eq!(limits.encode(Input::Sccm(endpoint)), Ok(target));
            assert_eq!(
                limits.encode(Input::Sccm(endpoint.next_up())),
                Err(TargetError::AboveLimit)
            );
        }
    }

    #[test]
    fn invalid_settings_or_targets_do_not_produce_codes() {
        for bad in [0.0, -1.0, f64::INFINITY, f64::NAN] {
            let limits = Limits {
                full_scale_sccm: bad,
                ..Limits::default()
            };
            assert_eq!(
                limits.encode(Input::Percent(0.0)),
                Err(TargetError::InvalidFullScale)
            );
        }
        for bad in [150.01, f64::NAN, -1.0] {
            let limits = Limits {
                max_percent: bad,
                ..Limits::default()
            };
            assert_eq!(
                limits.encode(Input::Percent(0.0)),
                Err(TargetError::InvalidLimit)
            );
        }
        for bad in [-1.0, f64::INFINITY, f64::NAN] {
            for input in [Input::Percent(bad), Input::Sccm(bad)] {
                assert_eq!(
                    Limits::default().encode(input),
                    Err(TargetError::InvalidTarget)
                );
            }
        }
    }

    #[test]
    fn only_the_code_is_rounded_and_halfway_values_use_even_codes() {
        let encode = |p| Limits::default().encode(Input::Percent(p)).unwrap();
        let target = encode(12.3456);
        assert_eq!(target.percent, 12.3456);
        assert!((target.sccm - 24.6912).abs() < 1e-12);
        assert_eq!(encode(50.0 / 32_768.0).code, 16_384);
        assert_eq!(encode(150.0 / 32_768.0).code, 16_386);
    }

    #[test]
    fn offline_reference_frames_use_little_endian_codes() {
        assert_eq!(
            reference_frame(38, 20_316),
            Ok([38, 2, 128, 3, 106, 92, 79, 0, 65])
        );
        assert_eq!(
            reference_frame(38, 65_535),
            Ok([38, 2, 128, 3, 106, 255, 255, 0, 148])
        );
        assert_eq!(reference_frame(38, 0), Err(TargetError::InvalidCode(0)));
    }

    #[test]
    fn only_an_exact_ack_for_one_pending_request_can_confirm() {
        let mut bus = AckTracker::default();
        bus.begin(38).unwrap();
        assert_eq!(bus.begin(39), Err(Busy { address: 38 }));
        for invalid in [&[][..], &[6], &[6, 0], &[6, 6, 0], &[6, 6, 6, 6]] {
            assert_eq!(bus.receive(invalid), Ack::Invalid);
        }
        assert_eq!(bus.receive(&[6, 6]), Ack::Confirmed(38));
        assert_eq!(bus.receive(&[6, 6]), Ack::Unattributed);
        assert_eq!(bus.timeout(), None);
    }

    #[test]
    fn a_timeout_makes_later_addressless_acks_ambiguous() {
        let mut bus = AckTracker::default();
        bus.begin(38).unwrap();
        assert_eq!(bus.timeout(), Some(38));
        bus.begin(39).unwrap();
        assert_eq!(bus.receive(&[6, 6]), Ack::Unattributed);
        assert_eq!(bus.receive(&[6, 6]), Ack::Unattributed);
        assert_eq!(bus.timeout(), Some(39));
    }
}
