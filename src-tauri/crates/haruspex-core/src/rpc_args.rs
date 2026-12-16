//! The argument, result and threading helpers every RPC dispatcher shares:
//! core's HTTP API, the services' host commands and the server's admin
//! commands. One wording for a bad argument, so a browser sees the same error
//! whichever dispatcher refused it.

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

/// The error text for arguments that don't fit the command.
pub fn bad_args_message(err: impl std::fmt::Display) -> String {
    format!("Invalid RPC arguments: {err}")
}

/// A command's arguments, as `T`.
pub fn parse<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(bad_args_message)
}

/// A command's result, as JSON.
pub fn to_json<T: Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}

/// Run blocking work off the async threads.
pub async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Args {
        #[allow(dead_code)]
        id: String,
    }

    #[test]
    fn parse_names_bad_arguments() {
        let err = parse::<Args>(serde_json::json!({})).err().unwrap();
        assert!(err.starts_with("Invalid RPC arguments: "), "{err}");
    }

    #[tokio::test]
    async fn blocking_returns_the_result() {
        assert_eq!(blocking(|| Ok(2)).await, Ok(2));
    }
}
