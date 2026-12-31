//! Regression cases drive egui, with a simulated bus and an isolated workspace.
use super::*;
use egui::Event;
use experiment::script::Draft;
use plot::Span;

impl Screen {
    // Native events may arrive between paints, including the final motion and
    // release in one frame. The cursor can also leave the window on release.
    fn quick_drag(&mut self, from: Pos2, to: Pos2, separate_down: bool) {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let mut events = vec![Event::PointerMoved(from), button(from, true)];
        if separate_down {
            self.frame(std::mem::take(&mut events));
        }
        events.extend([
            Event::PointerMoved(to),
            Event::PointerMoved(to),
            button(to, false),
            Event::PointerGone,
        ]);
        self.frame(events);
        self.settle();
    }
    fn drag(&mut self, from: Pos2, to: Pos2) {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(from)]);
        self.frame(vec![button(from, true)]);
        self.frame(vec![Event::PointerMoved(from.lerp(to, 0.5))]);
        self.frame(vec![Event::PointerMoved(to)]);
        self.frame(vec![button(to, false)]);
        self.settle();
    }
    fn scroll_at(&mut self, p: Pos2) {
        self.frame(vec![
            Event::PointerMoved(p),
            Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0., 50.),
                modifiers: Modifiers::NONE,
            },
        ]);
        self.settle();
    }
    pub(super) fn press(&mut self, k: Key, mods: Modifiers) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key: k,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: mods,
            }]);
        }
        self.settle();
    }
    fn contains(&self, label: &str) -> bool {
        self.labels
            .iter()
            .any(|(t, r, c)| t.contains(label) && r.intersects(*c))
    }
}

#[test]
fn coalesced_drag_uses_the_press_axis_and_the_release_position_once() {
    for separate in [false, true] {
        let mut t = Screen::new();
        let r = t.app.charts.view.plot.unwrap();
        let lower = t.app.charts.view.lower_plot.unwrap();
        let from = r.center_bottom() + vec2(0., 11.);
        t.quick_drag(from, from - vec2(r.width() / 4., 50.), separate);
        let x = t.app.charts.view.x.expect("time axis drag");
        assert!((x.0 - 75.).abs() < 0.01 && (x.len() - 300.).abs() < 0.01);
        assert_eq!(t.app.charts.view.y, [None; 6]);
        let right = lower.right_center() + vec2(13., 0.);
        t.quick_drag(right, right + vec2(-28., 31.), separate);
        assert!(t.app.charts.view.y[3].is_some());
        assert_eq!(t.app.charts.view.y[2], None);
        assert_eq!(t.app.charts.view.x, Some(x));
        t.quick_drag(r.left_center() - vec2(9., 0.), r.center(), separate);
        assert_eq!(t.app.charts.view.x, Some(x));
        t.graph_command("复位");
        t.quick_drag(r.center(), r.center() + vec2(1., 1.), separate);
        assert_eq!(t.app.charts.view.x, None);
        t.quick_drag(r.center(), r.right_bottom() - vec2(20., 25.), separate);
        assert!(t.app.charts.view.x.unwrap().len() < 150.);
        t.graph_command("复位");
        t.choose_run("独立采集");
        assert!(t.app.dialog.is_some());
        t.quick_drag(from, from - vec2(100., 0.), separate);
        assert_eq!(t.app.charts.view.x, None);
    }
}

#[test]
fn time_axis_keeps_the_last_delta_and_bounds_a_page_of_scroll() {
    let mut t = Screen::new();
    let r = t.app.charts.view.plot.unwrap();
    let p = r.center_bottom() + vec2(0., 12.);
    let end = p - vec2(r.width() / 4., 0.);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    t.frame(vec![Event::PointerMoved(p), button(p, true)]);
    t.frame(vec![Event::PointerMoved(p.lerp(end, 0.5))]);
    t.frame(vec![Event::PointerMoved(end), button(end, false)]);
    t.settle();
    assert!((t.app.charts.view.x.unwrap().0 - 75.).abs() < 0.01);
    t.graph_command("复位");
    t.frame(vec![
        Event::PointerMoved(p),
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Page,
            delta: vec2(0., 1.),
            modifiers: Modifiers::NONE,
        },
    ]);
    t.settle();
    let zoom = t.app.charts.view.x.unwrap();
    assert!((150.0..300.0).contains(&zoom.len()));
    assert!((zoom.at(0.5) - 150.).abs() < 0.01);
    assert_eq!(t.app.charts.view.y, [None; 6]);
}

