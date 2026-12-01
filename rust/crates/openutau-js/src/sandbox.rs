//! Port of `OpenUtau.Core/Js/JsSandbox.cs`: one QuickJS VM running one entry point module of a package.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::{Duration, Instant};

use rquickjs::allocator::{Allocator, RustAllocator};
use rquickjs::context::intrinsic;
use rquickjs::function::Rest;
use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::module::{Declarations, Exports, ModuleDef};
use rquickjs::{
    qjs, Array, CaughtError, Coerced, Constructor, Context, Ctx, Exception, FromJs, Function, JsLifetime, Module,
    Object, Persistent, Runtime, Value, WriteOptions,
};

pub const TIMEOUT: Duration = Duration::from_secs(10);
pub const MEMORY_LIMIT: usize = 256 * 1024 * 1024;
pub const MAX_READ_SIZE: u64 = 64 * 1024 * 1024;
/// Jint limits each function to 256 recursive calls; QuickJS can only limit the native stack. A QuickJS frame
/// takes 3 to 12 KB, so this fits 256 nested calls even through callbacks such as `Array.prototype.map`.
pub const MAX_STACK_SIZE: usize = 8 * 1024 * 1024;
/// Calls into the script run on a thread of their own, as the caller's stack may be much smaller.
const SCRIPT_THREAD_STACK_SIZE: usize = 2 * MAX_STACK_SIZE;
/// Globals of QuickJS that Jint doesn't have.
const QUICKJS_ONLY_GLOBALS: [&str; 2] = ["InternalError", "queueMicrotask"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsSandboxErrorKind {
    Script,
    Timeout,
    MemoryLimit,
}

/// `JsSandboxException`: an error of the script, named relative to its package.
#[derive(Clone, Debug)]
pub struct JsSandboxError {
    pub kind: JsSandboxErrorKind,
    pub message: String,
}

impl JsSandboxError {
    pub fn new(message: impl Into<String>) -> Self {
        JsSandboxError { kind: JsSandboxErrorKind::Script, message: message.into() }
    }
}

impl fmt::Display for JsSandboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for JsSandboxError {}

/// Why a call into the script failed: a JavaScript exception, or a result the host rejects.
pub(crate) enum Failure {
    Js(rquickjs::Error),
    Invalid(String),
}

impl From<rquickjs::Error> for Failure {
    fn from(error: rquickjs::Error) -> Self {
        Failure::Js(error)
    }
}

#[derive(Default)]
struct Limits {
    deadline: Cell<Option<Instant>>,
    is_timed_out: Cell<bool>,
    live_bytes: Cell<usize>,
    requested_bytes: Cell<usize>,
    is_memory_exceeded: Cell<bool>,
}

impl Limits {
    fn admit(&self, extra_bytes: usize) -> bool {
        let requested = self.live_bytes.get().saturating_add(extra_bytes);
        if requested <= MEMORY_LIMIT {
            return true;
        }
        self.requested_bytes.set(requested);
        self.is_memory_exceeded.set(true);
        false
    }

    fn should_interrupt(&self) -> bool {
        if self.is_memory_exceeded.get() {
            return true;
        }
        let is_late = self.deadline.get().is_some_and(|deadline| Instant::now() >= deadline);
        if is_late {
            self.is_timed_out.set(true);
        }
        is_late
    }
}

/// Counts the live bytes of the VM. Jint stops a script once it allocated more than the limit; here the failed
/// allocation also marks the call as failed, so a script can't catch the error and carry on.
struct LimitedAllocator {
    limits: Rc<Limits>,
}

unsafe impl Allocator for LimitedAllocator {
    fn alloc(&mut self, size: usize) -> *mut u8 {
        if !self.limits.admit(size) {
            return std::ptr::null_mut();
        }
        let ptr = RustAllocator.alloc(size);
        if !ptr.is_null() {
            self.limits.live_bytes.set(self.limits.live_bytes.get() + unsafe { RustAllocator::usable_size(ptr) });
        }
        ptr
    }

    fn calloc(&mut self, count: usize, size: usize) -> *mut u8 {
        let Some(total) = count.checked_mul(size) else {
            return std::ptr::null_mut();
        };
        if !self.limits.admit(total) {
            return std::ptr::null_mut();
        }
        let ptr = RustAllocator.calloc(count, size);
        if !ptr.is_null() {
            self.limits.live_bytes.set(self.limits.live_bytes.get() + unsafe { RustAllocator::usable_size(ptr) });
        }
        ptr
    }

    unsafe fn dealloc(&mut self, ptr: *mut u8) {
        let size = unsafe { RustAllocator::usable_size(ptr) };
        self.limits.live_bytes.set(self.limits.live_bytes.get() - size);
        unsafe { RustAllocator.dealloc(ptr) }
    }

    unsafe fn realloc(&mut self, ptr: *mut u8, new_size: usize) -> *mut u8 {
        let old_size = unsafe { RustAllocator::usable_size(ptr) };
        if new_size > old_size && !self.limits.admit(new_size - old_size) {
            return std::ptr::null_mut();
        }
        let new_ptr = unsafe { RustAllocator.realloc(ptr, new_size) };
        if !new_ptr.is_null() {
            let live = self.limits.live_bytes.get() - old_size + unsafe { RustAllocator::usable_size(new_ptr) };
            self.limits.live_bytes.set(live);
        }
        new_ptr
    }

    unsafe fn usable_size(ptr: *mut u8) -> usize {
        unsafe { RustAllocator::usable_size(ptr) }
    }
}

/// The exports of the host modules, kept in the runtime so [`HostModule`] can reach them.
#[derive(Default)]
struct HostModules(HashMap<String, Vec<(String, Persistent<Value<'static>>)>>);

unsafe impl<'js> JsLifetime<'js> for HostModules {
    type Changed<'to> = HostModules;
}

struct HostModule;

impl HostModule {
    fn exports<'js>(module: &Module<'js>) -> rquickjs::Result<Vec<(String, Persistent<Value<'static>>)>> {
        let specifier: String = module.name()?;
        let modules = module.ctx().userdata::<HostModules>();
        Ok(modules.and_then(|m| m.0.get(&specifier).cloned()).unwrap_or_default())
    }
}

impl ModuleDef for HostModule {
    fn declare<'js>(decl: &Declarations<'js>) -> rquickjs::Result<()> {
        for (name, _) in Self::exports(decl.module())? {
            decl.declare(name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &Exports<'js>) -> rquickjs::Result<()> {
        for (name, value) in Self::exports(exports.module())? {
            exports.export(name, value.restore(ctx)?)?;
        }
        Ok(())
    }
}

/// Resolves imports like Jint's default module loader restricted to the package folder. Modules are named by
/// their path relative to the package, so stack traces read e.g. "main.js:35:36".
struct PackageResolver {
    package_path: PathBuf,
    host_modules: Rc<RefCell<Vec<String>>>,
}

impl Resolver for PackageResolver {
    fn resolve<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        if self.host_modules.borrow().iter().any(|m| m == name) {
            return Ok(name.to_string());
        }
        let is_path = name.starts_with('.') || is_path_rooted(name);
        if !is_path {
            return Err(Exception::throw_message(
                ctx,
                &format!(
                    "The default module loader can only resolve files. You can define modules directly to allow \
                     imports using Engine.Add(). Attempted to resolve: '{name}'."
                ),
            ));
        }
        let base_dir = self.package_path.join(Path::new(base).parent().unwrap_or(Path::new("")));
        let full_path = full_path(&base_dir, name);
        if is_path_rooted(name) || !is_in_package(&self.package_path, &full_path) {
            return Err(Exception::throw_message(
                ctx,
                &format!("Unauthorized Module Path in module '{base}': '{name}'"),
            ));
        }
        if full_path.is_dir() {
            return Err(Exception::throw_message(
                ctx,
                &format!("Unsupported Directory Import in module '{base}': '{name}'"),
            ));
        }
        if !full_path.is_file() {
            return Err(Exception::throw_message(ctx, &format!("Could not load module {name}")));
        }
        Ok(relative_module_name(&self.package_path, &full_path))
    }
}

/// Compiles package modules in a separate context: the script's own context has no compiler, which is what
/// disables `eval` and `Function` (Jint's `DisableStringCompilation`).
struct PackageLoader {
    package_path: PathBuf,
    compiler: NonNull<qjs::JSContext>,
    /// QuickJS reads modules in place; the bytes must outlive the runtime.
    bytecode: Rc<RefCell<Vec<Vec<u8>>>>,
    host_modules: Rc<RefCell<Vec<String>>>,
}

impl Loader for PackageLoader {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js>> {
        if self.host_modules.borrow().iter().any(|m| m == name) {
            return Module::declare_def::<HostModule, _>(ctx.clone(), name);
        }
        let source = match std::fs::read(self.package_path.join(name)) {
            Ok(bytes) => decode_text(&bytes),
            Err(_) => return Err(Exception::throw_message(ctx, &format!("Could not load module {name}"))),
        };
        let bytes = self.compile(name, source).map_err(|message| throw_error(ctx, "SyntaxError", &message))?;
        let module = unsafe { Module::load(ctx.clone(), &bytes) };
        self.bytecode.borrow_mut().push(bytes);
        module
    }
}

impl PackageLoader {
    fn compile(&self, name: &str, source: String) -> Result<Vec<u8>, String> {
        let compiler = unsafe { Ctx::from_raw(self.compiler) };
        let compiled = Module::declare(compiler.clone(), name, source).and_then(|m| m.write(WriteOptions::default()));
        compiled.map_err(|error| {
            let (message, stack) = describe_error(&compiler, error);
            let location = stack.trim().trim_start_matches("at ").to_string();
            format!("Error while loading module: error in module '{name}': {message} ({location})")
        })
    }
}

/// Throws a new error of a global error type. rquickjs and QuickJS cut messages of native errors at 256 bytes.
pub(crate) fn throw_error(ctx: &Ctx<'_>, constructor: &str, message: &str) -> rquickjs::Error {
    let error = ctx
        .globals()
        .get::<_, Constructor>(constructor)
        .and_then(|c| c.construct::<_, Value>((message,)));
    match error {
        Ok(error) => ctx.throw(error),
        Err(error) => error,
    }
}

pub(crate) fn null<'js>(ctx: &Ctx<'js>) -> Value<'js> {
    Value::new_null(ctx.clone())
}

