//! Compile the vendored drawable mailbox directly, so its lifecycle test runs
//! here: Cargo does not run a vendored crate's own tests.
#![cfg(all(target_os = "macos", feature = "test-support"))]

mod renderer {
    pub use gpui_platform_apple::metal_renderer::MetalRenderer;
}

#[allow(
    clippy::all,
    clippy::pedantic,
    dead_code,
    unsafe_code,
    reason = "vendored source keeps upstream's style"
)]
#[rustfmt::skip]
#[path = "../../../third-party/vendor/gpui_platform_macos-0.3.0/src/drawable_request.rs"]
mod drawable_request;

/// Presenting with display sync off to an external display matches a macOS
/// kernel panic. See `docs/agents/window-presentation.md`.
#[test]
fn window_layers_keep_display_sync_on() {
    let renderer =
        renderer::MetalRenderer::new(std::sync::Arc::default(), false, false)
            .expect("create a Metal renderer");
    let layer = renderer.layer().expect("a window renderer has a layer");
    assert!(layer.displaySyncEnabled());
}
