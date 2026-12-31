//! Package verification. Always creates an isolated, simulated experiment,
//! without enumeration, hardware writes or a dependency on saved preferences.
use experiment::{
    Action, Engine, Notice, Outcome, Port, Recipe, Role, Start, demo, replay,
    script::{Draft, Meter},
};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

pub fn run(root: &Path) -> Result<(), String> {
    let engine = Engine::new(Arc::new(devices::array24()), true, |_| {});
    let mut draft = Draft::parse(demo::EXAMPLE)?;
    for step in &mut draft.steps {
        step.seconds = "1".into();
    }
    let spec = Start {
        root: root.join("demo-workspace").join("self-check"),
        name: "Serial24 模拟联动".into(),
        interval: 60,
        recipe: Some(Recipe {
            draft,
            source: "模拟自检".into(),
            modified: false,
            meters: vec![Meter::new(1, 33), Meter::new(6, 38)],
            extra: 1,
        }),
    };
    for (role, name) in [(Role::Board, demo::BOARD), (Role::Gas, demo::GAS)] {
        engine.send(Action::Connect(
            role,
            Port {
                name: name.into(),
                baud: 115200,
            },
        ))?;
    }
    engine.send(Action::Start(spec))?;
    let limit = Instant::now() + Duration::from_secs(20);
    let mut location = None;
    let mut samples = 0;
    let mut responses = 0;
    let info = loop {
        match engine
            .recv(limit.saturating_duration_since(Instant::now()))
            .ok_or("模拟自检超时")?
        {
            Notice::Error(msg) | Notice::Rejected(msg) | Notice::Blocked(_, msg) => {
                return Err(msg);
            }
            Notice::Started { dir, .. } => location = Some(dir),
            Notice::Sample(row) => {
                if row.sec != samples || row.values.iter().any(Option::is_none) {
                    return Err("采样秒不连续或回读缺失".into());
                }
                samples += 1;
            }
            Notice::GasDone(_, results) => {
                if !results
                    .iter()
                    .all(|d| d.status == experiment::Receipt::Confirmed && d.attempts == 1)
                {
                    return Err("模拟配气应答不匹配".into());
                }
                responses += results.len();
            }
            Notice::Ended(m) => break m,
            _ => (),
        }
    };
    let dir = location.ok_or("未创建实验目录")?;
    let history = replay::open(&dir)?;
    if !history.entry.issues.is_empty() {
        return Err(history.entry.issues.join("\n"));
    }
    if !info.simulated
        || info.outcome != Outcome::Completed
        || !info.clean()
        || samples != 4
        || responses != 6
        || info.format != 2
        || history.gas.len() != 2
        || history
            .gas
            .iter()
            .any(|t| t.end() != 4 || (0..4).any(|sec| t.get(4, sec) != Some(28.63)))
        || history.gas[0].get(0, 0) == Some(12.)
        || info.files.len() != 4
        || !info.files.iter().all(|f| f.confirmed == 4)
        || history.series.len() != 2
        || !history.series.iter().all(|t| t.end() == 4)
        || info.finish.iter().map(|f| f.address).collect::<Vec<_>>() != [33, 38]
    {
        return Err("模拟实验或回放核对失败".into());
    }
    println!(
        "Serial24 simulated dual-port experiment passed, 4 aligned samples, 6 ACKs, 8 readings, validated replay, {}",
        dir.display()
    );
    Ok(())
}
