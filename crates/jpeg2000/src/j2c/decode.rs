// Modified for Centollo. Reuse a bounded team across the sub-bands of each component.
use alloc::boxed::Box;
use alloc::vec::Vec;

use super::bitplane::{BitPlaneDecodeBuffers, BitPlaneDecodeContext};
use super::build::{CodeBlock, Decomposition, Layer, Precinct, Segment, SubBand, SubBandType};
use super::codestream::{ComponentInfo, Header, QuantizationStyle, WaveletTransform};
use super::progression::{ProgressionData, progression_iterator};
use super::tag_tree::TagNode;
use super::tile::{ComponentTile, ResolutionTile, Tile};
use super::{ComponentData, bitplane, build, idwt, mct, segment, tile};
use crate::cancel::Cancel;
use crate::error::{DecodingError, Result, TileError, ValidationError, bail};
use crate::j2c::segment::MAX_BITPLANE_COUNT;
use crate::math::SimdBuffer;
use crate::reader::BitReader;
use core::ops::Range;

pub(crate) fn decode<'a>(
    data: &'a [u8],
    header: &'a Header,
    ctx: &mut DecoderContext<'a>,
    cancel: Cancel<'_>,
) -> Result<()> {
    let mut reader = BitReader::new(data);
    let tiles = tile::parse(&mut reader, header)?;

    if tiles.is_empty() {
        bail!(TileError::Invalid);
    }

    ctx.reset(header, &tiles[0], cancel)?;

    for tile in &tiles {
        cancel.check()?;

        let progression_iterator = progression_iterator(tile, header)?;

        decode_tile(
            tile,
            header,
            progression_iterator,
            &mut ctx.tile_decode_context,
            &mut ctx.channel_data,
            &mut ctx.storage,
            cancel,
        )?;
    }

    // Assumes either all tiles or none use MCT.
    if tiles[0].mct {
        mct::apply_inverse(
            &mut ctx.channel_data,
            &tiles[0].component_infos,
            header,
            cancel,
        )?;
    }

    apply_sign_shift(&mut ctx.channel_data, &header.component_infos, cancel)?;

    Ok(())
}

/// A decoder context for decoding JPEG2000 images.
#[derive(Default)]
pub struct DecoderContext<'a> {
    tile_decode_context: TileDecodeContext,
    pub(crate) channel_data: Vec<ComponentData>,
    storage: DecompositionStorage<'a>,
}

impl DecoderContext<'_> {
    /// Set a ceiling for concurrent code-block decoding, including the caller.
    /// Decoding stays sequential by default and for small components.
    #[cfg(feature = "std")]
    pub fn set_workers(&mut self, workers: usize) {
        self.tile_decode_context.workers = workers.clamp(1, 12);
    }

    fn reset(
        &mut self,
        header: &Header,
        initial_tile: &Tile<'_>,
        cancel: Cancel<'_>,
    ) -> Result<()> {
        self.tile_decode_context.reset();
        self.storage.reset();

        self.channel_data.clear();
        let sample_count = (header.size_data.image_width() as usize)
            .checked_mul(header.size_data.image_height() as usize)
            .ok_or(ValidationError::ImageTooLarge)?;
        // TODO: SIMD Buffers should be reused across runs!
        for info in &initial_tile.component_infos {
            cancel.check()?;

            self.channel_data.push(ComponentData {
                container: SimdBuffer::zeros(sample_count),
                bit_depth: info.size_info.precision,
            });
        }

        Ok(())
    }
}

fn decode_tile<'a, 'b>(
    tile: &'b Tile<'a>,
    header: &Header,
    progression_iterator: Box<dyn Iterator<Item = ProgressionData> + '_>,
    tile_ctx: &mut TileDecodeContext,
    channel_data: &mut [ComponentData],
    storage: &mut DecompositionStorage<'a>,
    cancel: Cancel<'_>,
) -> Result<()> {
    storage.reset();

    build::build(tile, storage, header.skipped_resolution_levels, cancel)?;
    segment::parse(tile, progression_iterator, header, storage, cancel)?;

    for (idx, component_info) in header.component_infos.iter().enumerate() {
        cancel.check()?;

        decode_component_tile_bit_planes(idx, tile, tile_ctx, storage, header, cancel)?;
        let inverse = idwt::Inverse::new(storage, idx, header.skipped_resolution_levels);
        reconstruct(
            tile,
            header,
            tile_ctx,
            &mut channel_data[idx],
            component_info,
            &inverse,
            cancel,
        )?;
    }

    Ok(())
}

