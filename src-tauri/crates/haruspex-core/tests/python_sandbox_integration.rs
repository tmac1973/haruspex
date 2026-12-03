//! Integration tests for the host-side sandboxed Python runner in `haruspex-core`.

use std::sync::Arc;

use haruspex_core::secrets::SecretRedactor;
use haruspex_core::tools::native::python::{
    PythonExecutionRequest, PythonSandboxConfig, PythonSandboxRunner, UvPythonSandboxRunner,
};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn runs_python_captures_files_redacts_secrets_blocks_network_and_enforces_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = PythonSandboxConfig::for_data_dir(dir.path());
    cfg.install_core_packages = false;
    let runner = Arc::new(UvPythonSandboxRunner::new(cfg));
    let redactor = SecretRedactor::new();
    redactor.register("sk-super-secret-token-999");

    // 1. Basic stdout + file output in scratch dir + secret redaction.
    let res = runner
        .run(
            PythonExecutionRequest {
                session_id: "sess-1".into(),
                code: "print('sum=', 20 + 22)\nprint('leak=sk-super-secret-token-999')\nwith open('out.txt', 'w') as f:\n    f.write('hello')\n".into(),
                workdir: None,
                timeout_secs: Some(10),
                allow_network: false,
            },
            &redactor,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(res.ok, "stderr: {}", res.stderr);
    assert!(res.stdout.contains("sum= 42"));
    assert!(!res.stdout.contains("sk-super-secret-token-999"));
    assert!(res.created_files.iter().any(|p| p.ends_with("out.txt")));

    // 2. Network disabled blocks socket creation.
    let net_res = runner
        .run(
            PythonExecutionRequest {
                session_id: "sess-1".into(),
                code: "import socket; socket.socket()".into(),
                workdir: None,
                timeout_secs: Some(10),
                allow_network: false,
            },
            &redactor,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(!net_res.ok);
    assert!(net_res.stderr.contains("Network access is disabled"));

    // 3. Timeout kills runaway loops.
    let timeout_err = runner
        .run(
            PythonExecutionRequest {
                session_id: "sess-1".into(),
                code: "import time; time.sleep(5)".into(),
                workdir: None,
                timeout_secs: Some(1),
                allow_network: false,
            },
            &redactor,
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(timeout_err.contains("timed out"));

    // 4. Matplotlib plt.show() + plt.close() auto-captures PNG data URL artifact.
    let mpl_res = runner
        .run(
            PythonExecutionRequest {
                session_id: "sess-1".into(),
                code: "import matplotlib.pyplot as plt\nplt.plot([1, 2, 3])\nplt.show()\nplt.close()\n".into(),
                workdir: None,
                timeout_secs: Some(15),
                allow_network: false,
            },
            &redactor,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    if mpl_res.ok {
        assert_eq!(
            mpl_res.image_data_urls.len(),
            1,
            "expected 1 captured PNG from plt.show()+plt.close(), created={:?}",
            mpl_res.created_files
        );
        assert!(mpl_res.image_data_urls[0].starts_with("data:image/png;base64,"));
    }

    // 5. Reset cleans scratch dir.
    runner.reset_session("sess-1").await.unwrap();
}
