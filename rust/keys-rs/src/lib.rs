//! Python bindings for `keys.py`: generated from the signatures in `port.rs` by rust-anything.
//! Regenerate with `rust-anything refresh` after changing them.

#![allow(clippy::too_many_arguments)]
// Without the module (a front door links the crate as a plain library) nothing calls these.
#![cfg_attr(not(feature = "python-module"), allow(dead_code, unused_imports))]

use pyo3::prelude::*;

pub mod js;
pub mod port;
pub mod resolve;

/// rusty_alloc: faster than the system allocator per call, and batches on all cores do
/// not serialize on it.
#[cfg(feature = "global-allocator")]
#[global_allocator]
static GLOBAL: rusty_alloc_api::RustyAlloc = rusty_alloc_api::RustyAlloc;

pub mod pyconv;
pub mod pynum;

#[allow(unused_imports)]
use pynum::Num;

fn encoded_error(message: &str) -> Option<PyErr> {
    let value: serde_json::Value = serde_json::from_str(message).ok()?;
    let error = value.get("$error")?;
    let kind = error.get("type")?.as_str()?;
    let encoded = error.get("message")?;
    Python::attach(|py| {
        use pyo3::types::{PyList, PyString, PyType};

        const ORIGINAL_PACKAGES: &[&str] = &["keys"];
        let (marker, inner) = encoded.as_object()?.iter().next()?;
        let points = match marker.as_str() {
            "$utf16" => inner
                .as_array()?
                .iter()
                .map(|unit| {
                    let unit = unit.as_u64()?;
                    (unit <= u16::MAX as u64).then_some(unit as u32)
                })
                .collect::<Option<Vec<_>>>()?,
            "$codepoints" => inner
                .as_array()?
                .iter()
                .map(|point| {
                    let point = point.as_u64()?;
                    (point <= 0x10FFFF).then_some(point as u32)
                })
                .collect::<Option<Vec<_>>>()?,
            _ => return None,
        };
        let builtins = py.import("builtins").ok()?;
        let chr = builtins.getattr("chr").ok()?;
        let chars = PyList::empty(py);
        for point in points {
            chars.append(chr.call1((point,)).ok()?).ok()?;
        }
        let text = PyString::new(py, "").call_method1("join", (chars,)).ok()?;
        let (module, name) = kind.rsplit_once('.').unwrap_or(("builtins", kind));
        let target = if module == "builtins" {
            builtins.into_any()
        } else {
            let loaded = py.import("sys").ok()?.getattr("modules").ok()?;
            let top = module.split('.').next().unwrap_or(module);
            match loaded.get_item(module) {
                Ok(module) => module,
                Err(_) if ORIGINAL_PACKAGES.contains(&top) => py.import(module).ok()?.into_any(),
                Err(_) => return None,
            }
        };
        let class = target.getattr(name).ok()?.cast_into::<PyType>().ok()?;
        if !class
            .is_subclass_of::<pyo3::exceptions::PyException>()
            .ok()?
        {
            return None;
        }
        let value = if kind == "KeyError" {
            let key = py
                .import("ast")
                .ok()?
                .call_method1("literal_eval", (&text,))
                .ok()?;
            class.call1((key,)).ok()?
        } else {
            match class.call1((&text,)) {
                Ok(value) if value.is_instance(&class).ok()? => value,
                _ => {
                    let value = class.call_method1("__new__", (&class, &text)).ok()?;
                    if !value.is_instance(&class).ok()? {
                        return None;
                    }
                    py.import("builtins")
                        .ok()?
                        .getattr("BaseException")
                        .ok()?
                        .getattr("args")
                        .ok()?
                        .call_method1("__set__", (&value, (&text,)))
                        .ok()?;
                    value
                }
            }
        };
        Some(PyErr::from_value(value))
    })
}

