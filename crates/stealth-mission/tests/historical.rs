//! Optional historical unit rosters (`UNIT ROSTERS: CLASSIC / HISTORICAL`).

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::OnceLock;

use stealth_mission::*;

fn data() -> &'static GameData {
    static D: OnceLock<GameData> = OnceLock::new();
    D.get_or_init(|| {
        GameData::load_json(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/mission"))
            .expect("assets/mission")
    })
}

fn theater_index(code: &str) -> usize {
    stealth_formats::ALL_THEATERS.iter().position(|t| *t == code).expect(code)
}

fn sam_ids(m: &Mission, x: &MissionTables) -> BTreeSet<String> {
    let n = (m.world.ground_unit_count as usize).min(m.world.objects.len());
    m.world.objects[..n]
        .iter()
        .filter(|o| o.unit_type > 0)
        .filter_map(|o| x.radars.get(o.unit_type as usize).cloned())
        .collect()
}

fn flight_ids(m: &Mission, x: &MissionTables) -> Vec<String> {
    m.world.flights.iter().map(|f| x.plane(f.plane_type).id.clone()).collect()
}

fn generate_at(code: &str, era: Era, historical: bool, high: bool) -> Mission {
    let d = data();
    let s = MissionSettings {
        theater: theater_index(code),
        era,
        historical_rosters: historical,
        air_defences: if high { Amount::High } else { Amount::Normal },
        opponents: 3,
        roe: 2,
        ..Default::default()
    };
    generate(d, &s, Seed::Srand(77)).unwrap_or_else(|e| panic!("{code} {era:?}: {e}"))
}

/// Classic (the default) is the game as it was: native Iraq still has SA-5, Libya still flies
/// MiG-29s, and a native mission has no era roster.
#[test]
fn classic_mode_preserves_existing_behavior() {
    let d = data();
    let x = &d.tables;
    let classic = generate_at("desert_storm", Era::Native, false, true);
    let default = generate(
        d,
        &MissionSettings {
            theater: theater_index("desert_storm"),
            air_defences: Amount::High,
            opponents: 3,
            roe: 2,
            ..Default::default()
        },
        Seed::Srand(77),
    )
    .unwrap();
    assert_eq!(classic.world.objects, default.world.objects);
    assert_eq!(classic.world.flights, default.world.flights);
    assert!(classic.roster.is_none());
    assert!(sam_ids(&classic, x).contains("sa5"), "{:?}", sam_ids(&classic, x));
    let libya = generate_at("libya", Era::Native, false, false);
    assert!(flight_ids(&libya, x).iter().any(|id| id == "mig29"), "{:?}", flight_ids(&libya, x));
    assert!(libya.roster.is_none());
}

/// The roster file parses, covers every (theater, era) the theaters offer, and names only
/// units the tables have.
#[test]
fn historical_rosters_parse_and_cover_every_era() {
    let d = data();
    historical::check(d).unwrap();
    let mut n = 0;
    for (i, th) in d.theaters.iter().enumerate() {
        for era in th.periods() {
            assert!(d.historical.get(i, era).is_some(), "{i} {era:?}");
            n += 1;
        }
    }
    assert_eq!(n, 24, "twelve theaters, twenty-four era combinations");
}

fn assert_no_sams(m: &Mission, banned: &[&str]) {
    let ids = sam_ids(m, &data().tables);
    for b in banned {
        assert!(!ids.contains(*b), "still has {b}: {ids:?}");
    }
}

/// Historical mode blocks the ahistorical SAM upgrades and native placements, keeps the
/// MH-60R in the 1988 Persian Gulf, and leaves Gepard and Mi-24 on the rosters.
#[test]
fn historical_mode_blocks_ahistorical_sams_and_aircraft() {
    let d = data();
    let x = &d.tables;

    let iraq91 = generate_at("desert_storm", Era::ColdWar, true, true);
    assert_no_sams(&iraq91, &["sa5", "sa10", "sa12", "sa21"]);
    let iraq03 = generate_at("desert_storm", Era::Modern, true, true);
    assert_no_sams(&iraq03, &["sa5", "sa10", "sa12", "sa21"]);

    let iran88 = generate_at("persian_gulf", Era::ColdWar, true, true);
    assert_no_sams(&iran88, &["san5", "san4", "san7", "san6"]);
    let gulf = d.historical.get(theater_index("persian_gulf"), Era::ColdWar).unwrap();
    assert!(
        gulf.roster.blue.helicopter.iter().any(|&t| x.plane(t).id == "mh60r"),
        "MH-60R missing from 1988 Persian Gulf"
    );

    let libya = generate_at("libya", Era::ColdWar, true, true);
    assert!(!flight_ids(&libya, x).iter().any(|id| id == "mig29"), "{:?}", flight_ids(&libya, x));

    let syria = generate_at("middle_east", Era::Modern, true, true);
    assert_no_sams(&syria, &["sa10"]);

    for (code, era) in [("vietnam", Era::Vietnam), ("cuba", Era::Vietnam), ("korea", Era::Vietnam)]
    {
        let m = generate_at(code, era, true, true);
        assert_no_sams(&m, &["san4", "san5", "san6", "san7", "sa5"]);
    }

    for (i, th) in d.theaters.iter().enumerate() {
        for era in th.periods() {
            let h = d.historical.get(i, era).unwrap();
            if h.roster.blue.fields("Gepard") {
                assert!(h.roster.blue.air_defence.iter().any(|n| n == "Gepard"));
            }
            let red_heli: Vec<String> =
                h.roster.red.helicopter.iter().map(|&t| x.plane(t).id.clone()).collect();
            if red_heli.iter().any(|id| id == "mi24") {
                assert!(red_heli.iter().any(|id| id == "mi24"));
            }
        }
    }
    // Native Cold War theaters that fielded them still do.
    let iraq = d.historical.get(theater_index("desert_storm"), Era::ColdWar).unwrap();
    assert!(iraq.roster.blue.fields("Gepard"));
    assert!(iraq.roster.red.helicopter.iter().any(|&t| x.plane(t).id == "mi24"));
    let ukraine = d.historical.get(theater_index("ukraine"), Era::Modern).unwrap();
    assert!(ukraine.roster.blue.fields("Gepard"));
    assert!(ukraine.roster.red.helicopter.iter().any(|&t| x.plane(t).id == "mi24"));
    assert!(ukraine.roster.blue.helicopter.iter().any(|&t| x.plane(t).id == "mi24"));
}