#[derive(Clone)]
pub(crate) struct TileDecompositions {
    pub(crate) first_ll_sub_band: usize,
    pub(crate) decompositions: Range<usize>,
    pub(crate) coefficient_count: usize,
}

impl TileDecompositions {
    pub(crate) fn sub_band_iter(
        &self,
        resolution: u8,
        decompositions: &[Decomposition],
    ) -> SubBandIter {
        let indices = if resolution == 0 {
            [
                self.first_ll_sub_band,
                self.first_ll_sub_band,
                self.first_ll_sub_band,
            ]
        } else {
            decompositions[self.decompositions.clone()][resolution as usize - 1].sub_bands
        };

        SubBandIter {
            next_idx: 0,
            indices,
            resolution,
        }
    }
}

#[derive(Clone)]
pub(crate) struct SubBandIter {
    resolution: u8,
    next_idx: usize,
    indices: [usize; 3],
}

impl Iterator for SubBandIter {
    type Item = usize;

    fn next(&mut self) -> Option<Self::Item> {
        let value = if self.resolution == 0 {
            if self.next_idx > 0 {
                None
            } else {
                Some(self.indices[0])
            }
        } else if self.next_idx >= self.indices.len() {
            None
        } else {
            Some(self.indices[self.next_idx])
        };

        self.next_idx += 1;

        value
    }
}

#[derive(Default)]
pub(crate) struct DecompositionStorage<'a> {
    pub(crate) segments: Vec<Segment<'a>>,
    pub(crate) layers: Vec<Layer>,
    pub(crate) code_blocks: Vec<CodeBlock>,
    pub(crate) precincts: Vec<Precinct>,
    pub(crate) tag_tree_nodes: Vec<TagNode>,
    pub(crate) coefficients: Vec<f32>,
    pub(crate) sub_bands: Vec<SubBand>,
    pub(crate) decompositions: Vec<Decomposition>,
    pub(crate) tile_decompositions: Vec<TileDecompositions>,
}

impl DecompositionStorage<'_> {
    fn reset(&mut self) {
        self.segments.clear();
        self.layers.clear();
        self.code_blocks.clear();
        self.precincts.clear();
        self.sub_bands.clear();
        self.decompositions.clear();
        self.tile_decompositions.clear();
        self.tag_tree_nodes.clear();
    }
}

#[derive(Default)]
pub(crate) struct TileDecodeContext {
    #[cfg(feature = "std")]
    workers: usize,
    idwt_output: Vec<f32>,
    pub(crate) idwt_scratch_buffer: Vec<f32>,
    pub(crate) bit_plane_decode_context: BitPlaneDecodeContext,
    pub(crate) bit_plane_decode_buffers: BitPlaneDecodeBuffers,
}

impl TileDecodeContext {
    fn reset(&mut self) {}
}

