//! [`PageRunner`] on a real browser: one headless browser per call, drawing
//! WebGL on the CPU (`BrowserProcess::launch_for_webgl`).

use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

use super::{Page, PageRunner, OPEN_TIMEOUT};
use crate::proxy::browser::cdp::CdpTab;
use crate::proxy::browser::process::BrowserProcess;
use crate::proxy::browser::DetectedBrowser;

pub struct ChromeRunner {
    browser: DetectedBrowser,
}

impl ChromeRunner {
    pub fn new(browser: DetectedBrowser) -> Self {
        Self { browser }
    }
}

/// A launch still under way. Dropped before it finishes (the turn was
/// stopped), it closes the browser once it is up: killing the process the
/// app spawned leaves Chrome's own tree running (see `BrowserProcess::close`).
struct Launching(Option<tokio::task::JoinHandle<Result<BrowserProcess, String>>>);

impl Drop for Launching {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            tokio::spawn(async move {
                if let Ok(Ok(mut process)) = handle.await {
                    process.close().await;
                }
            });
        }
    }
}

#[async_trait]
impl PageRunner for ChromeRunner {
    async fn start(&self) -> Result<Box<dyn Page>, String> {
        let browser = self.browser.clone();
        let mut launching = Launching(Some(tokio::task::spawn_blocking(move || {
            BrowserProcess::launch_for_webgl(&browser)
        })));
        let handle = launching.0.as_mut().expect("just set");
        let launched = handle.await;
        launching.0 = None;
        let process = launched.map_err(|e| e.to_string())?.map_err(|e| {
            let container = crate::command_sandbox::in_container();
            explain_start_failure(e, container)
        })?;
        Ok(Box::new(ChromePage { process, tab: None }))
    }
}

/// `error`, and in a container what usually causes it: Chromium ends at once
/// when it can't make the namespaces of its own sandbox, which Docker refuses
/// by default. The page runs code a model wrote, so the sandbox stays on.
fn explain_start_failure(error: String, container: bool) -> String {
    if !container || !error.contains("exited during startup") {
        return error;
    }
    format!(
        "{error}. Haruspex is running in a container, which may refuse the browser's sandbox: \
         start the container with --security-opt seccomp=unconfined (Docker), and on an \
         AppArmor host --security-opt apparmor=haruspex-container as well."
    )
}

struct ChromePage {
    process: BrowserProcess,
    tab: Option<CdpTab>,
}

#[async_trait]
impl Page for ChromePage {
    async fn open(&mut self, url: &str) -> Result<(), String> {
        self.tab = Some(CdpTab::open(self.process.port, url, OPEN_TIMEOUT).await?);
        Ok(())
    }

    async fn evaluate(&mut self, expression: &str, timeout: Duration) -> Result<Value, String> {
        let tab = self.tab.as_mut().ok_or("no page is open")?;
        tab.evaluate(expression, timeout).await
    }

    async fn close(mut self: Box<Self>) {
        if let Some(tab) = self.tab.take() {
            tab.close().await;
        }
        self.process.close().await;
    }
}

#[cfg(test)]
mod tests {
    use super::explain_start_failure;

    #[test]
    fn a_browser_that_ends_at_once_in_a_container_names_the_sandbox() {
        let ended = "browser exited during startup (signal: 5)".to_string();
        let said = explain_start_failure(ended.clone(), true);
        assert!(said.starts_with(&ended), "{said}");
        assert!(said.contains("seccomp=unconfined"), "{said}");
        assert_eq!(explain_start_failure(ended.clone(), false), ended);
        let slow = "browser did not open a debugging port in time".to_string();
        assert_eq!(explain_start_failure(slow.clone(), true), slow);
    }
}