fn error(message: String) -> PyErr {
    if let Some(error) = encoded_error(&message) {
        return error;
    }
    use pyo3::exceptions as e;
    const ORIGINAL_PACKAGES: &[&str] = &["keys"];
    /// The subclass that prints the message, made once per original class and kept, so every raise
    /// of the class gives the same type. It pickles through `_unpickled_error`, since pickle looks the
    /// name up and finds the original.
    fn printing<'py>(
        py: Python<'py>,
        class: &Bound<'py, pyo3::types::PyType>,
        base_str: &Bound<'py, PyAny>,
    ) -> Option<Bound<'py, pyo3::types::PyType>> {
        static MADE: pyo3::sync::PyOnceLock<Py<pyo3::types::PyDict>> =
            pyo3::sync::PyOnceLock::new();
        let made = MADE
            .get_or_init(py, || pyo3::types::PyDict::new(py).unbind())
            .bind(py);
        if let Ok(Some(found)) = made.get_item(class) {
            return found.cast_into().ok();
        }
        let attrs = pyo3::types::PyDict::new(py);
        attrs.set_item("__str__", base_str).ok()?;
        for key in ["__module__", "__qualname__", "__doc__"] {
            attrs.set_item(key, class.getattr(key).ok()?).ok()?;
        }
        static REDUCE: pyo3::sync::PyOnceLock<Option<Py<PyAny>>> = pyo3::sync::PyOnceLock::new();
        let reduce = REDUCE.get_or_init(py, || {
            let rebuild = NATIVE.get(py)?.bind(py).getattr("_unpickled_error").ok()?;
            let globals = pyo3::types::PyDict::new(py);
            py.run(
                cr"
def make(rebuild):
    def __reduce__(self):
        kind = f'{type(self).__module__}.{type(self).__name__}'
        state = getattr(self, '__dict__', None)
        return (rebuild, (kind, str(self)), state) if state else (rebuild, (kind, str(self)))
    return __reduce__
",
                Some(&globals),
                None,
            )
            .ok()?;
            Some(
                globals
                    .get_item("make")
                    .ok()??
                    .call1((rebuild,))
                    .ok()?
                    .unbind(),
            )
        });
        if let Some(reduce) = reduce {
            attrs.set_item("__reduce__", reduce.bind(py)).ok()?;
        }
        let built = py
            .import("builtins")
            .ok()?
            .getattr("type")
            .ok()?
            .call1((class.name().ok()?, (class,), attrs))
            .ok()?;
        let kept = made
            .call_method1("setdefault", (class, &built))
            .unwrap_or(built);
        kept.cast_into().ok()
    }
    /// The class made without running its `__init__`, for a constructor that takes other arguments
    /// than the message (or none): `__new__` keeps the message as the exception's `args`. A class
    /// whose own `__str__` reads what its `__init__` would have set is raised through a subclass of
    /// the same name and module that prints the message, so `except` on the class still catches it.
    fn without_init<'py>(
        py: Python<'py>,
        class: &Bound<'py, pyo3::types::PyType>,
        text: &str,
    ) -> Option<Bound<'py, PyAny>> {
        let builtins = py.import("builtins").ok()?;
        let base_str = builtins
            .getattr("BaseException")
            .ok()?
            .getattr("__str__")
            .ok()?;
        let target = if class.getattr("__str__").ok()?.is(&base_str) {
            class.clone()
        } else {
            printing(py, class, &base_str)?
        };
        let value = target.call_method1("__new__", (&target, text)).ok()?;
        // A `__new__` of the class's own may hand back another object: leave that one alone.
        if !value.is_instance(class).ok()? {
            return None;
        }
        // It may also drop its arguments: the message goes in `args` either way, through
        // `BaseException.args` itself, since the class may override `__setattr__`.
        builtins
            .getattr("BaseException")
            .ok()?
            .getattr("args")
            .ok()?
            .call_method1("__set__", (&value, (text,)))
            .ok()?;
        Some(value)
    }
    /// `Err("Kind: text")` for a `Kind` the match below does not know: a built-in exception's name or
    /// `package.module.Class`, called with the text, or made without its `__init__` when that takes
    /// other arguments. None when it names no `Exception` subclass or no instance can be made.
    fn named_error(kind: &str, text: &str) -> Option<PyErr> {
        Python::attach(|py| {
            // Each dotted part must be a Python identifier, by Python's own rules (`str.isidentifier`).
            let identifier = |part: &str| {
                pyo3::types::PyString::new(py, part)
                    .call_method0("isidentifier")
                    .and_then(|ok| ok.extract::<bool>())
                    .unwrap_or(false)
            };
            if !kind.split('.').all(identifier) {
                return None;
            }
            let (module, name) = kind.rsplit_once('.').unwrap_or(("builtins", kind));
            let target_mod = if module == "builtins" {
                py.import("builtins").ok()?.into_any()
            } else {
                let sys_modules = py.import("sys").ok()?.getattr("modules").ok()?;
                let top = module.split('.').next().unwrap_or(module);
                match sys_modules.get_item(module) {
                    Ok(loaded) => loaded,
                    Err(_) if ORIGINAL_PACKAGES.contains(&top) => {
                        py.import(module).ok()?.into_any()
                    }
                    Err(_) => return None,
                }
            };
            let class = target_mod.getattr(name).ok()?;
            let class = class.cast_into::<pyo3::types::PyType>().ok()?;
            if !class
                .is_subclass_of::<pyo3::exceptions::PyException>()
                .ok()?
            {
                return None;
            }
            let value = match class.call1((text,)) {
                Ok(value) if value.is_instance(&class).ok()? => value,
                _ => without_init(py, &class, text)?,
            };
            Some(PyErr::from_value(value))
        })
    }
    let (kind, text) = message.split_once(": ").unwrap_or(("", message.as_str()));
    let text = text.to_string();
    match kind {
        "TypeError" => e::PyTypeError::new_err(text),
        "KeyError" => key_error(text),
        "IndexError" => e::PyIndexError::new_err(text),
        "OverflowError" => e::PyOverflowError::new_err(text),
        "ZeroDivisionError" => e::PyZeroDivisionError::new_err(text),
        "AttributeError" => e::PyAttributeError::new_err(text),
        "RuntimeError" => e::PyRuntimeError::new_err(text),
        "NotImplementedError" => e::PyNotImplementedError::new_err(text),
        "LookupError" => e::PyLookupError::new_err(text),
        "ArithmeticError" => e::PyArithmeticError::new_err(text),
        "UnicodeError" => e::PyUnicodeError::new_err(text),
        "ValueError" => e::PyValueError::new_err(text),
        _ => named_error(kind, &text).unwrap_or_else(|| e::PyValueError::new_err(message)),
    }
}

