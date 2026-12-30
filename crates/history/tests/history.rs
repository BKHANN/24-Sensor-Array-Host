use history::History;
use std::ops::Range;

fn random(state: &mut u64) -> u64 {
    *state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
    *state >> 18
}

// 独立参考模型保留全部输入，直接根据序号算列号，不依赖被测实现的分块和余数算法。
fn compare(
    history: &History,
    received: &[[f64; 3]],
    capacity: usize,
    channel: usize,
    range: Range<u64>,
    columns: usize,
) {
    let start = received.len().saturating_sub(capacity);
    assert_eq!(history.start(), start as u64);
    assert_eq!(history.end(), received.len() as u64);
    assert_eq!(history.len(), received.len() - start);
    assert_eq!(history.is_empty(), received.len() == start);
    let first = range.start.max(start as u64).min(history.end()) as usize;
    let end = range.end.min(history.end()).max(first as u64) as usize;
    let xs = &received[first..end];
    let mut bounds = None;
    if let Some(frame) = xs.first() {
        let mut min = frame[channel];
        let mut max = min;
        for frame in xs {
            min = min.min(frame[channel]);
            max = max.max(frame[channel]);
        }
        bounds = Some((min, max));
    }
    assert_eq!(history.extrema(channel, range.clone()), bounds);

    let mut expected = Vec::new();
    let point = |i: usize| [(first + i) as f64, xs[i][channel]];
    if xs.len() <= columns.saturating_mul(4) {
        expected.extend((0..xs.len()).map(point));
    } else if columns != 0 {
        let col = |i: usize| (i as u128 * columns as u128 / xs.len() as u128) as usize;
        let mut i = 0;
        while i < xs.len() {
            let mut min = i;
            let mut max = i;
            let mut j = i + 1;
            while j < xs.len() && col(j) == col(i) {
                if xs[j][channel] < xs[min][channel] {
                    min = j;
                }
                if xs[j][channel] > xs[max][channel] {
                    max = j;
                }
                j += 1;
            }
            let mut indices = vec![i, min, max, j - 1];
            indices.sort_unstable();
            indices.dedup();
            expected.extend(indices.into_iter().map(point));
            i = j;
        }
    }

    let mut out = vec![[-1.0, f64::NAN]; 11];
    history.points(channel, range.clone(), columns, &mut out);
    assert!(out.len() <= columns.saturating_mul(4));
    assert!(out.windows(2).all(|pair| pair[0][0] < pair[1][0]));
    assert_eq!(
        out,
        expected,
        "capacity={capacity} end={} channel={channel} range={range:?} columns={columns}",
        history.end()
    );
    for &[index, y] in &out {
        assert_eq!(history.get(channel, index as u64), Some(y));
    }
}

#[test]
fn random_windows_across_multiple_wraps_match_full_scan() {
    let mut state = 173;
    for capacity in [
        0, 1, 2, 5, 15, 16, 17, 31, 32, 33, 127, 255, 256, 257, 512, 1025, 4095, 4096, 4097, 8192,
        9137, 16009,
    ] {
        let mut history = History::new(3, capacity);
        assert_eq!(history.channels(), 3);
        let mut frames = Vec::new();
        for i in 0..capacity * 3 + 71 {
            let frame = [
                random(&mut state) as f64 / 37.0,
                (random(&mut state) % 9) as f64 - 4.0,
                i as f64 - 865.125,
            ];
            history.push(&frame);
            frames.push(frame);
            let oldest = frames.len().saturating_sub(capacity);
            assert_eq!(history.get(0, frames.len() as u64), None);
            if oldest > 0 {
                assert_eq!(history.get(1, oldest as u64 - 1), None);
            }
            if capacity > 0 {
                assert_eq!(history.get(2, i as u64), Some(frame[2]));
                assert_eq!(history.get(0, oldest as u64), Some(frames[oldest][0]));
            }
            if i % (capacity / 120 + 1) != 0 && !(i + 1).is_multiple_of(4096) {
                continue;
            }
            let base = oldest.saturating_sub(37) as u64;
            let mut edge = || base + random(&mut state) % (capacity as u64 + 75);
            let (a, b) = (edge(), edge());
            let columns = [0, 1, 2, 7, 33, 124, 1023, usize::MAX][random(&mut state) as usize % 8];
            let range = match random(&mut state) % 6 {
                0 => 0..u64::MAX,
                1 => a..b,
                2 => a..a + 17,
                _ => a.min(b)..a.max(b),
            };
            let channel = random(&mut state) as usize % 3;
            compare(&history, &frames, capacity, channel, range, columns);
        }
    }
}

#[test]
fn partial_overwrite_never_reuses_evicted_peaks() {
    // 每次覆盖都会淘汰当前最小/最大值，旧摘要一旦残留就会被发现。
    for capacity in [16, 33, 256, 4096, 4137, 8192] {
        let mut history = History::new(2, capacity);
        for i in 0..capacity * 3 {
            let y = i as f64 + 0.75;
            history.push(&[y, -y]);
            let earliest = (i + 1).saturating_sub(capacity) as f64 + 0.75;
            assert_eq!(history.extrema(0, 0..u64::MAX), Some((earliest, y)));
            assert_eq!(history.extrema(1, 0..u64::MAX), Some((-y, -earliest)));
        }
    }
}

