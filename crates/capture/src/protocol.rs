use std::fmt::Write;

/// Number formatting shared by the status text and the CSV writer.
pub fn format_values(values: &[f64]) -> String {
    let mut out = String::with_capacity(values.len() * 8);
    append_values(&mut out, values);
    out
}

pub(crate) fn append_values(out: &mut String, values: &[f64]) {
    for (i, &v) in values.iter().enumerate() {
        if i != 0 {
            out.push(',');
        }
        if v.is_nan() {
            out.push_str("nan");
            continue;
        }

        // Rust Debug and Python use the same shortest precision and switch
        // to exponents at 1e-5 and 1e16. For exact ties Debug rounds up,
        // Python rounds to even. Redo odd endings with fixed precision.
        let start = out.len();
        write!(out, "{v:?}").unwrap();
        let shortest = &out[start..];
        let (mantissa, exponent) = match shortest.split_once('e') {
            Some((m, e)) => (m, Some(e.parse::<i32>().unwrap())),
            None => (shortest, None),
        };
        if mantissa.ends_with(['1', '3', '5', '7', '9']) {
            let precision = mantissa.split_once('.').map_or(0, |(_, dec)| dec.len());
            let even = if exponent.is_some() {
                format!("{v:.precision$e}")
            } else {
                format!("{v:.precision$}")
            };
            // At a power of two the two adjacent spacings can differ.
            // Only substitute another shortest decimal if it round-trips.
            if even != shortest && even.parse::<f64>() == Ok(v) {
                out.truncate(start);
                out.push_str(&even);
            }
        }
        if let Some(exponent) = exponent {
            out.truncate(out.rfind('e').unwrap());
            write!(out, "e{exponent:+03}").unwrap();
        }
    }
}

/// One frame per request. Whitespace is allowed around numbers. A partial
/// line may look numeric but must never establish the session's column count.
pub(crate) fn parse(line: &[u8], columns: Option<usize>) -> Result<Vec<f64>, String> {
    if line.is_empty() {
        return Err("接收超时，未收到有效返回".into());
    }
    let line = std::str::from_utf8(line)
        .map_err(|_| "接收数据解码失败（非UTF-8数据），请检查波特率与接线")?;
    let body = line.strip_suffix('\n').ok_or("接收超时，数据帧不完整")?;
    let body = body.strip_suffix('\r').unwrap_or(body);
    let body = body.strip_suffix(',').unwrap_or(body);
    if body.trim().is_empty() {
        return Err("数据解析失败：空数据帧".into());
    }

    let mut values = Vec::with_capacity(columns.unwrap_or(8));
    for token in body.split(',') {
        match token.trim().parse::<f64>() {
            Ok(value) if value.is_finite() => values.push(value),
            _ => {
                // Keep broken device data from filling the status widget.
                let excerpt: String = body.trim().chars().take(128).collect();
                return Err(format!("数据解析失败：{excerpt}"));
            }
        }
    }
    if let Some(expected) = columns
        && expected != values.len()
    {
        return Err(format!(
            "数据解析失败：数据列数与表头不一致（期望 {expected}，实际 {}）",
            values.len()
        ));
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_optional_trailing_comma_and_decimal_exponents() {
        for frame in [
            b"+1, -.2,3e-3,\r\n".as_slice(),
            b"1,-0.2,0.003\n",
            b"1,-.2,0.003,\n",
        ] {
            assert_eq!(parse(frame, None).unwrap(), [1.0, -0.2, 0.003]);
        }
    }

    #[test]
    fn invalid_values_and_truncated_frames_never_set_the_width() {
        for frame in [
            b"".as_slice(),
            b"\xff\xfe\r\n",
            b"\r\n",
            b" , , \r\n",
            b",\r\n",
            b"1,,2\r\n",
            b"1,2,,\r\n",
            b"1,2",
            b"1,2\r",
            b"1,22",
            b"NaN,2\r\n",
            b"inf\r\n",
            b"1e400\r\n",
            b"1,\0\r\n",
        ] {
            assert!(parse(frame, None).is_err(), "{frame:?}");
        }
        assert!(parse(b"1,2\r\n", Some(1)).unwrap_err().contains("列数"));
        assert!(parse(b"1\r\n", Some(2)).unwrap_err().contains("列数"));
    }

    #[test]
    fn python_str_format_for_boundaries_ties_and_signed_zero() {
        assert_eq!(format_values(&[]), "");
        assert_eq!(
            format_values(&[0., -0., 1., 2.5, 1e-4, -1e-5, 1e15, 1e16, 1e100]),
            "0.0,-0.0,1.0,2.5,0.0001,-1e-05,1000000000000000.0,1e+16,1e+100"
        );
        assert_eq!(
            format_values(&[1e15 + 0.25, 129.0 / 2_097_152.0]),
            "1000000000000000.2,6.151199340820312e-05"
        );
        assert_eq!(
            format_values(&[f64::from_bits(0x0060_0000_0000_0000)]),
            "7.120236347223045e-307"
        );
        assert_eq!(
            format_values(&[
                f64::from_bits(1),
                f64::MAX,
                f64::NAN,
                f64::INFINITY,
                f64::NEG_INFINITY
            ]),
            "5e-324,1.7976931348623157e+308,nan,inf,-inf"
        );
    }
}
