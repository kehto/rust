//! NAP-BLE at napplet/naps#62, b46b8691. Input permits assigned names or
//! numbers. Public results use canonical lowercase UUIDs exclusively.

use super::ports::{DeviceState, MAX_DEVICE_BYTES, valid_label};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// GATT input UUID. Assigned names and numbers are resolved by the backend.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum BleUuid {
    /// 16-bit or 32-bit assigned number.
    Number(u32),
    /// Assigned name or canonical UUID.
    Text(String),
}

impl BleUuid {
    pub(super) fn valid(&self) -> bool {
        match self {
            Self::Number(_) => true,
            // A name cannot inject extra fields into the exact resource key.
            Self::Text(s) => {
                (1..=128).contains(&s.len())
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
            }
        }
    }

    fn key(&self) -> String {
        match self {
            Self::Number(n) => n.to_string(),
            Self::Text(s) => s.clone(),
        }
    }

    fn matches(&self, value: Uuid) -> bool {
        match self {
            Self::Number(n) => {
                value.as_u128() == ((*n as u128) << 96) | 0x0000_1000_8000_0080_5f9b_34fb
            }
            Self::Text(s) => match Uuid::parse_str(s) {
                Ok(uuid) => uuid == value,
                // The selected backend owns resolution of assigned names.
                Err(_) => true,
            },
        }
    }
}

/// Manufacturer-specific match requested in the chooser.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BleManufacturerDataFilter {
    /// Assigned company identifier.
    pub company_identifier: u32,
    /// Optional manufacturer prefix.
    pub data_prefix: Option<Vec<u8>>,
    /// Optional bit mask.
    pub mask: Option<Vec<u8>>,
}

/// Service-specific match requested in the chooser.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BleServiceDataFilter {
    /// Advertised service.
    pub service: BleUuid,
    /// Optional service data prefix.
    pub data_prefix: Option<Vec<u8>>,
    /// Optional bit mask.
    pub mask: Option<Vec<u8>>,
}

/// Bluetooth discovery constraints. The host can add stricter policy.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BleDeviceFilter {
    /// Required services.
    pub services: Option<Vec<BleUuid>>,
    /// Exact display name.
    pub name: Option<String>,
    /// Display name prefix.
    pub name_prefix: Option<String>,
    /// Manufacturer-specific filters.
    pub manufacturer_data: Option<Vec<BleManufacturerDataFilter>>,
    /// Service-specific filters.
    pub service_data: Option<Vec<BleServiceDataFilter>>,
}

fn bounded(value: &Option<Vec<u8>>) -> bool {
    value
        .as_ref()
        .is_none_or(|bytes| bytes.len() <= MAX_DEVICE_BYTES)
}

impl BleDeviceFilter {
    fn valid(&self) -> bool {
        valid_label(&self.name)
            && valid_label(&self.name_prefix)
            && self.services.iter().flatten().all(BleUuid::valid)
            && self
                .manufacturer_data
                .iter()
                .flatten()
                .all(|data| bounded(&data.data_prefix) && bounded(&data.mask))
            && self.service_data.iter().flatten().all(|data| {
                data.service.valid() && bounded(&data.data_prefix) && bounded(&data.mask)
            })
    }
}

/// Validated chooser input. Approval takes place before host discovery.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BleOpenRequest {
    /// Optional positive filters. At least one is required for filtered discovery.
    pub filters: Option<Vec<BleDeviceFilter>>,
    /// Devices that must stay hidden.
    pub exclusion_filters: Option<Vec<BleDeviceFilter>>,
    /// Unfiltered discovery, incompatible with either filter list.
    #[serde(default)]
    pub accept_all_devices: bool,
    /// Extra services requested by the applet.
    pub optional_services: Option<Vec<BleUuid>>,
    /// Untrusted chooser explanation.
    pub label: Option<String>,
}

impl BleOpenRequest {
    pub(super) fn valid(&self) -> bool {
        if !valid_label(&self.label) || !self.optional_services.iter().flatten().all(BleUuid::valid)
        {
            return false;
        }
        if self.accept_all_devices {
            return self.filters.is_none() && self.exclusion_filters.is_none();
        }
        self.filters.as_ref().is_some_and(|filters| {
            !filters.is_empty() && filters.iter().all(BleDeviceFilter::valid)
        }) && self
            .exclusion_filters
            .iter()
            .flatten()
            .all(BleDeviceFilter::valid)
    }
}

/// A characteristic or descriptor in a particular service.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
pub struct BleAttribute {
    /// Parent GATT service.
    pub service: BleUuid,
    /// Target characteristic.
    pub characteristic: BleUuid,
    /// Descriptor, when the request targets one.
    pub descriptor: Option<BleUuid>,
}

impl BleAttribute {
    pub(super) fn valid(&self, notifications: bool) -> bool {
        self.service.valid()
            && self.characteristic.valid()
            && self
                .descriptor
                .as_ref()
                .is_none_or(|id| !notifications && id.valid())
    }

    pub(super) fn scope(&self, device: &str) -> String {
        let mut key = format!(
            "{device}:service:{}:characteristic:{}",
            self.service.key(),
            self.characteristic.key()
        );
        if let Some(descriptor) = &self.descriptor {
            key.push_str(":descriptor:");
            key.push_str(&descriptor.key());
        }
        key
    }

    pub(super) fn matches(&self, service: Uuid, characteristic: Uuid) -> bool {
        self.service.matches(service) && self.characteristic.matches(characteristic)
    }
}

/// How a native GATT transport should acknowledge this write.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BleWriteResponse {
    /// Request a response.
    WithResponse,
    /// Send without waiting for a response.
    WithoutResponse,
    /// Let the backend choose.
    Auto,
}

/// Options associated with a GATT write request.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct BleWriteOptions {
    /// Requested acknowledgement mode.
    pub response: Option<BleWriteResponse>,
}

/// Public device metadata. Never use a hardware address as the ID.
#[derive(Clone, Debug, Serialize)]
pub struct BleDeviceInfo {
    /// Runtime-scoped opaque ID.
    pub id: String,
    /// Optional display label.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Approved services only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub services: Option<Vec<Uuid>>,
}

/// A connection to one approved Bluetooth peripheral.
#[derive(Clone, Debug, Serialize)]
pub struct BleSession {
    /// Opaque public session ID.
    pub id: String,
    /// Current connection state.
    pub state: DeviceState,
    /// Redacted device metadata.
    pub device: BleDeviceInfo,
}

/// Properties of a granted GATT characteristic.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BleCharacteristicProperties {
    /// Supports GATT reads.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read: Option<bool>,
    /// Supports GATT writes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub write: Option<bool>,
    /// Supports writes without a response.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub write_without_response: Option<bool>,
    /// Supports notifications.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notify: Option<bool>,
    /// Supports indications.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indicate: Option<bool>,
}

/// One approved GATT characteristic.
#[derive(Clone, Debug, Serialize)]
pub struct BleCharacteristic {
    /// Canonical characteristic UUID.
    pub uuid: Uuid,
    /// Properties visible to this applet.
    pub properties: BleCharacteristicProperties,
}

/// One approved GATT service in the `ble.services` result.
#[derive(Clone, Debug, Serialize)]
pub struct BleService {
    /// Canonical service UUID.
    pub uuid: Uuid,
    /// Characteristics within the selected device grant.
    pub characteristics: Vec<BleCharacteristic>,
}
