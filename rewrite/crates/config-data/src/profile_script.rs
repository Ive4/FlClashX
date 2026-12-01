use rquickjs::context::EvalOptions;
use rquickjs::function::Rest;
use rquickjs::{
    Coerced, Context, Ctx, Error as JsError, FromJs, Function, Object, Promise, Runtime, Value,
};
use serde::de::IgnoredAny;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const TIME_LIMIT: Duration = Duration::from_secs(10);
pub const MAX_SCRIPT_BYTES: usize = 1024 * 1024;
const MEMORY_LIMIT: usize = 256 * 1024 * 1024;
const STACK_LIMIT: usize = 1024 * 1024;
const MAX_JSON_NESTING: usize = 10_000;

#[derive(Clone, Copy)]
pub struct ScriptLimits {
    pub timeout: Duration,
}

impl Default for ScriptLimits {
    fn default() -> Self {
        Self {
            timeout: TIME_LIMIT,
        }
    }
}

pub struct ScriptOutput {
    pub profile_json: String,
}

impl fmt::Debug for ScriptOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScriptOutput").finish_non_exhaustive()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ScriptError {
    Initialization,
    InvalidProfileJson,
    MissingMain,
    NonJsonResult,
    UnsettledPromise,
    TimedOut(Option<String>),
    JavaScript(String),
    Rejected(String),
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Initialization => f.write_str("cannot initialize script context"),
            Self::InvalidProfileJson => f.write_str("profile is not valid JSON"),
            Self::MissingMain => f.write_str("script does not define main()"),
            Self::NonJsonResult => f.write_str("main() returned a value that is not JSON"),
            Self::UnsettledPromise => f.write_str("main() returned a Promise that did not settle"),
            Self::TimedOut(detail) => {
                f.write_str(detail.as_deref().unwrap_or("script execution timed out"))
            }
            Self::JavaScript(message) => f.write_str(message),
            Self::Rejected(message) => write!(f, "main() rejected: {message}"),
        }
    }
}

impl std::error::Error for ScriptError {}

/// Evaluates a profile synchronously. Call from a background task.
pub fn evaluate(
    script: &str,
    profile_json: &str,
    limits: ScriptLimits,
) -> Result<ScriptOutput, ScriptError> {
    thread::scope(|scope| {
        // The VM's 1 MiB native stack budget must fit even when called from a smaller stack.
        let worker = thread::Builder::new()
            .stack_size(2 * STACK_LIMIT)
            .spawn_scoped(scope, || evaluate_on_thread(script, profile_json, limits))
            .map_err(|_| ScriptError::Initialization)?;
        worker.join().map_err(|_| ScriptError::Initialization)?
    })
}

fn evaluate_on_thread(
    script: &str,
    profile_json: &str,
    limits: ScriptLimits,
) -> Result<ScriptOutput, ScriptError> {
    let runtime = Runtime::new().map_err(|_| ScriptError::Initialization)?;
    runtime.set_memory_limit(MEMORY_LIMIT);
    runtime.set_max_stack_size(STACK_LIMIT);
    let deadline = Instant::now() + limits.timeout.min(TIME_LIMIT);
    let interrupted = Arc::new(AtomicBool::new(false));
    let interrupt_status = Arc::clone(&interrupted);
    runtime.set_interrupt_handler(Some(Box::new(move || {
        if Instant::now() < deadline {
            return false;
        }
        interrupt_status.store(true, Ordering::Relaxed);
        true
    })));

    // QuickJS-NG starts with blocking disabled, and this context installs no host modules.
    let context = Context::full(&runtime).map_err(|_| ScriptError::Initialization)?;
    if exceeds_json_nesting_limit(profile_json)
        || serde_json::from_str::<IgnoredAny>(profile_json).is_err()
    {
        return Err(ScriptError::InvalidProfileJson);
    }

    let result = context.with(|ctx| {
        check_deadline(deadline)?;
        let initial = ctx
            .json_parse(profile_json)
            .map_err(|err| engine_error(&ctx, err))?;
        install_console(&ctx).map_err(|err| engine_error(&ctx, err))?;

        let mut options = EvalOptions::default();
        options.strict = false;
        options.filename = Some("profile.js".to_owned());
        ctx.eval_with_options::<(), _>(script, options)
            .map_err(|err| engine_error(&ctx, err))?;
        let entry = ctx
            .eval::<Value, _>("main")
            .ok()
            .and_then(Value::into_function)
            .ok_or(ScriptError::MissingMain)?;
        let result: Value = entry
            .call((initial,))
            .map_err(|err| engine_error(&ctx, err))?;
        let result = match result.as_promise() {
            Some(promise) => resolve_promise(&ctx, promise, deadline)?,
            None => result,
        };
        check_deadline(deadline)?;

        if result.is_undefined() || result.is_null() {
            return Ok(profile_json.to_owned());
        }
        let json = ctx
            .json_stringify(result)
            .map_err(|err| engine_error(&ctx, err))?
            .ok_or(ScriptError::NonJsonResult)?;
        let output = json.to_string().map_err(|err| engine_error(&ctx, err))?;
        check_deadline(deadline)?;
        Ok(output)
    });
    let profile_json = result.map_err(|error| {
        if !interrupted.load(Ordering::Relaxed) {
            return error;
        }
        match error {
            ScriptError::TimedOut(_) => error,
            ScriptError::JavaScript(detail) => ScriptError::TimedOut(Some(detail)),
            error => ScriptError::TimedOut(Some(error.to_string())),
        }
    })?;
    Ok(ScriptOutput { profile_json })
}

