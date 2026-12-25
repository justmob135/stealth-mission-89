//! Optional historical unit rosters (`assets/mission/historical_rosters.ron`). Classic mode
//! leaves the theater and era as they are; Historical restricts SAM upgrades and placements
//! to the systems that side operated, and gives the campaign that roster.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use stealth_formats::{ALL_THEATERS, Era};

use crate::eras::{self, Roster, SideDef, SideRoster};
use crate::tables::MissionTables;
use crate::world::{MissionWorld, flags as F};

/// Naval SAM radars (`units.ron`).
const NAVAL: [&str; 5] = ["seacat", "san4", "san5", "san6", "san7"];
/// Cargo types a flight may be.
const CARGO: [&str; 3] = ["an72", "tu95", "c5"];
/// Helicopter types a flight may be.
const HELI: [&str; 9] = ["mi8", "mi24", "uh60", "ch47", "ah64", "mh60r", "oh58", "ah1z", "rah66"];
/// Airborne early warning types a flight may be.
const AWACS: [&str; 2] = ["a50", "e767"];

#[derive(Deserialize)]
struct File {
    theaters: BTreeMap<String, BTreeMap<Era, EraDef>>,
}

#[derive(Deserialize)]
struct EraDef {
    allowed_sams: Vec<String>,
    #[serde(default)]
    allowed_naval_sams: Vec<String>,
    /// A radar as the theater or era has it -> the types its sites have instead (in turn;
    /// `"none"`: no site).
    #[serde(default)]
    sam_replacements: BTreeMap<String, Vec<String>>,
    #[serde(default = "yes")]
    ciws: bool,
    red: SideDef,
    blue: SideDef,
}

fn yes() -> bool {
    true
}

/// One theater in one era, compiled against the unit tables.
#[derive(Debug, Clone)]
pub struct HistoricalEra {
    pub allowed_sams: Vec<i16>,
    pub allowed_naval_sams: Vec<i16>,
    sam_replacements: BTreeMap<i16, Vec<i16>>,
    pub roster: Roster,
}

/// Historical rosters of every theater (indexed as [`ALL_THEATERS`]).
#[derive(Debug, Clone, Default)]
pub struct HistoricalRosters {
    theaters: Vec<BTreeMap<Era, HistoricalEra>>,
}

impl HistoricalRosters {
    /// The roster of theater `theater` in period `era` (none: that combination is missing).
    pub fn get(&self, theater: usize, era: Era) -> Option<&HistoricalEra> {
        self.theaters.get(theater)?.get(&era)
    }
}

/// Read and check `historical_rosters.ron`.
pub fn read(text: &str, x: &MissionTables, natives: &[Era]) -> Result<HistoricalRosters> {
    let file: File = ron::from_str(text).context("historical_rosters.ron")?;
    for code in file.theaters.keys() {
        ensure!(
            ALL_THEATERS.iter().any(|t| t.eq_ignore_ascii_case(code)),
            "historical_rosters.ron: unknown theater `{code}`"
        );
    }
    let radar = |id: &str| eras::find(x.radars.iter(), id, "radar");
    let mut theaters = Vec::new();
    for (i, code) in ALL_THEATERS.iter().enumerate() {
        let Some(eras) = file.theaters.get(&code.to_ascii_lowercase()) else {
            anyhow::bail!("historical_rosters.ron: no entry for `{code}`");
        };
        let native = natives.get(i).copied().unwrap_or(Era::ColdWar);
        ensure!(
            eras.contains_key(&native),
            "historical_rosters.ron `{code}`: missing native era {native:?}"
        );
        let mut compiled = BTreeMap::new();
        for (&era, d) in eras {
            ensure!(!era.is_native(), "historical_rosters.ron `{code}`: era is a period");
            compiled.insert(
                era,
                compile(era, d, x, radar)
                    .with_context(|| format!("historical_rosters.ron `{code}` {era:?}"))?,
            );
        }
        theaters.push(compiled);
    }
    Ok(HistoricalRosters { theaters })
}

