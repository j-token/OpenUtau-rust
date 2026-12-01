use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use openutau_core::api::{Note, Phoneme, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::SingerRef;
use serde_json::{json, Value};

use crate::host::{Bridge, CallError, Session};
use crate::protocol::{notes_wire, CreateResult, ExpressionTableWire, ProcessResultWire, SingerDescriptor, Timing};

const CREATE_TIMEOUT: Duration = Duration::from_secs(60);
/// Loading a large voicebank or an ML model in SetSinger can take minutes.
const SET_SINGER_TIMEOUT: Duration = Duration::from_secs(300);
const SET_UP_TIMEOUT: Duration = Duration::from_secs(120);
const PROCESS_TIMEOUT: Duration = Duration::from_secs(60);
const SHORT_TIMEOUT: Duration = Duration::from_secs(10);

static NEXT_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);

struct HostInstance {
    id: u64,
    generation: u64,
}

/// A phonemizer living in the host process. It keeps what it last sent, so after a host
/// restart it recreates its instance and replays SetSinger, SetTiming and SetUp transparently.
pub struct PluginPhonemizer {
    bridge: Arc<Bridge>,
    factory_id: String,
    instance: Option<HostInstance>,
    legacy_mapping: bool,
    singer: Option<Option<SingerDescriptor>>,
    timing: Option<(i64, Value)>,
    set_up: Option<Value>,
}

impl PluginPhonemizer {
    pub fn new(bridge: Arc<Bridge>, factory_id: String) -> Self {
        let mut phonemizer = PluginPhonemizer {
            bridge,
            factory_id,
            instance: None,
            legacy_mapping: false,
            singer: None,
            timing: None,
            set_up: None,
        };
        // Creating eagerly reads LegacyMapping, which callers may ask for before any other call.
        let bridge = phonemizer.bridge.clone();
        if let Err(e) = bridge.session(|session| phonemizer.ensure_instance(session)) {
            log::warn!("Cannot create plugin phonemizer {}: {e}", phonemizer.factory_id);
        }
        phonemizer
    }

    fn ensure_instance(&mut self, session: &mut Session) -> Result<u64, CallError> {
        let generation = session.ensure_running()?;
        if let Some(instance) = self.instance.as_ref().filter(|i| i.generation == generation) {
            return Ok(instance.id);
        }
        let id = NEXT_INSTANCE_ID.fetch_add(1, Ordering::Relaxed);
        let created: CreateResult = session.call(
            "create",
            &json!({ "instanceId": id, "factoryId": self.factory_id }),
            CREATE_TIMEOUT,
        )?;
        self.legacy_mapping = created.legacy_mapping;
        self.instance = Some(HostInstance { id, generation });
        if let Some(singer) = &self.singer {
            session.call::<_, ()>("setSinger", &json!({ "instanceId": id, "singer": singer }), SET_SINGER_TIMEOUT)?;
        }
        if let Some((_, timing)) = &self.timing {
            session.call::<_, ()>("setTiming", &with_instance(timing, id), SHORT_TIMEOUT)?;
        }
        if let Some(set_up) = &self.set_up {
            session.call::<_, ()>("setUp", &with_instance(set_up, id), SET_UP_TIMEOUT)?;
        }
        Ok(id)
    }

    fn send_timing_if_changed(&mut self, session: &mut Session, id: u64, ctx: &PhonemizerContext) -> Result<(), CallError> {
        let stamp = ctx.time_axis.timestamp;
        if self.timing.as_ref().is_some_and(|(sent, _)| *sent == stamp) {
            return Ok(());
        }
        let timing = serde_json::to_value(Timing::of(ctx)).expect("timing serializes");
        session.call::<_, ()>("setTiming", &with_instance(&timing, id), SHORT_TIMEOUT)?;
        self.timing = Some((stamp, timing));
        Ok(())
    }
}

fn with_instance(params: &Value, id: u64) -> Value {
    let mut params = params.clone();
    params["instanceId"] = json!(id);
    params
}