fn key_error(text: String) -> PyErr {
    if text.is_empty() {
        return pyo3::exceptions::PyKeyError::new_err(());
    }
    let key = Python::attach(|py| {
        let literal = py
            .import("ast")
            .ok()?
            .call_method1("literal_eval", (&text,))
            .ok()
            .filter(|key| {
                key.repr()
                    .and_then(|r| r.extract::<String>())
                    .is_ok_and(|r| r == text)
            });
        if let Some(key) = literal {
            return Some(key.unbind());
        }
        static PRINTED: pyo3::sync::PyOnceLock<Option<Py<PyAny>>> = pyo3::sync::PyOnceLock::new();
        let printed = PRINTED.get_or_init(py, || {
            let globals = pyo3::types::PyDict::new(py);
            py.run(
                cr"
class KeyText(str):
    __slots__ = ()
    def __repr__(self):
        return str.__str__(self)
    def __reduce__(self):
        return (str, (str.__str__(self),))
",
                Some(&globals),
                None,
            )
            .ok()?;
            Some(globals.get_item("KeyText").ok()??.unbind())
        });
        Some(printed.as_ref()?.bind(py).call1((&text,)).ok()?.unbind())
    });
    match key {
        Some(key) => pyo3::exceptions::PyKeyError::new_err((key,)),
        None => pyo3::exceptions::PyKeyError::new_err(text),
    }
}

/// The native module, kept so `error()` can name `_unpickled_error` for pickle.
static NATIVE: pyo3::sync::PyOnceLock<Py<PyModule>> = pyo3::sync::PyOnceLock::new();

/// What unpickling (or copying) an error of an original class calls: the error `error()` raises
/// for `kind: text`.
#[pyfunction]
#[pyo3(name = "_unpickled_error")]
fn unpickled_error(py: Python<'_>, kind: &str, text: &str) -> Py<PyAny> {
    error(format!("{kind}: {text}"))
        .value(py)
        .clone()
        .into_any()
        .unbind()
}

#[allow(dead_code)]
mod py_str {
    use pyo3::prelude::*;
    use pyo3::types::PyString;

    fn lone(obj: &Bound<'_, PyAny>) -> bool {
        obj.is_instance_of::<PyString>() && obj.extract::<String>().is_err()
    }

    fn refused(name: &str) -> PyErr {
        pyo3::exceptions::PyTypeError::new_err(format!(
            "argument '{name}': str holds a lone surrogate, which a Rust String cannot hold"
        ))
    }

    #[allow(dead_code)]
    fn one(obj: &Bound<'_, PyAny>, name: &str) -> PyResult<String> {
        obj.extract::<String>()
            .map_err(|e| if lone(obj) { refused(name) } else { e })
    }

    #[allow(dead_code)]
    fn optional(obj: &Bound<'_, PyAny>, name: &str) -> PyResult<Option<String>> {
        if obj.is_none() {
            Ok(None)
        } else {
            one(obj, name).map(Some)
        }
    }

    #[allow(dead_code)]
    fn list(obj: &Bound<'_, PyAny>, name: &str) -> PyResult<Vec<String>> {
        obj.extract::<Vec<String>>().map_err(|e| {
            let holds_lone = !obj.is_instance_of::<PyString>()
                && obj
                    .try_iter()
                    .is_ok_and(|items| items.flatten().any(|x| lone(&x)));
            if holds_lone { refused(name) } else { e }
        })
    }

    pub fn one_config_vdf(obj: &Bound<'_, PyAny>) -> PyResult<String> {
        one(obj, "config_vdf")
    }

    pub fn one_depotkey(obj: &Bound<'_, PyAny>) -> PyResult<String> {
        one(obj, "depotkey")
    }

    pub fn one_hint(obj: &Bound<'_, PyAny>) -> PyResult<String> {
        one(obj, "hint")
    }

    pub fn one_key(obj: &Bound<'_, PyAny>) -> PyResult<String> {
        one(obj, "key")
    }

    pub fn one_keys_file(obj: &Bound<'_, PyAny>) -> PyResult<String> {
        one(obj, "keys_file")
    }
}

fn exc_text(py: Python<'_>, err: &PyErr) -> String {
    err.value(py)
        .str()
        .and_then(|s| s.extract::<String>())
        .unwrap_or_default()
}

fn log_note(py: Python<'_>, msg: String) -> PyResult<()> {
    py.import("log")?.getattr("note")?.call1((msg,))?;
    Ok(())
}

fn log_warn(py: Python<'_>, msg: String) -> PyResult<()> {
    py.import("log")?.getattr("warn")?.call1((msg,))?;
    Ok(())
}

fn empty_dict() -> serde_json::Value {
    serde_json::json!({"$dict": []})
}