fn decode_component_tile_bit_planes<'a>(
    component_idx: usize,
    tile: &Tile<'a>,
    tile_ctx: &mut TileDecodeContext,
    storage: &mut DecompositionStorage<'a>,
    header: &Header,
    cancel: Cancel<'_>,
) -> Result<()> {
    let component_info = &tile.component_infos[component_idx];

    let composition = &storage.tile_decompositions[component_idx];
    let packets = (storage.layers.as_slice(), storage.segments.as_slice());
    let decode = |stripe: Stripe<'_>, ctx: &mut TileDecodeContext| {
        decode_stripe(stripe, component_info, ctx, packets, header, cancel)
    };
    #[cfg(feature = "std")]
    let workers = tile_ctx.workers.min(composition.coefficient_count / 32768);
    #[cfg(not(feature = "std"))]
    let workers = 1;
    let mut tasks = Vec::new();
    let mut output = &mut storage.coefficients[..composition.coefficient_count];
    for resolution in 0..component_info.num_resolution_levels() - header.skipped_resolution_levels {
        for index in composition.sub_band_iter(resolution, &storage.decompositions) {
            cancel.check()?;
            let band = &storage.sub_bands[index];
            // build() assigns contiguous coefficients in resolution and band order.
            let (mut band_out, tail) = output.split_at_mut(band.coefficients.len());
            output = tail;
            let precincts = &storage.precincts[band.precincts.clone()];
            // A single precinct is a complete rectangular grid. Its blocks
            // overwrite all samples, including those absent from the stream.
            if precincts.len() != 1 {
                band_out.fill(0.0);
            }
            for precinct in precincts {
                let blocks = &storage.code_blocks[precinct.code_blocks.clone()];
                if workers <= 1 || precincts.len() != 1 {
                    decode(
                        Stripe {
                            band,
                            resolution,
                            blocks,
                            output: band_out,
                            first_row: 0,
                        },
                        tile_ctx,
                    )?;
                    continue;
                }
                // Only a single precinct guarantees a whole rectangular grid.
                // Keep complete rows together, including clipped boundary blocks.
                let cols = blocks.partition_point(|b| b.y_idx == 0).max(1);
                let mut first_row = 0;
                let width = band.rect.width() as usize;
                // Even an unusually tall band creates at most two stripes per worker.
                let rows = blocks.len().div_ceil(cols);
                let group = rows.div_ceil(2 * workers).max(1);
                for row in blocks.chunks(cols * group) {
                    let end = (row[row.len() - 1].rect.y1 - band.rect.y0) as usize;
                    let (dst, rest) = band_out.split_at_mut((end - first_row) * width);
                    tasks.push(Stripe {
                        band,
                        resolution,
                        blocks: row,
                        output: dst,
                        first_row,
                    });
                    band_out = rest;
                    first_row = end;
                }
            }
        }
    }
    #[cfg(feature = "std")]
    if workers > 1 && tasks.len() > 1 {
        // Reuse the same workers and MQ scratch across all sub-bands of
        // this component. Start the most expensive rows before the tail.
        let workers = workers.min(tasks.len());
        tasks.sort_unstable_by_key(|s| s.output.len());
        let initial = tasks.split_off(tasks.len() - workers);
        let queue = std::sync::Mutex::new(tasks);
        let run = |first: Stripe<'_>, ctx: &mut TileDecodeContext| -> Result<()> {
            decode(first, ctx)?;
            loop {
                let task = queue.lock().unwrap().pop();
                let Some(stripe) = task else {
                    return Ok(());
                };
                decode(stripe, ctx)?;
            }
        };
        return std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(workers - 1);
            let mut initial = initial.into_iter();
            let caller = initial.next().unwrap();
            let run = &run;
            for stripe in initial {
                handles.push(
                    std::thread::Builder::new()
                        .spawn_scoped(scope, move || {
                            run(stripe, &mut TileDecodeContext::default())
                        })
                        .map_err(|_| DecodingError::CodeBlockDecodeFailure)?,
                );
            }
            let last = run(caller, tile_ctx);
            for handle in handles {
                handle
                    .join()
                    .map_err(|_| DecodingError::CodeBlockDecodeFailure)??;
            }
            last
        });
    }
    for stripe in tasks {
        decode(stripe, tile_ctx)?;
    }
    Ok(())
}

struct Stripe<'a> {
    band: &'a SubBand,
    resolution: u8,
    blocks: &'a [CodeBlock],
    output: &'a mut [f32],
    first_row: usize,
}

