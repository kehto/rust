use crate::{SessionRegistry, SessionToken};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub(super) struct Endpoint {
    pub id: String,
    pub owner: SessionToken,
}

pub(super) struct Endpoints {
    by_window: HashMap<String, Arc<Endpoint>>,
    by_id: HashMap<String, Arc<Endpoint>>,
    issued: HashSet<[u8; 16]>,
    pub source: Box<dyn FnMut() -> Option<[u8; 16]> + Send>,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            by_window: HashMap::new(),
            by_id: HashMap::new(),
            issued: HashSet::new(),
            source: Box::new(|| {
                let mut bytes = [0; 16];
                getrandom::fill(&mut bytes).ok().map(|()| bytes)
            }),
        }
    }
}

impl Endpoints {
    // Match the web runtime's bounded retry policy. Keep channel IDs in the
    // same reservation set so a stale close can never affect another channel.
    pub fn mint(&mut self) -> Option<String> {
        for _ in 0..4 {
            let bytes = (self.source)()?;
            if self.issued.insert(bytes) {
                return Some(format!("{:032x}", u128::from_be_bytes(bytes)));
            }
        }
        None
    }

    pub fn assign(&mut self, window: &str, sessions: &SessionRegistry) -> Option<Arc<Endpoint>> {
        let token = sessions.token(window)?;
        if let Some(endpoint) = self.by_window.get(window) {
            // Callers of the standalone router must retire a replaced window.
            // Fail closed until then, even when the new manifest is identical.
            return (endpoint.owner == token).then(|| Arc::clone(endpoint));
        }
        let endpoint = Arc::new(Endpoint {
            id: self.mint()?,
            owner: token,
        });
        self.by_id
            .insert(endpoint.id.clone(), Arc::clone(&endpoint));
        self.by_window
            .insert(window.to_owned(), Arc::clone(&endpoint));
        Some(endpoint)
    }

    pub fn resolve(&self, id: &str, sessions: &SessionRegistry) -> Option<Arc<Endpoint>> {
        self.by_id
            .get(id)
            .filter(|endpoint| sessions.is_current(&endpoint.owner))
            .cloned()
    }

    pub fn retire(&mut self, window: &str) {
        if let Some(endpoint) = self.by_window.remove(window) {
            self.by_id.remove(&endpoint.id);
        }
    }

    pub fn clear(&mut self) {
        self.by_window.clear();
        self.by_id.clear();
        self.issued.clear();
    }
}
