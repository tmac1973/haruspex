//! Classify llama-server log lines into the small set of signals the
//! supervisor cares about: "is this a GPU-init failure?" (the
//! supervisor stashes the line as the CPU-fallback reason and respawns
//! on CPU after the child exits) and "is this a context/KV-cache
//! allocation failure?" (the supervisor backs the context size down
//! one ladder rung and retries on the same device).
//!
//! Extracted as a free function so the output-reader task in mod.rs
//! can match on a typed enum instead of an ad-hoc boolean, and so
//! the pattern list can be unit-tested without the rest of the
//! lifecycle machinery.

/// Substring patterns that — combined with a generic error word —
/// flag a stderr line as a GPU-init failure. Case-insensitive: the
/// classifier lowercases the line before matching.
const GPU_ERROR_PATTERNS: &[&str] = &[
    "vulkan",
    "vk_",
    "GGML_CUDA",
    "metal",
    "gpu",
    "failed to initialize",
    "no device found",
    "out of memory",
];

/// Known-benign lines that contain error words but signal nothing wrong.
/// llama.cpp's auto-fit step (`common_fit_params`) logs "failed to fit
/// params to free device memory: n_gpu_layers already set by user to 99,
/// abort" whenever we pin the layer count — the "abort" is the fit *step*
/// declining to override our value, after which loading proceeds normally.
/// The same happens for a tensor split or `-ot` override a power user puts
/// in extra args. Without this exclusion the line matches the GPU patterns
/// ("gpu" + "fail") and arms a spurious CPU fallback.
///
/// Only the "already set by user" form is benign. With RAM offload on we
/// leave the layer count to fit, and a fit that genuinely fails is a real
/// warning sign; if the load then dies, the CPU fallback is the right answer.
const BENIGN_PATTERNS: &[&str] = &["already set by user"];

/// Substring patterns that name multi-token prediction / speculative
/// decoding as the failing subsystem. Only reachable when the supervisor
/// passed `--spec-type draft-mtp`, so a match means the one flag we can
/// safely drop is implicated. `draft model` and `nextn` are included because
/// llama.cpp reports MTP failures through the generic speculative-decoding
/// paths (`common_speculative_impl_draft_mtp`, the `ctx_dft` assert).
const MTP_ERROR_PATTERNS: &[&str] = &["mtp", "speculative", "draft model", "nextn", "spec-type"];

/// Substring patterns that flag a line as a *context-dependent*
/// allocation failure — the KV cache and compute buffers are the parts
/// of llama-server's memory footprint that scale with `--ctx-size`, so
/// these are the failures a smaller context can actually fix. Weights
/// that don't fit fail earlier with device-alloc lines that match only
/// the GPU patterns, and keep going straight to CPU fallback.
const CTX_ALLOC_ERROR_PATTERNS: &[&str] = &[
    "kv cache",
    "kv buffer",
    "compute buffer",
    "failed to initialize the context",
    "failed to create context",
];

/// What a log line means to the supervisor. `None` is the common case
/// (plain progress logs flow straight to the ring buffer without
/// triggering any state change).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LogSignal {
    /// Line contains a context-allocation pattern AND a generic error
    /// word. The supervisor backs the context size down one rung and
    /// retries. Checked before `GpuError` — KV-cache failure lines
    /// (e.g. "failed to initialize the context") also match the GPU
    /// patterns, and retrying with a smaller context on the GPU beats
    /// falling back to CPU.
    CtxAllocError,
    /// Line contains a GPU-init pattern AND a generic error word
    /// ("error" / "fail" / "not found"). The supervisor uses this to
    /// (a) flag the current start as having tripped GPU init, and (b)
    /// preserve the first such line as the CPU-fallback reason.
    GpuError,
    /// Line names MTP / speculative decoding as the failure. Checked
    /// FIRST: these lines also match the GPU patterns (a Vulkan MTP
    /// assert says both), and dropping one optional decode flag is a
    /// smaller loss than falling back to CPU or shrinking the context.
    MtpError,
    /// Nothing actionable — just append to the log ring buffer.
    None,
}

/// Classify a single line of llama-server stderr/stdout.
pub(super) fn classify(line: &str) -> LogSignal {
    let lower = line.to_lowercase();
    let has_error_word =
        lower.contains("error") || lower.contains("fail") || lower.contains("not found");
    if !has_error_word {
        return LogSignal::None;
    }
    if BENIGN_PATTERNS.iter().any(|p| lower.contains(p)) {
        return LogSignal::None;
    }
    if MTP_ERROR_PATTERNS.iter().any(|p| lower.contains(p)) {
        return LogSignal::MtpError;
    }
    if CTX_ALLOC_ERROR_PATTERNS.iter().any(|p| lower.contains(p)) {
        return LogSignal::CtxAllocError;
    }
    if GPU_ERROR_PATTERNS.iter().any(|p| lower.contains(p)) {
        return LogSignal::GpuError;
    }
    LogSignal::None
}

