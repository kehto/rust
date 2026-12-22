use std::collections::BTreeSet;

use super::{MockRouteContext, MockService, Value, bytes, increment, items, json, options, text};
use crate::store::strings;
use base64::{Engine as _, engine::general_purpose::STANDARD};

fn dimension(value: &Value) -> Option<usize> {
    value
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| *n > 0)
}

fn size(d: &Value) -> Option<(usize, usize)> {
    Some((dimension(&d["width"])?, dimension(&d["height"])?))
}

fn framebuffer(state: &Value, id: &str) -> Vec<u8> {
    STANDARD
        .decode(text(&state["framebuffers"][id]))
        .expect("fixture RGB buffer")
}

pub(super) fn configure(state: &mut Value, settings: &Value) {
    let Some(displays) = settings["displays"].as_array() else {
        return;
    };
    state["displays"] = json!([]);
    state["framebuffers"] = json!({});
    for d in displays {
        let Some((w, h)) = size(d) else {
            continue;
        };
        let Some(len) = w.checked_mul(h).and_then(|n| n.checked_mul(3)) else {
            continue;
        };
        let Some(id) = d["id"].as_str() else {
            continue;
        };
        if state["framebuffers"].get(id).is_some()
            || !matches!(text(&d["type"]), "eink" | "led-matrix" | "lcd" | "other")
        {
            continue;
        }
        let descriptor = json!({"id":id,"width":w,"height":h,"type":d["type"]});
        state["displays"]
            .as_array_mut()
            .expect("display list")
            .push(descriptor);
        state["framebuffers"][id] = json!(STANDARD.encode(vec![0; len]));
    }
}

fn lookup(state: &Value, id: &str) -> Option<(usize, usize)> {
    size(items(&state["displays"]).iter().find(|d| d["id"] == id)?)
}

fn apply(state: &mut Value, msg: &Value, settings: &Value) -> Result<(), &'static str> {
    let id = text(&msg["displayId"]);
    let (w, h) = lookup(state, id).ok_or("not-found")?;
    for (field, reason) in [("unavailable", "unavailable"), ("denied", "denied")] {
        if strings(&settings[field]).any(|name| name == id) {
            return Err(reason);
        }
    }
    let pixels = items(&msg["pixels"]);
    if pixels.is_empty() {
        return Err("invalid-pixel");
    }
    if pixels.len() as u64
        > settings["maxBatchPixels"]
            .as_u64()
            .unwrap_or((w * h) as u64)
    {
        return Err("too-large");
    }
    // Work on a private framebuffer so a late invalid pixel aborts the whole batch.
    let mut buffer = framebuffer(state, id);
    let mut seen = BTreeSet::new();
    for pixel in pixels {
        let coordinate = |v: &Value, limit: usize| {
            v.as_u64()
                .filter(|n| *n < limit as u64)
                .ok_or("invalid-pixel")
                .map(|n| n as usize)
        };
        let x = coordinate(&pixel["x"], w)?;
        let y = coordinate(&pixel["y"], h)?;
        let offset = (y * w + x) * 3;
        if !seen.insert(offset) || items(&pixel["bytes"]).len() != 3 {
            return Err("invalid-pixel");
        }
        let rgb = bytes(&pixel["bytes"]).ok_or("invalid-pixel")?;
        buffer[offset..offset + 3].copy_from_slice(&rgb);
    }
    state["framebuffers"][id] = json!(STANDARD.encode(buffer));
    increment(&mut state["batches"][id]);
    Ok(())
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    if c.route == "display.list" {
        return c.reply(json!({"displays":state["displays"]}));
    }
    match apply(state, c.message, options(c.options, "display")) {
        Ok(()) => c.reply(json!({})),
        Err(reason) => c.fail(reason),
    }
}

impl MockService {
    /// Read one logical RGB pixel, or return `None` for an unknown display or position.
    pub fn display_pixel_at(&self, display_id: &str, x: usize, y: usize) -> Option<[u8; 3]> {
        if self.domain() != "display" {
            return None;
        }
        let e = self.mock.lock();
        let (w, h) = lookup(&e.data, display_id)?;
        if x >= w || y >= h {
            return None;
        }
        let buffer = framebuffer(&e.data, display_id);
        let i = (y * w + x) * 3;
        Some([buffer[i], buffer[i + 1], buffer[i + 2]])
    }
}