#[test]
fn axes_lock_on_press_and_zoom_about_pointer() {
    for (size, dpi) in [(vec2(1360., 860.), 2.), (vec2(1036., 476.), 1.25)] {
        let mut t = Screen::new();
        t.dpi = dpi;
        t.size = size;
        t.app.charts.view.x = Some(Span(50., 250.));
        t.settle();
        let upper = t.app.charts.view.plot.unwrap();
        let lower = t.app.charts.view.lower_plot.unwrap();
        let time = upper.center_bottom() + vec2(0., 10.);
        t.drag(time, time + vec2(-50., -45.));
        let x = t.app.charts.view.x.unwrap();
        assert!(x.0 > 50. && (x.len() - 200.).abs() < 1e-5);
        assert!(t.app.charts.view.box_start.is_none());
        assert_eq!(t.app.charts.view.y, [None; 6]);
        t.scroll_at(lower.center_bottom() + vec2(0., 14.));
        let new = t.app.charts.view.x.unwrap();
        assert!(new.len() < x.len() && (new.at(0.5) - x.at(0.5)).abs() < 0.002);
        assert_eq!(t.app.charts.view.y, [None; 6]);
        for (idx, side, dx) in [
            (0, upper.left_center(), 19.),
            (2, lower.left_center(), 19.),
            (3, lower.right_center(), -19.),
        ] {
            let before = t.app.charts.view.y;
            let start = side - vec2(dx, 0.);
            t.drag(start, start + vec2(2. * dx, 15.));
            let shifted = t.app.charts.view.y[idx].expect("axis panned");
            assert_eq!(t.app.charts.view.x, Some(new));
            assert!(t.app.charts.view.box_start.is_none());
            t.scroll_at(start);
            let after = t.app.charts.view.y;
            let changed = after[idx].unwrap();
            assert!(changed.len() < shifted.len());
            assert!((changed.at(0.5) - shifted.at(0.5)).abs() < 0.002);
            for i in 0..6 {
                if i != idx {
                    assert_eq!(after[i], before[i]);
                }
            }
        }
        t.graph_command("复位");
        assert_eq!(t.app.charts.view.y, [None; 6]);
        assert_eq!(t.app.charts.view.x, None);
    }
}

#[test]
fn reset_to_protocol_addresses_is_explicit_even_if_first_address_is_already_33() {
    let mut t = Screen::new();
    t.app.config.meters[1].address = 39;
    t.app.config.meters[1].full_scale = 752.;
    t.hit("流量计控制");
    t.hit("设备数量与地址");
    t.hit("默认地址");
    t.hit("取消");
    assert_eq!(t.app.meters()[1].address, 39);
    t.hit("设备数量与地址");
    t.hit("应用配置");
    assert_eq!(t.app.meters()[1].address, 39);
    t.hit("设备数量与地址");
    t.hit("默认地址");
    t.hit("应用配置");
    assert_eq!(t.app.meters()[1].address, 34);
    assert_eq!(t.app.meters()[1].full_scale, 752.);
}

#[test]
fn idle_chart_refreshes_after_sampling_switching_recordings_and_rescaling() {
    fn series(offset: f64) -> Traces {
        let mut t = Traces::new(32, 500_000);
        for i in 0..400 {
            t.append(Some(&[15. + (offset + i as f64 * 0.04).sin(); 32]));
        }
        t
    }
    fn path(t: &mut Screen) -> Vec<Pos2> {
        let frame = t.frame(vec![]);
        frame
            .shapes
            .into_iter()
            .find_map(|item| match item.shape {
                Shape::Path(p) if p.points.len() > 95 => Some(p.points),
                _ => None,
            })
            .expect("visible curve")
    }
    let mut t = Screen::new();
    t.app.charts.curves.on = ["data1".into()].into_iter().collect();
    t.app.live.data[0] = series(0.);
    t.settle();
    let initial = path(&mut t);
    let p = t.app.charts.view.plot.unwrap().center();
    t.frame(vec![Event::PointerMoved(p)]);
    assert!(path(&mut t) == initial);
    t.app.live.data[0] = series(1.);
    let other = path(&mut t);
    assert!(other != initial);
    t.app.live.data[0].append(Some(&[100.; 32]));
    let appended = path(&mut t);
    assert!(appended != other);
    t.app.charts.view.x = Some(plot::Span(5., 297.));
    assert!(path(&mut t) != appended);
}