fn is_instance_of(py: Python<'_>, err: &PyErr, module: Option<&str>, name: &str) -> bool {
    let cls = match module {
        Some(m) => py.import(m).and_then(|m| m.getattr(name)),
        None => py.import("builtins").and_then(|m| m.getattr(name)),
    };
    match cls {
        Ok(cls) => err.value(py).is_instance(&cls).unwrap_or(false),
        Err(_) => false,
    }
}

fn is_os_error(py: Python<'_>, err: &PyErr) -> bool {
    is_instance_of(py, err, None, "OSError")
}

fn is_value_error(py: Python<'_>, err: &PyErr) -> bool {
    is_instance_of(py, err, None, "ValueError")
}

fn is_network_error(py: Python<'_>, err: &PyErr) -> bool {
    is_os_error(py, err)
        || is_instance_of(py, err, Some("urllib.error"), "URLError")
        || is_instance_of(py, err, None, "TimeoutError")
}

fn from_keys_file_impl(py: Python<'_>, path: &Bound<'_, PyAny>) -> PyResult<serde_json::Value> {
    let p = py
        .import("pathlib")?
        .getattr("Path")?
        .call1((path,))?
        .call_method0("expanduser")?;
    let display: String = p.str()?.extract()?;
    let kwargs = pyo3::types::PyDict::new(py);
    kwargs.set_item("encoding", "utf-8")?;
    kwargs.set_item("errors", "replace")?;
    match p.call_method("read_text", (), Some(&kwargs)) {
        Ok(text_obj) => {
            let text: String = text_obj.extract()?;
            port::from_keys_file(text).map_err(crate::error)
        }
        Err(err) => {
            if is_os_error(py, &err) {
                let detail = exc_text(py, &err);
                log_warn(py, format!("could not read {display}: {detail}"))?;
                Ok(empty_dict())
            } else {
                Err(err)
            }
        }
    }
}

/// `from_keys_file`.
#[pyfunction]
#[pyo3(name = "from_keys_file", signature = (path))]
fn from_keys_file_py(py: Python<'_>, path: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let out = from_keys_file_impl(py, &path)?;
    crate::pyconv::ToPy::into_py(out, py)
}

/// `from_lua`.
#[pyfunction]
#[pyo3(name = "from_lua", signature = (plan))]
fn from_lua_py(py: Python<'_>, plan: Option<Bound<'_, PyAny>>) -> PyResult<Py<PyAny>> {
    let plan_val = match &plan {
        None => None,
        Some(v) => Some(crate::pyconv::FromPy::from_py(v).map_err(crate::error)?),
    };
    let out = port::from_lua(plan_val).map_err(crate::error)?;
    crate::pyconv::ToPy::into_py(out, py)
}

fn vdf_parse_error(py: Python<'_>, err: &PyErr) -> bool {
    is_instance_of(py, err, Some("vdf"), "VdfError")
        || is_instance_of(py, err, None, "UnicodeDecodeError")
        || is_os_error(py, err)
}

fn from_config_vdf_given(py: Python<'_>, p: &Bound<'_, PyAny>) -> PyResult<serde_json::Value> {
    let display: String = p.str()?.extract()?;
    let raw_obj = match p.call_method0("read_bytes") {
        Ok(raw) => raw,
        Err(err) => {
            if is_os_error(py, &err) {
                let detail = exc_text(py, &err);
                log_warn(py, format!("could not read {display}: {detail}"))?;
                return Ok(empty_dict());
            }
            return Err(err);
        }
    };
    let raw: Vec<u8> = raw_obj.cast::<pyo3::types::PyBytes>()?.as_bytes().to_vec();
    let binary = raw[..raw.len().min(4096)].contains(&0);
    let vdf = py.import("vdf")?;
    let parsed = if binary {
        vdf.getattr("loads_binary")
            .and_then(|f| f.call1((pyo3::types::PyBytes::new(py, &raw),)))
    } else {
        pyo3::types::PyBytes::new(py, &raw)
            .call_method1("decode", ("utf-8", "replace"))
            .and_then(|text| vdf.getattr("loads")?.call1((text,)))
    };
    match parsed {
        Ok(tree_obj) => {
            let tree: serde_json::Value =
                crate::pyconv::FromPy::from_py(&tree_obj).map_err(crate::error)?;
            let encoding = if binary { "binary" } else { "text" };
            let out = port::from_config_vdf(serde_json::json!({
                "display": display,
                "encoding": encoding,
                "tree": tree,
            }))
            .map_err(crate::error)?;
            if let Some(note) = out.get("note").and_then(serde_json::Value::as_str)
                && !note.is_empty()
            {
                log_note(py, note.to_string())?;
            }
            Ok(out.get("keys").cloned().unwrap_or_else(empty_dict))
        }
        Err(err) => {
            if vdf_parse_error(py, &err) {
                let detail = exc_text(py, &err);
                log_warn(py, format!("{display} is not readable KeyValues: {detail}"))?;
                Ok(empty_dict())
            } else {
                Err(err)
            }
        }
    }
}

