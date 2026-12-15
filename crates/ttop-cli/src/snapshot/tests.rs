use std::time::Instant;

use ttop_core::model::{Snapshot, Tier};
use ttop_transport::fleet::LinkState;
use ttop_transport::seed::SeedHost;

use super::{chosen, complete, line_for, parse, Line, Options, Outcome};
use crate::config::Config;

fn seed(name: &str) -> SeedHost {
    SeedHost {
        name: name.into(),
        ssh: Some(name.into()),
        ..SeedHost::default()
    }
}

fn line(link: LinkState, close: Option<&str>) -> Line {
    let host = SeedHost {
        maint: Some("disk swap".into()),
        ..seed("nas")
    };
    line_for(
        &host,
        Outcome {
            link: &link,
            snapshot: None,
            close,
        },
    )
}

fn json(l: &Line) -> serde_json::Value {
    serde_json::to_value(l).expect("a line serialises")
}

#[test]
fn a_live_machine_carries_its_snapshot_and_no_error() {
    let snap = Snapshot {
        host: "nas".into(),
        proc_count: 7,
        ..Snapshot::default()
    };
    let l = line_for(
        &seed("nas"),
        Outcome {
            link: &LinkState::Live,
            snapshot: Some(Box::new(snap)),
            close: None,
        },
    );
    let v = json(&l);
    assert_eq!(v["machine"], "nas");
    assert_eq!(v["state"], "live");
    assert_eq!(v["snapshot"]["proc_count"], 7);
    assert!(v.get("error").is_none());
    let keys: Vec<&String> = v.as_object().expect("an object").keys().collect();
    assert_eq!(keys.len(), 3);
}

#[test]
fn each_link_state_maps_to_one_state_with_a_reason() {
    let at = Instant::now();
    let cases = [
        (LinkState::Asleep, "asleep"),
        (LinkState::Maintenance, "maint"),
        (LinkState::NotInstalled, "no-ttop"),
        (LinkState::Incompatible { probe: 9 }, "no-ttop"),
        (LinkState::Unreachable, "unreachable"),
        (LinkState::Retrying { attempt: 1, at }, "unreachable"),
        (LinkState::Connecting, "unreachable"),
        (LinkState::Live, "unreachable"),
    ];
    for (link, want) in cases {
        let v = json(&line(link.clone(), None));
        assert_eq!(v["state"], want, "{link:?}");
        assert!(
            v["error"].as_str().is_some_and(|e| !e.is_empty()),
            "{link:?}"
        );
        assert!(v.get("snapshot").is_none());
    }
}

#[test]
fn a_closed_link_reports_the_last_line_ssh_printed() {
    let at = Instant::now();
    let l = line(
        LinkState::Retrying { attempt: 1, at },
        Some("banner\nssh: connect to host nas port 22: Connection timed out\n"),
    );
    assert_eq!(
        l.error.as_deref(),
        Some("ssh: connect to host nas port 22: Connection timed out")
    );
    let maint = line(LinkState::Maintenance, None);
    assert!(maint.error.is_some_and(|e| e.contains("disk swap")));
}

#[test]
fn only_unreachable_machines_fail_the_run() {
    let ok = [
        line(LinkState::Asleep, None),
        line(LinkState::NotInstalled, None),
    ];
    assert_eq!(super::exit_code(&ok), std::process::ExitCode::SUCCESS);
    let bad = [line(LinkState::Connecting, None)];
    assert_eq!(super::exit_code(&bad), std::process::ExitCode::from(1));
}

#[test]
fn machines_filter_by_name_or_alias_and_default_to_this_machine() {
    let cfg = Config::default();
    let mut web = seed("web");
    web.alias = Some("w".into());
    let opts = Options {
        machines: Some(vec!["w".into(), "nas".into()]),
        ..Options::default()
    };
    let kept: Vec<String> = chosen(vec![seed("nas"), web, seed("db")], (&cfg, &opts))
        .into_iter()
        .map(|h| h.name)
        .collect();
    assert_eq!(kept, vec!["nas", "web"]);
    let alone = chosen(Vec::new(), (&cfg, &Options::default()));
    assert_eq!(alone.len(), 1);
    assert_eq!(alone[0].ssh, None);
}

#[test]
fn options_parse() {
    let args = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
    let o = parse(&args("--machines a,b --full --config=/c.toml")).expect("parses");
    assert_eq!(o.machines, Some(vec!["a".to_string(), "b".to_string()]));
    assert!(o.full);
    assert_eq!(o.config.as_deref(), Some(std::path::Path::new("/c.toml")));
    assert!(parse(&args("--machines")).is_err());
    assert!(parse(&args("--machines= ,")).is_err());
    assert!(parse(&args("--nope")).is_err());
    assert_eq!(parse(&[]).expect("parses"), Options::default());
}

#[test]
fn the_first_complete_snapshot_is_the_second_at_the_asked_tier() {
    assert!(!complete(1, (Tier::Summary, Tier::Summary)));
    assert!(complete(2, (Tier::Summary, Tier::Summary)));
    assert!(!complete(1, (Tier::Full, Tier::Full)));
    assert!(!complete(2, (Tier::Summary, Tier::Full)));
    assert!(complete(2, (Tier::Full, Tier::Full)));
}
