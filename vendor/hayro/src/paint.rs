// Modified for Centollo PDF. See vendor/README.md for the changes to Hayro 0.10.0.
use crate::Renderer;
use hayro_interpret::Paint;
use hayro_interpret::encode::{EncodedShadingPattern, EncodedShadingType, texture_dimensions};
use hayro_interpret::gradient::SvgGradientKind;
use hayro_interpret::pattern::Pattern;
use hayro_interpret::util::x_y_advances;
use kurbo::{Affine, BezPath, Rect};
use std::sync::Arc;
use vello_cpu::color::{AlphaColor, DynamicColor, Srgb};
use vello_cpu::peniko::{ColorStop, Gradient, ImageQuality, ImageSampler};
use vello_cpu::{Image, ImageSource, PaintType, PixelMetadata, Pixmap, peniko};

// The same mesh can paint both a layer and its soft mask. Cache only the
// uncomposited texture during this render, never the mask or blend result.
pub(super) struct MeshTexture {
    source: std::sync::Weak<hayro_interpret::shading::ShadingType>,
    matrix: Affine,
    opacity: f32,
    bounds: Rect,
    grid: Affine,
    pixels: Arc<Pixmap>,
}

impl Renderer<'_> {
    fn shading_texture(
        &self,
        s: &hayro_interpret::pattern::ShadingPattern,
        encoded: &EncodedShadingPattern,
        bbox: Rect,
    ) -> (Arc<Pixmap>, Affine) {
        let eligible = matches!(encoded.shading_type, EncodedShadingType::Mesh(_))
            && s.transfer_function.is_none()
            && s.shading.background.is_none();
        let source = Arc::downgrade(&s.shading.shading_type);
        if eligible
            && let Some(cache) = self.global.last_mesh.borrow().as_ref()
            && cache.source.ptr_eq(&source)
            && cache.bounds == bbox
            && cache.matrix == s.matrix
            && cache.opacity == s.opacity
        {
            return (cache.pixels.clone(), cache.grid);
        }
        let (width, height) = texture_dimensions(bbox, 1.0);
        let mut image = Vec::with_capacity(width as usize * height as usize);
        let mut may_have_transparency = false;
        let (width, height, transform) = encoded.sample_texture(bbox, 1.0, |sample| {
            let pixel = AlphaColor::<Srgb>::new(sample).premultiply().to_rgba8();
            may_have_transparency |= pixel.a != 255;
            image.push(pixel);
        });

        let pixmap = Pixmap::from_parts(
            bytemuck::cast_vec(image),
            width as u16,
            height as u16,
            PixelMetadata {
                may_have_transparency,
                ..Default::default()
            },
        );

        let pixels = Arc::new(pixmap);
        if eligible && u64::from(width) * u64::from(height) <= 4 * 1024 * 1024 {
            *self.global.last_mesh.borrow_mut() = Some(MeshTexture {
                source,
                matrix: s.matrix,
                opacity: s.opacity,
                bounds: bbox,
                grid: transform,
                pixels: pixels.clone(),
            });
        }
        (pixels, transform)
    }

    #[must_use]
    pub(super) fn set_paint(
        &mut self,
        paint: &Paint<'_>,
        path_bbox: impl Fn() -> Rect,
        is_stroke: bool,
    ) -> Option<BezPath> {
        let mut paint_transform = Affine::IDENTITY;
        let mut clip_path = None;

        let paint: PaintType = match paint.clone() {
            Paint::Color(c) => {
                let c = c.to_rgba().to_rgba8();
                AlphaColor::from_rgba8(c[0], c[1], c[2], c[3]).into()
            }
            Paint::Pattern(p) => {
                let path_transform = self.ctx.transform();
                let bbox = {
                    let mut bbox = path_transform.transform_rect_bbox(path_bbox());

                    if is_stroke {
                        let (a1, a2) = x_y_advances(path_transform);
                        let factor = a1.length().max(a2.length()) * self.ctx.stroke().width;
                        bbox = bbox.inflate(factor, factor);
                    }

                    bbox.intersect(Rect::new(
                        0.0,
                        0.0,
                        self.ctx.width() as f64,
                        self.ctx.height() as f64,
                    ))
                };

                if bbox.width() <= 0.0 || bbox.height() <= 0.0 {
                    self.ctx
                        .set_paint(vello_cpu::color::palette::css::TRANSPARENT);
                    return None;
                }
                match *p {
                    Pattern::Shading(s) => {
                        const NATIVE_GRADIENT_TOLERANCE: f32 = 0.01;

                        clip_path = s.shading.clip_path.clone();
                        let encoded = s.encode();

                        if let EncodedShadingType::RadialAxial(gradient) = &encoded.shading_type
                            && let Some(native) =
                                gradient.as_svg_gradient(&encoded, NATIVE_GRADIENT_TOLERANCE)
                        {
                            paint_transform = path_transform.inverse() * native.transform;

                            let stops = native
                                .stops
                                .iter()
                                .map(|stop| ColorStop {
                                    offset: stop.offset,
                                    color: DynamicColor::from_alpha_color(AlphaColor::<Srgb>::new(
                                        stop.color,
                                    )),
                                })
                                .collect::<Vec<_>>();

                            let gradient = match native.kind {
                                SvgGradientKind::Linear { start, end } => {
                                    Gradient::new_linear(start, end)
                                }
                                SvgGradientKind::Radial {
                                    start_center,
                                    start_radius,
                                    end_center,
                                    end_radius,
                                } => Gradient::new_two_point_radial(
                                    start_center,
                                    start_radius,
                                    end_center,
                                    end_radius,
                                ),
                            }
                            .with_extend(peniko::Extend::Pad)
                            .with_stops(stops.as_slice());

                            PaintType::Gradient(gradient)
                        } else {
                            let bbox = bbox.expand();
                            let (pixels, grid) = self.shading_texture(&s, &encoded, bbox);
                            paint_transform = path_transform.inverse() * grid;
                            let image = Image {
                                image: ImageSource::Pixmap(pixels),
                                sampler: ImageSampler {
                                    x_extend: peniko::Extend::Pad,
                                    y_extend: peniko::Extend::Pad,
                                    quality: ImageQuality::Medium,
                                    alpha: 1.0,
                                },
                            };

                            PaintType::Image(image)
                        }
                    }
                    Pattern::Tiling(t) => {
                        let (image, transform) = self.tiling_paint(&t, bbox);
                        paint_transform = path_transform.inverse() * transform;

                        PaintType::Image(image)
                    }
                }
            }
        };

        self.ctx.set_paint_transform(paint_transform);
        self.ctx.set_paint(paint);

        clip_path
    }
}