/// `from_config_vdf`.
#[pyfunction]
#[pyo3(name = "from_config_vdf", signature = (hint=None))]
fn from_config_vdf_py(py: Python<'_>, hint: Option<Bound<'_, PyAny>>) -> PyResult<Py<PyAny>> {
    let hint_obj = match hint {
        Some(h) => h,
        None => py.None().bind(py).clone(),
    };
    let path = py
        .import("depotkeys")?
        .getattr("find_config_vdf")?
        .call1((&hint_obj,))?;
    let keys = if path.is_none() {
        empty_dict()
    } else {
        from_config_vdf_given(py, &path)?
    };
    crate::pyconv::ToPy::into_py(keys, py)
}

const KEYDB_URLS: [&str; 2] = [
    "https://raw.githubusercontent.com/KoriaPolis/Steam-Depot/main/fallback_depotkeys.json",
    "https://pub-d3ba7941fdf24c2c84da530b93221e1c.r2.dev/fallback_depotkeys.json",
];
const MANIFESTHUB_URL: &str =
    "https://raw.githubusercontent.com/SteamAutoCracks/ManifestHub/main/depotkeys.json";
const NETWORK_TIMEOUT: i64 = 180;

fn py_len(py: Python<'_>, obj: &Bound<'_, PyAny>) -> PyResult<usize> {
    py.import("builtins")?
        .getattr("len")?
        .call1((obj,))?
        .extract::<usize>()
}

fn flatten_obj(_py: Python<'_>, data: &Bound<'_, PyAny>) -> PyResult<serde_json::Value> {
    let value = crate::pyconv::FromPy::from_py(data).map_err(crate::error)?;
    port::flatten(&value).map_err(crate::error)
}

fn json_loads<'py>(py: Python<'py>, text: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    py.import("json")?.call_method1("loads", (text,))
}

fn decode_utf8_replace<'py>(py: Python<'py>, raw: &[u8]) -> PyResult<Bound<'py, PyAny>> {
    pyo3::types::PyBytes::new(py, raw).call_method1("decode", ("utf-8", "replace"))
}

fn try_cache(
    py: Python<'_>,
    cache: &Bound<'_, PyAny>,
    force: bool,
) -> PyResult<Option<serde_json::Value>> {
    let display: String = cache.str()?.extract()?;
    if force || !cache.call_method0("is_file")?.is_truthy()? {
        return Ok(None);
    }
    let kwargs = pyo3::types::PyDict::new(py);
    kwargs.set_item("encoding", "utf-8")?;
    kwargs.set_item("errors", "replace")?;
    let text = match cache.call_method("read_text", (), Some(&kwargs)) {
        Ok(text) => text,
        Err(err) => {
            if is_os_error(py, &err) {
                let detail = exc_text(py, &err);
                log_warn(
                    py,
                    format!("{display} could not be read ({detail}); will refetch"),
                )?;
                return Ok(None);
            }
            return Err(err);
        }
    };
    let data = match json_loads(py, &text) {
        Ok(data) => data,
        Err(err) => {
            if is_value_error(py, &err) || is_os_error(py, &err) {
                let detail = exc_text(py, &err);
                log_warn(
                    py,
                    format!("{display} could not be read ({detail}); will refetch"),
                )?;
                return Ok(None);
            }
            return Err(err);
        }
    };
    if !data.is_instance_of::<pyo3::types::PyDict>() {
        log_warn(py, format!("{display} is not a key map; ignoring it"))?;
        return Ok(None);
    }
    let flat = flatten_obj(py, &data)?;
    let n = py_len(py, &data)?;
    Ok(Some(serde_json::json!({
        "$tuple": [flat, format!("{display} ({n} entries)")],
    })))
}

fn fetch_url<'py>(py: Python<'py>, url: &str) -> PyResult<Bound<'py, PyAny>> {
    let req_mod = py.import("urllib.request")?;
    let headers = pyo3::types::PyDict::new(py);
    headers.set_item("User-Agent", "zaku/1")?;
    let req_kwargs = pyo3::types::PyDict::new(py);
    req_kwargs.set_item("headers", &headers)?;
    let request = req_mod
        .getattr("Request")?
        .call((url,), Some(&req_kwargs))?;
    let open_kwargs = pyo3::types::PyDict::new(py);
    open_kwargs.set_item("timeout", NETWORK_TIMEOUT)?;
    let response = req_mod
        .getattr("urlopen")?
        .call((&request,), Some(&open_kwargs))?;
    let read = response.call_method0("read");
    let _ = response.call_method0("close");
    read
}

fn cache_write(py: Python<'_>, cache: &Bound<'_, PyAny>, raw: &[u8], label: &str) -> PyResult<()> {
    let display: String = cache.str()?.extract()?;
    let result: PyResult<()> = (|| {
        let parent = cache.getattr("parent")?;
        let kwargs = pyo3::types::PyDict::new(py);
        kwargs.set_item("parents", true)?;
        kwargs.set_item("exist_ok", true)?;
        parent.call_method("mkdir", (), Some(&kwargs))?;
        cache.call_method1("write_bytes", (pyo3::types::PyBytes::new(py, raw),))?;
        Ok(())
    })();
    match result {
        Ok(()) => Ok(()),
        Err(err) => {
            if is_os_error(py, &err) {
                let detail = exc_text(py, &err);
                log_warn(
                    py,
                    format!("could not cache {label} at {display}: {detail}"),
                )?;
                Ok(())
            } else {
                Err(err)
            }
        }
    }
}

