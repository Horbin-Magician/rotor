use super::*;

impl Services {
    pub async fn render_canvas<
        T: image::GenericImageView<Pixel = image::Rgba<u8>> + Send + Sync + 'static,
    >(
        &self,
        image: Arc<T>,
        scene: rotor_canvas::Scene,
        output: rotor_canvas::ImageSize,
    ) -> Result<Arc<RgbaImage>, String> {
        self.ensure_running()?;
        let permit = self
            .slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| "canvas rendering service is closed")?;
        self.ensure_running()?;
        let fonts = self.canvas_fonts.clone();
        self.runtime()
            .spawn_blocking(move || {
                let _permit = permit;
                let image = image.as_ref();
                if scene.has_text() {
                    let renderer = {
                        let mut loaded = lock(&fonts);
                        if loaded.is_none() {
                            *loaded = Some(Arc::new(rotor_canvas::Renderer::with_system_fonts()?));
                        }
                        loaded.as_ref().unwrap().clone()
                    };
                    renderer.render(image, &scene, output).map(Arc::new)
                } else {
                    rotor_canvas::Renderer::without_fonts()
                        .render(image, &scene, output)
                        .map(Arc::new)
                }
            })
            .await
            .map_err(|error| error.to_string())?
    }

    fn submit_pin(
        &self,
        command: impl FnOnce(OperationId) -> PinCommand,
    ) -> Result<OperationId, String> {
        self.ensure_running()?;
        let id = next_operation();
        self.pins.submit(command(id))?;
        Ok(id)
    }

    pub fn restore_pins(&self) -> Result<OperationId, String> {
        self.submit_pin(|id| PinCommand::Restore { id })
    }
    /// The image already contains just the selection. Keep its monitor origin in image_rect.
    pub fn create_pin(
        &self,
        image: Arc<RgbaImage>,
        config: crate::ShotterConfig,
    ) -> Result<OperationId, String> {
        self.submit_pin(|id| PinCommand::Create { id, image, config })
    }
    pub fn update_pin(
        &self,
        pin_id: u32,
        config: crate::ShotterConfig,
    ) -> Result<OperationId, String> {
        self.submit_pin(|id| PinCommand::Update { id, pin_id, config })
    }
    pub fn delete_pin(&self, pin_id: u32) -> Result<OperationId, String> {
        self.submit_pin(|id| PinCommand::Delete { id, pin_id })
    }
    /// The canvas has already applied the viewport and annotations.
    pub fn export_pin_frame(
        &self,
        pin_id: Option<u32>,
        image: Arc<RgbaImage>,
        target: crate::PinExportTarget,
    ) -> Result<OperationId, String> {
        self.submit_pin(|id| PinCommand::ExportFrame {
            id,
            pin_id,
            image,
            target,
        })
    }
}
