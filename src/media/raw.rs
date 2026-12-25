//! Camera RAW (ARW, CR2, CR3, NEF, DNG, RAF, ORF, RW2, PEF, ...) via rawler.
//!
//! Opening shows the embedded JPEG preview immediately; the demosaiced develop
//! is produced afterwards in the background.

use super::decode::{Decoded, ImageInfo};
use image::DynamicImage;
use rawler::decoders::{Orientation, RawDecodeParams, RawMetadata};
use rawler::imgop::develop::RawDevelop;
use rawler::rawsource::RawSource;
use std::path::Path;

fn apply_orientation(img: DynamicImage, o: Orientation) -> DynamicImage {
    match o {
        Orientation::Normal | Orientation::Unknown => img,
        Orientation::HorizontalFlip => img.fliph(),
        Orientation::Rotate180 => img.rotate180(),
        Orientation::VerticalFlip => img.flipv(),
        Orientation::Transpose => img.rotate90().fliph(),
        Orientation::Rotate90 => img.rotate90(),
        Orientation::Transverse => img.rotate270().fliph(),
        Orientation::Rotate270 => img.rotate270(),
    }
}

fn orientation_from_exif(v: Option<u16>) -> Orientation {
    match v {
        Some(2) => Orientation::HorizontalFlip,
        Some(3) => Orientation::Rotate180,
        Some(4) => Orientation::VerticalFlip,
        Some(5) => Orientation::Transpose,
        Some(6) => Orientation::Rotate90,
        Some(7) => Orientation::Transverse,
        Some(8) => Orientation::Rotate270,
        _ => Orientation::Normal,
    }
}

fn info_from(md: Option<&RawMetadata>, ext: &str) -> ImageInfo {
    let mut info = ImageInfo { format: format!("RAW ({})", ext.to_uppercase()), bit_depth: "RAW".into(), ..Default::default() };
    let Some(md) = md else { return info };
    let cam = format!("{} {}", md.make, md.model).trim().to_string();
    if !cam.is_empty() {
        info.props.push(("camera".into(), cam));
    }
    if let Some(l) = &md.lens {
        info.props.push(("lens".into(), format!("{} {}", l.lens_make, l.lens_model).trim().to_string()));
    }
    let ex = &md.exif;
    if let Some(r) = ex.exposure_time {
        let v = if r.n > 0 && r.d / r.n.max(1) > 1 { format!("1/{} s", r.d / r.n.max(1)) } else { format!("{:.1} s", r.n as f64 / r.d.max(1) as f64) };
        info.props.push(("exposure".into(), v));
    }
    if let Some(r) = ex.fnumber {
        info.props.push(("aperture".into(), format!("f/{:.1}", r.n as f64 / r.d.max(1) as f64)));
    }
    if let Some(iso) = ex.iso_speed_ratings.map(|v| v as u32).or(ex.iso_speed) {
        info.props.push(("iso".into(), iso.to_string()));
    }
    if let Some(r) = ex.focal_length {
        info.props.push(("focal".into(), format!("{:.0} mm", r.n as f64 / r.d.max(1) as f64)));
    }
    if let Some(d) = &ex.date_time_original {
        info.props.push(("taken".into(), d.clone()));
    }
    info
}

fn open(path: &Path) -> Result<(RawSource, Box<dyn rawler::decoders::Decoder>), String> {
    let src = RawSource::new(path).map_err(|e| e.to_string())?;
    let dec = rawler::get_decoder(&src).map_err(|e| e.to_string())?;
    Ok((src, dec))
}

/// Camera data for files saved from this one.
fn exif_block(md: &RawMetadata) -> Result<Vec<u8>, String> {
    use rawler::formats::tiff::writer::{DirectoryWriter, TiffWriter};
    use rawler::tags::{ExifTag, TiffCommonTag};
    let mut out = std::io::Cursor::new(Vec::new());
    let mut write = || -> rawler::formats::tiff::Result<()> {
        let mut tiff = TiffWriter::new(&mut out)?;
        let (mut root, mut exif) = (DirectoryWriter::new(), DirectoryWriter::new());
        exif.add_tag_undefined(ExifTag::ExifVersion, b"0230".to_vec());
        md.write_exif_tags(&mut tiff, &mut root, &mut exif)?;
        root.add_tag(TiffCommonTag::Make, md.make.as_str());
        root.add_tag(TiffCommonTag::Model, md.model.as_str());
        // the pixels are turned already
        root.add_tag(TiffCommonTag::Orientation, 1u16);
        let at = exif.build(&mut tiff)?;
        root.add_tag(TiffCommonTag::ExifIFDPointer, at);
        tiff.build(root)
    };
    write().map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// Largest embedded JPEG preview, oriented.
pub fn decode_preview(path: &Path) -> Result<Decoded, String> {
    let (src, dec) = open(path)?;
    let params = RawDecodeParams::default();
    let md = dec.raw_metadata(&src, &params).ok();
    let ext = super::ext_of(path);
    let img = dec
        .full_image(&src, &params)
        .ok()
        .flatten()
        .or_else(|| dec.preview_image(&src, &params).ok().flatten())
        .ok_or_else(|| "no embedded preview".to_string())?;
    if img.width() < 640 && img.height() < 640 {
        return Err("embedded preview too small".into());
    }
    let orient = orientation_from_exif(md.as_ref().and_then(|m| m.exif.orientation));
    let img = apply_orientation(img, orient);
    Ok(Decoded::from_dynamic(img, info_from(md.as_ref(), &ext), true))
}

/// Full demosaic + colour conversion to sRGB.
pub fn decode_full(path: &Path) -> Result<Decoded, String> {
    let (src, dec) = open(path)?;
    let params = RawDecodeParams::default();
    let md = dec.raw_metadata(&src, &params).ok();
    let raw = dec.raw_image(&src, &params, false).map_err(|e| e.to_string())?;
    let orient = raw.orientation;
    let dev = RawDevelop::default();
    let inter = dev.develop_intermediate(&raw).map_err(|e| e.to_string())?;
    let img = inter.to_dynamic_image().ok_or_else(|| "develop failed".to_string())?;
    let img = apply_orientation(img, orient);
    let ext = super::ext_of(path);
    let mut info = info_from(md.as_ref(), &ext);
    info.bit_depth = format!("{} bit RAW", raw.bps);
    info.exif = md.as_ref().and_then(|m| exif_block(m).inspect_err(|e| log::warn!("exif of {}: {e}", path.display())).ok());
    Ok(Decoded::from_dynamic(img, info, false))
}

pub fn thumbnail(path: &Path, max: u32) -> Result<(u32, u32, Vec<u8>), String> {
    let (src, dec) = open(path)?;
    let params = RawDecodeParams::default();
    let md = dec.raw_metadata(&src, &params).ok();
    let img = dec
        .thumbnail_image(&src, &params)
        .ok()
        .flatten()
        .filter(|i| i.width().max(i.height()) >= max.min(160))
        .or_else(|| dec.preview_image(&src, &params).ok().flatten())
        .or_else(|| dec.full_image(&src, &params).ok().flatten())
        .ok_or_else(|| "no thumbnail".to_string())?;
    let orient = orientation_from_exif(md.as_ref().and_then(|m| m.exif.orientation));
    let img = apply_orientation(img, orient).into_rgba8();
    let (w, h) = img.dimensions();
    Ok(super::decode::downscale(w, h, img.as_raw(), max))
}