fn keydb_load_value(py: Python<'_>, force: bool) -> PyResult<serde_json::Value> {
    let cache = py.import("keys")?.getattr("keydb_path")?.call0()?;
    if let Some(hit) = try_cache(py, &cache, force)? {
        return Ok(hit);
    }
    for url in KEYDB_URLS {
        let raw_obj = match fetch_url(py, url) {
            Ok(raw) => raw,
            Err(err) => {
                if is_network_error(py, &err) {
                    let detail = exc_text(py, &err);
                    log_warn(py, format!("key database: {url} -> {detail}"))?;
                    continue;
                }
                return Err(err);
            }
        };
        let raw: Vec<u8> = raw_obj.cast::<pyo3::types::PyBytes>()?.as_bytes().to_vec();
        let text = decode_utf8_replace(py, &raw)?;
        let data = match json_loads(py, &text) {
            Ok(data) => data,
            Err(err) => {
                if is_value_error(py, &err) {
                    let detail = exc_text(py, &err);
                    log_warn(
                        py,
                        format!(
                            "key database: {url} answered something that is not JSON ({detail})"
                        ),
                    )?;
                    continue;
                }
                return Err(err);
            }
        };
        if !data.is_instance_of::<pyo3::types::PyDict>() {
            let t: String = data.get_type().name()?.to_string();
            log_warn(
                py,
                format!("key database: {url} answered a {t}, not an object"),
            )?;
            continue;
        }
        cache_write(py, &cache, &raw, "the key database")?;
        let flat = flatten_obj(py, &data)?;
        let n = py_len(py, &data)?;
        return Ok(serde_json::json!({
            "$tuple": [flat, format!("{url} ({n} entries)")],
        }));
    }
    Ok(serde_json::json!({
        "$tuple": [empty_dict(), "no key database could be fetched"],
    }))
}

fn manifesthub_load_value(py: Python<'_>, force: bool) -> PyResult<serde_json::Value> {
    let cache = py.import("keys")?.getattr("manifesthub_path")?.call0()?;
    if let Some(hit) = try_cache(py, &cache, force)? {
        return Ok(hit);
    }
    let url = MANIFESTHUB_URL;
    let raw_obj = match fetch_url(py, url) {
        Ok(raw) => raw,
        Err(err) => {
            if is_network_error(py, &err) {
                let detail = exc_text(py, &err);
                log_warn(py, format!("ManifestHub: {url} -> {detail}"))?;
                return Ok(serde_json::json!({
                    "$tuple": [empty_dict(), format!("could not fetch {url}: {detail}")],
                }));
            }
            return Err(err);
        }
    };
    let raw: Vec<u8> = raw_obj.cast::<pyo3::types::PyBytes>()?.as_bytes().to_vec();
    let text = decode_utf8_replace(py, &raw)?;
    let data = match json_loads(py, &text) {
        Ok(data) => data,
        Err(err) => {
            if is_value_error(py, &err) {
                let detail = exc_text(py, &err);
                log_warn(
                    py,
                    format!("ManifestHub: answered something that is not JSON ({detail})"),
                )?;
                return Ok(serde_json::json!({
                    "$tuple": [
                        empty_dict(),
                        format!("{url} answered something that is not JSON: {detail}"),
                    ],
                }));
            }
            return Err(err);
        }
    };
    if !data.is_instance_of::<pyo3::types::PyDict>() {
        let t: String = data.get_type().name()?.to_string();
        log_warn(py, format!("ManifestHub: answered a {t}, not an object"))?;
        return Ok(serde_json::json!({
            "$tuple": [
                empty_dict(),
                format!("{url} answered a {t}, not an object"),
            ],
        }));
    }
    cache_write(py, &cache, &raw, "ManifestHub")?;
    let flat = flatten_obj(py, &data)?;
    let n = py_len(py, &data)?;
    Ok(serde_json::json!({
        "$tuple": [flat, format!("{url} ({n} entries)")],
    }))
}

/// `keydb_load`.
#[pyfunction]
#[pyo3(name = "keydb_load", signature = (force=None))]
fn keydb_load_py(py: Python<'_>, force: Option<Bound<'_, PyAny>>) -> PyResult<Py<PyAny>> {
    let force = match force {
        Some(v) => v.is_truthy()?,
        None => false,
    };
    let out = keydb_load_value(py, force)?;
    crate::pyconv::ToPy::into_py(out, py)
}

/// `manifesthub_load`.
#[pyfunction]
#[pyo3(name = "manifesthub_load", signature = (force=None))]
fn manifesthub_load_py(py: Python<'_>, force: Option<Bound<'_, PyAny>>) -> PyResult<Py<PyAny>> {
    let force = match force {
        Some(v) => v.is_truthy()?,
        None => false,
    };
    let out = manifesthub_load_value(py, force)?;
    crate::pyconv::ToPy::into_py(out, py)
}

