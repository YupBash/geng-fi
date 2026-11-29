//! One `.rhai` file: compiled AST, persistent `this` state, handler table and
//! error bookkeeping.

use super::api::SharedBridge;
use gengfi_model::Event;
use rhai::{AST, CallFnOptions, Dynamic, Engine, FuncArgs, Map, Scope};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

/// Largest script file loaded.
pub const MAX_SCRIPT_BYTES: u64 = 256 * 1024;

/// File identity used to detect changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub modified: Option<SystemTime>,
    pub len: u64,
}

impl Stamp {
    /// Reads the stamp of `path`.
    pub fn of(path: &Path) -> Option<Stamp> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Stamp { modified: meta.modified().ok(), len: meta.len() })
    }
}

/// A loaded (or failed) script.
pub struct Script {
    pub name: String,
    pub path: PathBuf,
    pub stamp: Option<Stamp>,
    ast: Option<AST>,
    scope: Scope<'static>,
    /// Persistent object bound as `this` in every handler.
    this: Dynamic,
    /// Top-level constants (shared with the engine variable resolver).
    consts: Arc<Map>,
    /// Handler name -> parameter count.
    handlers: HashMap<String, usize>,
    consecutive_errors: u32,
    max_errors: u32,
    disabled: bool,
    pub last_error: Option<String>,
}

impl Script {
    /// Reads, compiles and initialises `path` (runs its top-level statements).
    /// Failures are recorded in `last_error` and the script stays inert until
    /// the file changes.
    pub fn load(engine: &Engine, bridge: &SharedBridge, path: &Path, max_errors: u32) -> Script {
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let mut script = Script {
            name,
            path: path.to_path_buf(),
            stamp: Stamp::of(path),
            ast: None,
            scope: Scope::new(),
            this: Dynamic::from_map(Map::new()),
            consts: Arc::new(Map::new()),
            handlers: HashMap::new(),
            consecutive_errors: 0,
            max_errors: max_errors.max(1),
            disabled: false,
            last_error: None,
        };
        let source = match read_source(path) {
            Ok(source) => source,
            Err(e) => {
                script.fail(bridge, "load", e);
                return script;
            }
        };
        let ast = match engine.compile(&source) {
            Ok(ast) => ast,
            Err(e) => {
                script.fail(bridge, "compile", e.to_string());
                return script;
            }
        };
        script.handlers = ast.iter_functions().map(|f| (f.name.to_owned(), f.params.len())).collect();
        bridge.lock().begin(&script.name, &script.consts);
        if let Err(e) = engine.run_ast_with_scope(&mut script.scope, &ast) {
            script.fail(bridge, "init", e.to_string());
            return script;
        }
        script.consts = Arc::new(
            script
                .scope
                .iter()
                .filter(|(_, constant, _)| *constant)
                .map(|(name, _, value)| (name.into(), value))
                .collect(),
        );
        script.ast = Some(ast);
        tracing::info!("scripts: loaded {} ({} functions)", script.path.display(), script.handlers.len());
        script
    }

    /// `true` when the script defines `name` with `arity` parameters.
    pub fn has_handler(&self, name: &str, arity: usize) -> bool {
        self.ast.is_some() && !self.disabled && self.handlers.get(name) == Some(&arity)
    }

    /// `true` once the script was disabled after too many consecutive errors.
    pub fn is_disabled(&self) -> bool {
        self.disabled
    }

    /// Calls handler `name` if defined with `arity` parameters. Errors are
    /// logged, published as an `script_error` extension event and counted; the
    /// script is disabled after `max_errors` consecutive failures.
    pub fn call(&mut self, engine: &Engine, bridge: &SharedBridge, name: &str, arity: usize, args: impl FuncArgs) {
        if !self.has_handler(name, arity) {
            return;
        }
        let Some(ast) = &self.ast else { return };
        bridge.lock().begin(&self.name, &self.consts);
        let options = CallFnOptions::new().eval_ast(false).rewind_scope(true).bind_this_ptr(&mut self.this);
        match engine.call_fn_with_options::<Dynamic>(options, &mut self.scope, ast, name, args) {
            Ok(_) => self.consecutive_errors = 0,
            Err(e) => {
                self.consecutive_errors += 1;
                self.fail(bridge, name, e.to_string());
                if self.consecutive_errors >= self.max_errors {
                    self.disabled = true;
                    tracing::warn!(
                        "scripts: {} disabled after {} consecutive errors (fix the file to reload it)",
                        self.name,
                        self.consecutive_errors
                    );
                }
            }
        }
    }

    fn fail(&mut self, bridge: &SharedBridge, stage: &str, error: impl Into<String>) {
        let error = error.into();
        tracing::warn!("scripts: {} failed in {stage}: {error}", self.name);
        bridge.lock().emit(Event::Extension {
            extension: super::ID.to_owned(),
            name: "script_error".to_owned(),
            payload: serde_json::json!({ "script": self.name, "stage": stage, "error": error }),
        });
        self.last_error = Some(format!("{stage}: {error}"));
    }
}

fn read_source(path: &Path) -> Result<String, String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > MAX_SCRIPT_BYTES {
        return Err(format!("file is larger than {MAX_SCRIPT_BYTES} bytes"));
    }
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}
