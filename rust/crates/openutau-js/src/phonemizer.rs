//! Port of `OpenUtau.Core/Js/JsPhonemizer.cs`: a phonemizer written in JavaScript and shipped in an oudep package.
//!
//! The entry point is an ES module that exports:
//! ```js
//! export const info = { name: "...", tag: "XX YYY", author: "...", language: "XX" };
//! export function setSinger(singer) { }                    // optional
//! export function setUp(groups) { }                        // optional
//! export function process(notes, prev, next, prevNeighbour, nextNeighbour, prevNeighbours) {
//!     return { phonemes: [{ phoneme: "a", position: 0 }] };
//! }
//! export function cleanUp() { }                            // optional
//! ```
//! Helpers are imported from the "openutau" module. Each instance runs in its own [`JsSandbox`].

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use openutau_core::api::{
    to_unicode_elements, Note, Phoneme, PhonemeExpression, Phonemizer, PhonemizerContext, PhonemizerResult,
};
use openutau_core::ustx::{SingerRef, UOto};
use rquickjs::function::Rest;
use rquickjs::{Coerced, Ctx, FromJs, Function, IntoJs, Object, Persistent, Value};

use crate::sandbox::{describe_error, new_array, null, read_package_text, Failure, JsSandbox, JsSandboxError};

pub const HOST_MODULE: &str = "openutau";

/// What a phonemizer instance needs to load its package: the factory's part of `JsPhonemizerFactory`.
#[derive(Clone, Debug)]
pub(crate) struct JsEntrypoint {
    pub id: String,
    pub package_path: PathBuf,
    pub entrypoint_path: String,
}

pub struct JsPhonemizer {
    entry: Arc<JsEntrypoint>,
    loaded: Option<LoadedModule>,
}

pub(crate) struct ExportedInfo {
    pub name: String,
    pub tag: String,
    pub author: Option<String>,
    pub language: Option<String>,
}

/// The exported functions are JavaScript values, declared before the sandbox so they are freed before it.
struct LoadedModule {
    process: Persistent<Value<'static>>,
    set_singer: Persistent<Value<'static>>,
    set_up: Persistent<Value<'static>>,
    clean_up: Persistent<Value<'static>>,
    namespace: Persistent<rquickjs::Object<'static>>,
    host_context: Rc<RefCell<PhonemizerContext>>,
    sandbox: JsSandbox,
}

// Every JS handle and `Rc` reaching the sandbox's runtime lives inside this struct and none is handed out,
// so the whole runtime moves between threads as one unit. `Rc` keeps it `!Sync`, so one thread uses it at a
// time, and each call into script runs on a scoped thread that is joined before returning.
unsafe impl Send for LoadedModule {}

impl LoadedModule {
    fn load(entry: &JsEntrypoint) -> anyhow::Result<Self> {
        let sandbox = JsSandbox::new(&entry.package_path, &entry.entrypoint_path, &entry.id)?;
        let host_context = Rc::new(RefCell::new(PhonemizerContext::default()));
        let package_path = sandbox.package_path().to_path_buf();
        let context = host_context.clone();
        sandbox.add_host_module(HOST_MODULE, move |ctx| host_exports(ctx, package_path, context))?;
        let namespace = sandbox.import()?;
        let exports = sandbox.enter(|ctx| -> rquickjs::Result<_> {
            let module = namespace.clone().restore(&ctx)?;
            let get = |name: &str| -> rquickjs::Result<(bool, Persistent<Value<'static>>)> {
                let value: Value = module.get(name)?;
                Ok((value.is_function(), Persistent::save(&ctx, value)))
            };
            Ok([get("process")?, get("setSinger")?, get("setUp")?, get("cleanUp")?])
        });
        let [(is_process_callable, process), (_, set_singer), (_, set_up), (_, clean_up)] =
            exports.map_err(|_| JsSandboxError::new(format!("{}: failed to read the exports.", entry.id)))?;
        if !is_process_callable {
            return Err(JsSandboxError::new(format!("{}: does not export a process function.", entry.id)).into());
        }
        Ok(LoadedModule { process, set_singer, set_up, clean_up, namespace, host_context, sandbox })
    }