fn exceeds_json_nesting_limit(json: &str) -> bool {
    let mut depth = 0_usize;
    let mut quoted = false;
    let mut escaped = false;
    for byte in json.bytes() {
        if escaped {
            escaped = false;
            continue;
        }
        match byte {
            b'"' => quoted = !quoted,
            b'\\' if quoted => escaped = true,
            b'{' | b'[' if !quoted => {
                depth += 1;
                if depth > MAX_JSON_NESTING {
                    return true;
                }
            }
            b'}' | b']' if !quoted => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    false
}

fn resolve_promise<'js>(
    ctx: &Ctx<'js>,
    promise: &Promise<'js>,
    deadline: Instant,
) -> Result<Value<'js>, ScriptError> {
    loop {
        if let Some(result) = promise.result() {
            return result.map_err(|_| {
                let reason = ctx.catch();
                if reason.is_error() {
                    ScriptError::JavaScript(describe_exception(ctx, reason))
                } else {
                    ScriptError::Rejected(stringify_error_value(ctx, reason))
                }
            });
        }
        check_deadline(deadline)?;
        if !ctx.execute_pending_job() {
            return Err(ScriptError::UnsettledPromise);
        }
        // rquickjs reports a job as executed even if it throws.
        if ctx.has_exception() {
            return Err(engine_error(ctx, JsError::Exception));
        }
    }
}

fn check_deadline(deadline: Instant) -> Result<(), ScriptError> {
    if Instant::now() >= deadline {
        Err(ScriptError::TimedOut(None))
    } else {
        Ok(())
    }
}

fn install_console<'js>(ctx: &Ctx<'js>) -> rquickjs::Result<()> {
    let console = Object::new(ctx.clone())?;
    for level in ["log", "info", "warn", "error", "debug", "trace"] {
        let function = Function::new(ctx.clone(), discard_console_output)?;
        console.set(level, function)?;
    }
    ctx.globals().set("console", console)
}

fn discard_console_output<'js>(ctx: Ctx<'js>, Rest(values): Rest<Value<'js>>) {
    // Stringification may call a script's toJSON. Discard text that can contain profile secrets.
    for value in values {
        if !value.is_string() && ctx.json_stringify(value).is_err() && ctx.has_exception() {
            drop(ctx.catch());
        }
    }
}

fn engine_error(ctx: &Ctx<'_>, error: JsError) -> ScriptError {
    let message = if ctx.has_exception() {
        describe_exception(ctx, ctx.catch())
    } else {
        error.to_string()
    };
    ScriptError::JavaScript(message)
}

fn describe_exception<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> String {
    let stack = value.as_exception().and_then(|error| error.stack());
    let message = stringify_error_value(ctx, value);
    match stack.as_deref().map(str::trim_end) {
        Some(stack) if !stack.is_empty() => format!("{message}\n{stack}"),
        _ => message,
    }
}

fn stringify_error_value<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> String {
    Coerced::<String>::from_js(ctx, value)
        .map(|text| text.0)
        .unwrap_or_else(|_| "[unprintable value]".to_owned())
}
