use super::*;

impl PinView {
    pub(in crate::pin) fn canvas_element(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let transform = self.transform();
        let scale_x = self.canvas_scale();
        let scale_y = scale_x;
        let mut layer = div().size_full().overflow_hidden();
        for tile in self.image.tiles.iter() {
            let crop = transform.crop;
            if tile.x >= crop.x + crop.width
                || tile.y >= crop.y + crop.height
                || tile.x + tile.width <= crop.x
                || tile.y + tile.height <= crop.y
            {
                continue;
            }
            layer = layer.child(
                img(tile.render.clone())
                    .absolute()
                    .left(px(
                        ((f64::from(tile.x) - f64::from(transform.crop.x)) * scale_x) as f32,
                    ))
                    .top(px(
                        ((f64::from(tile.y) - f64::from(transform.crop.y)) * scale_y) as f32,
                    ))
                    .w(px((f64::from(tile.width) * scale_x) as f32))
                    .h(px((f64::from(tile.height) * scale_y) as f32)),
            );
        }
        let key = (self.canvas.document.revision(), scale_y.to_bits());
        if self.canvas.display_key != Some(key) {
            let reuse = self
                .canvas
                .display_key
                .is_some_and(|previous| previous.1 == key.1);
            self.canvas.display = Arc::new(
                self.canvas
                    .document
                    .scene()
                    .annotations
                    .iter()
                    .enumerate()
                    .map(|(index, annotation)| {
                        if let Some(mark) = self.canvas.display.get(index)
                            && (reuse || annotation.text_content().is_none())
                            && mark.annotation == *annotation
                        {
                            return mark.clone();
                        }
                        Arc::new(DisplayMark::new(
                            annotation.clone(),
                            scale_y,
                            window,
                            &self.image,
                        ))
                    })
                    .collect(),
            );
            self.canvas.display_key = Some(key);
        }
        let display = self.canvas.display.clone();
        let weak = cx.weak_entity();
        let preview = self.mode.editing().and_then(Editing::stroke).cloned();
        let selection = self.mode.editing().and_then(|editing| editing.selected);
        let moving = selection.is_some() && preview.is_some();
        let moved_preview = moving
            .then(|| DisplayMark::new(preview.clone().unwrap(), scale_y, window, &self.image));
        let selection_outline = preview
            .as_ref()
            .filter(|_| moving)
            .or_else(|| {
                selection.and_then(|index| self.canvas.document.scene().annotations.get(index))
            })
            .map(|mark| {
                let (start, end) = mark.bounds();
                Annotation::Rectangle {
                    start,
                    end,
                    style: StrokeStyle {
                        color: Color([40, 150, 255, 255]),
                        width: 1. / scale_y,
                    },
                }
            });
        let dragging = self.mode.canvas_drag();
        let cursor = match self.mode.editing().map(Editing::tool) {
            None => self.crop_cursor(),
            Some(Tool::Text) => CursorStyle::IBeam,
            Some(_) => CursorStyle::Crosshair,
        };
        layer = layer.child(
            canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |bounds, hitbox, window, cx| {
                    window.set_cursor_style(cursor, &hitbox);
                    if dragging {
                        window.capture_pointer(hitbox.id);
                    }
                    for (index, mark) in display.iter().enumerate() {
                        if moving && selection == Some(index) {
                            continue;
                        }
                        mark.paint(transform, bounds.origin, window, cx);
                    }
                    if let Some(mark) = &moved_preview {
                        mark.paint(transform, bounds.origin, window, cx);
                    } else if let Some(annotation) = &preview {
                        paint_preview(annotation, transform, bounds.origin, window);
                    }
                    if let Some(outline) = &selection_outline {
                        paint_preview(outline, transform, bounds.origin, window);
                    }
                    let down_view = weak.clone();
                    let down_hitbox = hitbox.clone();
                    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble
                            && event.button == MouseButton::Left
                            && down_hitbox.is_hovered(window)
                        {
                            let capture = down_view
                                .update(cx, |this, cx| {
                                    this.begin_mark(event.position - bounds.origin, window, cx)
                                })
                                .unwrap_or(false);
                            if capture {
                                window.capture_pointer(down_hitbox.id);
                            }
                            cx.stop_propagation();
                        }
                    });
                    let move_view = weak.clone();
                    let move_hitbox = hitbox.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble
                            && (dragging || move_hitbox.is_hovered(window))
                        {
                            let _ = move_view.update(cx, |this, cx| {
                                if event.pressed_button != Some(MouseButton::Left)
                                    && this.mode.canvas_drag()
                                {
                                    this.end_mark(window, cx);
                                    return;
                                }
                                this.move_mark(event.position - bounds.origin, window, cx)
                            });
                        }
                    });
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                            let _ = weak.update(cx, |this, cx| {
                                if this.mode.is_cropping() {
                                    this.move_crop(event.position - bounds.origin, window, cx);
                                }
                                this.end_mark(window, cx);
                            });
                        }
                    });
                },
            )
            .absolute()
            .size_full(),
        );
        if let Some(editor) = self.mode.text_editor() {
            let origin = transform
                .to_view(editor.origin)
                .unwrap_or(ImagePoint { x: 0., y: 0. });
            let (left, top, width, height) =
                text_editor_bounds(origin, transform.width, transform.height);
            layer = layer.child(
                div()
                    .id("canvas-text-editor")
                    .absolute()
                    .left(px(left as f32))
                    .top(px(top as f32))
                    .w(px(width as f32))
                    .font_family(rotor_canvas::FONT_FAMILY)
                    .text_size(px(16.))
                    .occlude()
                    .child(
                        Input::new(&editor.input)
                            .h(px(height as f32))
                            .aria_label(self.t("标注文字", "Annotation text")),
                    ),
            );
        }
        layer.into_any_element()
    }
}