    /// Calls an exported function if it is one. `args` builds the arguments in the script's context.
    fn call<T>(
        &self,
        function: &Persistent<Value<'static>>,
        export_name: &str,
        args: impl for<'js> FnOnce(&Ctx<'js>) -> rquickjs::Result<Vec<Value<'js>>>,
        convert: impl for<'js> FnOnce(Value<'js>) -> Result<T, Failure>,
    ) -> Result<Option<T>, JsSandboxError> {
        self.sandbox.run(export_name, |ctx| {
            let value = function.clone().restore(&ctx)?;
            let Some(function) = value.as_function() else {
                return Ok(None);
            };
            let mut call_args = rquickjs::function::Args::new(ctx.clone(), 6);
            call_args.push_args(args(&ctx)?)?;
            let result: Value = function.call_arg(call_args)?;
            convert(result).map(Some)
        })
    }
}

impl JsPhonemizer {
    pub(crate) fn new(entry: Arc<JsEntrypoint>) -> Self {
        JsPhonemizer { entry, loaded: None }
    }

    pub fn id(&self) -> &str {
        &self.entry.id
    }

    fn ensure_loaded(&mut self) -> anyhow::Result<&LoadedModule> {
        if self.loaded.is_none() {
            self.loaded = Some(LoadedModule::load(&self.entry)?);
        }
        Ok(self.loaded.as_ref().expect("loaded above"))
    }

    /// Loads the entry point and reads its exported `info`, then unloads it.
    pub(crate) fn read_info(&mut self) -> anyhow::Result<ExportedInfo> {
        let id = self.entry.id.clone();
        let loaded = self.ensure_loaded()?;
        let info = loaded.sandbox.enter(|ctx| -> Result<ExportedInfo, JsSandboxError> {
            let js_error = |error| JsSandboxError::new(format!("{id}: {}", describe_error(&ctx, error).0));
            let namespace = loaded.namespace.clone().restore(&ctx).map_err(js_error)?;
            let info: Value = namespace.get("info").map_err(js_error)?;
            let Some(info) = info.as_object() else {
                return Err(JsSandboxError::new(format!("{id}: does not export info.")));
            };
            let get = |key: &str, is_required: bool| -> Result<Option<String>, JsSandboxError> {
                let value: Value = info.get(key).map_err(js_error)?;
                info_string(&id, key, value, is_required)
            };
            Ok(ExportedInfo {
                name: get("name", true)?.unwrap_or_default(),
                tag: get("tag", true)?.unwrap_or_default(),
                author: get("author", false)?,
                language: get("language", false)?,
            })
        });
        self.loaded = None;
        Ok(info?)
    }
}

fn info_string(id: &str, key: &str, value: Value<'_>, is_required: bool) -> Result<Option<String>, JsSandboxError> {
    if let Some(string) = value.as_string() {
        let string = string.to_string().unwrap_or_default();
        if !is_required || !string.is_empty() {
            return Ok(Some(string));
        }
    }
    if !is_required && value.is_undefined() {
        return Ok(None);
    }
    let non_empty = if is_required { "non-empty " } else { "" };
    Err(JsSandboxError::new(format!("{id}: info.{key} must be a {non_empty}string.")))
}

