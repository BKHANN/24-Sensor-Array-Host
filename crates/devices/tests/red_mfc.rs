//! Independent wire vectors from the red controller, without a hardware port.
use devices::mfc::*;

fn hex(s: &str) -> Vec<u8> {
    s.split_ascii_whitespace()
        .map(|s| u8::from_str_radix(s, 16).unwrap())
        .collect()
}

#[test]
fn all_documented_flow_frames_match_including_checksum_and_address_exclusion() {
    for (pct, suffix) in [
        (100., "00 C0 00 56"),
        (99.9, "DF BF 00 34"),
        (99., "B8 BE 00 0C"),
        (90., "33 B3 00 7C"),
        (80., "66 A6 00 A2"),
        (71., "E1 9A 00 11"),
        (70., "9A 99 00 C9"),
        (60., "CD 8C 00 EF"),
        (50., "00 80 00 16"),
        (40., "33 73 00 3C"),
        (30., "66 66 00 62"),
        (20., "9A 59 00 89"),
        (10., "CD 4C 00 AF"),
        (0., "00 40 00 D6"),
    ] {
        let code = Limits::default().encode(Input::Percent(pct)).unwrap().code;
        let want = hex(&format!("26 02 81 05 69 01 A4 {suffix}"));
        assert_eq!(set_flow_frame(38, code).unwrap().as_slice(), want, "{pct}%");
        for addr in 33..=39 {
            assert_eq!(set_flow_frame(addr, code).unwrap()[1..], want[1..]);
        }
    }
    for invalid in [0, 1, 32, 40, 43, 255] {
        assert!(set_flow_frame(invalid, 0x4000).is_err());
        assert!(Query::Information.frame(invalid).is_err());
        assert!(AddressMap::new(33, &[(1, Some(invalid))]).is_err());
        assert!(prepare_range_frame(invalid).is_err());
        assert!(set_range_frame(invalid, 100).is_err());
    }
}

const AA: &str = "06 00 02 80 0B 6A 01 AA CE 4C 4C 11 7D 30 2F 0B 00 00";
const AC: &str = "06 00 02 80 0F 6A 01 AC 37 40 54 11 73 05 72 05 F9 1C BC 0A 00 4E";
const RIV: &str = "06 00 02 80 0A A2 00 A2 31 2C 37 35 32 2C 42 00 39";
const OK: &str = "06 00 02 80 05 A2 00 A2 4F 4B 00 65";

#[test]
fn separate_measurement_and_status_layouts_and_read_signed_offset() {
    assert_eq!(
        Query::Information.frame(38).unwrap(),
        hex("26 02 80 03 6A 01 AA 00 9A")
    );
    assert_eq!(
        Query::Status.frame(38).unwrap(),
        hex("26 02 80 03 6A 01 AC 00 9C")
    );
    let v = decode_information(&hex(AA)).unwrap();
    assert_eq!(v.percent, 10.003662109375);
    assert_eq!(v.sccm(200.), 20.00732421875);
    assert!((v.pressure_kpa - 4428. / 14.5037).abs() < 1e-7);
    assert_eq!(v.valve_percent, 12413. / 32768. * 100.);
    assert_eq!(v.temperature_c, 28.63);
    assert_eq!(
        decode_status(&hex(AC)).unwrap(),
        [0x4037, 0x1154, 0x0573, 0x0572, 0x1cf9, 0x0abc]
    );
    assert!(decode_information(&hex(AC)).is_err());
    for (code, expected) in [
        (0x3fffu16, -100. / 32768.),
        (0x4000, 0.),
        (0x8000, 50.),
        (0xc000, 100.),
        (0xffff, 150. - 100. / 32768.),
    ] {
        let mut data = hex(AA);
        data[8..10].copy_from_slice(&code.to_le_bytes());
        data[17] = checksum(&data[2..17]);
        assert_eq!(decode_information(&data).unwrap().percent, expected);
    }
}

#[test]
fn range_query_and_two_confirmations_have_distinct_payloads() {
    assert_eq!(
        Query::Range.frame(36).unwrap(),
        hex("24 02 80 06 A2 00 A2 52 49 56 00 BD")
    );
    let data = decode_range(&hex(RIV)).unwrap();
    assert_eq!(data.raw, "1,752,B");
    assert_eq!(data.value, 752.);
    assert_eq!(
        prepare_range_frame(33).unwrap(),
        hex("21 02 80 0D A2 00 A2 27 21 2B 52 45 56 45 52 53 45 00 62")
    );
    assert_eq!(
        set_range_frame(33, 100).unwrap(),
        hex("21 02 80 09 A2 00 A2 41 49 46 31 30 30 00 30")
    );
    assert!(set_range_frame(33, 0).is_err());
    assert!(expect_ok(&hex(OK)).is_ok());
    assert!(expect_ok(&[6, 6]).is_err());
    assert!(expect_ok(&hex(RIV)).is_err());
    assert!(decode_range(&hex(OK)).is_err());
}

#[test]
fn truncation_wrong_headers_trailing_bytes_and_corruption_are_rejected() {
    for (sample, valid) in [
        (
            AA,
            (|v: &[u8]| decode_information(v).is_ok()) as fn(&[u8]) -> bool,
        ),
        (AC, |v| decode_status(v).is_ok()),
        (RIV, |v| decode_range(v).is_ok()),
        (OK, |v| expect_ok(v).is_ok()),
    ] {
        let bytes = hex(sample);
        assert!(valid(&bytes));
        for i in 0..bytes.len() {
            assert!(!valid(&bytes[..i]));
            let mut corrupt = bytes.clone();
            corrupt[i] ^= 0x80;
            assert!(!valid(&corrupt));
        }
        let mut extra = bytes;
        extra.push(0);
        assert!(!valid(&extra));
    }
}