#[test]
fn hover_toggle_keeps_click_navigation_and_is_shared_with_settings() {
    let mut t = Screen::new();
    let p = t.app.charts.view.plot.unwrap().center();
    t.frame(vec![Event::PointerMoved(p)]);
    assert_eq!(t.app.charts.view.hover, None);
    t.click(p);
    let sel = t.app.charts.view.select.unwrap();
    t.graph_command("鼠标悬停读数");
    let q = p + vec2(30., 10.);
    t.frame(vec![Event::PointerMoved(q)]);
    assert!(t.app.charts.view.hover.is_some_and(|v| v > sel));
    assert_eq!(t.app.charts.view.select, Some(sel));
    t.restart();
    assert!(t.app.config.hover_readings);
    t.hit("设置");
    t.hit("曲线显示");
    t.hit("鼠标悬停读数");
    assert!(!t.app.config.hover_readings);
    t.hit("实验总览");
    t.frame(vec![Event::PointerMoved(q)]);
    assert_eq!(t.app.charts.view.hover, None);
}

#[test]
fn chart_menu_only_opens_on_secondary_click_and_follow_has_no_badge() {
    let mut t = Screen::new();
    let upper = t.app.charts.view.plot.unwrap();
    let lower = t.app.charts.view.lower_plot.unwrap();
    assert!(upper.top() < 75.);
    assert!(!t.contains("平移") && !t.contains("导出图片"));
    t.right_click(lower.center());
    assert!(t.find("复位").is_some() && t.find("导出图片").is_some());
    assert!(!t.contains("显示步骤标记"));
    t.hit("暂停跟随");
    assert!(t.app.charts.view.x.is_some());
    assert!(!t.contains("已暂停跟随"));
    t.graph_command("回到实时");
    assert!(t.app.charts.view.x.is_none());
    for r in [upper, lower] {
        let start = r.center();
        let end = start + vec2(-44., 29.);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Secondary,
            modifiers: Modifiers::NONE,
        };
        t.frame(vec![Event::PointerMoved(start), button(start, true)]);
        t.frame(vec![Event::PointerMoved(end), button(end, false)]);
        t.settle();
        assert!(t.app.charts.view.x.unwrap().len() < 300.);
        assert!(!t.contains("复位") && !Popup::is_any_open(&t.ctx));
        t.press(Key::Home, Modifiers::NONE);
        assert_eq!(t.app.charts.view.x, None);
    }
    t.press(Key::Space, Modifiers::NONE);
    assert!(t.app.charts.view.x.is_some() && !t.contains("已暂停跟随"));
    t.press(Key::Space, Modifiers::NONE);
    assert!(t.app.charts.view.x.is_none());
}

#[test]
fn channel_grid_shows_each_interleaved_pair_at_the_selected_second() {
    let mut t = Screen::new();
    t.hit("通道  4/24");
    t.click(t.app.charts.view.plot.unwrap().center());
    for size in [vec2(1360., 860.), vec2(1036., 476.)] {
        t.size = size;
        t.app.config.scale = 1;
        t.settle();
        t.press(Key::ArrowLeft, Modifiers::NONE);
        let sec = t.app.charts.view.select.unwrap();
        for n in 0..4 {
            for (kind, index) in [("T", 6), ("H", 7)] {
                let label = format!("{kind}{}", n + 1);
                let point = t.find(&label).unwrap();
                let sample = t.app.live.data[0].get(8 * n + index, sec).unwrap();
                let text = format!("{sample:.2}");
                assert!(
                    t.labels.iter().any(|(v, rect, clip)| {
                        let delta = rect.center() - point;
                        *v == text
                            && delta.x.abs() < 6.
                            && (10.0..26.).contains(&delta.y)
                            && clip.contains_rect(*rect)
                    }),
                    "{label} at {sec}s should display {text}"
                );
            }
        }
    }
}

#[test]
fn blank_overview_is_quiet_and_climate_has_right_hand_controls() {
    let mut t = Screen::new();
    t.app.live = Live::new(&t.app.schema);
    t.app.charts.curves.on.clear();
    t.settle();
    assert!(!t.contains("点击 T1") && !t.contains("点击「通道」"));
    t.hit("全显");
    assert_eq!(t.app.charts.curves.on.len(), 24);
    assert!(t.find("01").is_none() && !t.contains("等待首个采样周期"));
    let env = t.app.charts.view.lower_plot.unwrap();
    assert!(t.find("T1").is_none());
    assert!(t.find("温度（°C）").unwrap().x < env.center().x);
    assert!(t.find("湿度（%RH）").unwrap().x > env.center().x);
    t.hit("通道  24/24");
    let t1 = t.find("T1").unwrap();
    assert!(t1.x > t.app.charts.view.lower_plot.unwrap().right());
    assert!(t.find("H4").unwrap().x > t1.x);
    t.hit("T1");
    assert!(t.app.charts.curves.on.contains("t1"));
    assert!(t.find("1/8").is_some());
    t.hit("全显");
    assert_eq!(t.app.charts.curves.on.len(), 32);
    t.size = vec2(1036., 476.);
    t.settle();
    let short = t.app.charts.view.lower_plot.unwrap();
    t.hit("放大");
    assert!(t.app.charts.view.lower_plot.unwrap().height() > short.height() * 2.);
    t.hit("还原");
    assert_eq!(t.app.charts.view.lower_plot.unwrap(), short);
}