impl Phonemizer for JsPhonemizer {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        let loaded = self.ensure_loaded()?;
        loaded.call(&loaded.set_singer, "setSinger", |ctx| Ok(vec![singer_to_js(ctx, singer)?]), |_| Ok(()))?;
        Ok(())
    }

    fn set_up(&mut self, notes: &[Vec<Note>], ctx: &PhonemizerContext) -> anyhow::Result<()> {
        let loaded = self.ensure_loaded()?;
        *loaded.host_context.borrow_mut() = ctx.clone();
        loaded.call(
            &loaded.set_up,
            "setUp",
            |ctx| {
                let groups = notes.iter().map(|group| notes_to_js(ctx, group)).collect::<rquickjs::Result<Vec<_>>>()?;
                Ok(vec![new_array(ctx, groups)?])
            },
            |_| Ok(()),
        )?;
        Ok(())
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
        let id = self.entry.id.clone();
        let loaded = self.ensure_loaded()?;
        *loaded.host_context.borrow_mut() = ctx.clone();
        let result = loaded.call(
            &loaded.process,
            "process",
            |ctx| {
                Ok(vec![
                    notes_to_js(ctx, notes)?,
                    note_to_js(ctx, prev)?,
                    note_to_js(ctx, next)?,
                    note_to_js(ctx, prev_neighbour)?,
                    note_to_js(ctx, next_neighbour)?,
                    notes_to_js(ctx, prevs)?,
                ])
            },
            |result| parse_result(&id, result),
        )?;
        Ok(result.expect("process is checked to be a function on load"))
    }

    fn clean_up(&mut self) {
        let Some(loaded) = &self.loaded else {
            return;
        };
        if let Err(e) = loaded.call(&loaded.clean_up, "cleanUp", |_| Ok(Vec::new()), |_| Ok(())) {
            log::error!("{e}");
        }
    }
}

fn host_exports<'js>(
    ctx: &Ctx<'js>,
    package_path: PathBuf,
    context: Rc<RefCell<PhonemizerContext>>,
) -> rquickjs::Result<Vec<(&'static str, Value<'js>)>> {
    let read_text = move |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> rquickjs::Result<String> {
        read_package_text(&ctx, &package_path, &string_arg(&ctx, &args, 0)?)
    };
    let to_unicode = |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> rquickjs::Result<Vec<String>> {
        Ok(to_unicode_elements(&string_arg(&ctx, &args, 0)?))
    };
    let tick_context = context.clone();
    let tick_to_ms = move |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> rquickjs::Result<f64> {
        Ok(tick_context.borrow().time_axis.tick_pos_to_ms_pos(number_arg(&ctx, &args, 0)?))
    };
    let ms_context = context.clone();
    let ms_to_tick = move |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> rquickjs::Result<i32> {
        Ok(ms_context.borrow().time_axis.ms_pos_to_tick_pos(number_arg(&ctx, &args, 0)?))
    };
    let ratio_context = context.clone();
    let stretch_ratio = move || ratio_context.borrow().parent_consonant_stretch_ratio();
    let shift_context = context.clone();
    let tone_shift = move || shift_context.borrow().parent_tone_shift();
    let alternate_context = context.clone();
    let alternate = move |ctx: Ctx<'js>| -> rquickjs::Result<Value<'js>> {
        match alternate_context.borrow().parent_alternate() {
            Some(alt) => alt.into_js(&ctx),
            None => Ok(null(&ctx)),
        }
    };
    let voice_color = move || context.borrow().parent_voice_color();

    Ok(vec![
        ("readText", named(ctx, "readText", read_text)?),
        ("toUnicodeElements", named(ctx, "toUnicodeElements", to_unicode)?),
        ("tickToMs", named(ctx, "tickToMs", tick_to_ms)?),
        ("msToTick", named(ctx, "msToTick", ms_to_tick)?),
        ("getParentConsonantStretchRatio", named(ctx, "getParentConsonantStretchRatio", stretch_ratio)?),
        ("getParentToneShift", named(ctx, "getParentToneShift", tone_shift)?),
        ("getParentAlternate", named(ctx, "getParentAlternate", alternate)?),
        ("getParentVoiceColor", named(ctx, "getParentVoiceColor", voice_color)?),
    ])
}

fn named<'js, P>(ctx: &Ctx<'js>, name: &str, f: impl rquickjs::function::IntoJsFunc<'js, P> + 'js) -> rquickjs::Result<Value<'js>> {
    Ok(Function::new(ctx.clone(), f)?.with_name(name)?.into_value())
}