#[test]
fn order_ties_boundaries_and_latest_point() {
    let mut history = History::new(1, 18);
    let values = [
        -99., -99., 4., 5., 5., 0., 0., 3., 1., 3., 4., // 第一列
        0., -2., -2., 99., 99., 0., 3., 0., 7., // 第二列跨环尾
    ];
    for value in values {
        history.push(&[value]);
    }
    let mut out = Vec::new();
    history.points(0, 0..u64::MAX, 2, &mut out);
    assert_eq!(
        out,
        [
            [2., 4.],
            [3., 5.],
            [5., 0.],
            [10., 4.],
            [11., 0.],
            [12., -2.],
            [14., 99.],
            [19., 7.],
        ]
    );
    let buffer = out.as_ptr();
    history.points(0, 16..100, 1, &mut out);
    assert_eq!(out, [[16., 0.], [17., 3.], [18., 0.], [19., 7.]]);
    assert_eq!(buffer, out.as_ptr());
    history.points(0, 19..20, 1, &mut out);
    assert_eq!(out, [[19., 7.]]);
    assert_eq!(history.extrema(0, 2..14), Some((-2., 5.)));
}

#[test]
fn invalid_and_empty_queries_clear_output() {
    let mut history = History::new(1, 2);
    let mut out = vec![[1., 1.]];
    history.points(0, 0..u64::MAX, 1, &mut out);
    assert!(out.is_empty());
    for value in [3., 4., 5.] {
        history.push(&[value]);
    }
    assert_eq!(history.get(7, 1), None);
    assert_eq!(history.get(0, u64::MAX), None);
    assert_eq!(history.extrema(7, 1..3), None);
    let reversed = Range { start: 3, end: 1 };
    for range in [0..1, 1..1, 3..u64::MAX, reversed] {
        assert_eq!(history.extrema(0, range.clone()), None);
        out.push([-1., -1.]);
        history.points(0, range, usize::MAX, &mut out);
        assert!(out.is_empty());
    }
    for (channel, columns) in [(7, 5), (0, 0)] {
        out.push([-1., -1.]);
        history.points(channel, 0..5, columns, &mut out);
        assert!(out.is_empty());
    }
    assert_ne!(History::new(0, 0).id(), History::new(0, 0).id());
}

#[test]
fn exact_f64_values_survive_zoom_and_wrap() {
    let mut history = History::new(1, 4100);
    let finite = [
        f64::MAX,
        f64::MIN,
        f64::MIN_POSITIVE,
        f64::from_bits(1),
        1.0 + f64::EPSILON,
        1.0,
        -0.0,
        0.0,
    ];
    for i in 0..9101 {
        history.push(&[finite[i % finite.len()]]);
    }
    let mut out = Vec::new();
    history.points(0, 0..u64::MAX, usize::MAX, &mut out);
    assert_eq!(out.len(), history.len());
    for (i, [x, y]) in out.into_iter().enumerate() {
        let t = history.start() as usize + i;
        assert_eq!(x, t as f64);
        assert_eq!(y.to_bits(), finite[t % finite.len()].to_bits());
    }
    assert_eq!(history.extrema(0, 0..u64::MAX), Some((f64::MIN, f64::MAX)));
    for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        history.push(&[v]);
    }
    assert_eq!(history.extrema(0, 9101..9104), Some((0., 0.)));
}

#[test]
fn frame_width_mismatch_is_atomic() {
    let mut history = History::new(2, 100);
    history.push(&[1., 2.]);
    for frame in [&[3.][..], &[3., 4., 5.][..]] {
        let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            history.push(frame);
        }));
        assert!(error.is_err());
        assert_eq!(history.end(), 1);
        assert_eq!(history.get(1, 0), Some(2.));
    }
}

#[test]
fn sparse_sessions_grow_on_demand_and_full_storage_is_reused() {
    let mut sparse = History::new(512, 500_000);
    sparse.push(&[1.; 512]);
    assert!(sparse.allocated_bytes() < 1_048_576);
    assert_eq!(sparse.get(511, 0), Some(1.));

    let mut history = History::new(10, 500_000);
    for t in 0..500_000 {
        let mut frame = [1.0; 10];
        if t == 250_000 {
            frame[9] = -61.75;
        } else if t == 499_999 {
            frame[9] = 13.5;
        }
        history.push(&frame);
    }
    let bytes = history.allocated_bytes();
    assert!(bytes < 64 * 1024 * 1024);
    for _ in 0..4099 {
        history.push(&[1.0; 10]);
    }
    assert_eq!(history.allocated_bytes(), bytes);
    assert_eq!(history.extrema(9, 0..u64::MAX), Some((-61.75, 13.5)));
    let mut out = Vec::new();
    history.points(9, 0..u64::MAX, 1, &mut out);
    assert_eq!(
        out,
        [
            [4099., 1.],
            [250_000., -61.75],
            [499_999., 13.5],
            [504_098., 1.]
        ]
    );
}