fn decode_stripe(
    stripe: Stripe<'_>,
    component_info: &ComponentInfo,
    tile_ctx: &mut TileDecodeContext,
    packets: (&[Layer], &[Segment<'_>]),
    header: &Header,
    cancel: Cancel<'_>,
) -> Result<()> {
    let Stripe {
        band: sub_band,
        resolution,
        blocks,
        output: base_store,
        first_row,
    } = stripe;
    let width = sub_band.rect.width() as usize;
    let quantised =
        component_info.quantization_info.quantization_style != QuantizationStyle::NoQuantization;
    let irreversible = component_info.wavelet_transform() == WaveletTransform::Irreversible97;
    let dequantization_step = {
        if !quantised {
            1.0
        } else {
            let (exponent, mantissa) =
                component_info.exponent_mantissa(sub_band.sub_band_type, resolution)?;

            let r_b = {
                let log_gain = match sub_band.sub_band_type {
                    SubBandType::LowLow => 0,
                    SubBandType::LowHigh => 1,
                    SubBandType::HighLow => 1,
                    SubBandType::HighHigh => 2,
                };

                component_info.size_info.precision as u16 + log_gain
            };

            crate::math::pow2i(r_b as i32 - exponent as i32) * (1.0 + (mantissa as f32) / 2048.0)
        }
    };

    let num_bitplanes = {
        let (exponent, _) = component_info.exponent_mantissa(sub_band.sub_band_type, resolution)?;
        let num_bitplanes = (component_info.quantization_info.guard_bits as u16)
            .checked_add(exponent)
            .and_then(|x| x.checked_sub(1))
            .and_then(|x| x.checked_add(component_info.roi_shift as u16))
            .ok_or(DecodingError::InvalidBitplaneCount)?;

        if num_bitplanes > MAX_BITPLANE_COUNT as u16 {
            bail!(DecodingError::TooManyBitplanes);
        }

        num_bitplanes as u8
    };

    for code_block in blocks {
        cancel.check()?;

        let x_offset = code_block.rect.x0 - sub_band.rect.x0;
        let y_offset = code_block.rect.y0 - sub_band.rect.y0;

        let mut base_idx = (y_offset as usize - first_row) * width + x_offset as usize;

        // A block omitted at every quality layer represents zero detail.
        // Clear its own rectangle, even when reusing the previous tile.
        if !code_block.has_been_included {
            let cols = code_block.rect.width() as usize;
            for _ in 0..code_block.rect.height() {
                base_store[base_idx..][..cols].fill(0.0);
                base_idx += width;
            }
            continue;
        }

        bitplane::decode(
            code_block,
            sub_band.sub_band_type,
            num_bitplanes,
            &component_info.coding_style.parameters.code_block_style,
            tile_ctx,
            packets,
            header.strict,
        )?;

        for (coefficients, coefficient_states) in
            tile_ctx.bit_plane_decode_context.coefficient_rows()
        {
            let out_row = &mut base_store[base_idx..];

            for ((output, coefficient), coefficient_state) in
                out_row.iter_mut().zip(coefficients).zip(coefficient_states)
            {
                *output = coefficient.reconstructed(
                    coefficient_state,
                    irreversible,
                    component_info.roi_shift,
                );
                *output *= dequantization_step;
            }

            base_idx += width;
        }
    }
    Ok(())
}

fn apply_sign_shift(
    channel_data: &mut [ComponentData],
    component_infos: &[ComponentInfo],
    cancel: Cancel<'_>,
) -> Result<()> {
    use crate::math::{Level, dispatch, f32x8};

    for (channel, component_info) in channel_data.iter_mut().zip(component_infos.iter()) {
        cancel.check()?;

        let offset = (1_u32 << (component_info.size_info.precision - 1)) as f32;
        dispatch!(Level::new(), simd => {
            let offset_v = f32x8::splat(simd, offset);
            for chunk in channel.container.as_chunks_mut::<8>().0 {
                let v = f32x8::from_slice(simd, chunk);
                (v + offset_v).store(chunk);
            }
        });
    }

    Ok(())
}

fn reconstruct<'a>(
    tile: &'a Tile<'a>,
    header: &Header,
    tile_ctx: &mut TileDecodeContext,
    channel_data: &mut ComponentData,
    component_info: &ComponentInfo,
    inverse: &idwt::Inverse<'_>,
    cancel: Cancel<'_>,
) -> Result<()> {
    let rect = inverse.rect;
    let component_tile = ComponentTile::new(tile, component_info);
    let resolution_tile = ResolutionTile::new(
        component_tile,
        component_info.num_resolution_levels() - 1 - header.skipped_resolution_levels,
    );

    if rect.width() == 0 || rect.height() == 0 {
        return Ok(());
    }

    let (scale_x, scale_y) = (
        component_info.size_info.horizontal_resolution,
        component_info.size_info.vertical_resolution,
    );

    let (image_x_offset, image_y_offset) = (
        header.size_data.image_x_offset(),
        header.size_data.image_y_offset(),
    );

    let transform = component_info.wavelet_transform();
    let scratch = &mut tile_ctx.idwt_scratch_buffer;
    // Write directly to the final component when no cropping, positioning
    // or upsampling is needed. Leave SIMD padding outside the transform.
    if scale_x == 1
        && scale_y == 1
        && resolution_tile.rect == rect
        && rect.x0 == image_x_offset
        && rect.y0 == image_y_offset
        && rect.width() == header.size_data.image_width()
        && rect.height() == header.size_data.image_height()
    {
        let plane = &mut channel_data.container[..rect.area() as usize];
        return inverse.write(plane, scratch, transform, cancel);
    }
    let idwt_output = &mut tile_ctx.idwt_output;
    cancel.resize(idwt_output, rect.area() as usize)?;
    inverse.write(idwt_output, scratch, transform, cancel)?;

    if scale_x == 1 && scale_y == 1 {
        let skip_x = image_x_offset.saturating_sub(rect.x0);
        let skip_y = image_y_offset.saturating_sub(rect.y0);

        let input_row_iter = idwt_output
            .chunks_exact(rect.width() as usize)
            .skip(skip_y as usize)
            .take(rect.height() as usize);

        let output_row_iter = channel_data
            .container
            .chunks_exact_mut(header.size_data.image_width() as usize)
            .skip(resolution_tile.rect.y0.saturating_sub(image_y_offset) as usize);

        for (input_row, output_row) in input_row_iter.zip(output_row_iter) {
            cancel.check()?;

            let input_row = &input_row[skip_x as usize..];
            let output_row = &mut output_row
                [resolution_tile.rect.x0.saturating_sub(image_x_offset) as usize..]
                [..input_row.len()];

            output_row.copy_from_slice(input_row);
        }
    } else {
        let image_width = header.size_data.image_width();
        let image_height = header.size_data.image_height();

        let x_shrink_factor = header.size_data.x_shrink_factor;
        let y_shrink_factor = header.size_data.y_shrink_factor;

        let first_x = (tile.rect.x0 == header.size_data.image_area_x_offset)
            .then_some(resolution_tile.rect.x0);
        let first_y = (tile.rect.y0 == header.size_data.image_area_y_offset)
            .then_some(resolution_tile.rect.y0);

        for y in resolution_tile.rect.y0..resolution_tile.rect.y1 {
            cancel.check()?;

            let relative_y = (y - rect.y0) as usize;
            let reference_grid_y = if first_y == Some(y) {
                image_y_offset
            } else {
                (scale_y as u32 * y) / y_shrink_factor
            };
            let y_end = (scale_y as u32 * (y + 1)) / y_shrink_factor;

            for x in resolution_tile.rect.x0..resolution_tile.rect.x1 {
                let relative_x = (x - rect.x0) as usize;
                let reference_grid_x = if first_x == Some(x) {
                    image_x_offset
                } else {
                    (scale_x as u32 * x) / x_shrink_factor
                };
                let x_end = (scale_x as u32 * (x + 1)) / x_shrink_factor;

                let sample = idwt_output[relative_y * rect.width() as usize + relative_x];

                for x_position in u32::max(reference_grid_x, image_x_offset)
                    ..u32::min(x_end, image_width + image_x_offset)
                {
                    for y_position in u32::max(reference_grid_y, image_y_offset)
                        ..u32::min(y_end, image_height + image_y_offset)
                    {
                        let pos = (y_position - image_y_offset) as usize * image_width as usize
                            + (x_position - image_x_offset) as usize;

                        channel_data.container[pos] = sample;
                    }
                }
            }
        }
    }

    Ok(())
}