pub struct JsSandbox {
    /// A name for logs and errors, e.g. "js:package-id/entry.js".
    name: String,
    package_path: PathBuf,
    entrypoint: String,
    limits: Rc<Limits>,
    host_modules: Rc<RefCell<Vec<String>>>,
    // Only held, in drop order: the bytecode must outlive the runtime, which frees its modules.
    context: Context,
    _compiler: Context,
    _runtime: Runtime,
    _bytecode: Rc<RefCell<Vec<Vec<u8>>>>,
}

impl JsSandbox {
    pub fn new(package_path: &Path, entrypoint_path: &str, name: &str) -> anyhow::Result<Self> {
        let package_path = full_path(&std::path::absolute(package_path)?, "");
        let full_entrypoint = full_path(&package_path, entrypoint_path);
        if !is_in_package(&package_path, &full_entrypoint) {
            anyhow::bail!("Entry point {entrypoint_path} is outside of package {}.", package_path.display());
        }
        if !full_entrypoint.is_file() {
            anyhow::bail!("Entry point {entrypoint_path} not found in package {}.", package_path.display());
        }
        let entrypoint = relative_module_name(&package_path, &full_entrypoint);

        let limits = Rc::new(Limits::default());
        let runtime = Runtime::new_with_alloc(LimitedAllocator { limits: limits.clone() })?;
        runtime.set_max_stack_size(MAX_STACK_SIZE);
        let interrupt_limits = limits.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || interrupt_limits.should_interrupt())));
        type ScriptIntrinsics = (
            intrinsic::Date,
            intrinsic::RegExpCompiler,
            intrinsic::RegExp,
            intrinsic::Json,
            intrinsic::Proxy,
            intrinsic::MapSet,
            intrinsic::TypedArrays,
            intrinsic::Promise,
            intrinsic::WeakRef,
        );
        let context = Context::custom::<ScriptIntrinsics>(&runtime)?;
        let compiler = Context::custom::<(intrinsic::Eval, intrinsic::RegExpCompiler, intrinsic::RegExp)>(&runtime)?;
        let host_modules = Rc::new(RefCell::new(Vec::new()));
        let bytecode = Rc::new(RefCell::new(Vec::new()));
        runtime.set_loader(
            PackageResolver { package_path: package_path.clone(), host_modules: host_modules.clone() },
            PackageLoader {
                package_path: package_path.clone(),
                compiler: compiler.as_raw(),
                bytecode: bytecode.clone(),
                host_modules: host_modules.clone(),
            },
        );
        let sandbox = JsSandbox {
            name: name.to_string(),
            package_path,
            entrypoint,
            limits,
            host_modules,
            context,
            _compiler: compiler,
            _runtime: runtime,
            _bytecode: bytecode,
        };
        sandbox.enter(|ctx| -> rquickjs::Result<()> {
            ctx.store_userdata(HostModules::default()).map_err(|_| rquickjs::Error::Unknown)?;
            for name in QUICKJS_ONLY_GLOBALS {
                ctx.globals().remove(name)?;
            }
            install_console(&ctx, &sandbox.name)
        })?;
        Ok(sandbox)
    }

    pub fn package_path(&self) -> &Path {
        &self.package_path
    }

    /// Adds a module the script can import by `specifier`. Must be called before [`JsSandbox::import`].
    pub fn add_host_module(
        &self,
        specifier: &str,
        build_exports: impl for<'js> FnOnce(&Ctx<'js>) -> rquickjs::Result<Vec<(&'static str, Value<'js>)>>,
    ) -> anyhow::Result<()> {
        self.enter(|ctx| -> rquickjs::Result<()> {
            let exports = build_exports(&ctx)?
                .into_iter()
                .map(|(name, value)| (name.to_string(), Persistent::save(&ctx, value)))
                .collect();
            let mut modules = ctx.remove_userdata::<HostModules>().ok().flatten().map(|m| *m).unwrap_or_default();
            modules.0.insert(specifier.to_string(), exports);
            ctx.store_userdata(modules).map_err(|_| rquickjs::Error::Unknown)?;
            Ok(())
        })?;
        self.host_modules.borrow_mut().push(specifier.to_string());
        Ok(())
    }

    /// Loads and evaluates the entry point module. Returns its namespace object.
    pub fn import(&self) -> Result<Persistent<Object<'static>>, JsSandboxError> {
        self.run("load", |ctx| {
            let promise = Module::import(&ctx, format!("./{}", self.entrypoint))?;
            let namespace: Object = promise.finish()?;
            Ok(Persistent::save(&ctx, namespace))
        })
    }

    /// Runs `body` with the time and memory limits of one call into the script, named `what` in errors.
    pub(crate) fn run<T>(
        &self,
        what: &str,
        body: impl for<'js> FnOnce(Ctx<'js>) -> Result<T, Failure>,
    ) -> Result<T, JsSandboxError> {
        self.limits.deadline.set(Some(Instant::now() + TIMEOUT));
        self.limits.is_timed_out.set(false);
        self.limits.is_memory_exceeded.set(false);
        let result = self.enter(|ctx| {
            body(ctx.clone()).map_err(|failure| match failure {
                Failure::Js(error) => {
                    let (message, stack) = describe_error(&ctx, error);
                    let mut text = format!("{}: {what}: {message}", self.name);
                    if !stack.is_empty() {
                        text.push('\n');
                        text.push_str(&stack);
                    }
                    JsSandboxError::new(text)
                }
                Failure::Invalid(message) => JsSandboxError::new(message),
            })
        });
        self.limits.deadline.set(None);
        if self.limits.is_memory_exceeded.get() {
            return Err(JsSandboxError {
                kind: JsSandboxErrorKind::MemoryLimit,
                message: format!(
                    "{}: {what}: Script has allocated {} but is limited to {MEMORY_LIMIT}",
                    self.name,
                    self.limits.requested_bytes.get()
                ),
            });
        }
        if self.limits.is_timed_out.get() {
            return Err(JsSandboxError {
                kind: JsSandboxErrorKind::Timeout,
                message: format!("{}: {what}: The operation has timed out.", self.name),
            });
        }
        result
    }

    /// Enters the script context, without time and memory limits.
    pub(crate) fn enter<R>(&self, f: impl for<'js> FnOnce(Ctx<'js>) -> R) -> R {
        let context = &self.context;
        let task = AssertSend(move || {
            unsafe { qjs::JS_UpdateStackTop(context.get_runtime_ptr()) };
            AssertSend(context.with(f))
        });
        let joined = std::thread::scope(|scope| {
            std::thread::Builder::new()
                .name(format!("js {}", self.name))
                .stack_size(SCRIPT_THREAD_STACK_SIZE)
                .spawn_scoped(scope, move || task.call())
                .expect("failed to start a script thread")
                .join()
        });
        match joined {
            Ok(result) => result.0,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }
}

