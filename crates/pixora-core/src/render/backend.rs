//! Render backend port and the mandatory CPU reference backend.

use crate::document::DocumentSnapshot;
use crate::render::compositor::Compositor;
use crate::render::request::RenderRequest;
use crate::render::surface::Surface;
use crate::util::CoreResult;

/// Backend capable of rendering a scene region to an RGBA8 surface.
///
/// The CPU implementation is the reference; a future GPU presentation backend
/// must match it bit-for-bit for the golden vector suite.
pub trait RenderBackend {
    /// Renders `request` from an immutable snapshot.
    fn render_scene_region(
        &mut self,
        snapshot: &DocumentSnapshot,
        request: &RenderRequest,
    ) -> CoreResult<Surface>;

    /// Reads back straight RGBA8 bytes from a rendered surface.
    fn readback(&self, surface: &Surface) -> CoreResult<Vec<u8>> {
        Ok(surface.bytes().to_vec())
    }
}

/// CPU reference render backend (delegates to [`Compositor`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct CpuRenderBackend;

impl CpuRenderBackend {
    /// Creates a CPU backend.
    pub fn new() -> Self {
        Self
    }
}

impl RenderBackend for CpuRenderBackend {
    fn render_scene_region(
        &mut self,
        snapshot: &DocumentSnapshot,
        request: &RenderRequest,
    ) -> CoreResult<Surface> {
        Compositor::render(snapshot.document(), request)
    }
}