fn compile(
    era: Era,
    d: &EraDef,
    x: &MissionTables,
    radar: impl Fn(&str) -> Result<i16>,
) -> Result<HistoricalEra> {
    ensure!(!d.allowed_sams.is_empty(), "no allowed land SAM");
    let allowed_sams = d.allowed_sams.iter().map(|id| radar(id)).collect::<Result<Vec<_>>>()?;
    let allowed_naval_sams =
        d.allowed_naval_sams.iter().map(|id| radar(id)).collect::<Result<Vec<_>>>()?;
    for id in d.allowed_sams.iter().chain(&d.allowed_naval_sams) {
        ensure!(id != "none", "allowed SAM `none`");
    }
    let mut sam_replacements = BTreeMap::new();
    for (from, to) in &d.sam_replacements {
        ensure!(!to.is_empty(), "radar `{from}` without a stand-in");
        let to = to.iter().map(|r| radar(r)).collect::<Result<Vec<_>>>()?;
        sam_replacements.insert(radar(from)?, to);
    }
    let roster = Roster {
        era,
        red: eras::parse_side(&d.red, x)?,
        blue: eras::parse_side(&d.blue, x)?,
        ciws: d.ciws,
    };
    Ok(HistoricalEra { allowed_sams, allowed_naval_sams, sam_replacements, roster })
}

impl HistoricalEra {
    /// Put `world` on this roster: SAM replacements, then any remaining site whose radar the
    /// side did not operate, then flights whose aircraft are not on the side's list.
    pub fn apply(&self, world: &mut MissionWorld, x: &MissionTables) {
        self.apply_sams(world, x);
        self.apply_flights(world, x);
    }

    fn apply_sams(&self, world: &mut MissionWorld, x: &MissionTables) {
        let n = (world.ground_unit_count as usize).min(world.objects.len());
        let mut turn: BTreeMap<i16, usize> = BTreeMap::new();
        for o in &mut world.objects[..n] {
            if o.flags & (F::FRIENDLY | F::NEUTRAL) != 0 || o.unit_type <= 0 {
                continue;
            }
            if let Some(to) = self.sam_replacements.get(&o.unit_type) {
                let k = turn.entry(o.unit_type).or_default();
                o.unit_type = to[*k % to.len()];
                *k += 1;
            }
            if o.unit_type <= 0 {
                continue;
            }
            let sam = x.sam_radars.get(o.unit_type as usize).copied().unwrap_or(false);
            if !sam {
                continue;
            }
            let ship = o.flags & F::SHIP != 0;
            let allowed = if ship { &self.allowed_naval_sams } else { &self.allowed_sams };
            if allowed.contains(&o.unit_type) {
                continue;
            }
            o.unit_type = allowed.first().copied().unwrap_or(0);
        }
    }

    fn apply_flights(&self, world: &mut MissionWorld, x: &MissionTables) {
        let n = world.flights.len();
        for (i, f) in world.flights.iter_mut().enumerate() {
            let blue = i + 4 >= n;
            let side = self.roster.side(blue);
            f.plane_type = stand_in(f.plane_type, side, x);
        }
    }

    /// SAM ladder steps that stay inside this roster (and the era's years).
    pub fn capped_steps(&self, x: &MissionTables, era: Era) -> Vec<(i16, i16)> {
        let mut steps = eras::capped_steps(x, era);
        for (i, (up, down)) in steps.iter_mut().enumerate() {
            *up = self.keep_step(x, i as i16, *up);
            *down = self.keep_step(x, i as i16, *down);
        }
        steps
    }

    fn keep_step(&self, x: &MissionTables, from: i16, to: i16) -> i16 {
        if to == from || to <= 0 {
            return to;
        }
        let id = x.radars.get(to as usize).map(String::as_str).unwrap_or("");
        let allowed =
            if NAVAL.contains(&id) { &self.allowed_naval_sams } else { &self.allowed_sams };
        if allowed.contains(&to) { to } else { from }
    }