/// Carries the sandbox's values to the script thread and back. The calling thread waits for the script thread,
/// so the values are never used by two threads at once.
struct AssertSend<T>(T);

unsafe impl<T> Send for AssertSend<T> {}

impl<R, F: FnOnce() -> R> AssertSend<F> {
    fn call(self) -> R {
        (self.0)()
    }
}

impl Drop for JsSandbox {
    fn drop(&mut self) {
        // The host exports are JavaScript values and must be freed before the runtime.
        self.enter(|ctx| {
            let _ = ctx.remove_userdata::<HostModules>();
        });
    }
}

/// The message and stack of a thrown value, like Jint's `JavaScriptException.Message` and `JavaScriptStackTrace`.
pub(crate) fn describe_error(ctx: &Ctx<'_>, error: rquickjs::Error) -> (String, String) {
    let thrown = match CaughtError::from_error(ctx, error) {
        CaughtError::Exception(exception) => exception.into_value(),
        CaughtError::Value(value) => value,
        CaughtError::Error(error) => return (error.to_string(), String::new()),
    };
    let message = match thrown.as_object() {
        Some(object) => object.get::<_, Value>("message").map(|m| to_js_string(ctx, m)),
        None => Ok(to_js_string(ctx, thrown.clone())),
    }
    .unwrap_or_default();
    let stack = thrown
        .as_object()
        .and_then(|object| object.get::<_, Option<Coerced<String>>>("stack").ok().flatten())
        .map(|stack| stack.0.trim_end().to_string())
        .unwrap_or_default();
    (message, stack)
}

