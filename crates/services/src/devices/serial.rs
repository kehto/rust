//! NAP-SERIAL at napplet/naps#61, 0c6e88ab.

use super::ports::{
    Connection, DeviceClose, DeviceContext, DeviceOpen, DeviceSelector, DeviceState,
    DeviceWindowCleanup, MAX_DEVICE_BYTES, Peripheral, PeripheralService, bytes, parse,
    valid_label,
};
use super::session::{DeviceError, DeviceResult};
use kehto_runtime::ServiceRuntimeContext;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Serial parity requested by the applet.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SerialParity {
    /// No parity bit.
    None,
    /// Even parity.
    Even,
    /// Odd parity.
    Odd,
}

/// Native flow-control mode.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SerialFlowControl {
    /// No flow control.
    None,
    /// Hardware handshaking.
    Hardware,
}

/// Framing and port speed requested by the applet.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SerialOpenOptions {
    /// Positive safe integer, bits per second.
    pub baud_rate: u64,
    /// Seven or eight data bits.
    pub data_bits: Option<u8>,
    /// One or two stop bits.
    pub stop_bits: Option<u8>,
    /// Optional parity.
    pub parity: Option<SerialParity>,
    /// Requested buffer capacity in bytes.
    pub buffer_size: Option<u64>,
    /// Optional flow control.
    pub flow_control: Option<SerialFlowControl>,
}

/// Host-facing chooser filter. These fields do not grant any device access.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SerialPortFilter {
    /// USB vendor identifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usb_vendor_id: Option<u32>,
    /// USB product identifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usb_product_id: Option<u32>,
    /// Bluetooth service class by name or number.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bluetooth_service_class_id: Option<SerialServiceClass>,
}

/// Bluetooth service class in a serial chooser or redacted result.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum SerialServiceClass {
    /// Assigned identifier.
    Number(u32),
    /// Service class text.
    Name(String),
}

/// Parsed serial chooser request.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SerialOpenRequest {
    /// Optional hints to narrow the chooser.
    pub filters: Option<Vec<SerialPortFilter>>,
    /// Validated port framing and speed.
    pub options: SerialOpenOptions,
    /// Untrusted explanatory label.
    pub label: Option<String>,
}

/// Optional port metadata, with no fields for native paths or handles.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SerialPortInfo {
    /// Public device-class metadata.
    #[serde(flatten)]
    pub identifiers: SerialPortFilter,
    /// Redacted display text chosen by the host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

/// Public session returned by the host's serial opener.
#[derive(Clone, Debug, Serialize)]
pub struct SerialSession {
    /// Opaque ID unique to the live caller, independent of the private scope.
    pub id: String,
    /// Current port state.
    pub state: DeviceState,
    /// Optional redacted metadata.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub info: Option<SerialPortInfo>,
}

/// Context supplied to serial hooks. Call [`DeviceContext::emit_data`]
/// from the native reader after a successful open.
pub type SerialServiceContext = DeviceContext;

impl DeviceContext {
    /// Deliver one byte array to the owning serial applet. Returns false on
    /// revocation, after close, on another domain or when the queue is full.
    pub fn emit_data(&self, data: &[u8]) -> bool {
        self.domain == "serial"
            && data.len() <= MAX_DEVICE_BYTES
            && self.active()
            && self.events.emit(json!({"type":"data","data":data}))
    }
}

/// Write one complete frame to the native serial transport in call order.
pub type SerialWrite =
    Box<dyn FnMut(&str, &[u8], &SerialServiceContext) -> DeviceResult<()> + Send>;

/// Host callbacks. Supply `select`, `open` and `close` together. The service
/// separately approves the chooser and the selected private device scope.
#[derive(Default)]
pub struct SerialServiceOptions {
    /// Choose a scope like `serial:device:controller` without opening a port.
    pub select: Option<DeviceSelector<SerialOpenRequest>>,
    /// Open only the selected device specified by `context.device_scope`.
    pub open: Option<DeviceOpen<SerialOpenRequest, SerialSession>>,
    /// Ordered writes. The service validates and copies the input first.
    pub write: Option<SerialWrite>,
    /// Stop the native reader and close the port.
    pub close: Option<DeviceClose>,
    /// Optional cleanup when the window is destroyed.
    pub destroy_window: Option<DeviceWindowCleanup>,
}

/// Handler for the `serial` domain.
pub type SerialService = PeripheralService<SerialServiceOptions>;

/// Create an approval-gated serial service. Every window has independent
/// sessions, even when adapters use the same local ID for both windows.
///
/// ```
/// use kehto_services::{SerialServiceOptions, create_serial_service};
/// use kehto_runtime::ServiceHandler;
/// let serial = create_serial_service(SerialServiceOptions::default());
/// assert_eq!(serial.descriptor().name, "serial");
/// ```
pub fn create_serial_service(options: SerialServiceOptions) -> SerialService {
    PeripheralService::new(options)
}

impl Peripheral for SerialServiceOptions {
    type Request = SerialOpenRequest;
    const DOMAIN: &'static str = "serial";
    const DESCRIPTION: &'static str =
        "NAP-SERIAL reference handler for shell-mediated serial sessions";
    const EVENT: &'static str = "serial.event";

    fn supported(&self, action: &str) -> Option<bool> {
        Some(match action {
            "open" => self.open.is_some() && self.close.is_some(),
            "write" => self.write.is_some(),
            "close" => self.close.is_some(),
            _ => return None,
        })
    }

    fn parse(value: &Value) -> DeviceResult<Self::Request> {
        const MAX_SAFE_INT: u64 = (1 << 53) - 1;
        let request: SerialOpenRequest = parse(value)?;
        let options = &request.options;
        if !(1..=MAX_SAFE_INT).contains(&options.baud_rate)
            || !matches!(options.data_bits, None | Some(7 | 8))
            || !matches!(options.stop_bits, None | Some(1 | 2))
            || options.buffer_size.is_some_and(|n| n > MAX_SAFE_INT)
            || !valid_label(&request.label)
        {
            return Err(DeviceError::INVALID_DATA);
        }
        Ok(request)
    }

    fn select(&mut self) -> Option<&mut DeviceSelector<Self::Request>> {
        self.select.as_mut()
    }

    fn open(
        &mut self,
        request: &Self::Request,
        context: &DeviceContext,
    ) -> DeviceResult<(String, Value)> {
        let session = self.open.as_mut().ok_or(DeviceError::UNSUPPORTED)?(request, context)?;
        let public = json!(session);
        Ok((session.id, public))
    }

    fn operation(
        &mut self,
        message: &Value,
        id: &str,
        live: &mut Connection,
        runtime: &ServiceRuntimeContext,
    ) -> DeviceResult<Value> {
        let data = bytes(&message["data"])?;
        let ctx = live
            .context
            .operation(runtime, "serial.write", &live.context.device_scope)?;
        self.write.as_mut().ok_or(DeviceError::UNSUPPORTED)?(id, &data, &ctx)?;
        Ok(json!({}))
    }

    fn close(&mut self) -> Option<&mut DeviceClose> {
        self.close.as_mut()
    }

    fn cleanup(&mut self) -> Option<&mut DeviceWindowCleanup> {
        self.destroy_window.as_mut()
    }
}
