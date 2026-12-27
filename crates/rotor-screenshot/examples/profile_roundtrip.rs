//! Synthetic native configuration and pin persistence roundtrip.
//! Does not capture the desktop or open any windows.
use rotor_canvas::{Annotation, Color, ImagePoint};
use rotor_common::ConfigService;
use rotor_screenshot::{
    pin_store::{source_crop, PinStore},
    shotter_record::ShotterConfig,
};
use std::{fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let directory = PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or("usage: profile_roundtrip <new fixture directory>")?,
    );
    fs::create_dir(&directory)?;
    let directory = directory.canonicalize()?;
    let native = directory.join("native");
    fs::create_dir_all(native.join("pins/images"))?;
    fs::write(
        native.join("config.toml"),
        "theme = '1'\nfuture_key = 'keep me'\nquick_actions = '[]'\n",
    )?;
    fs::write(
        native.join("pins/record.toml"),
        "future_top = 'keep me'\n[future_section]\nvalue = 'keep me'\n",
    )?;
    let image = image::RgbaImage::from_fn(8, 8, |x, y| {
        image::Rgba([x as u8 * 20, y as u8 * 20, 90, 255])
    });
    let mut settings = ConfigService::load_from(&native)?;
    let saved = settings.set_many([("theme".into(), "2".into())])?;
    assert_eq!(saved["future_key"], "keep me");
    assert_eq!(ConfigService::load_from(&native)?.snapshot(), saved);
    let mut store = PinStore::load_from(&native)?;
    let annotations = vec![
        Annotation::Redaction {
            start: ImagePoint { x: 0., y: 0. },
            end: ImagePoint { x: 2., y: 2. },
        },
        Annotation::Text {
            origin: ImagePoint { x: 2., y: 2. },
            text: "sample".into(),
            font_size: 2.,
            color: Color::RED,
        },
        Annotation::Mosaic {
            start: ImagePoint { x: 4., y: 4. },
            end: ImagePoint { x: 8., y: 8. },
            block_size: 4,
        },
    ];
    let id = store.create(
        &image,
        ShotterConfig {
            annotations: annotations.clone(),
            monitor_pos: (-1920, 0),
            monitor_size: (1920, 1080),
            rect: (102, 201, 4, 6),
            image_rect: (100, 200, 8, 8),
            offset: (-1800, 40),
            zoom_factor: 100,
            mask_label: "ssmask-1".into(),
            minimized: false,
        },
    )?;
    let (pins, warnings) = store.load_pins();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(pins.len(), 1);
    let mut config = pins[0].config.clone();
    assert_eq!(config.annotations, annotations);
    config.annotations[1] = config.annotations[1]
        .translated(1., 0.)
        .recolored(Color([0, 128, 255, 255]));
    let edited_annotations = config.annotations.clone();
    assert_eq!(source_crop(&config, 8, 8)?, (2, 1, 4, 6));
    config.zoom_factor = 200;
    config.offset = (-1750, 60);
    store.update(id, config)?;
    let native_text = fs::read_to_string(native.join("pins/record.toml"))?;
    let document: toml::Value = toml::from_str(&native_text)?;
    assert_eq!(document["future_top"].as_str(), Some("keep me"));
    assert_eq!(
        document["future_section"]["value"].as_str(),
        Some("keep me")
    );
    assert_eq!(
        image::open(native.join(format!("pins/images/{id}.png")))?.to_rgba8(),
        image
    );
    assert_eq!(
        fs::read_to_string(native.join("pins/record.toml"))?,
        native_text
    );
    let (pins, warnings) = PinStore::load_from(&native)?.load_pins();
    assert!(warnings.is_empty());
    assert_eq!(pins[0].config.annotations, edited_annotations);
    assert_eq!(pins[0].config.zoom_factor, 200);
    assert_eq!(pins[0].config.offset, (-1750, 60));
    println!(
        "Native config and pin roundtrip passed at {}",
        directory.display()
    );
    Ok(())
}