/// JavaScript `String(value)`.
pub(crate) fn to_js_string<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> String {
    if let Some(symbol) = value.as_symbol() {
        let description = symbol.description().ok().and_then(|d| d.as_string().and_then(|s| s.to_string().ok()));
        return format!("Symbol({})", description.unwrap_or_default());
    }
    Coerced::<String>::from_js(ctx, value).map(|s| s.0).unwrap_or_else(|_| {
        let _ = ctx.catch();
        "[object Object]".to_string()
    })
}

/// Jint's `JsValue.ToString()`, as `console.log` prints its arguments.
fn console_text<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> String {
    if let Some(string) = value.as_string() {
        return string.to_string().unwrap_or_default();
    }
    if let Some(array) = value.as_array() {
        return format!("({})[]", array.len());
    }
    if let Some(function) = value.as_function() {
        let name: String = function.get::<_, Option<String>>("name").ok().flatten().unwrap_or_default();
        return format!("function {name}() {{ [native code] }}");
    }
    to_js_string(ctx, value)
}

fn install_console<'js>(ctx: &Ctx<'js>, name: &str) -> rquickjs::Result<()> {
    let console = Object::new(ctx.clone())?;
    for (method, level) in
        [("log", log::Level::Info), ("info", log::Level::Info), ("warn", log::Level::Warn), ("error", log::Level::Error)]
    {
        let name = name.to_string();
        let function = Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            let texts: Vec<String> = args.0.into_iter().map(|arg| console_text(&ctx, arg)).collect();
            log::log!(level, "[{name}] {}", texts.join(" "));
        })?
        .with_name(method)?;
        console.set(method, function)?;
    }
    ctx.globals().set("console", console)
}