#[test]
fn spikes_on_either_side_of_block_and_ring_edges_match_full_scan() {
    let capacity = 2 * 4096 + 31;
    let mut history = History::new(3, capacity);
    let mut frames = Vec::new();
    for t in 0..capacity * 2 + 9 {
        let slot = t % capacity;
        let value = if slot.is_multiple_of(16) {
            100.0 + t as f64
        } else if slot % 16 == 15 || slot == capacity - 1 {
            -(t as f64) - 100.0
        } else {
            0.0
        };
        let frame = [value, -value, value.signum()];
        frames.push(frame);
        history.push(&frame);
    }
    for left in [0, 9, 15, 16, 17, 63, 64, 65, 4095, 4096, 4097, 8192, 8222] {
        let first = (capacity + left) as u64;
        for width in [5, 16, 64, 65, 4096, 8193, 9000] {
            for columns in [1, 7, 256] {
                for channel in 0..3 {
                    compare(
                        &history,
                        &frames,
                        capacity,
                        channel,
                        first..first + width,
                        columns,
                    );
                }
            }
        }
    }
}

#[test]
fn positive_gaps_release_pages_then_rebuild_unaligned_wrapped_ranges() {
    let capacity = 8192 + 37;
    let mut history = History::new(3, capacity);
    let id = history.id();
    let empty_bytes = history.allocated_bytes();
    let mut frames = Vec::new();
    let mut out = Vec::new();
    for gap in [23, 4161, 17_042] {
        let origin = history.end() + gap;
        assert_ne!(origin % 4096, 0);
        assert_ne!(origin % capacity as u64, 0);
        history.skip(gap);
        frames.resize(origin as usize, [f64::NAN; 3]);
        assert_eq!(history.id(), id);
        assert_eq!(history.channels(), 3);
        assert_eq!((history.start(), history.end()), (origin, origin));
        assert!(history.is_empty());
        assert_eq!(history.allocated_bytes(), empty_bytes);
        assert_eq!(history.extrema(1, 0..u64::MAX), None);
        out.push([-1., -1.]);
        history.points(0, 0..u64::MAX, 3, &mut out);
        assert!(out.is_empty());

        for offset in 0..2 * capacity + 65 {
            let y = match offset % 4096 {
                0 => 900_000. + offset as f64,
                4095 => -900_000. - offset as f64,
                _ => offset as f64,
            };
            let frame = [y, -y, (offset % 7) as f64];
            frames.push(frame);
            history.push(&frame);
            assert_eq!(history.get(1, origin + offset as u64), Some(-y));
            assert_eq!(history.get(1, origin - 1), None);
            if offset % 257 == 0 || [15, 63, 4095, 4096, capacity - 1, capacity].contains(&offset) {
                let retained = capacity.min(offset + 1);
                for channel in 0..3 {
                    compare(&history, &frames, retained, channel, 0..u64::MAX, 63);
                    let end = history.end();
                    compare(
                        &history,
                        &frames,
                        retained,
                        channel,
                        end.saturating_sub(517)..end,
                        500,
                    );
                }
            }
        }
    }
}

#[test]
fn zero_gap_keeps_full_history_including_extrema_and_buffers() {
    let mut history = History::new(1, 4099);
    for i in 0..9127 {
        history.push(&[i as f64]);
    }
    let snapshot = |history: &History| {
        let mut points = Vec::new();
        history.points(0, 0..u64::MAX, 123, &mut points);
        (
            history.id(),
            history.start(),
            history.end(),
            history.allocated_bytes(),
            history.extrema(0, 0..u64::MAX),
            points,
        )
    };
    let before = snapshot(&history);
    history.skip(0);
    assert_eq!(before, snapshot(&history));
    history.push(&[42.]);
    assert_eq!(history.extrema(0, 0..u64::MAX), Some((42., 9126.)));
}

#[test]
fn consecutive_large_gaps_do_not_allocate_placeholder_samples() {
    let mut history = History::new(1, 500_000);
    let empty_bytes = history.allocated_bytes();
    let origin = (1_u64 << 40) + 17;
    history.skip(1 << 40);
    history.skip(17);
    assert_eq!(history.end(), origin);
    assert_eq!(history.allocated_bytes(), empty_bytes);
    history.push(&[45.]);
    let mut out = Vec::new();
    history.points(0, 0..u64::MAX, 1, &mut out);
    assert_eq!(out, [[origin as f64, 45.]]);
    let overflow = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        history.skip(u64::MAX);
    }));
    assert!(overflow.is_err());
    assert_eq!(history.get(0, origin), Some(45.));
    assert_eq!(history.end(), origin + 1);

    let mut zero = History::new(1, 0);
    zero.skip(19);
    zero.push(&[4.]);
    assert_eq!((zero.start(), zero.end(), zero.len()), (20, 20, 0));
    assert_eq!(zero.get(0, 19), None);
}