#[test]
fn independent_readouts_and_keyboard_cursor() {
    let mut t = Screen::new();
    let plot = t.app.charts.view.plot.unwrap();
    t.click(plot.center());
    t.frame(vec![Event::PointerGone]);
    let n = t.app.charts.view.select.unwrap();
    t.press(Key::ArrowRight, Modifiers::NONE);
    assert_eq!(t.app.charts.view.select, Some(n + 1));
    assert!(t.contains(&format!("游标 {}", hms(n + 1))));
    assert!(t.contains("T1   ") && t.contains("H4   ") && t.contains("24   "));
    t.press(Key::Escape, Modifiers::NONE);
    assert!(!t.contains("T1   "));
    t.hit("通道  4/24");
    let v = t.app.live.data[0].get(0, n + 1).unwrap();
    assert!(t.contains(&format!("{v:.3}")));
    t.hit("最新值");
    assert!(t.app.charts.view.select.is_none());
}

#[test]
fn reports_gaps_during_flash_and_preserves_error_priority() {
    let mut t = Screen::new();
    t.app.live.example = false;
    t.app.flash("图片已导出");
    for sec in 1..=5 {
        t.app.live.missing = vec![0, sec];
        t.settle();
        assert!(t.contains("已写盘") && t.contains("待写入") && t.contains("图片已导出"));
        assert!(t.contains(&format!("加热连续缺测 {sec}/5 秒")));
    }
    t.app.fail("保存失败");
    t.app.flash("图片已导出");
    t.settle();
    assert!(t.contains("保存失败") && t.contains("加热连续缺测 5/5 秒"));
}

#[test]
fn review_six_meters_in_small_large_type_window() {
    let mut t = six_meter_preview("设备地址与量程核对".repeat(5));
    t.hit("返回修改");
    assert!(!t.app.live.busy());
}

fn six_meter_preview(name: String) -> Screen {
    let mut t = Screen::new();
    t.size = vec2(1036., 476.);
    t.app.config.scale = 1;
    t.connect();
    let mut draft = Draft::blank(&[1, 2, 3, 4, 5, 6]);
    for step in &mut draft.steps {
        step.label = if step.number == "end" {
            "Finish"
        } else {
            "测试"
        }
        .into();
        for (id, v) in &mut step.targets {
            *v = if *id == 6 { "12.75" } else { "0" }.into();
        }
    }
    t.app.editor.draft = draft;
    t.app.form.name = name;
    t.choose_run("联动实验");
    t.hit("检查并确认");
    let confirm = t.find("确认启动实验").unwrap();
    assert!(t.contains("结束目标非零"));
    for i in 1..=6 {
        let p = t.find(&format!("MFC{i}")).unwrap();
        assert!(p.y < confirm.y && p.y > 40.);
    }
    assert!(t.find("12.75%").is_some());
    t
}

#[test]
fn red_meter_range_requires_separate_confirmation_and_matching_readback() {
    let mut t = Screen::new();
    t.connect();
    t.hit("流量计控制");
    t.hit("读取实测");
    t.wait(|a| !a.gas.probing && a.gas.rows.iter().all(flow::Row::has_reading));
    t.hit("实测详情");
    assert!(t.contains("气路温度 28.63") && t.contains("入口压力"));
    t.hit("状态与量程…");
    t.hit("查询状态");
    t.wait(|a| !a.gas.servicing);
    assert!(t.contains("4037") && t.contains("0ABC"));
    t.hit("查询量程");
    t.wait(|a| !a.gas.servicing);
    assert!(t.contains("1,200,B"));
    t.hit("正整数");
    t.frame(vec![Event::Text("100".into())]);
    t.hit("写入量程…");
    assert!(t.app.dialog == Some(Dialog::ConfirmRange));
    assert!(t.contains("0x21"));
    t.hit("取消");
    t.hit("查询量程");
    t.wait(|a| !a.gas.servicing);
    assert!(t.contains("1,200,B"));
    t.hit("写入量程…");
    t.hit("确认写入设备");
    t.wait(|a| !a.gas.servicing);
    assert!(t.contains("1,100,B"));
    assert_eq!(t.app.meters()[0].full_scale, 100.);
    assert_eq!(t.app.meters()[1].full_scale, 200.);
    t.hit("关闭");
    t.hit("每秒监测");
    t.wait(|a| a.gas.rows.iter().all(flow::Row::has_reading));
    t.hit("实验总览");
    assert!(!t.app.gas.monitoring);
}

