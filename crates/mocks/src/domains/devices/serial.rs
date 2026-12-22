use super::{
    MockRouteContext, MockService, Value, bytes, create_session, disconnect, items, json, options,
    text,
};

/// Uppercase ASCII letters in a serial write while preserving every other byte.
///
/// ```
/// use kehto_mocks::mock_serial_echo;
/// assert_eq!(mock_serial_echo(b"ok\xff"), b"OK\xff");
/// ```
pub fn mock_serial_echo(bytes: &[u8]) -> Vec<u8> {
    bytes.to_ascii_uppercase()
}

fn is_request(request: &Value) -> bool {
    let config = &request["options"];
    config["baudRate"].is_u64()
        && config.get("bufferSize").is_none_or(Value::is_u64)
        && config
            .get("dataBits")
            .is_none_or(|n| matches!(n.as_u64(), Some(7 | 8)))
        && config
            .get("stopBits")
            .is_none_or(|n| matches!(n.as_u64(), Some(1 | 2)))
        && config
            .get("parity")
            .is_none_or(|s| matches!(text(s), "none" | "even" | "odd"))
        && config
            .get("flowControl")
            .is_none_or(|s| matches!(text(s), "none" | "hardware"))
        && request.get("label").is_none_or(Value::is_string)
        && request.get("filters").is_none_or(Value::is_array)
}

fn matches_port(port: &Value, filter: &Value) -> bool {
    filter.is_object()
        && filter.get("bluetoothServiceClassId").is_none()
        && ["usbVendorId", "usbProductId"]
            .iter()
            .all(|key| filter.get(key).is_none_or(|v| v == &port[key]))
}

pub(super) fn open(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let request = &c.message["request"];
    if !is_request(request) {
        return c.fail("open failed");
    }
    let filters = items(&request["filters"]);
    let Some(port) = items(&state["ports"])
        .iter()
        .find(|p| filters.is_empty() || filters.iter().any(|f| matches_port(p, f)))
    else {
        return c.fail("port unavailable");
    };
    let mut info = json!({});
    for key in ["usbVendorId", "usbProductId", "displayName"] {
        if let Some(value) = port.get(key) {
            info[key] = value.clone();
        }
    }
    let record = json!({"port":port,"options":request["options"]});
    let id = create_session(c, state, "serial", record);
    c.reply(json!({"session":{"id":id,"state":"open","info":info}}));
}

fn data_event(id: &str, data: &[u8]) -> Value {
    json!({"type":"serial.event","event":{"type":"data","sessionId":id,"data":data}})
}

pub(super) fn write(c: &mut MockRouteContext<'_>, record: &mut Value) {
    let Some(data) = bytes(&c.message["data"]) else {
        return c.fail("invalid data");
    };
    record["writes"]
        .as_array_mut()
        .expect("serial write log")
        .push(json!(data));
    c.reply(json!({}));
    if options(c.options, "serial")["echo"] != false {
        let echoed = c.options.serial_echo.unwrap_or(mock_serial_echo)(&data);
        if !echoed.is_empty() {
            c.push(data_event(text(&record["id"]), &echoed));
        }
    }
}

impl MockService {
    /// Deliver bytes from the device to an open serial session's owner.
    pub fn serial_receive(&self, session_id: &str, data: &[u8]) -> bool {
        if self.domain() != "serial" {
            return false;
        }
        let e = self.mock.lock();
        let record = &e.data["sessions"][session_id];
        record["state"] == "open"
            && e.mailbox
                .push(text(&record["windowId"]), data_event(session_id, data))
    }
    /// Close an open serial session and notify its owner exactly once.
    pub fn serial_disconnect(&self, session_id: &str, reason: Option<&str>) -> bool {
        disconnect(self, "serial", session_id, reason)
    }
}
