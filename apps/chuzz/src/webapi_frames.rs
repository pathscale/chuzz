//! Browsing contexts for `window.postMessage` between a page and its iframes.
//!
//! Each frame is a browsing context with a stable id. A parent names a child
//! context by its `<iframe>` node, so `iframe.contentWindow` and the frame's own
//! `window` agree, and the context outlives the documents the frame navigates
//! through. Messages carry the structured-clone wire and the sender's origin;
//! only frames of the same top-level page reach each other.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use serde_json::{Value as Json, json};

use super::{LIMIT, NEXT_ID, PROCESS, Realm, lock, storage};

const MAX_FRAME_QUEUE_MESSAGES: usize = 1024;
const MAX_FRAMES: usize = 4096;
const MAX_TRANSFERRED_PORTS: usize = 64;

/// The browsing context a realm runs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameSlot {
    pub context: u64,
    pub parent: Option<u64>,
}

impl FrameSlot {
    /// A new top-level browsing context.
    pub fn top() -> Self {
        Self {
            context: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            parent: None,
        }
    }

    /// The context of the `<iframe>` at `node` in `parent`, created on first use.
    pub fn child(parent: u64, node: u64) -> Self {
        Self {
            context: child_context(parent, node),
            parent: Some(parent),
        }
    }
}

struct FrameMessage {
    wire: Arc<str>,
    origin: Arc<str>,
    source: u64,
    ports: Vec<u64>,
    target_origin: Option<String>,
}

#[derive(Default)]
pub(super) struct FrameState {
    contexts: HashMap<u64, Context>,
    children: HashMap<(u64, u64), u64>,
}

struct Context {
    parent: Option<u64>,
    /// The `<iframe>` node in the parent document, for document order.
    node: Option<u64>,
    /// The frame's name, as `parent.frames[name]` finds it.
    name: Option<Arc<str>>,
    /// The realm of the document the frame shows now, and its public origin.
    realm: Option<(u64, Arc<str>)>,
    inbox: VecDeque<FrameMessage>,
}

impl FrameState {
    pub(super) fn has_unread(&self, slot: FrameSlot, realm_id: u64) -> bool {
        self.contexts.get(&slot.context).is_some_and(|entry| {
            entry.realm.as_ref().is_some_and(|(id, _)| *id == realm_id) && !entry.inbox.is_empty()
        })
    }

    fn top_of(&self, mut context: u64) -> u64 {
        // Parents are created before children, so the chain is finite; the
        // bound guards a corrupted map rather than a real page.
        for _ in 0..64 {
            match self.contexts.get(&context).and_then(|entry| entry.parent) {
                Some(parent) => context = parent,
                None => break,
            }
        }
        context
    }

    fn queued_bytes(&self) -> usize {
        self.contexts
            .values()
            .flat_map(|context| context.inbox.iter())
            .map(|message| message.wire.len())
            .fold(0usize, usize::saturating_add)
    }
}

fn child_context(parent: u64, node: u64) -> u64 {
    let mut process = lock(&PROCESS);
    let frames = &mut process.frames;
    if let Some(context) = frames.children.get(&(parent, node)) {
        return *context;
    }
    let context = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    if frames.contexts.len() < MAX_FRAMES {
        frames.children.insert((parent, node), context);
        frames.contexts.insert(
            context,
            Context {
                parent: Some(parent),
                node: Some(node),
                name: None,
                realm: None,
                inbox: VecDeque::new(),
            },
        );
    }
    context
}

/// Make `realm` the document of its frame. Messages queued for the frame's
/// previous document are dropped, as a navigation drops them.
pub(super) fn attach(realm: &Realm) {
    let Some(slot) = realm.frame else {
        return;
    };
    let mut guard = lock(&PROCESS);
    let process = &mut *guard;
    let (frames, ports) = (&mut process.frames, &mut process.ports.ports);
    if frames.contexts.len() >= MAX_FRAMES && !frames.contexts.contains_key(&slot.context) {
        return;
    }
    let entry = frames.contexts.entry(slot.context).or_insert(Context {
        parent: slot.parent,
        node: None,
        name: None,
        realm: None,
        inbox: VecDeque::new(),
    });
    let replacing = entry.realm.is_some();
    entry.realm = Some((realm.id, Arc::from(realm.public_origin.as_str())));
    if replacing {
        entry.inbox.clear();
    } else if !entry.inbox.is_empty() {
        let public_origin = realm.public_origin.as_str();
        entry.inbox.retain(|msg| {
            let keep = msg
                .target_origin
                .as_deref()
                .is_none_or(|wanted| wanted == public_origin);
            if keep {
                for id in &msg.ports {
                    if let Some(port) = ports.get_mut(id)
                        && port.owner == 0
                    {
                        port.owner = realm.id;
                        port.started = false;
                    }
                }
            }
            keep
        });
        let has_ready = !entry.inbox.is_empty();
        drop(guard);
        if has_ready {
            storage::mark_platform_ready(realm.id);
        }
    }
}

/// Detach `realm` from its frame. A top-level page takes its whole frame tree.
pub(super) fn detach(realm: &Realm) {
    let Some(slot) = realm.frame else {
        return;
    };
    let mut process = lock(&PROCESS);
    let frames = &mut process.frames;
    let current = frames
        .contexts
        .get(&slot.context)
        .is_some_and(|entry| entry.realm.as_ref().is_some_and(|(id, _)| *id == realm.id));
    if !current {
        return;
    }
    if slot.parent.is_some() {
        if let Some(entry) = frames.contexts.get_mut(&slot.context) {
            entry.realm = None;
            entry.inbox.clear();
        }
        return;
    }
    let doomed = frames
        .contexts
        .keys()
        .copied()
        .filter(|context| frames.top_of(*context) == slot.context)
        .collect::<Vec<_>>();
    for context in &doomed {
        frames.contexts.remove(context);
    }
    frames
        .children
        .retain(|(parent, _), child| !doomed.contains(parent) && !doomed.contains(child));
}

