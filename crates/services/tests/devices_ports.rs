//! NAP-SERIAL and NAP-BLE input and authorization boundaries.

use kehto_runtime::ServiceHandler;
use kehto_services::{
    BleServiceOptions, SerialServiceOptions, create_ble_service, create_serial_service,
};
use serde_json::{Value, json};

fn request(service: &mut dyn ServiceHandler, input: &Value) -> Vec<Value> {
    let mut replies = Vec::new();
    service.handle_message("one", input, &mut |m| replies.push(m));
    replies
}

#[test]
fn unavailable_operations_and_unknown_types_match_the_web_services() {
    let mut serial = create_serial_service(SerialServiceOptions::default());
    let mut ble = create_ble_service(BleServiceOptions::default());
    let services: [(&mut dyn ServiceHandler, &[&str]); 2] = [
        (&mut serial, &["open", "write", "close"]),
        (
            &mut ble,
            &[
                "open",
                "services",
                "read",
                "write",
                "subscribe",
                "unsubscribe",
                "close",
            ],
        ),
    ];
    for (handler, operations) in services {
        let domain = handler.descriptor().name;
        assert_eq!(handler.descriptor().version, "1.0.0");
        for operation in operations {
            let kind = format!("{domain}.{operation}");
            let output = request(handler, &json!({"type":kind,"id":"a"}));
            assert_eq!(
                output,
                [
                    json!({"type":format!("{kind}.result"),"error":format!("{kind} unavailable"),"id":"a"})
                ]
            );
        }
        for kind in [
            format!("{domain}.event"),
            format!("{domain}.open.result"),
            "future.open".into(),
            "missing".into(),
        ] {
            assert!(request(handler, &json!({"type":kind,"id":"a"})).is_empty());
        }
    }
}

fn rejected(service: &mut dyn ServiceHandler, input: Value, error: &str) {
    let kind = format!("{}.open", service.descriptor().name);
    let output = request(service, &json!({"type":kind,"id":"failed","request":input}));
    assert_eq!(
        output,
        [json!({"type":format!("{kind}.result"),"id":"failed","error":error})]
    );
}

#[test]
fn serial_input_is_checked_before_device_selection() {
    let mut service = create_serial_service(SerialServiceOptions {
        select: Some(Box::new(|_, _, _| panic!("missing approval"))),
        open: Some(Box::new(|_, _| panic!("missing approval"))),
        close: Some(Box::new(|_, _, _| Ok(()))),
        ..Default::default()
    });
    for input in [
        json!({}),
        json!({"options":{"baudRate":0}}),
        json!({"options":{"baudRate":500,"parity":"space"}}),
        json!({"options":{"baudRate":9007199254740992u64}}),
        json!({"options":{"baudRate":9600,"dataBits":10}}),
        json!({"options":{"baudRate":9600,"stopBits":0}}),
        json!({"options":{"baudRate":9600,"bufferSize":9007199254740992u64}}),
        json!({"options":{"baudRate":9600},"filters":[{"usbVendorId":-1}]}),
        json!({"options":{"baudRate":9600},"label":"🚀".repeat(129)}),
        json!({"options":{"baudRate":9600},"label":null}),
    ] {
        rejected(&mut service, input, "invalid data");
    }
    let missing = request(
        &mut service,
        &json!({"type":"serial.close","id":"close","sessionId":"unbound"}),
    );
    assert_eq!(missing[0]["error"], "session not found");
    rejected(
        &mut service,
        json!({"options":{"baudRate":9600,"dataBits":7,"stopBits":2,"parity":"even","flowControl":"hardware"},
        "filters":[{"bluetoothServiceClassId":"serial_port"},{"bluetoothServiceClassId":4353}]}),
        "approval unavailable",
    );
}

#[test]
fn bluetooth_accept_all_excludes_both_filter_lists_and_names_cannot_inject_scopes() {
    let mut service = create_ble_service(BleServiceOptions {
        select: Some(Box::new(|_, _, _| panic!("missing approval"))),
        open: Some(Box::new(|_, _| panic!("missing approval"))),
        close: Some(Box::new(|_, _, _| Ok(()))),
        ..Default::default()
    });
    for input in [
        json!({}),
        json!({"filters":[]}),
        json!({"acceptAllDevices":true,"filters":[]}),
        json!({"acceptAllDevices":true,"exclusionFilters":[]}),
        json!({"filters":[{"services":["a:characteristic:b"]}]}),
        json!({"acceptAllDevices":true,"optionalServices":[""]}),
        json!({"filters":[{"manufacturerData":[{"companyIdentifier":1,"mask":[256]}]}]}),
        json!({"filters":[{"serviceData":[{"service":-1}]}]}),
        json!({"filters":[{"namePrefix":"x".repeat(257)}]}),
        json!({"filters":[{}],"exclusionFilters":[{"services":[true]}]}),
    ] {
        rejected(&mut service, input, "invalid data");
    }
    for input in [
        json!({"acceptAllDevices":true,"optionalServices":["battery_service"]}),
        json!({"filters":[{"services":[6159],"manufacturerData":[{"companyIdentifier":1,"dataPrefix":[5],"mask":[255]}],
            "serviceData":[{"service":6159,"dataPrefix":[0],"mask":[255]}]}],"exclusionFilters":[{"name":"unwanted"}]}),
    ] {
        rejected(&mut service, input, "approval unavailable");
    }
}
