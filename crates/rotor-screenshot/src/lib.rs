pub mod detection;
pub mod monitor;
pub mod ocr;
pub mod pin_store;
pub mod recorder;
pub mod session;
pub mod shotter_record;
pub mod stitch;

fn check_cancelled(cancelled: &impl Fn() -> bool) -> Result<(), String> {
    if cancelled() {
        Err("Image operation cancelled".into())
    } else {
        Ok(())
    }
}