pub(crate) fn new_array<'js>(ctx: &Ctx<'js>, items: impl IntoIterator<Item = Value<'js>>) -> rquickjs::Result<Value<'js>> {
    let array = Array::new(ctx.clone())?;
    for (i, item) in items.into_iter().enumerate() {
        array.set(i, item)?;
    }
    Ok(array.into_value())
}

/// Reads a text file of the package for a host function. `path` is relative to the package folder.
/// Throws a JavaScript error the script can catch if the file can't be read.
pub(crate) fn read_package_text(ctx: &Ctx<'_>, package_path: &Path, path: &str) -> rquickjs::Result<String> {
    if path.is_empty() || is_path_rooted(path) {
        return Err(throw_error(ctx, "TypeError", &format!("Path must be relative to the package: \"{path}\"")));
    }
    let full_path = full_path(package_path, path);
    if !is_in_package(package_path, &full_path) {
        return Err(Exception::throw_message(ctx, &format!("Path is outside of the package: \"{path}\"")));
    }
    if !full_path.is_file() {
        return Err(Exception::throw_message(ctx, &format!("File not found: \"{path}\"")));
    }
    // A link inside the package could point anywhere.
    let mut current = full_path.as_path();
    while current.as_os_str().len() > package_path.as_os_str().len() {
        if is_reparse_point(current) {
            return Err(Exception::throw_message(ctx, &format!("Path is a link: \"{path}\"")));
        }
        current = current.parent().unwrap_or(package_path);
    }
    let size = std::fs::metadata(&full_path).map(|m| m.len()).unwrap_or(0);
    if size > MAX_READ_SIZE {
        let megabytes = MAX_READ_SIZE / 1024 / 1024;
        return Err(Exception::throw_message(ctx, &format!("File is larger than {megabytes} MB: \"{path}\"")));
    }
    match std::fs::read(&full_path) {
        Ok(bytes) => Ok(decode_text(&bytes)),
        Err(e) => Err(Exception::throw_message(ctx, &format!("Failed to read \"{path}\": {e}"))),
    }
}

