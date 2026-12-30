//! Test-only agent stub for the command face: a real [`phi_agent::PhiAgent`]
//! whose LLM provider panics if the model is ever reached. The command face
//! settles locally — a test that trips the stub is a test that caught a
//! fall-through into a model turn.

use std::sync::Arc;

use phi_agent::llm_trait;

/// The provider the stub agent is wired to. Both methods panic: the command
/// face must never reach the model.
pub(crate) struct StubProvider;

#[async_trait::async_trait]
impl llm_trait::LlmProvider for StubProvider {
    async fn stream(
        &self,
        _request: llm_trait::ChatRequest,
    ) -> Result<llm_trait::ChatStream, llm_trait::LlmError> {
        panic!("the command face must never reach the model");
    }

    async fn chat(
        &self,
        _request: llm_trait::ChatRequest,
    ) -> Result<llm_trait::ChatResponse, llm_trait::LlmError> {
        panic!("the command face must never reach the model");
    }

    fn capabilities(&self) -> llm_trait::Capabilities {
        Default::default()
    }

    fn info(&self) -> llm_trait::ProviderInfo {
        llm_trait::ProviderInfo {
            name: "stub".to_string(),
            model: "stub".to_string(),
            version: None,
        }
    }
}

/// The build path (agent-works prompt composition) calls `block_in_place`
/// and spawns the multi-agent event forwarder, which needs a live multi-thread
/// runtime — `#[tokio::test]` is current_thread by default and the trace
/// probes are thread-local, so the stub agent builds once on a
/// process-global runtime of its own instead of forcing test flavors.
fn build_runtime() -> &'static tokio::runtime::Runtime {
    static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("stub runtime builds")
    })
}

/// A [`phi_agent::PhiAgent`] wired to [`StubProvider`] — enough agent for
/// command-face tests (sessions, history, the steer queue). The build runs on
/// a plain thread (the test thread's `current_thread` context would panic
/// `block_in_place` even under an `enter()` guard).
pub(crate) fn stub_agent() -> Arc<phi_agent::PhiAgent> {
    let rt = build_runtime();
    std::thread::spawn(move || {
        let _guard = rt.enter();
        let builder =
            phi_agent::PhiAgent::builder(Arc::new(StubProvider), "test system prompt".into());
        let config = phi_agent::PhiAgentConfig {
            model: "stub".to_string(),
            ..Default::default()
        };
        Arc::new(phi_agent::PhiAgent::build(builder, config).expect("stub agent builds"))
    })
    .join()
    .expect("stub build thread")
}
