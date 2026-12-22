//! NIP-89 parsing and template expansion checked against @kehto/nip/89.

use kehto_nip::{
    HANDLER_INFORMATION_KIND, HANDLER_PLATFORMS, HANDLER_RECOMMENDATION_KIND, HandlerEntityValues,
    HandlerPlatform, build_handler_url, handles_kind, parse_handler_information,
    parse_handler_recommendation,
};
use serde_json::{Value, from_value, json};

fn vectors() -> Value {
    let vectors: Value = serde_json::from_str(include_str!("auxiliary.json")).unwrap();
    vectors["nip89"].clone()
}

#[test]
fn handler_metadata_kinds_and_platforms_match_web() {
    let data = vectors();
    assert_eq!(json!(HANDLER_PLATFORMS), data["platforms"]);
    assert_eq!(
        json!(HANDLER_PLATFORMS.map(HandlerPlatform::as_str)),
        data["platforms"]
    );
    assert_eq!(HANDLER_INFORMATION_KIND, data["infoKind"]);
    for case in data["announcements"].as_array().unwrap() {
        let event = from_value(case["input"].clone()).unwrap();
        let info = parse_handler_information(&event);
        assert_eq!(json!(info), case["parsed"]);
        assert_eq!(handles_kind(&info, 1_u16), case["handlesNote"]);
    }
}

#[test]
fn recommendation_coordinates_and_hints_match_web() {
    let data = vectors();
    assert_eq!(HANDLER_RECOMMENDATION_KIND, data["recommendationKind"]);
    for case in data["recommendations"].as_array().unwrap() {
        let event = from_value(case["input"].clone()).unwrap();
        assert_eq!(json!(parse_handler_recommendation(&event)), case["parsed"]);
    }
}

#[test]
fn targets_and_raw_templates_share_the_same_expansion_rules() {
    let data = vectors();
    for case in data["templates"].as_array().unwrap() {
        let values = from_value(case["values"].clone()).unwrap();
        let url = build_handler_url(case["target"].as_str().unwrap(), &values);
        assert_eq!(url.as_deref(), case["url"].as_str());
    }
    let announcement = from_value(data["announcements"][0]["input"].clone()).unwrap();
    let info = parse_handler_information(&announcement);
    let target = &info.platforms[&HandlerPlatform::Web][0];
    let values = HandlerEntityValues {
        bech32: Some("nevent1abc".into()),
        raw: None,
    };
    assert_eq!(
        build_handler_url(target, &values).unwrap(),
        "https://app.example/e/nevent1abc"
    );
}