fn res_value_and_fields(res: &Bound<'_, PyAny>) -> PyResult<(serde_json::Value, Vec<String>)> {
    let mut value = crate::pyconv::FromPy::from_py(res).map_err(crate::error)?;
    let fields: Vec<String> = port::resolution_attrs(&value)
        .map(|a| a.keys().cloned().collect())
        .unwrap_or_default();
    if port::resolution_attrs(&value).is_some() {
        let has_state = res.hasattr("state").unwrap_or(false);
        if let serde_json::Value::Object(o) = &mut value {
            o.insert("$has_state".into(), serde_json::json!(has_state));
        }
    }
    Ok((value, fields))
}

fn sync_back(
    py: Python<'_>,
    res: &Bound<'_, PyAny>,
    value: &serde_json::Value,
    fields: &[String],
) -> PyResult<()> {
    if let Some(attrs) = port::resolution_attrs(value) {
        for name in fields {
            if let Some(val) = attrs.get(name) {
                let pyv = crate::pyconv::to_py(py, val)?;
                res.setattr(name.as_str(), pyv)?;
            }
        }
    }
    Ok(())
}

fn effects_result(
    py: Python<'_>,
    res: &Bound<'_, PyAny>,
    failure: Option<String>,
) -> PyResult<Py<PyAny>> {
    let ret: Py<PyAny> = py.None();
    let after_py = py
        .import("copy")
        .and_then(|c| c.call_method1("deepcopy", (res,)))
        .map(|v| v.unbind())
        .unwrap_or_else(|_| res.clone().unbind());
    let after: Vec<Py<PyAny>> = vec![after_py];
    let exception: Py<PyAny> = match failure {
        Some(e) => crate::error(e).into_value(py).into_any(),
        None => py.None(),
    };
    let items = [
        ret,
        pyo3::types::PyList::new(py, after)?.into_any().unbind(),
        pyo3::types::PyString::new(py, "").into_any().unbind(),
        exception,
    ];
    Ok(pyo3::types::PyTuple::new(py, items)?.into_any().unbind())
}

/// `corroborate`.
#[pyfunction]
#[pyo3(name = "corroborate", signature = (res, second, wanted=None))]
fn corroborate_py(
    py: Python<'_>,
    res: Bound<'_, PyAny>,
    second: Bound<'_, PyAny>,
    wanted: Option<Bound<'_, PyAny>>,
) -> PyResult<Py<PyAny>> {
    let second_val = crate::pyconv::FromPy::from_py(&second).map_err(crate::error)?;
    let wanted_val = match &wanted {
        None => None,
        Some(v) => Some(crate::pyconv::FromPy::from_py(v).map_err(crate::error)?),
    };
    let (mut res_val, fields) = res_value_and_fields(&res)?;
    let failure = port::corroborate(&mut res_val, second_val, wanted_val).err();
    sync_back(py, &res, &res_val, &fields)?;
    effects_result(py, &res, failure)
}

fn unpack_tuple(value: &serde_json::Value) -> (serde_json::Value, String) {
    let arr = value.get("$tuple").and_then(serde_json::Value::as_array);
    let keys = arr
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or_else(empty_dict);
    let note = arr
        .and_then(|a| a.get(1))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_string();
    (keys, note)
}

fn set_res_attr(res: &mut serde_json::Value, name: &str, value: serde_json::Value) {
    if let Some(attrs) = port::resolution_attrs_mut(res) {
        attrs.insert(name.to_string(), value);
    }
}