fn arg<'js>(ctx: &Ctx<'js>, args: &Rest<Value<'js>>, index: usize) -> Value<'js> {
    args.0.get(index).cloned().unwrap_or_else(|| Value::new_undefined(ctx.clone()))
}

/// Jint's `TypeConverter.ToString`.
fn string_arg<'js>(ctx: &Ctx<'js>, args: &Rest<Value<'js>>, index: usize) -> rquickjs::Result<String> {
    Ok(Coerced::<String>::from_js(ctx, arg(ctx, args, index))?.0)
}

/// Jint's `TypeConverter.ToNumber`.
fn number_arg<'js>(ctx: &Ctx<'js>, args: &Rest<Value<'js>>, index: usize) -> rquickjs::Result<f64> {
    Ok(Coerced::<f64>::from_js(ctx, arg(ctx, args, index))?.0)
}

fn nullable<'js, T: IntoJs<'js>>(ctx: &Ctx<'js>, value: Option<T>) -> rquickjs::Result<Value<'js>> {
    match value {
        Some(value) => value.into_js(ctx),
        None => Ok(null(ctx)),
    }
}

fn singer_to_js<'js>(ctx: &Ctx<'js>, singer: Option<SingerRef>) -> rquickjs::Result<Value<'js>> {
    let Some(singer) = singer else {
        return Ok(null(ctx));
    };
    let obj = Object::new(ctx.clone())?;
    obj.set("id", singer.id())?;
    obj.set("name", singer.name())?;
    obj.set("found", singer.found())?;
    let oto_singer = singer.clone();
    let try_get_oto = move |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> rquickjs::Result<Value<'js>> {
        let oto = oto_singer.try_get_oto(&string_arg(&ctx, &args, 0)?);
        oto_to_js(&ctx, oto.as_deref())
    };
    let try_get_mapped_oto = move |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> rquickjs::Result<Value<'js>> {
        let alias = string_arg(&ctx, &args, 0)?;
        let tone = number_arg(&ctx, &args, 1)? as i32;
        let color_arg = arg(&ctx, &args, 2);
        let color = if color_arg.is_null() || color_arg.is_undefined() { String::new() } else { string_arg(&ctx, &args, 2)? };
        let oto = singer.try_get_mapped_oto(&alias, tone, Some(&color));
        oto_to_js(&ctx, oto.as_deref())
    };
    obj.set("tryGetOto", named(ctx, "tryGetOto", try_get_oto)?)?;
    obj.set("tryGetMappedOto", named(ctx, "tryGetMappedOto", try_get_mapped_oto)?)?;
    Ok(obj.into_value())
}

fn oto_to_js<'js>(ctx: &Ctx<'js>, oto: Option<&UOto>) -> rquickjs::Result<Value<'js>> {
    let Some(oto) = oto else {
        return Ok(null(ctx));
    };
    let obj = Object::new(ctx.clone())?;
    obj.set("alias", oto.alias.as_str())?;
    obj.set("phonetic", oto.phonetic.as_str())?;
    obj.set("set", oto.set.as_str())?;
    obj.set("prefix", oto.prefix())?;
    obj.set("suffix", oto.suffix())?;
    let colors = oto.subbanks.iter().map(|s| s.color.as_str().into_js(ctx)).collect::<rquickjs::Result<Vec<_>>>()?;
    obj.set("colors", new_array(ctx, colors)?)?;
    Ok(obj.into_value())
}

fn notes_to_js<'js>(ctx: &Ctx<'js>, notes: &[Note]) -> rquickjs::Result<Value<'js>> {
    let items = notes.iter().map(|note| note_to_js(ctx, Some(note))).collect::<rquickjs::Result<Vec<_>>>()?;
    new_array(ctx, items)
}

