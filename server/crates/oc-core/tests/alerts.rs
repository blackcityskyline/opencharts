//! Golden cases for `oc_core::alerts`, shared with
//! `src/__tests__/line-alerts.test.ts` through `server/fixtures`.

use std::collections::HashMap;

use oc_core::alerts::{detect_crossings, line_price_at, DrawingLine};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fixture {
    line_price: Vec<LinePriceCase>,
    crossings: Vec<CrossingCase>,
}

#[derive(Deserialize)]
struct LinePriceCase {
    name: String,
    drawing: DrawingLine,
    time: f64,
    price: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CrossingCase {
    name: String,
    drawings: Vec<DrawingLine>,
    prev_mid: f64,
    mid: f64,
    now: i64,
    fired_at: HashMap<String, i64>,
    expect: Vec<String>,
}

fn fixture() -> Fixture {
    serde_json::from_str(include_str!("../../../fixtures/line-alerts.json"))
        .expect("fixture parses")
}

#[test]
fn line_price_matches_the_browser() {
    for case in fixture().line_price {
        assert_eq!(
            line_price_at(&case.drawing, case.time),
            case.price,
            "{}",
            case.name
        );
    }
}

#[test]
fn crossings_match_the_browser() {
    for case in fixture().crossings {
        let mut fired_at = case.fired_at.clone();
        let fired: Vec<String> = detect_crossings(
            &case.drawings,
            case.prev_mid,
            case.mid,
            case.now,
            &mut fired_at,
        )
        .into_iter()
        .map(|drawing| drawing.id.clone())
        .collect();
        assert_eq!(fired, case.expect, "{}", case.name);
    }
}

#[test]
fn a_fired_drawing_is_remembered_for_the_cooldown() {
    let line = DrawingLine {
        id: "h1".to_owned(),
        kind: "horizontal".to_owned(),
        price: 1.2,
        price2: None,
        time: None,
        time2: None,
        time3: None,
        price3: None,
        alert_enabled: true,
        alert_message: None,
        alert_condition: None,
    };
    let mut fired_at = HashMap::new();

    assert_eq!(
        detect_crossings(
            std::slice::from_ref(&line),
            1.19,
            1.21,
            2_000,
            &mut fired_at
        )
        .len(),
        1
    );
    assert_eq!(fired_at.get("h1"), Some(&2_000));
    assert!(detect_crossings(
        std::slice::from_ref(&line),
        1.19,
        1.21,
        2_029,
        &mut fired_at
    )
    .is_empty());
    assert_eq!(
        detect_crossings(&[line], 1.19, 1.21, 2_030, &mut fired_at).len(),
        1
    );
}

#[test]
fn channel_bounds_use_the_rendered_vertical_offset() {
    let channel = serde_json::from_value::<DrawingLine>(serde_json::json!({
        "id": "off",
        "type": "channel",
        "price": 1.0,
        "price2": 2.0,
        "time": 1_000,
        "time2": 3_000,
        "time3": 2_000,
        "price3": 1.4,
        "alertEnabled": true,
        "alertCondition": "leave"
    }))
    .expect("channel");
    let (low, high) = oc_core::alerts::geometry_bounds(&channel, 2_000.0).expect("bounds");
    assert!((low - 1.5).abs() < 1e-12, "low {low}");
    assert!((high - 1.9).abs() < 1e-12, "high {high}");
}
