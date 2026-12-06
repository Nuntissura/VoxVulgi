//! WP-0362 (VV-0362-TD-012, POLICY-010 to 013; A07): the quick-add table on Sat 5 Dec 2026 with an
//! injected today, the operator in Brussels (UTC+1). Spans are Unicode code points (lead decision
//! mt05-points).

use voxvulgi_calendar::parse::{parse_line, ParseAnswer, ParseInput};
use voxvulgi_calendar::rows::SubjectNames;
use voxvulgi_subjects::SubjectName;

fn subject(id: &str, names: &[&str]) -> SubjectNames {
    let names = names.iter().map(|n| SubjectName { name: n.to_string(), fold: voxvulgi_annotations::fold_tag_name(n), r#match: false }).collect::<Vec<_>>();
    SubjectNames { subject_id: id.into(), name: names[0].name.clone(), names }
}

fn subjects() -> Vec<SubjectNames> {
    vec![
        subject("7a4f2c1e-9b3d-4e5f-8a6b-000000000001", &["Summer", "써머"]),
        subject("7a4f2c1e-9b3d-4e5f-8a6b-000000000002", &["Karina", "카리나"]),
        subject("7a4f2c1e-9b3d-4e5f-8a6b-000000000003", &["Odd Youth", "오드유스"]),
    ]
}

fn input(line: &str) -> ParseInput {
    ParseInput {
        line: line.into(), today: 2026_12_05, local_zone: "Europe/Brussels".into(), local_offset_min: 60, default_zone: "Asia/Seoul".into(), subject_id: None,
        dropped_spans: Vec::new(),
    }
}

fn get(a: &ParseAnswer, key: &str) -> String {
    let w = a.when.as_ref();
    match key {
        "who" => a.who.iter().map(|w| w.name.clone()).collect::<Vec<_>>().join(","),
        "day" => w.map_or("-".into(), |w| w.bounds.earliest.to_string()),
        "last" => w.map_or("-".into(), |w| w.bounds.latest.to_string()),
        "prec" => w.map_or("-".into(), |w| w.start.precision.as_str().into()),
        "time" => w.filter(|w| w.start.value.len() > 10).map_or("-".into(), |w| w.start.value[11..16].to_owned()),
        "zone" => w.map_or("-".into(), |w| w.zone.clone()),
        "offset" => w.and_then(|w| w.offset_min).map_or("-".into(), |o| o.to_string()),
        "ms" => w.and_then(|w| w.start_ms).map_or("-".into(), |m| m.to_string()),
        "city" => a.r#where.city.clone().unwrap_or("-".into()),
        "venue" => a.r#where.venue.clone().unwrap_or("-".into()),
        "kind" => a.what.kind.clone(),
        "name" => a.what.name.clone(),
        "problem" => a.problems.first().cloned().unwrap_or("-".into()),
        "save" => a.can_save.to_string(),
        "text" => w.map_or("-".into(), |w| w.text.clone()),
        other => panic!("unknown key {other}"),
    }
}

#[test]
fn wp0362_quick_add_table() {
    let table: &[(&str, &str)] = &[
        // the decision's examples
        ("karina 14 dec mma seoul", "who=Karina;day=20261214;prec=date;kind=award_show;name=mma;city=Seoul;zone=Asia/Seoul;save=true"),
        ("summer fansign tomorrow 19:00 @ Yes24 Live Hall", "who=Summer;day=20261206;prec=minute;time=19:00;zone=Asia/Seoul;offset=540;venue=Yes24 Live Hall;kind=fansign;name=fansign;save=true"),
        ("써머 팬사인회 261219 영통", "who=Summer;day=20261219;kind=fansign;name=팬사인회 영통;zone=Asia/Seoul;save=true"),
        ("odd youth showcase dec 2026", "who=Odd Youth;day=20261201;last=20261231;prec=month;name=showcase;kind=other;save=true"),
        ("airport 14-15 dec kst", "day=20261214;last=20261215;prec=range;kind=airport;name=airport;zone=Asia/Seoul;save=true"),
        ("mcountdown next thu 6pm my time", "day=20261217;time=18:00;zone=Europe/Brussels;offset=60;kind=music_show;name=mcountdown;save=true"),
        // date forms
        ("fansign 14 dec", "day=20261214;prec=date;text=Mon 14 Dec 2026"),
        ("fansign dec 14", "day=20261214"),
        ("fansign 14 december 2026", "day=20261214"),
        ("fansign 14 december 2027", "day=20271214"),
        ("fansign 2026-12-14", "day=20261214"),
        ("fansign 2026.12.14", "day=20261214"),
        ("fansign 2026/12/14", "day=20261214"),
        ("fansign 14/12", "day=20261214"),
        ("fansign 14/12/2026", "day=20261214"),
        ("fansign 3/4", "day=20270403;text=Sat 3 Apr 2027"),
        ("fansign 261214", "day=20261214"),
        ("fansign 250426", "day=20250426"),
        ("fansign today", "day=20261205"),
        ("fansign tomorrow", "day=20261206"),
        ("fansign tmr", "day=20261206"),
        ("fansign sat", "day=20261205"),
        ("fansign saturday", "day=20261205"),
        ("fansign sun", "day=20261206"),
        ("fansign fri", "day=20261211"),
        ("fansign next sat", "day=20261212"),
        ("fansign next monday", "day=20261214"),
        ("festival jan 2027", "day=20270101;last=20270131;prec=month"),
        ("fanmeeting 14 dec - 2 jan", "day=20261214;last=20270102;prec=range;kind=fan_meeting"),
        ("concert 30-31 dec 2026", "day=20261230;last=20261231;prec=range;kind=concert"),
        // year inference: nearest occurrence, ties forward
        ("show 20 jan", "day=20270120"),
        ("show 28 nov", "day=20261128"),
        ("show 5 jun", "day=20270605"),
        ("show 6 jun", "day=20260606"),
        ("show 31 dec", "day=20261231"),
        ("show 1 dec", "day=20261201"),
        // times
        ("live 14 dec 7pm", "time=19:00;kind=live"),
        ("live 14 dec 7.30pm", "time=19:30"),
        ("live 14 dec 7:30pm", "time=19:30"),
        ("live 14 dec 19h", "time=19:00"),
        ("live 14 dec 12am", "time=00:00"),
        ("live 14 dec 12pm", "time=12:00"),
        ("broadcast 14 dec 19:00 utc", "time=19:00;zone=UTC;offset=0;kind=broadcast"),
        ("broadcast 14 dec 19:00 jst", "zone=Asia/Tokyo;offset=540"),
        ("broadcast 14 dec 19:00 seoul time", "zone=Asia/Seoul;offset=540;name=broadcast"),
        ("broadcast 14 dec 19:00 local", "zone=Europe/Brussels;offset=60"),
        ("broadcast 6 dec 19:00", "ms=1796551200000;zone=Asia/Seoul"),
        // cities and their zones
        ("fansign 14 dec busan", "city=Busan;zone=Asia/Seoul"),
        ("fansign 14 dec tokyo", "city=Tokyo;zone=Asia/Tokyo;offset=540"),
        ("fansign 14 dec hong kong", "city=Hong Kong;zone=Asia/Hong_Kong;offset=-"),
        ("fansign 14 dec 서울", "city=Seoul;zone=Asia/Seoul"),
        ("fansign 14 dec brussels 19:00", "city=Brussels;zone=Europe/Brussels;offset=60;time=19:00"),
        ("fansign 14 dec tokyo kst", "city=Tokyo;zone=Asia/Seoul"),
        // venue after @ or at
        ("fansign 14 dec at coex artium", "venue=coex artium;name=fansign"),
        ("fansign @coex 14 dec", "venue=coex;day=20261214"),
        // kinds
        ("music bank 14 dec", "kind=music_show;name=music bank"),
        ("the show 14 dec", "kind=music_show"),
        ("show champion 14 dec", "kind=music_show"),
        ("inkigayo 14 dec", "kind=music_show"),
        ("mama awards 14 dec", "kind=award_show;name=mama awards"),
        ("gda 14 dec", "kind=award_show"),
        ("공항 14 dec", "kind=airport;name=공항"),
        ("팬미팅 14 dec", "kind=fan_meeting"),
        ("showcase 14 dec", "kind=other;name=showcase"),
        // who
        ("SUMMER showcase 14 dec", "who=Summer;name=showcase"),
        ("카리나 팬사인 14 dec", "who=Karina;kind=fansign"),
        ("summertime 14 dec", "who=;name=summertime"),
        ("live 14 dec", "who=;kind=live;name=live;save=true"),
        // refusals
        ("summer fansign", "save=false;problem=No date found. Add one, for example 14 dec."),
        ("fansign 14 dec 15 dec", "save=false;problem=Two dates found: 14 Dec and 15 Dec. For a span write 14-15 dec."),
        ("fansign 31 nov", "save=false;problem=31 Nov is not a day."),
        ("fansign 29 feb 2026", "save=false;problem=29 Feb 2026 is not a day."),
        ("fansign 2026-02-30", "save=false;problem=30 Feb 2026 is not a day."),
        ("14 dec", "save=false;problem=Add what it is, for example fansign."),
        ("summer 14 dec", "save=false;problem=Add what it is, for example fansign."),
        ("fansign 19:00", "save=false;problem=No date found. Add one, for example 14 dec."),
        ("", "save=false;problem=No date found. Add one, for example 14 dec."),
    ];
    assert!(table.len() >= 60, "{} lines", table.len());
    let subjects = subjects();
    for (line, expect) in table {
        let answer = parse_line(&input(line), &subjects);
        for pair in expect.split(';') {
            let (key, want) = pair.split_once('=').unwrap();
            assert_eq!(get(&answer, key), want, "{line:?}: {key}");
        }
    }
    let long = format!("fansign 14 dec {}", "x".repeat(200));
    let answer = parse_line(&input(&long), &subjects);
    assert!(!answer.can_save && answer.problems[0].contains("longer than 200"));
    let answer = parse_line(&input("fansign 19:00"), &subjects);
    assert!(answer.problems.iter().any(|p| p.starts_with("A time needs a day")));
}

#[test]
fn wp0362_quick_add_spans_and_dropped() {
    let subjects = subjects();
    // code points: Hangul counts one per syllable
    let answer = parse_line(&input("써머 팬사인회 261219 영통"), &subjects);
    let roles: Vec<(usize, usize, &str, &str)> = answer.tokens.iter().map(|t| (t.start, t.end, t.role, t.text.as_str())).collect();
    assert_eq!(roles, [(0, 2, "who", "써머"), (3, 7, "kind", "팬사인회"), (8, 14, "date", "261219"), (15, 17, "name", "영통")]);
    // the chip's x: a dropped span becomes part of the name again
    let mut dropped = input("summer fansign 14 dec seoul");
    dropped.dropped_spans = vec![(22, 27)];
    let answer = parse_line(&dropped, &subjects);
    assert_eq!(answer.r#where.city, None);
    assert_eq!(answer.what.name, "fansign seoul");
    assert_eq!(answer.when.as_ref().unwrap().zone, "Asia/Seoul", "the default zone");
    let mut who_dropped = input("summer fansign 14 dec");
    who_dropped.dropped_spans = vec![(0, 6)];
    let answer = parse_line(&who_dropped, &subjects);
    assert!(answer.who.is_empty());
    assert_eq!(answer.what.name, "summer fansign");
    // the chosen subject is who when the line names none
    let mut chosen = input("fansign 14 dec");
    chosen.subject_id = Some(subjects[0].subject_id.clone());
    assert_eq!(parse_line(&chosen, &subjects).who[0].name, "Summer");
    let answer = parse_line(&input("summer fansign tomorrow 19:00 @ Yes24 Live Hall"), &subjects);
    let venue = answer.tokens.iter().find(|t| t.role == "venue").unwrap();
    assert_eq!((venue.start, venue.text.as_str()), (30, "@ Yes24 Live Hall"));
}