#[test]
fn flow_values_and_placeholders_stay_centered() {
    let mut t = Screen::new();
    t.app.go(Page::Flow);
    t.settle();
    assert!(!t.contains("本次范围须全部填写"));
    t.hit("—");
    t.frame(vec![Event::Text("43".into())]);
    for size in [vec2(1360., 860.), vec2(1036., 476.)] {
        t.size = size;
        t.settle();
        for (heading, value) in [("手动 %", "43"), ("目标 sccm", "86.00")] {
            let x = t.find(heading).unwrap().x;
            for text in [value, "—"] {
                assert!(
                    t.labels.iter().any(|(v, rect, clip)| {
                        v == text && clip.intersects(*rect) && (rect.center().x - x).abs() <= 2.
                    }),
                    "{heading} / {text} off center"
                );
            }
        }
    }
}

#[test]
fn curve_settings_align_by_column_even_for_short_labels() {
    let mut t = Screen::new();
    t.app.go(Page::Settings);
    t.settle();
    t.hit("曲线显示");
    for scale in [-1, 0, 1] {
        t.app.config.scale = scale;
        t.settle();
        let left = |name: &str| {
            t.labels
                .iter()
                .find(|(s, _, _)| s == name)
                .unwrap()
                .1
                .left()
        };
        for (short, long) in [
            ("t1  °C", "data15  kΩ"),
            ("h4  %RH", "data22  kΩ"),
            ("data1  kΩ", "data23  kΩ"),
            ("data2  kΩ", "data24  kΩ"),
        ] {
            assert!((left(short) - left(long)).abs() < 1.);
        }
    }
}

#[test]
fn native_window_icon_is_optional() {
    let dir = tempfile::tempdir().unwrap();
    let window = super::super::viewport(dir.path(), false);
    assert_eq!(window.icon.is_some(), crate::theme::ICON.is_some());
    let Some(icon) = window.icon else { return };
    assert_eq!((icon.width, icon.height), (256, 256));
    assert_eq!(icon.rgba.len(), 256 * 256 * 4);
    let mut alpha = icon.rgba.iter().skip(3).step_by(4);
    assert!(alpha.clone().any(|&a| a == 0));
    assert!(alpha.any(|&a| a == 255));
}

#[test]
fn live_heater_units_share_the_interface_font_and_idle_grid_is_clear() {
    let mut t = Screen::new();
    t.app.go(Page::Heating);
    t.settle();
    let out = t.frame(vec![]);
    assert!(!t.contains("点击通道卡片查看趋势"));
    for unit in ["mV", "mW"] {
        let mut count = 0;
        for item in &out.shapes {
            if let Shape::Text(txt) = &item.shape {
                let job = &txt.galley.job;
                if let [value, suffix] = job.sections.as_slice()
                    && &job.text[suffix.byte_range.clone()] == unit
                {
                    assert_eq!(value.format.font_id.family, FontFamily::Monospace);
                    assert_eq!(suffix.format.font_id.family, FontFamily::Proportional);
                    count += 1;
                }
            }
        }
        assert_eq!(count, 24);
    }
}

#[test]
fn manual_draft_and_finish_are_never_conflated() {
    let mut t = Screen::new();
    t.connect();
    t.hit("流量计控制");
    t.hit("—");
    t.frame(vec![Event::Text("12".into())]);
    t.settle();
    assert!(t.find("24.00").is_some());
    t.script();
    t.choose_run("联动实验");
    t.hit("检查并确认");
    t.hit("确认启动实验");
    t.wait(|a| a.live.linked() && a.live.rows() >= 1);
    t.hit("停止实验");
    t.wait(|a| !a.live.busy());
    t.hit("留在工作台");
    t.hit("流量计控制");
    assert!(t.contains("收尾 · 0.00%") && t.contains("已应答"));
    assert!(t.find("12").is_some() && t.contains("MFC1 手动目标未下发"));
}