fn error_result(message: String) -> PhonemizerResult {
    PhonemizerResult { phonemes: vec![Phoneme { phoneme: "error".into(), error: Some(message), ..Default::default() }] }
}

impl Phonemizer for PluginPhonemizer {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        let descriptor = singer.as_ref().map(SingerDescriptor::of);
        self.singer = Some(descriptor.clone());
        let bridge = self.bridge.clone();
        bridge
            .session(|session| -> Result<(), CallError> {
                let had_instance = self.instance.as_ref().map(|i| i.id);
                let id = self.ensure_instance(session)?;
                // A fresh instance already received the singer during its replay.
                if had_instance == Some(id) {
                    session.call::<_, ()>("setSinger", &json!({ "instanceId": id, "singer": descriptor }), SET_SINGER_TIMEOUT)?;
                }
                Ok(())
            })
            .map_err(anyhow::Error::from)
    }

    fn legacy_mapping(&self) -> bool {
        self.legacy_mapping
    }

    fn set_up(&mut self, notes: &[Vec<Note>], ctx: &PhonemizerContext) -> anyhow::Result<()> {
        let groups: Vec<_> = notes.iter().map(|group| notes_wire(group)).collect();
        let set_up = json!({ "notes": groups, "expressions": ExpressionTableWire::from(ctx.exp_table.as_ref()) });
        let bridge = self.bridge.clone();
        bridge
            .session(|session| -> Result<(), CallError> {
                let id = self.ensure_instance(session)?;
                self.send_timing_if_changed(session, id, ctx)?;
                session.call::<_, ()>("setUp", &with_instance(&set_up, id), SET_UP_TIMEOUT)?;
                self.set_up = Some(set_up);
                Ok(())
            })
            .map_err(anyhow::Error::from)
    }

    fn process(
        &mut self,
        notes: &[Note],
        prev: Option<&Note>,
        next: Option<&Note>,
        prev_neighbour: Option<&Note>,
        next_neighbour: Option<&Note>,
        prevs: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let params = json!({
            "notes": notes_wire(notes),
            "prev": prev.map(crate::protocol::NoteWire::from),
            "next": next.map(crate::protocol::NoteWire::from),
            "prevNeighbour": prev_neighbour.map(crate::protocol::NoteWire::from),
            "nextNeighbour": next_neighbour.map(crate::protocol::NoteWire::from),
            "prevs": notes_wire(prevs),
        });
        let bridge = self.bridge.clone();
        let result = bridge.session(|session| {
            let id = self.ensure_instance(session)?;
            self.send_timing_if_changed(session, id, ctx)?;
            session.call::<_, ProcessResultWire>("process", &with_instance(&params, id), PROCESS_TIMEOUT)
        });
        match result {
            Ok(wire) => Ok(PhonemizerResult { phonemes: wire.into_phonemes() }),
            Err(CallError::Plugin(message)) => Err(anyhow::anyhow!(message)),
            Err(host_error) => Ok(error_result(host_error.to_string())),
        }
    }

    fn clean_up(&mut self) {
        let Some(id) = self.instance.as_ref().map(|i| (i.id, i.generation)) else {
            return;
        };
        let result = self.bridge.session_if_running(|session| {
            if session.ensure_running().ok() != Some(id.1) {
                return Ok(());
            }
            session.call::<_, ()>("cleanUp", &json!({ "instanceId": id.0 }), SHORT_TIMEOUT)
        });
        if let Some(Err(e)) = result {
            log::warn!("Plugin phonemizer {} failed to clean up: {e}", self.factory_id);
        }
    }
}

impl Drop for PluginPhonemizer {
    fn drop(&mut self) {
        let Some(instance) = self.instance.take() else {
            return;
        };
        self.bridge.session_if_running(|session| {
            if session.ensure_running().ok() == Some(instance.generation) {
                let _ = session.call::<_, ()>("dispose", &json!({ "instanceId": instance.id }), SHORT_TIMEOUT);
            }
        });
    }
}
