use super::*;

fn ev(kind: &str, subject: &str, at: DateTime<Utc>) -> LogEvent {
    LogEvent {
        log: "System".into(),
        record: at.timestamp() as u64,
        at,
        provider: "p".into(),
        id: 1,
        level: 2,
        kind: kind.into(),
        subject: subject.into(),
        message: "m".into(),
        repeats: 0,
    }
}

#[test]
fn incidents_trends_and_verdict() {
    let now: DateTime<Utc> = "2026-12-20T12:00:00Z".parse().unwrap();
    let h = |hours: i64| now - Duration::hours(hours);
    let mut list = vec![
        // One driver reset logged three times counts once.
        ev("gpu_reset", "", h(5)),
        ev("gpu_reset", "", h(5) + Duration::seconds(10)),
        ev("gpu_reset", "", h(5) + Duration::seconds(30)),
        ev("gpu_reset", "", h(30)),
        // Before the range: many NVIDIA errors, none since.
        ev("gpu_driver_error", "", h(24 * 10)),
        ev("gpu_driver_error", "", h(24 * 11)),
        ev("blue_screen", "", h(2)),
        ev("routine_dcom", "", h(3)),
        ev("app_crash", "Code.exe", h(4)),
    ];
    // A flood: one program failing every few seconds.
    for i in 0..600 {
        list.push(ev(
            "app_missing_parts",
            "USBLCD.exe",
            h(48) + Duration::seconds(i * 3),
        ));
    }
    let hidden: BTreeSet<String> = ["app_crash|Code.exe".to_string()].into();
    let s = summarize(&list, now, 7, Tz::UTC, &hidden);
    assert_eq!(s.verdict, "act");
    assert_eq!(s.act, 1);
    let reset = s.insights.iter().find(|i| i.kind == "gpu_reset").unwrap();
    assert_eq!((reset.incidents, reset.events), (2, 4));
    assert_eq!(reset.trend, "new");
    assert_eq!(reset.daily.iter().sum::<u64>(), 2);
    let flood = s
        .insights
        .iter()
        .find(|i| i.kind == "app_missing_parts")
        .unwrap();
    assert!(flood.flood && flood.incidents == 1 && flood.events == 600);
    assert_eq!(flood.title, "USBLCD.exe couldn't start: missing parts");
    // Act first.
    assert_eq!(s.insights[0].kind, "blue_screen");
    assert!(s.gone_quiet.iter().any(|i| i.kind == "gpu_driver_error"));
    assert!(s.routine.iter().any(|i| i.kind == "routine_dcom"));
    assert!(s
        .routine
        .iter()
        .any(|i| i.key == "app_crash|Code.exe" && i.hidden));
    assert_eq!(s.dates.len(), 7);
    assert_eq!(s.restarts[0].how, "blue_screen");
    let graphics = s.areas.iter().find(|a| a.area == "graphics").unwrap();
    assert_eq!((graphics.incidents, graphics.prev_incidents), (2, 2));
    assert!(s.compared.contains("against"), "{}", s.compared);
    let alerts = alert_lines(&list, &hidden);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].0, "Windows stopped with a blue screen");
}

#[test]
fn calm_when_only_routine() {
    let now: DateTime<Utc> = "2026-12-20T12:00:00Z".parse().unwrap();
    let s = summarize(
        &[ev("routine", "", now - Duration::hours(1))],
        now,
        30,
        Tz::UTC,
        &BTreeSet::new(),
    );
    assert_eq!(s.verdict, "calm");
    assert_eq!(s.routine_events, 1);
}

#[test]
fn service_names_with_letters_that_change_length_in_lower_case() {
    // "İ" and the Kelvin sign "K" change byte length when fully
    // lower-cased; the name must still come out whole.
    assert_eq!(
        rules::service_in("İİİ The Foo service terminated unexpectedly."),
        "Foo"
    );
    assert_eq!(
        rules::service_in("The \u{212A}elvin Ünïcode service failed to start."),
        "\u{212A}elvin Ünïcode"
    );
}