#[test]
fn unapplied_voltage_cannot_enter_a_stale_preview() {
    let mut t = Screen::new();
    t.connect();
    t.hit("加热控制");
    t.hit("06");
    t.hit("0");
    t.press(Key::A, Modifiers::COMMAND);
    t.frame(vec![Event::Text("2500".into())]);
    t.settle();
    assert!(t.contains("输入未应用"));
    t.hit("整板下发");
    assert!(t.app.dialog.is_none() && t.app.heater.sent.is_none());
    t.hit("应用到选中  1");
    t.hit("整板下发");
    assert!(t.app.dialog == Some(Dialog::Heat));
    let six = t.find("06    2500").unwrap();
    let one = t.find("01       0").unwrap();
    assert!(six.x < one.x && (six.y - one.y).abs() < 0.5);
    t.hit("取消");
    assert!(t.app.heater.sent.is_none());
}

#[test]
fn modal_keeps_tab_inside_then_restores_focus() {
    let mut t = Screen::new();
    t.choose_run("独立采集");
    let origin = t.app.dialog_focus.unwrap().1.expect("invoking button");
    for n in 0..40 {
        let focus = t
            .ctx
            .memory(|m| m.focused())
            .unwrap_or_else(|| panic!("lost focus on tab {n}"));
        let item = t.ctx.read_response(focus).expect("focused control");
        assert_eq!(item.layer_id.order, Order::Foreground, "tab {n} {item:?}");
        t.press(
            Key::Tab,
            if n < 20 {
                Modifiers::NONE
            } else {
                Modifiers::SHIFT
            },
        );
    }
    t.press(Key::Escape, Modifiers::NONE);
    assert!(t.app.dialog.is_none());
    assert_eq!(t.ctx.memory(|m| m.focused()), Some(origin));
}

#[test]
fn modal_blocks_background_but_preserves_stop() {
    let mut t = Screen::new();
    t.connect();
    t.choose_run("独立采集");
    t.hit("检查并确认");
    t.hit("确认启动采集");
    t.wait(|a| a.live.rows() > 0 && !a.live.example);
    t.graph_command("导出图片");
    t.hit("设置");
    assert_eq!(t.app.page, Page::Overview);
    assert!(t.app.dialog == Some(Dialog::Export));
    t.hit("停止采集");
    t.wait(|a| !a.live.busy());
    assert_eq!(t.app.live.meta.as_ref().unwrap().outcome, Outcome::Stopped);
}

#[test]
fn accessible_custom_controls_include_channel_and_state() {
    let mut t = Screen::new();
    t.ctx.enable_accesskit();
    t.app.go(Page::Heating);
    t.settle();
    let tree = t.frame(vec![]).platform_output.accesskit_update.unwrap();
    let labels = tree
        .nodes
        .iter()
        .filter_map(|(_, n)| n.label())
        .collect::<Vec<_>>();
    assert!(labels.contains(&"选择或取消整列 1"));
    assert!(labels.iter().any(|s| s.starts_with("选中通道加热目标，")));
    assert!(labels.contains(&"切换侧栏"));
    for i in 1..=24 {
        assert!(
            labels
                .iter()
                .any(|s| s.starts_with(&format!("{i:02} 路 · 目标")) && s.contains("mW"))
        );
    }
    for (page, expected) in [
        (Page::Flow, "MFC6 手动目标，满量程百分比"),
        (Page::Script, "第 2 行，MFC6 满量程百分比"),
        (Page::Overview, "显示或隐藏传感器第 3 行"),
    ] {
        t.app.charts.panel = true;
        t.app.go(page);
        t.settle();
        let tree = t.frame(vec![]).platform_output.accesskit_update.unwrap();
        assert!(
            tree.nodes.iter().any(|(_, n)| n.label() == Some(expected)),
            "missing {expected}"
        );
    }
}

#[test]
fn script_row_undo_and_keyboard_shortcut_restore_the_original_order() {
    let mut t = Screen::new();
    t.script();
    t.hit("配气脚本");
    let before = t.app.editor.draft.txt();
    for (op, shortcut) in [
        ("删除", false),
        ("下移", true),
        ("复制", false),
        ("添加步骤", true),
    ] {
        t.hit(op);
        assert_ne!(t.app.editor.draft.txt(), before, "{op}");
        if shortcut {
            t.press(Key::Z, Modifiers::COMMAND);
        } else {
            t.hit("撤销");
        }
        assert_eq!(t.app.editor.draft.txt(), before, "undo {op}");
    }
    t.hit("删除");
    t.hit("删除");
    t.press(Key::Z, Modifiers::CTRL);
    t.press(Key::Z, Modifiers::CTRL);
    assert_eq!(t.app.editor.draft.txt(), before);
}