pub(super) fn text_editor_bounds(
    origin: ImagePoint,
    width: f64,
    height: f64,
) -> (f64, f64, f64, f64) {
    let editor_width = width.clamp(0., 320.);
    let editor_height = height.clamp(0., 40.);
    (
        origin.x.clamp(0., (width - editor_width).max(0.)),
        // Leave room for the toolbar and any status message.
        origin.y.clamp(0., (height - editor_height - 64.).max(0.)),
        editor_width,
        editor_height,
    )
}

impl DisplayMark {
    fn new(annotation: Annotation, scale: f64, window: &Window, image: &PreparedImage) -> Self {
        let lines = if let Some((_, text, font_size, color)) = annotation.text_content() {
            text.lines()
                .map(|text| {
                    let text: SharedString = text.to_owned().into();
                    window.text_system().shape_line(
                        text.clone(),
                        px((font_size * scale) as f32),
                        &[TextRun {
                            len: text.len(),
                            font: font(rotor_canvas::FONT_FAMILY),
                            color: rgba(u32::from_be_bytes(color.0)).into(),
                            ..Default::default()
                        }],
                        None,
                    )
                })
                .collect()
        } else {
            Vec::new()
        };
        let paths = if let Annotation::Mosaic {
            start,
            end,
            block_size,
        } = &annotation
        {
            rotor_canvas::mosaic_tiles(image, *start, *end, *block_size)
                .into_iter()
                .flat_map(|(rect, color)| {
                    outline_paths(
                        Outline::Fill(vec![
                            ImagePoint {
                                x: rect.x as f64,
                                y: rect.y as f64,
                            },
                            ImagePoint {
                                x: (rect.x + rect.width) as f64,
                                y: rect.y as f64,
                            },
                            ImagePoint {
                                x: (rect.x + rect.width) as f64,
                                y: (rect.y + rect.height) as f64,
                            },
                            ImagePoint {
                                x: rect.x as f64,
                                y: (rect.y + rect.height) as f64,
                            },
                        ]),
                        color,
                    )
                })
                .collect()
        } else {
            annotation_paths(&annotation)
        };
        Self {
            annotation,
            lines,
            paths,
        }
    }