#[cfg(windows)]
fn is_reparse_point(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

#[cfg(not(windows))]
fn is_reparse_point(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// .NET `File.ReadAllText(path, Encoding.UTF8)`: UTF-8 unless a byte order mark says otherwise.
pub(crate) fn decode_text(bytes: &[u8]) -> String {
    fn utf16(bytes: &[u8], from_bytes: fn([u8; 2]) -> u16) -> String {
        let units = bytes.chunks_exact(2).map(|c| from_bytes([c[0], c[1]]));
        char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
    }
    fn utf32(bytes: &[u8], from_bytes: fn([u8; 4]) -> u32) -> String {
        let chars = bytes.chunks_exact(4).map(|c| from_bytes([c[0], c[1], c[2], c[3]]));
        chars.map(|c| char::from_u32(c).unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
    }
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xFF, 0xFE, 0, 0, rest @ ..] => utf32(rest, u32::from_le_bytes),
        [0, 0, 0xFE, 0xFF, rest @ ..] => utf32(rest, u32::from_be_bytes),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// .NET `Path.IsPathRooted`.
pub(crate) fn is_path_rooted(path: &str) -> bool {
    let bytes = path.as_bytes();
    if cfg!(windows) {
        let has_drive = bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic();
        bytes.first().is_some_and(|&b| b == b'/' || b == b'\\') || has_drive
    } else {
        bytes.first() == Some(&b'/')
    }
}

/// .NET `Path.GetFullPath(Path.Combine(base, path))` for a relative `path`: resolves "." and ".." without
/// touching the file system.
pub(crate) fn full_path(base: &Path, path: &str) -> PathBuf {
    let mut result = PathBuf::new();
    for component in base.join(path).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(result.components().next_back(), Some(Component::Normal(_))) {
                    result.pop();
                }
            }
            other => result.push(other),
        }
    }
    result
}

/// Compared ignoring case like the C#, on every platform.
pub(crate) fn is_in_package(package_path: &Path, full_path: &Path) -> bool {
    let package = package_path.to_string_lossy().trim_end_matches(std::path::MAIN_SEPARATOR).to_lowercase();
    let path = full_path.to_string_lossy().to_lowercase();
    path.starts_with(&format!("{package}{}", std::path::MAIN_SEPARATOR))
}

fn relative_module_name(package_path: &Path, full_path: &Path) -> String {
    let relative = full_path.strip_prefix(package_path).map(Path::to_path_buf).unwrap_or_else(|_| {
        let skip = package_path.components().count();
        full_path.components().skip(skip).collect()
    });
    let parts: Vec<String> = relative.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    parts.join("/")
}