/// Properties are set in the C# order, which `Object.keys` and `JSON.stringify` show.
fn note_to_js<'js>(ctx: &Ctx<'js>, note: Option<&Note>) -> rquickjs::Result<Value<'js>> {
    let Some(note) = note else {
        return Ok(null(ctx));
    };
    let obj = Object::new(ctx.clone())?;
    obj.set("lyric", note.lyric.as_str())?;
    obj.set("phoneticHint", nullable(ctx, note.phonetic_hint.as_deref())?)?;
    obj.set("tone", note.tone)?;
    obj.set("position", note.position)?;
    obj.set("duration", note.duration)?;
    let mut attributes = Vec::with_capacity(note.phoneme_attributes.len());
    for attr in &note.phoneme_attributes {
        let a = Object::new(ctx.clone())?;
        a.set("index", attr.index)?;
        a.set("consonantStretchRatio", nullable(ctx, attr.consonant_stretch_ratio)?)?;
        a.set("toneShift", nullable(ctx, attr.tone_shift)?)?;
        a.set("alternate", nullable(ctx, attr.alternate)?)?;
        a.set("voiceColor", nullable(ctx, attr.voice_color.as_deref())?)?;
        attributes.push(a.into_value());
    }
    obj.set("phonemeAttributes", new_array(ctx, attributes)?)?;
    Ok(obj.into_value())
}

fn parse_result(id: &str, result: Value<'_>) -> Result<PhonemizerResult, Failure> {
    let invalid = |message: String| Failure::Invalid(format!("{id}: {message}"));
    let phonemes = match result.as_object() {
        Some(object) => object.get::<_, Value>("phonemes")?,
        None => Value::new_undefined(result.ctx().clone()),
    };
    let Some(array) = phonemes.as_array() else {
        return Err(invalid("process must return { phonemes: [...] }.".into()));
    };
    let mut parsed = Vec::with_capacity(array.len());
    for i in 0..array.len() {
        let item: Value = array.get(i)?;
        let Some(item) = item.as_object() else {
            return Err(invalid(format!("phonemes[{i}] is not an object.")));
        };
        let phoneme: Value = item.get("phoneme")?;
        let Some(phoneme) = phoneme.as_string() else {
            return Err(invalid(format!("phonemes[{i}].phoneme is not a string.")));
        };
        let int = |key: &str| -> Result<Option<i32>, Failure> {
            let value: Value = item.get(key)?;
            if value.is_null() || value.is_undefined() {
                return Ok(None);
            }
            match value.as_number().filter(|n| n.is_finite()) {
                Some(number) => Ok(Some(number.round_ties_even() as i32)),
                None => Err(invalid(format!("phonemes[{i}].{key} is not a number."))),
            }
        };
        let position = int("position")?.unwrap_or(0);
        let index = int("index")?;
        let expressions_value: Value = item.get("expressions")?;
        let mut expressions = Vec::new();
        if !expressions_value.is_null() && !expressions_value.is_undefined() {
            let Some(list) = expressions_value.as_array() else {
                return Err(invalid(format!("phonemes[{i}].expressions is not an array.")));
            };
            for e in list.iter::<Value>() {
                let e = e?;
                let (abbr, value) = match e.as_object() {
                    Some(o) => (o.get::<_, Value>("abbr")?, o.get::<_, Value>("value")?),
                    None => (Value::new_undefined(e.ctx().clone()), Value::new_undefined(e.ctx().clone())),
                };
                let (Some(abbr), Some(value)) = (abbr.as_string(), value.as_number()) else {
                    return Err(invalid(format!(
                        "phonemes[{i}].expressions must be [{{ abbr: string, value: number }}]."
                    )));
                };
                expressions.push(PhonemeExpression { abbr: abbr.to_string()?, value: value as f32 });
            }
        }
        parsed.push(Phoneme { index, phoneme: phoneme.to_string()?, position, error: None, expressions });
    }
    Ok(PhonemizerResult { phonemes: parsed })
}

pub(crate) fn entry(id: String, package_path: &Path, entrypoint_path: &str) -> Arc<JsEntrypoint> {
    Arc::new(JsEntrypoint { id, package_path: package_path.to_path_buf(), entrypoint_path: entrypoint_path.to_string() })
}