    fn paint(
        &self,
        transform: ViewTransform,
        offset: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some((origin, _, font_size, _)) = self.annotation.text_content() {
            let scale = transform.height / transform.crop.height as f64;
            if let Some(origin) = transform.to_view(origin) {
                for (index, line) in self.lines.iter().enumerate() {
                    let position = offset
                        + point(
                            px(origin.x as f32),
                            px((origin.y + index as f64 * font_size * scale * 1.25) as f32),
                        );
                    // Align the font's top edge with SVG text-before-edge; line spacing
                    // is separate from GPUI line-box padding.
                    if let Err(error) = line.paint(
                        position,
                        line.ascent + line.descent,
                        gpui::TextAlign::Left,
                        None,
                        window,
                        cx,
                    ) {
                        log::error!("Cannot paint annotation text: {error}");
                    }
                }
            }
        } else {
            paint_paths(&self.paths, transform, offset, window);
        }
    }
}

fn paint_preview(
    annotation: &Annotation,
    transform: ViewTransform,
    origin: Point<Pixels>,
    window: &mut Window,
) {
    paint_paths(&annotation_paths(annotation), transform, origin, window);
}

fn paint_paths(
    paths: &[(gpui::Path<Pixels>, Color)],
    transform: ViewTransform,
    origin: Point<Pixels>,
    window: &mut Window,
) {
    // Paths are tessellated once in document coordinates. Crop and zoom only
    // transform the retained vertices; they never resample the base image.
    let point = |position: Point<Pixels>| {
        origin
            + gpui_kit::point(
                px(
                    ((position.x.as_f32() as f64 - transform.crop.x as f64) * transform.width
                        / transform.crop.width as f64) as f32,
                ),
                px(
                    ((position.y.as_f32() as f64 - transform.crop.y as f64) * transform.height
                        / transform.crop.height as f64) as f32,
                ),
            )
    };
    for (path, color) in paths {
        let mut path = path.clone();
        let end = point(path.bounds.bottom_right());
        path.bounds.origin = point(path.bounds.origin);
        path.bounds.size =
            gpui_kit::size(end.x - path.bounds.origin.x, end.y - path.bounds.origin.y);
        for vertex in &mut path.vertices {
            vertex.xy_position = point(vertex.xy_position);
        }
        window.paint_path(path, rgba(u32::from_be_bytes(color.0)));
    }
}

/// Tessellate the shared [`Outline`] in document coordinates. The shape rules
/// live in rotor-canvas so the export renders the same geometry.
pub(super) fn annotation_paths(annotation: &Annotation) -> Vec<(gpui::Path<Pixels>, Color)> {
    let Some((outline, color)) = annotation.outline() else {
        return Vec::new();
    };
    outline_paths(outline, color)
}
fn outline_paths(outline: Outline, color: Color) -> Vec<(gpui::Path<Pixels>, Color)> {
    let mut paths = Vec::new();
    let point = |point: ImagePoint| gpui_kit::point(px(point.x as f32), px(point.y as f32));
    let trace = |builder: &mut PathBuilder, points: &[ImagePoint]| {
        for (index, position) in points.iter().enumerate() {
            if index == 0 {
                builder.move_to(point(*position));
            } else {
                builder.line_to(point(*position));
            }
        }
    };
    let built = match outline {
        Outline::Dot { center, radius } => {
            let center = point(center);
            let radius = px(radius as f32);
            let mut circle = PathBuilder::fill();
            circle.move_to(center + gpui_kit::point(radius, px(0.)));
            circle.arc_to(
                gpui_kit::point(radius, radius),
                px(0.),
                false,
                true,
                center - gpui_kit::point(radius, px(0.)),
            );
            circle.arc_to(
                gpui_kit::point(radius, radius),
                px(0.),
                false,
                true,
                center + gpui_kit::point(radius, px(0.)),
            );
            circle.close();
            circle.build()
        }
        Outline::Stroke {
            points,
            width,
            closed,
            rounded,
        } => {
            let mut options = gpui::StrokeOptions::default().with_line_width(width as f32);
            if rounded {
                options = options
                    .with_line_cap(lyon::path::LineCap::Round)
                    .with_line_join(lyon::path::LineJoin::Round);
            }
            let mut path =
                PathBuilder::stroke(px(width as f32)).with_style(gpui::PathStyle::Stroke(options));
            trace(&mut path, &points);
            if closed {
                path.close();
            }
            path.build()
        }
        Outline::Fill(points) => {
            let mut fill = PathBuilder::fill();
            trace(&mut fill, &points);
            fill.close();
            fill.build()
        }
    };
    if let Ok(path) = built {
        paths.push((path, color));
    }
    paths
}
