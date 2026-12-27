use gpui_kit::{AssetSource, Result, SharedString, assets::Assets};
use std::borrow::Cow;

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        CirclePlus,
        Pencil,
        Trash,
        Square,
        MousePointer2,
        Grid2x2,
        PaintBucket,
        TextCursorInput,
        Minus,
        Plus,
        MoveUpRight,
        Type,
        ScanText,
        Download,
        GripVertical,
        Film,
        Mic,
        MicOff,
        Volume2,
        VolumeX,
        Image
    ]
);

/// Default component assets plus the additional icons used by Rotor's controls.
pub struct UiAssets;

impl AssetSource for UiAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let search_icon: Option<&'static [u8]> = match path {
            "search/ai.svg" => Some(include_bytes!("search_icons/ai.svg")),
            "search/search.svg" => Some(include_bytes!("search_icons/search.svg")),
            "search/admin.svg" => Some(include_bytes!("search_icons/admin.svg")),
            "search/folder.svg" => Some(include_bytes!("search_icons/folder.svg")),
            _ => None,
        };
        if let Some(bytes) = search_icon {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        match ExtraIcons.load(path)? {
            Some(bytes) => Ok(Some(bytes)),
            None => Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.extend(
            [
                "search/search.svg",
                "search/ai.svg",
                "search/admin.svg",
                "search/folder.svg",
            ]
            .into_iter()
            .filter(|icon| icon.starts_with(path))
            .map(SharedString::from),
        );
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::assets::IconName;

    #[test]
    fn toolbar_icons_load_from_application_assets() {
        for icon in [
            IconName::ArrowRight,
            IconName::GripVertical,
            IconName::Film,
            IconName::Mic,
            IconName::MicOff,
            IconName::Volume2,
            IconName::VolumeX,
            IconName::Image,
            IconName::Pause,
            IconName::Play,
            IconName::FolderOpen,
            IconName::ChevronLeft,
            IconName::Square,
            IconName::MousePointer2,
            IconName::Grid2x2,
            IconName::PaintBucket,
            IconName::TextCursorInput,
            IconName::Trash,
            IconName::Minus,
            IconName::Plus,
            IconName::MoveUpRight,
            IconName::Type,
            IconName::Undo2,
            IconName::Pencil,
        ] {
            let path = icon.path();
            let bytes = UiAssets
                .load(&path)
                .expect("icon resource should load")
                .unwrap_or_else(|| panic!("missing toolbar icon: {path}"));
            assert!(
                std::str::from_utf8(&bytes)
                    .expect("SVG should be UTF-8")
                    .contains("<svg"),
                "invalid toolbar icon: {path}"
            );
        }
    }
}
