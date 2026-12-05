//! [`PageRunner`] on a real browser: one headless browser per call, drawing
//! WebGL on the CPU (`BrowserProcess::launch_for_webgl`).

use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

use super::{Page, PageRunner, OPEN_TIMEOUT};
use crate::proxy::browser::cdp::CdpTab;
use crate::proxy::browser::process::BrowserProcess;
use crate::proxy::browser::DetectedBrowser;

pub(crate) struct ChromeRunner {
    browser: DetectedBrowser,
}

impl ChromeRunner {
    pub(crate) fn new(browser: DetectedBrowser) -> Self {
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
        let process = launched.map_err(|e| e.to_string())??;
        Ok(Box::new(ChromePage { process, tab: None }))
    }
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
