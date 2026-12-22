use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};

use indexmap::IndexMap;

use crate::grants::validate_grant;
use crate::{
    PermissionError, PermissionGrant, PermissionLifetime, PermissionLimits,
    PermissionPolicyOptions, PermissionState, permission_limits, permission_rule_subject,
};

/// An admitted decision and its impact on existing sessions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PermissionAdmitResult {
    /// Updated grants in insertion order.
    pub state: PermissionState,
    /// Session grants displaced by this decision, in eviction order.
    pub evicted: Vec<PermissionGrant>,
}

#[derive(Default)]
struct Holder {
    count: usize,
    sessions: VecDeque<usize>,
}

impl Holder {
    // Every heap entry has a next eviction. Reverse puts the oldest at the
    // head when multiple holders have the same total grant count.
    fn queued(mut self) -> Option<(usize, Reverse<usize>, VecDeque<usize>)> {
        let index = self.sessions.pop_front()?;
        Some((self.count, Reverse(index), self.sessions))
    }
}

// Evict the oldest eligible session belonging to this subject until the
// decision fits its share. For global overflow, the largest holder loses
// a session first. Equal-sized holders are ordered by oldest eligible grant.
fn eviction_order(
    kept: &[&PermissionGrant],
    subject: Option<&str>,
    incoming: usize,
    limits: PermissionLimits,
    keep: &[String],
) -> Result<Vec<usize>, PermissionError> {
    let overflow = PermissionError::GrantLimitExceeded;
    let pinned: HashSet<_> = keep.iter().collect();
    let mut holders: HashMap<String, Holder> = HashMap::new();
    for (index, grant) in kept.iter().enumerate() {
        let owner = permission_rule_subject(&grant.principal);
        let holder = holders.entry(owner).or_default();
        holder.count += 1;
        if grant.lifetime == PermissionLifetime::Session && !pinned.contains(&grant.id) {
            holder.sessions.push_back(index);
        }
    }

    let mut evict = Vec::new();
    if let Some(holder) = subject.and_then(|owner| holders.get_mut(owner)) {
        while holder.count + incoming > limits.max_grants_per_principal {
            evict.push(holder.sessions.pop_front().ok_or(overflow)?);
            holder.count -= 1;
        }
    }

    let mut queue: BinaryHeap<_> = holders.into_values().filter_map(Holder::queued).collect();
    while kept.len() - evict.len() + incoming > limits.max_grants {
        let (count, Reverse(index), sessions) = queue.pop().ok_or(overflow)?;
        evict.push(index);
        let holder = Holder {
            count: count - 1,
            sessions,
        };
        queue.extend(holder.queued());
    }
    Ok(evict)
}

/// Admit one napplet's grants subject to the host's per-napplet and global limits.
///
/// Only unpinned session grants can be evicted. Pass any IDs relied on by the
/// same decision in `keep`. The input state remains intact if admission fails.
pub fn admit_permission_grants(
    state: &PermissionState,
    grants: &[PermissionGrant],
    options: &PermissionPolicyOptions,
    keep: &[String],
) -> Result<PermissionAdmitResult, PermissionError> {
    let limits = permission_limits(options)?;
    let subject = grants
        .first()
        .map(|g| permission_rule_subject(&g.principal));
    if grants
        .iter()
        .skip(1)
        .any(|g| Some(permission_rule_subject(&g.principal)) != subject)
    {
        return Err(PermissionError::MixedPrincipals);
    }
    if grants.len() > limits.max_grants_per_principal {
        return Err(PermissionError::GrantLimitExceeded);
    }

    // Replacing an ID removes its old row before capacity accounting. A
    // repeated approval moves that ID to the end of the insertion order.
    let mut incoming = IndexMap::new();
    for grant in grants {
        let entry = validate_grant(grant, options)?;
        incoming.shift_remove(&grant.id);
        incoming.insert(&grant.id, entry);
    }
    let kept: Vec<_> = state
        .grants()
        .iter()
        .filter(|g| !incoming.contains_key(&g.id))
        .collect();
    let order = eviction_order(&kept, subject.as_deref(), grants.len(), limits, keep)?;
    let evicted = order.iter().map(|&index| kept[index].clone()).collect();
    let displaced: HashSet<_> = order.into_iter().collect();
    let retained = kept
        .into_iter()
        .enumerate()
        .filter(|(index, _)| !displaced.contains(index))
        .map(|(_, grant)| grant.clone());
    let state = PermissionState::snapshot(retained.chain(incoming.into_values()).collect());
    Ok(PermissionAdmitResult { state, evicted })
}