    /// The patrol fighter of this roster (the theater's, if the roster flies it).
    pub fn patrol_fighter(&self, current: Option<&str>, x: &MissionTables) -> Option<String> {
        if let Some(id) = current
            && self.roster.red.fighter.iter().any(|&t| plane_id(x, t) == id)
        {
            return Some(id.to_string());
        }
        self.roster.red.fighter.first().map(|&t| plane_id(x, t).to_string())
    }
}

fn plane_id(x: &MissionTables, t: i16) -> &str {
    x.planes.get(t as usize).map(|p| p.id.as_str()).unwrap_or("")
}

fn side_ids(side: &SideRoster) -> BTreeSet<i16> {
    side.fighter
        .iter()
        .chain(&side.strike)
        .chain(&side.recon)
        .chain(&side.helicopter)
        .chain(&side.cargo)
        .chain(&side.awacs)
        .copied()
        .collect()
}

fn stand_in(plane: i16, side: &SideRoster, x: &MissionTables) -> i16 {
    if side_ids(side).contains(&plane) {
        return plane;
    }
    let id = plane_id(x, plane);
    let pick = if CARGO.contains(&id) {
        side.cargo.first()
    } else if HELI.contains(&id) {
        side.helicopter.first()
    } else if AWACS.contains(&id) {
        side.awacs.first().or(side.recon.first()).or(side.fighter.first())
    } else {
        side.fighter.first().or(side.strike.first())
    };
    pick.copied().unwrap_or(plane)
}

/// Every radar, aircraft, missile and air defence unit a historical roster names.
pub fn units_of(h: &HistoricalEra, x: &MissionTables) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    for &t in h.allowed_sams.iter().chain(&h.allowed_naval_sams) {
        if let Some(id) = x.radars.get(t as usize) {
            out.push(("radar", id.clone()));
        }
    }
    for to in h.sam_replacements.values() {
        for &t in to {
            if t > 0
                && let Some(id) = x.radars.get(t as usize)
            {
                out.push(("radar", id.clone()));
            }
        }
    }
    for s in [&h.roster.red, &h.roster.blue] {
        for &t in s
            .fighter
            .iter()
            .chain(&s.strike)
            .chain(&s.recon)
            .chain(&s.helicopter)
            .chain(&s.cargo)
            .chain(&s.awacs)
        {
            if let Some(p) = x.planes.get(t as usize) {
                out.push(("aircraft", p.id.clone()));
            }
        }
        for t in [s.radar_missile, s.ir_missile].into_iter().chain(s.manpads) {
            if let Some((id, _)) = x.missiles.get(t as usize) {
                out.push(("missile", id.clone()));
            }
        }
        for a in &s.air_defence {
            out.push(("air defence", a.clone()));
        }
        for a in s.garrison.iter().flat_map(|(t, i)| [t, i]) {
            out.push(("armour", a.clone()));
        }
    }
    out
}

/// Check that every offered (theater, era) has a roster, and that every id exists.
pub fn check(data: &crate::GameData) -> Result<()> {
    let x = &data.tables;
    let mut missing = Vec::new();
    for (i, (code, th)) in ALL_THEATERS.iter().zip(&data.theaters).enumerate() {
        for era in th.periods() {
            let Some(h) = data.historical.get(i, era) else {
                missing.push(format!("{code} {era:?}"));
                continue;
            };
            for (kind, id) in units_of(h, x) {
                let ok = match kind {
                    "radar" => x.radars.iter().any(|r| r == &id) || id == "none",
                    "aircraft" => x.planes.iter().any(|p| p.id == id),
                    "missile" => x.missiles.iter().any(|m| m.0 == id),
                    "air defence" => eras::AIR_DEFENCE.iter().any(|d| d.0 == id),
                    "armour" => eras::GARRISON.iter().any(|g| g.0 == id),
                    _ => true,
                };
                ensure!(ok, "historical_rosters.ron `{code}` {era:?}: unknown {kind} `{id}`");
            }
        }
    }
    ensure!(missing.is_empty(), "historical_rosters.ron missing {}", missing.join(", "));
    Ok(())
}