#[test]
fn validator_navigates_to_the_correct_sparse_target_after_blank_lines() {
    let mut t = Screen::new();
    t.app.editor.draft=Draft::parse("MFC_number, 2\n\n0, 标定\nTime(s),10\nMFC1,0\nMFC6,123\n\nend, Finish\nTime(s),1\nMFC1,0\nMFC6,0\n").unwrap();
    t.hit("配气脚本");
    t.hit("检查脚本");
    assert!(t.contains("MFC6 目标"));
    t.hit("定位第 1 行");
    t.press(Key::A, Modifiers::COMMAND);
    t.frame(vec![Event::Text("35".into())]);
    t.settle();
    assert_eq!(
        t.app.editor.draft.steps[0].targets,
        vec![(1, "0".into()), (6, "35".into())]
    );
    t.hit("检查脚本");
    assert!(t.contains("检查通过"));
}

#[test]
#[ignore = "23 s complete desktop simulation, including the final step"]
fn workstation_demo_from_manual_draft_through_final_receipts() {
    let mut t = Screen::new();
    t.connect();
    t.hit("流量计控制");
    t.hit("—");
    t.frame(vec![Event::Text("12".into())]);
    t.settle();
    t.hit("下发已修改项  1");
    t.wait(|a| !a.gas.busy && a.gas.rows[0].delivery.is_some());
    assert!(t.contains("手动 · 12%") || t.contains("手动 · 12.00%"));
    t.hit("配气脚本");
    assert_eq!(t.app.editor.draft.steps.len(), 3);
    t.choose_run("联动实验");
    t.hit("检查并确认");
    t.snap("demo-review");
    t.hit("确认启动实验");
    t.wait(|a| a.live.linked() && a.live.rows() >= 1);
    let start = Instant::now();
    for (count, label) in [(5, "步骤 1"), (13, "步骤 2"), (21, "收尾")] {
        while t.app.live.rows() < count {
            assert!(t.app.live.busy() && start.elapsed() < Duration::from_secs(32));
            t.frame(vec![]);
            std::thread::sleep(Duration::from_millis(25));
        }
        if count == 13 {
            t.hit("实验总览");
            t.snap("demo-running");
            let r = t.app.charts.view.plot.unwrap();
            t.click(pos2(r.left() + r.width() * 0.1, r.center().y));
            t.frame(vec![Event::PointerGone]);
            t.press(Key::ArrowRight, Modifiers::NONE);
            t.snap("demo-keyboard");
            t.hit("通道  4/24");
            t.snap("demo-cursor");
            t.hit("配气脚本");
            assert!(t.contains("第 2 行执行中"));
        }
        t.hit("流量计控制");
        assert!(
            t.contains(&format!("{label} · ")),
            "{label} not in current receipts"
        );
        if count == 13 {
            t.snap("demo-gas");
        }
    }
    t.wait(|a| !a.live.busy());
    let m = t.app.live.meta.as_ref().unwrap();
    assert!(m.clean() && m.simulated && m.outcome == Outcome::Completed);
    assert_eq!(m.frontier.complete, Some(22));
    assert_eq!(
        m.finish
            .iter()
            .map(|d| (d.address, d.status))
            .collect::<Vec<_>>(),
        [(33, Receipt::Confirmed), (38, Receipt::Confirmed)]
    );
    let dir = t.app.live.dir.clone();
    for file in ["sensor.csv", "heating.csv", "mfc.csv"] {
        let data = fs::read_to_string(dir.join(file)).unwrap();
        assert_eq!(data.lines().count(), 24);
        for (sec, row) in data.lines().skip(1).enumerate() {
            let mut parts = row.split(',');
            assert_eq!(parts.nth(1).unwrap(), sec.to_string());
            if file == "mfc.csv" {
                assert_eq!(
                    parts.next().unwrap(),
                    if sec < 10 {
                        "0"
                    } else if sec < 20 {
                        "1"
                    } else {
                        "end"
                    }
                );
            }
        }
    }
    assert!(replay::open(&dir).unwrap().entry.issues.is_empty());
    t.hit("留在工作台");
    t.hit("流量计控制");
    assert!(t.contains("收尾 · 0.00%") && t.contains("MFC1 保留上次手动输入"));
    t.snap("demo-finished");
    eprintln!(
        "23 aligned rows, MFC1/MFC6, step boundaries 0/10/20, both Finish receipts confirmed"
    );
}

