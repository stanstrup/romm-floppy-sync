//! Prints what a sync would do for a list of games in RomM's JSON format. Handy for comparing
//! rule changes: dump_plan <gotek|pi1541> <roms.json>
use floppy_core::{mode::Mode, picks, plan, romm::Rom};
use std::collections::BTreeMap;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let mode: Mode = serde_json::from_value(args[1].as_str().into())?;
    let roms: Vec<Rom> = serde_json::from_slice(&std::fs::read(&args[2])?)?;
    let out: BTreeMap<i64, &str> = roms.iter().flat_map(|r| picks::left_out(mode, r)).collect();
    let targets: BTreeMap<i64, String> =
        plan::targets(mode, mode.default_layout(), &roms, &|_, _| true).into_iter().map(|t| (t.file.id, t.rel)).collect();
    println!("{}", serde_json::json!({"left_out": out, "targets": targets}));
    Ok(())
}
