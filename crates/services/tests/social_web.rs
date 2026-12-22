//! Replay stateful request sequences from the built kehto/web service handlers.
//! Adapter traces in this same fixture run in social_dm{,_ndr,_cordn}.rs.
use kehto_runtime::ServiceHandler;
use kehto_services::*;
use serde_json::Value;

const TARGET: &str = "nip5d:35129:aa:primary";

fn intent() -> IntentService {
    let note = IntentArchetypeSupport {
        contracts: vec![IntentContract {
            convention: "napplet:note/open".into(),
            params: vec!["event".into(), "relay".into()],
        }],
    };
    let entry = IntentCatalogEntry {
        id: TARGET.into(),
        title: Some("Notes".into()),
        archetypes: [("note".into(), note)].into(),
    };
    let mut options = CatalogIntentResolverOptions::new(
        move || Ok(vec![entry.clone()]),
        |accepted| {
            assert_eq!(accepted.delivery.sender, "catalog-source");
            Ok(())
        },
    );
    options.get_default_handler = Some(Box::new(|role| (role == "note").then(|| TARGET.into())));
    create_intent_service(IntentServiceOptions::new(
        create_catalog_intent_resolver(options),
        |w| (w == "w").then(|| "catalog-source".into()),
    ))
}

fn bookmarks() -> ListsService {
    create_lists_service(ListsServiceOptions {
        supported: Some(Box::new(|_| {
            Ok(vec![ListSupport {
                kind: 10003,
                name: "bookmarks".into(),
                addressable: false,
                supported_item_types: Some(vec![ListItemType::Event]),
                private_items: None,
            }])
        })),
        add: Some(Box::new(|_, items, _, _| ListMutationResult {
            ok: true,
            event_id: Some("add-event".into()),
            added: Some(items.len()),
            ..Default::default()
        })),
        remove: Some(Box::new(|_, items, _, _| ListMutationResult {
            ok: true,
            event_id: Some("remove-event".into()),
            removed: Some(items.len()),
            ..Default::default()
        })),
        ..Default::default()
    })
}

fn service(name: &str) -> Box<dyn ServiceHandler> {
    match name {
        "intent" => Box::new(intent()),
        "common" => Box::new(create_common_service(Default::default())),
        "unavailableLists" => Box::new(create_lists_service(Default::default())),
        "lists" => Box::new(bookmarks()),
        "link" => Box::new(create_link_service(LinkServiceOptions {
            allowed_protocols: vec!["https:".into(), "nostr:".into(), "javascript:".into()],
            open: Some(Box::new(|context| match context.url.scheme() {
                "https" => LinkOpenResult::Opened,
                _ => LinkOpenResult::Denied,
            })),
            ..Default::default()
        })),
        _ => panic!("missing service for {name}"),
    }
}

#[test]
fn public_wire_sequences_match_the_web_services() {
    let fixture: Value = serde_json::from_str(include_str!("social-web.json")).unwrap();
    let traces = fixture["wire"].as_object().unwrap();
    assert_eq!(traces.len(), 5);
    for (name, trace) in traces {
        let mut handler = service(name);
        let cases = trace.as_array().unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let input = &case["request"];
            let mut replies = Vec::new();
            handler.handle_message("w", input, &mut |m| replies.push(m));
            assert_eq!(Value::Array(replies), case["replies"], "{name}, {input}");
        }
    }
}