#[test]
#[ignore = "targeted alignment and state galleries"]
fn workstation_review_screens() {
    overview_and_field_screens();
    let mut compact = six_meter_preview("六路配气核对".into());
    compact.snap("review-six");
    let mut t = Screen::new();
    t.app.config.palette = 4;
    t.app.config.scale = 0;
    t.size = vec2(1360., 860.);
    t.app.live = Live::new(&t.app.schema);
    t.app.charts.curves.on = (1..=24).map(|n| format!("data{n}")).collect();
    t.dpi = 2.;
    t.snap("violet-2x");
    t.dpi = 1.;
    t.app.config.palette = 0;
    t.connect();
    t.hit("加热控制");
    t.wait(|a| a.heater.actual.is_some());
    t.hit("整板下发");
    t.hit("确认整板下发");
    t.wait(|a| a.heater.sent.is_some());
    t.hit("06");
    t.hit("0");
    t.press(Key::A, Modifiers::COMMAND);
    t.frame(vec![Event::Text("2500".into())]);
    t.settle();
    t.snap("unapplied");
    t.hit("应用到选中  1");
    t.hit("整板下发");
    assert!(t.contains("修改 1 路"));
    t.snap("heat-change");
    t.hit("取消");
    t.hit("实验总览");
    t.app.live.missing = vec![0, 3];
    t.app.flash("图片已导出");
    t.snap("gap-warning");

    let mut wide = Screen::new();
    wide.size = vec2(1536., 900.);
    wide.dpi = 1.25;
    wide.settle();
    wide.hit("全显");
    wide.hit("通道  24/24");
    wide.snap("wide-array");
    wide.app.config.appearance = 1;
    wide.app.config.scale = -1;
    wide.snap("wide-dark");
    wide.app.config.scale = 1;
    wide.size = vec2(1036., 476.);
    wide.app.config.appearance = 0;
    wide.dpi = 1.;
    wide.settle();
    wide.hit("放大");
    wide.snap("climate-enlarged");
    wide.hit("还原");
    wide.press(Key::ArrowLeft, Modifiers::NONE);
    wide.snap("compact-keyboard");
}

fn overview_and_field_screens() {
    let mut t = Screen::new();
    t.action_button(false);
    t.snap("new-menu");
    t.press(Key::Escape, Modifiers::NONE);
    t.right_click(t.app.charts.view.plot.unwrap().center());
    t.snap("plot-menu");
    t.press(Key::Escape, Modifiers::NONE);
    t.app.go(Page::Heating);
    t.settle();
    t.hit("恒功率");
    t.snap("heat-idle");
    t.app.go(Page::Flow);
    t.settle();
    for (meter, value) in [("MFC1", "100"), ("MFC2", "43")] {
        t.click(pos2(t.find("手动 %").unwrap().x, t.find(meter).unwrap().y));
        t.frame(vec![Event::Text(value.into())]);
        t.settle();
    }
    t.hit("手动流量");
    assert!(t.contains("200.00") && t.contains("86.00"));
    t.snap("flow-input");
    t.app.config.palette = 1;
    t.app.go(Page::Settings);
    t.app.settings_tab = 2;
    t.snap("curve-settings");
}

#[test]
fn rapid_clicks_on_different_channels_do_not_solo_either() {
    let mut t = Screen::new();
    t.hit("通道  4/24");
    let mut expected = t.app.charts.curves.clone();
    for (label, key) in [("T1", "t1"), ("H2", "h2"), ("H3", "h3"), ("06", "data6")] {
        let pos = t.find(label).unwrap();
        t.frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            t.frame(vec![Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            }]);
        }
        expected.toggle(key);
        assert_eq!(t.app.charts.curves.on, expected.on);
    }
}

#[test]
fn double_click_isolates_only_the_chosen_group() {
    let mut t = Screen::new();
    t.hit("通道  4/24");
    let p = t.find("H2").unwrap();
    t.frame(vec![Event::PointerMoved(p)]);
    for _ in 0..2 {
        for pressed in [true, false] {
            t.frame(vec![Event::PointerButton {
                pos: p,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            }]);
        }
    }
    t.settle();
    let on = &t.app.charts.curves.on;
    assert!(on.contains("h2") && on.contains("data1") && on.len() == 5);
    assert_eq!(t.app.charts.view.focus, Some(15));
}

#[test]
fn script_error_can_be_repaired_directly_in_the_txt_view() {
    let mut t = Screen::new();
    t.hit("配气脚本");
    t.hit("TXT 视图");
    t.app.editor.raw =
        Some("MFC_number, 1\n0, 示例\n错误,10\nMFC1,0\nend, Finish\nTime(s),1\nMFC1,0\n".into());
    t.hit("检查脚本");
    t.hit("定位原文");
    t.frame(vec![Event::Text("Time(s),10".into())]);
    t.settle();
    t.hit("检查脚本");
    assert!(t.contains("检查通过"));
}