/// The level a llama-server output line goes to the app log at, from stdout
/// or stderr. llama-server writes its routine progress to stderr, so the
/// stream says nothing about severity: a line that says it failed or errored
/// is a warning, and the rest is info. The known-benign lines stay info.
pub fn output_level(line: &str) -> log::Level {
    let lower = line.to_lowercase();
    if BENIGN_PATTERNS.iter().any(|p| lower.contains(p)) {
        return log::Level::Info;
    }
    let says_failed = lower.contains("error")
        || lower.contains("failed")
        || lower.contains("ggml_assert")
        || lower.contains("exception");
    if says_failed {
        log::Level::Warn
    } else {
        log::Level::Info
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_line_is_a_warning_and_progress_is_info() {
        assert_eq!(
            output_level("error: failed to load model '/m/q.gguf'"),
            log::Level::Warn
        );
        assert_eq!(
            output_level("GGML_ASSERT(ctx_tgt && ctx_dft) failed"),
            log::Level::Warn
        );
        assert_eq!(
            output_level("srv  update_slots: all slots are idle"),
            log::Level::Info
        );
        assert_eq!(
            output_level(
                "failed to fit params to free device memory: n_gpu_layers already set by user to 99, abort"
            ),
            log::Level::Info
        );
    }

    #[test]
    fn detect_mtp_error_ahead_of_the_gpu_and_ctx_signals() {
        // The assert llama.cpp raises when the MTP draft context is missing —
        // it names both MTP and the GPU backend, and MTP must win.
        assert_eq!(
            classify(
                "GGML_ASSERT(ctx_tgt && ctx_dft && \"MTP requires ctx_tgt and ctx_dft\") failed"
            ),
            LogSignal::MtpError
        );
        assert_eq!(
            classify("error: unknown speculative type: mtp"),
            LogSignal::MtpError
        );
        assert_eq!(
            classify("vulkan: failed to allocate MTP draft context"),
            LogSignal::MtpError
        );
    }

    #[test]
    fn detect_gpu_error_vulkan() {
        assert_eq!(
            classify("vulkan: failed to initialize device"),
            LogSignal::GpuError
        );
        assert_eq!(
            classify("VK_ERROR_OUT_OF_DEVICE_MEMORY: vulkan failed"),
            LogSignal::GpuError
        );
    }

    #[test]
    fn detect_gpu_error_metal() {
        assert_eq!(classify("metal device not found"), LogSignal::GpuError);
        assert_eq!(
            classify("Metal error: failed to compile"),
            LogSignal::GpuError
        );
    }

    #[test]
    fn detect_ctx_alloc_error() {
        assert_eq!(
            classify("llama_kv_cache_unified: failed to allocate buffer for kv cache"),
            LogSignal::CtxAllocError
        );
        assert_eq!(
            classify("llama_init_from_model: failed to initialize the context"),
            LogSignal::CtxAllocError
        );
        assert_eq!(
            classify(
                "ggml_gallocr_reserve_n: failed to allocate Vulkan0 compute buffer of size 12345"
            ),
            LogSignal::CtxAllocError
        );
        assert_eq!(
            classify("common_init_from_params: failed to create context with model 'foo.gguf'"),
            LogSignal::CtxAllocError
        );
    }

    #[test]
    fn ctx_alloc_takes_priority_over_gpu() {
        // A KV-cache failure on a GPU backend matches both pattern sets;
        // the context signal must win so the supervisor retries smaller
        // on the GPU instead of falling back to CPU.
        assert_eq!(
            classify("ggml_vulkan: failed to allocate buffer for kv cache"),
            LogSignal::CtxAllocError
        );
        // Weights-don't-fit device alloc stays a plain GPU error.
        assert_eq!(
            classify("ggml_vulkan: Device memory allocation of size 999 failed"),
            LogSignal::GpuError
        );
    }

    #[test]
    fn detect_gpu_error_no_false_positives() {
        assert_eq!(classify("loading model from file"), LogSignal::None);
        assert_eq!(classify("server listening on port 8765"), LogSignal::None);
        assert_eq!(
            classify("error parsing config file"),
            LogSignal::None,
            "generic 'error' without a GPU keyword should not match"
        );
        assert_eq!(
            classify("vulkan extension supported"),
            LogSignal::None,
            "GPU keyword without an error word should not match"
        );
        assert_eq!(
            classify("llama_kv_cache: size = 1024.00 MiB"),
            LogSignal::None,
            "KV-cache progress line without an error word should not match"
        );
    }

    #[test]
    fn fit_params_abort_is_benign() {
        // Logged on every start by newer llama.cpp builds because we pass
        // --n-gpu-layers explicitly; the model loads fine afterwards. Must
        // not arm the CPU fallback (it contains "gpu" + "fail").
        assert_eq!(
            classify(
                "common_fit_params: failed to fit params to free device memory: \
                 n_gpu_layers already set by user to 99, abort"
            ),
            LogSignal::None
        );
        assert_eq!(
            classify(
                "common_fit_params: failed to fit params to free device memory: \
                 model_params::tensor_buft_overrides already set by user, abort"
            ),
            LogSignal::None
        );
    }

    /// A fit that fails for any other reason under RAM offload is not
    /// excused: if the GPU load then dies, the CPU fallback has to arm.
    #[test]
    fn a_genuine_fit_failure_is_not_excused() {
        assert_eq!(
            classify(
                "common_fit_params: failed to fit params to free device memory: \
                 cannot fit model on gpu"
            ),
            LogSignal::GpuError
        );
    }
}