/// Record the name a frame's window starts with.
pub fn set_name(context: u64, name: &str) {
    let mut process = lock(&PROCESS);
    if let Some(entry) = process.frames.contexts.get_mut(&context) {
        entry.name = (!name.is_empty()).then(|| Arc::from(name));
    }
}

/// The child frames of `context`, in document order, when it is in the
/// caller's page.
pub(super) fn children(realm: &Realm, context: u64) -> Json {
    let Some(slot) = realm.frame else {
        return Json::Array(Vec::new());
    };
    let process = lock(&PROCESS);
    let frames = &process.frames;
    if frames.top_of(context) != frames.top_of(slot.context) {
        return Json::Array(Vec::new());
    }
    let mut children = frames
        .contexts
        .iter()
        .filter(|(_, entry)| entry.parent == Some(context))
        .map(|(id, entry)| (entry.node.unwrap_or(u64::MAX), *id, entry.name.clone()))
        .collect::<Vec<_>>();
    children.sort_unstable_by_key(|(node, id, _)| (*node, *id));
    Json::Array(
        children
            .into_iter()
            .map(|(_, id, name)| json!({ "context": id, "name": name.as_deref() }))
            .collect(),
    )
}

pub(super) fn info(realm: &Realm) -> Json {
    let Some(slot) = realm.frame else {
        return Json::Null;
    };
    let process = lock(&PROCESS);
    json!({
        "self": slot.context,
        "parent": slot.parent,
        "top": process.frames.top_of(slot.context),
    })
}

pub(super) fn child(realm: &Realm, node: u64, name: &str) -> Json {
    match realm.frame {
        Some(slot) => {
            let child = FrameSlot::child(slot.context, node);
            if !name.is_empty() {
                set_name(child.context, name);
            }
            json!(child.context)
        }
        None => Json::Null,
    }
}

/// Queue a message for `target` when its document's origin matches
/// `target_origin`. A mismatch drops the message silently, as browsers do.
pub(super) fn post(
    realm: &Realm,
    target: u64,
    wire: String,
    target_origin: &str,
    transfer: &[u64],
) -> Result<(), String> {
    let Some(slot) = realm.frame else {
        return Ok(());
    };
    if wire.len() > LIMIT {
        return Err("structured clone exceeds the allocation limit".to_owned());
    }
    let ready = {
        let mut guard = lock(&PROCESS);
        let process = &mut *guard;
        let (frames, ports) = (&mut process.frames, &mut process.ports.ports);
        if frames.top_of(target) != frames.top_of(slot.context) {
            return Ok(());
        }
        if frames.queued_bytes().saturating_add(wire.len()) > LIMIT {
            return Err("aggregate frame message queue limit reached".to_owned());
        }
        let Some(entry) = frames.contexts.get_mut(&target) else {
            return Ok(());
        };
        let wanted = match target_origin {
            "*" => None,
            "/" => Some(realm.public_origin.clone()),
            other => Some(
                url::Url::parse(other)
                    .map_err(|_| format!("SyntaxError: Invalid target origin '{other}'"))?
                    .origin()
                    .ascii_serialization(),
            ),
        };
        let target_owner = if let Some((owner, origin)) = entry.realm.clone() {
            if wanted.as_deref().is_some_and(|w| w != origin.as_ref()) {
                return Ok(());
            }
            Some(owner)
        } else {
            None
        };
        if entry.inbox.len() >= MAX_FRAME_QUEUE_MESSAGES {
            return Err("frame message queue limit reached".to_owned());
        }
        // Transferred ports move to the receiving document's realm, as a
        // MessagePort does when it is posted to another window.
        if transfer.len() > MAX_TRANSFERRED_PORTS
            || transfer
                .iter()
                .any(|id| !ports.get(id).is_some_and(|port| port.owner == realm.id))
        {
            return Err(
                "DataCloneError: a transferred port is not owned by this window".to_owned(),
            );
        }
        for id in transfer {
            if let Some(port) = ports.get_mut(id) {
                port.owner = target_owner.unwrap_or(0);
                port.started = false;
            }
        }
        entry.inbox.push_back(FrameMessage {
            wire: Arc::from(wire),
            origin: Arc::from(realm.public_origin.as_str()),
            source: slot.context,
            ports: transfer.to_vec(),
            target_origin: if target_owner.is_some() { None } else { wanted },
        });
        target_owner
    };
    if let Some(ready) = ready {
        storage::mark_platform_ready(ready);
    }
    Ok(())
}

pub(super) fn read(realm: &Realm) -> Json {
    let Some(slot) = realm.frame else {
        return Json::Array(Vec::new());
    };
    let mut process = lock(&PROCESS);
    let Some(entry) = process.frames.contexts.get_mut(&slot.context) else {
        return Json::Array(Vec::new());
    };
    if !entry.realm.as_ref().is_some_and(|(id, _)| *id == realm.id) {
        return Json::Array(Vec::new());
    }
    let count = entry.inbox.len().min(64);
    let messages = entry
        .inbox
        .drain(..count)
        .map(|message| {
            json!({
                "wire": message.wire.as_ref(),
                "origin": message.origin.as_ref(),
                "source": message.source,
                "ports": message.ports,
            })
        })
        .collect::<Vec<_>>();
    let more = !entry.inbox.is_empty();
    drop(process);
    if more {
        storage::mark_platform_ready(realm.id);
    }
    Json::Array(messages)
}
