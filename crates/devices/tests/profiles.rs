use devices::{Framing, array24, builtin, load_csv_device};

const TEMP: &str = include_str!("../../../profiles/temperature8.json");
const SENSOR: &str = include_str!("fixtures/sensor-header.txt");
const HEATING: &str = include_str!("fixtures/heating-synthetic.txt");

fn fields(n: usize) -> String {
    (1..=n).map(|i| i.to_string()).collect::<Vec<_>>().join(",")
}

#[test]
fn array_identity_and_column_order_exist_before_first_frame() {
    let board = builtin("array24").unwrap();
    let data = board.query("data").unwrap();
    let status = board.query("status").unwrap();
    assert_eq!(data.request, b"data\r\n");
    assert_eq!(status.request, b"status\r\n");
    for (query, sample) in [(data, SENSOR), (status, HEATING)] {
        assert_eq!(
            query.csv_header(),
            sample
                .lines()
                .next()
                .unwrap()
                .trim_start_matches('\u{feff}')
        );
    }
    let row = fields(32);
    let sample = data.decode(format!("{row},\r\n").as_bytes()).unwrap();
    assert_eq!(
        sample,
        data.decode(format!("{row}\r\n").as_bytes()).unwrap()
    );
    for (position, key, unit) in [
        (6, "data6", "kΩ"),
        (7, "t1", "°C"),
        (8, "h1", "%RH"),
        (9, "data7", "kΩ"),
        (17, "data13", "kΩ"),
        (25, "data19", "kΩ"),
        (30, "data24", "kΩ"),
        (31, "t4", "°C"),
        (32, "h4", "%RH"),
    ] {
        assert_eq!(data.fields[position - 1].key, key);
        assert_eq!(data.fields[position - 1].unit, unit);
        assert_eq!(sample.values[position - 1], position as f64);
    }
    assert!(status.decode(format!("{row}\r\n").as_bytes()).is_err());
}

#[test]
fn invalid_first_frame_never_changes_the_schema() {
    let device = array24();
    let data = device.query("data").unwrap();
    let row = fields(32);
    for n in [0, 31, 33, 48] {
        assert!(
            data.decode(format!("{}\r\n", fields(n)).as_bytes())
                .is_err()
        );
    }
    for bad in ["", "NaN", "INF", "-inf", "1e999", "\0", "1\r\n2", "1 2"] {
        assert!(
            data.decode(format!("{bad},{}\r\n", fields(31)).as_bytes())
                .is_err()
        );
    }
    for bad in [format!("{row},,\r\n"), format!("{row}\r"), row.clone()] {
        assert!(data.decode(bad.as_bytes()).is_err());
    }
    let sample = data
        .decode(format!(" 0.00000 ,{}\r\n", fields(31)).as_bytes())
        .unwrap();
    assert_eq!(sample.values[0], 0.);
    assert_eq!(sample.csv[0], "0.00000");
    assert_eq!(data.fields.len(), 32);
}

#[test]
fn configuration_alone_changes_legends_column_order_units_and_scaling() {
    let device = load_csv_device(TEMP).unwrap();
    assert_eq!(device.queries().len(), 1);
    assert!(device.query("status").is_err());
    assert!(device.query("diagnose").is_err());
    let query = device.query("data").unwrap();
    assert_eq!(query.fields[0].legend(), "探头 1 (°C)");
    assert_eq!(
        query.csv_header(),
        "Time,elapsed-s,temp1,temp2,temp3,temp4,temp5,temp6,temp7,temp8"
    );
    let frame = b"23.5000,0,1,2,3,4,5,-1\r\n";
    assert_eq!(query.decode(frame).unwrap().csv[0], "23.5000");
    let mut profile: serde_json::Value = serde_json::from_str(TEMP).unwrap();
    profile["fields"].as_array_mut().unwrap().swap(0, 7);
    profile["fields"][0]["scale"] = serde_json::json!(0.5);
    let edited = load_csv_device(&profile.to_string()).unwrap();
    let changed = edited.query("data").unwrap();
    assert_eq!(changed.fields[0].legend(), "探头 8 (°C)");
    assert_eq!(changed.decode(frame).unwrap().values[0], 11.75);
    assert!(changed.csv_header().starts_with("Time,elapsed-s,temp8,"));
    assert_eq!(query.fields[0].key, "temp1");
    assert!(
        query
            .decode(format!("{}\n", fields(32)).as_bytes())
            .is_err()
    );
}

#[test]
fn invalid_profiles_cannot_override_commands_or_alias_headers() {
    for bad in [
        TEMP.replace("temp8", "temp1"),
        TEMP.replace("temp1", "Time"),
        TEMP.replace("temp1", "elapsed-s"),
        TEMP.replace("temp1", "=1+2"),
        TEMP.replace("temperature8", "array24"),
        TEMP.replace("temperature8", "binary-demo"),
        TEMP.replace("\"revision\": 1", "\"revision\": 0"),
        TEMP.replace("\"decimals\": 2", "\"scale\": 0,\"decimals\": 2"),
        TEMP.replace("\"revision\": 1", "\"revision\": 1,\"request\":\"status\""),
    ] {
        assert!(load_csv_device(&bad).is_err(), "{bad}");
    }
    assert!(builtin("not-registered").is_none());
}

#[test]
fn binary_operations_validate_echo_length_checksum_and_signed_values() {
    let device = builtin("binary-demo").unwrap();
    assert!(device.query("data").is_err());
    let query = device.query("probe").unwrap();
    assert_eq!(query.framing, Framing::Fixed(5));
    let frame = [0xa5, 1, 0xfe, 0xff, 0xa5];
    assert_eq!(query.decode(&frame).unwrap().values, [-2.]);
    assert!(device.query("diagnose").unwrap().decode(&frame).is_err());
    assert!(query.decode(&frame[..4]).is_err());
    for index in 0..5 {
        let mut altered = frame;
        altered[index] ^= 1;
        assert!(query.decode(&altered).is_err());
    }
}
