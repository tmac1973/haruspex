//! ONNX Runtime's setup. It allows one for the whole process, so memory's
//! embedder and the turn detector share this one.

use crate::sync_util::LockExt;
use ort::environment::Environment;
use std::sync::Mutex;

/// The process's ONNX Runtime, set up the first time someone asks.
pub fn environment() -> Result<Environment, String> {
    static SHARED: Mutex<Option<Environment>> = Mutex::new(None);
    let mut shared = SHARED.lock_or_recover();
    if let Some(environment) = &*shared {
        return Ok(environment.clone());
    }
    let environment = ort::init()
        .build()
        .map_err(|e| format!("Couldn't set up ONNX Runtime: {e}"))?;
    Ok(shared.insert(environment).clone())
}