/// `resolve`.
#[pyfunction]
#[pyo3(name = "resolve", signature = (*, plan=None, keys_file=None, depotkey=None, wanted=None, config_vdf=None, use_config_vdf=true, use_keydb=true, use_manifesthub=true, allow_suspect=false))]
fn resolve_py(
    py: Python<'_>,
    plan: Option<Bound<'_, PyAny>>,
    keys_file: Option<Bound<'_, PyAny>>,
    depotkey: Option<Bound<'_, PyAny>>,
    wanted: Option<Bound<'_, PyAny>>,
    config_vdf: Option<Bound<'_, PyAny>>,
    use_config_vdf: bool,
    use_keydb: bool,
    use_manifesthub: bool,
    allow_suspect: bool,
) -> PyResult<Py<PyAny>> {
    let _ = &depotkey;
    let mut res = port::new_resolution();

    if let Some(kf) = &keys_file
        && kf.is_truthy()?
    {
        let found = from_keys_file_impl(py, kf)?;
        let count = port::dict_len(&found).unwrap_or(0);
        if count > 0 {
            let kf_text: String = kf.str()?.extract()?;
            log_note(py, format!("depot keys: {count} from {kf_text}"))?;
        }
        port::offer(&mut res, &found, "provider").map_err(crate::error)?;
    }

    let plan_val = match &plan {
        None => None,
        Some(v) => Some(crate::pyconv::FromPy::from_py(v).map_err(crate::error)?),
    };
    let lua = port::from_lua(plan_val).map_err(crate::error)?;
    port::offer(&mut res, &lua, "lua").map_err(crate::error)?;

    if use_config_vdf {
        let cv_obj = match &config_vdf {
            Some(o) => o.clone(),
            None => py.None().bind(py).clone(),
        };
        let path = py
            .import("depotkeys")?
            .getattr("find_config_vdf")?
            .call1((&cv_obj,))?;
        if path.is_none() {
            let cv_truthy = match &config_vdf {
                Some(o) => o.is_truthy()?,
                None => false,
            };
            if cv_truthy {
                let cv_text: String = cv_obj.str()?.extract()?;
                set_res_attr(
                    &mut res,
                    "config_vdf_error",
                    serde_json::json!(format!("no config.vdf at {cv_text}")),
                );
            } else {
                let places: Vec<String> = py
                    .import("depotkeys")?
                    .getattr("_CONFIG_VDF_PLACES")?
                    .extract()?;
                let joined = places
                    .iter()
                    .take(5)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ");
                set_res_attr(
                    &mut res,
                    "config_vdf_error",
                    serde_json::json!(format!(
                        "no config.vdf found; looked in {joined} and the rest -- pass --config-vdf or set ZC_STEAM_CONFIG_VDF"
                    )),
                );
            }
        } else {
            let display: String = path.str()?.extract()?;
            set_res_attr(&mut res, "config_vdf", serde_json::json!(display));
            let found = from_config_vdf_given(py, &path)?;
            port::offer(&mut res, &found, "config.vdf").map_err(crate::error)?;
        }
    }

    if use_keydb {
        let loaded = keydb_load_value(py, false)?;
        let (keys, note) = unpack_tuple(&loaded);
        let count = port::dict_len(&keys).unwrap_or(0);
        if count > 0 {
            set_res_attr(&mut res, "keydb", serde_json::json!(note));
            set_res_attr(&mut res, "keydb_entries", serde_json::json!(count));
            log_note(py, format!("key database: {note}"))?;
            port::offer(&mut res, &keys, "keydb").map_err(crate::error)?;
        } else {
            set_res_attr(&mut res, "keydb_error", serde_json::json!(note));
        }
    }

    let wanted_val = match &wanted {
        None => None,
        Some(v) => Some(crate::pyconv::FromPy::from_py(v).map_err(crate::error)?),
    };
    let has_candidates =
        port::has_suspect_candidates(&res, wanted_val.as_ref()).map_err(crate::error)?;

    if use_manifesthub && has_candidates {
        let loaded = manifesthub_load_value(py, false)?;
        let (second, note) = unpack_tuple(&loaded);
        let count = port::dict_len(&second).unwrap_or(0);
        if count > 0 {
            set_res_attr(&mut res, "manifesthub", serde_json::json!(note));
            set_res_attr(&mut res, "manifesthub_entries", serde_json::json!(count));
            log_note(py, format!("ManifestHub: {note}"))?;
            port::corroborate(&mut res, second, wanted_val.clone()).map_err(crate::error)?;
        } else {
            set_res_attr(&mut res, "manifesthub_error", serde_json::json!(note));
        }
    }

    let allow = allow_suspect;
    let logs =
        port::finish_resolution(&mut res, wanted_val.as_ref(), allow).map_err(crate::error)?;
    for msg in logs {
        if let Some(text) = msg.as_str() {
            log_warn(py, text.to_string())?;
        }
    }

    let class = py.import("keys")?.getattr("Resolution")?;
    let obj = class.call0()?;
    if let Some(attrs) = port::resolution_attrs(&res) {
        for (name, value) in attrs {
            let pyv = crate::pyconv::to_py(py, value)?;
            obj.setattr(name.as_str(), pyv)?;
        }
    }
    Ok(obj.unbind())
}

/// `attach_flag_key`.
#[pyfunction]
#[pyo3(name = "attach_flag_key", signature = (res, key, depots))]
fn attach_flag_key_py(
    py: Python<'_>,
    res: Bound<'_, PyAny>,
    key: Bound<'_, PyAny>,
    depots: Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    let key_val = crate::pyconv::FromPy::from_py(&key).map_err(crate::error)?;
    let depots_val = crate::pyconv::FromPy::from_py(&depots).map_err(crate::error)?;
    let (mut res_val, fields) = res_value_and_fields(&res)?;
    let failure = port::attach_flag_key(&mut res_val, key_val, depots_val).err();
    sync_back(py, &res, &res_val, &fields)?;
    effects_result(py, &res, failure)
}

#[cfg(feature = "python-module")]
#[pymodule]
#[pyo3(name = "_native")]
fn native_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let _ = crate::NATIVE.set(m.py(), m.clone().unbind());
    m.add_function(wrap_pyfunction!(crate::unpickled_error, m)?)?;
    m.add_function(wrap_pyfunction!(crate::from_keys_file_py, m)?)?;
    m.add_function(wrap_pyfunction!(crate::from_lua_py, m)?)?;
    m.add_function(wrap_pyfunction!(crate::from_config_vdf_py, m)?)?;
    m.add_function(wrap_pyfunction!(crate::keydb_load_py, m)?)?;
    m.add_function(wrap_pyfunction!(crate::manifesthub_load_py, m)?)?;
    m.add_function(wrap_pyfunction!(crate::corroborate_py, m)?)?;
    m.add_function(wrap_pyfunction!(crate::resolve_py, m)?)?;
    m.add_function(wrap_pyfunction!(crate::attach_flag_key_py, m)?)?;
    Ok(())
}
