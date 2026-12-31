//! Borrowed ISO Base Media File Format metadata for HEIF and AVIF.
//!
//! The file type box describes compatibility claims. Reading it does not
//! validate any image items, inspect the bitstream, or decode pixels.
//!
//! ```
//! use heif_core::FileType;
//! let data = b"\0\0\0\x18ftypavif\0\0\0\0avifmif1";
//! let info = FileType::parse(data)?;
//! assert_eq!(info.major_brand, *b"avif");
//! assert!(info.compatible_brands().any(|brand| brand == *b"mif1"));
//! # Ok::<(), heif_core::ParseError>(())
//! ```

pub mod av1;
pub mod avc;
pub use avc::AvcEntry;
pub mod vvc;
pub use vvc::VvcEntry;
mod backend;
mod hevc_brand;
mod hevc_sps;
pub use hevc_sps::{ChromaLocation, HevcSps};
mod icc;
pub use icc::{RgbIccProfile, icc_tags};
mod nal;
#[doc(hidden)]
pub use nal::{scan as scan_nal_units, split_nal_units};
pub mod parameters;
pub use backend::{DecoderBackend, DecoderInfo, coded_pixel_limit};

mod annotations;
pub use annotations::{TaiClockInfo, TaiTimestamp};
pub use item::annotations::{ItemMetadata, OmafProjection, TextItem};
/// Repack a still image or movie cover with text, image properties, regions and masks.
pub type AnnotationWriter<'a> = RegionWriter<'a>;
mod boxes;
mod capture;
pub use capture::CameraCalibration;
mod compression;
pub use compression::{MaskCompression, TextCompression};
mod depth;
pub mod diagnostics;
mod file_type;
mod item;
pub mod jpeg2000;
pub mod mini;
mod pair;
mod sequence;
mod single;
pub mod uncompressed;
pub use sequence::{UncompressedEntry, UncompressedTrack};
mod writer;

pub use boxes::{BoxView, Boxes, ItemError};
pub use depth::{
    CameraExtrinsics, CameraIntrinsics, CameraProjection, DEPTH_CALIBRATION_URI, DepthCalibration,
    DepthRepresentation, DepthType, StereoCalibration,
};
pub use file_type::{Brand, FileType, MAX_BRANDS, MAX_FTYP_BYTES, ParseError};
pub use item::regions::{MaskImage, Region, RegionItem, RegionTransform, RegionWriter};
pub use item::{
    AppleGainMap, ContentLightLevel, DecodedMasteringDisplayColourVolume, DerivedAppleGainMap,
    DerivedComponents, DerivedImage, DerivedNode, Grid, HdrMetadata, HuaweiGainMap, ImageIndex,
    IsoGainMap, IsoGainMapDiagnostics, IsoGainMapMetadata, IsoRendition, ItemInfo, ItemReference,
    MAX_OVERLAY_LAYERS, MasteringDisplayColourVolume, Nclx, OppoGainMap, Orientation, OverlayImage,
    OverlayLayer, PrimaryImage, PrimaryItem, Pyramid, PyramidLayer, TiledFields, TiledLayout,
    VividGainMapDiagnostics, VividLayout, grid_crop,
};
pub use pair::{
    DerivedItem, GridTransform, GridView, ImageCollection, IsoPresentation, IsoRenditionProperties,
    OverlayInput, OverlayItem, SequenceCover, StillEdits, mux_alpha, mux_calibrated_image,
    mux_collection, mux_derived, mux_derived_with_apple_gain_map, mux_derived_with_auxiliaries,
    mux_derived_with_graphs, mux_derived_with_presentation, mux_derived_with_scaled_alpha,
    mux_grid, mux_grid_with_alpha, mux_grid_with_transforms, mux_image_with_transforms, mux_images,
    mux_iso_gain_map, mux_iso_gain_map_grid, mux_iso_gain_map_grid_with_alpha,
    mux_iso_gain_map_grid_with_transforms, mux_iso_gain_map_with_alpha,
    mux_iso_gain_map_with_presentation, mux_overlay, mux_overlay_graph,
    mux_overlay_graph_with_alpha, mux_overlay_graph_with_icc, mux_thumbnail, mux_tiled,
    mux_tiled_alpha_with_properties, mux_tiled_volume, mux_tiled_with_alpha,
    mux_tiled_with_properties,
};
pub use sequence::{
    AudioDescription, AudioSample, AudioWindow, AuxiliaryOptions, AuxiliaryStream, Av1Entry,
    AvcTrack, AvifTrack, CttsVersion, DecodePackets, DecoderRun, DepthCalibrationSample,
    DepthCalibrationTimeline, FragmentCheckpoint, FragmentPacket, FragmentPacketCheckpoint,
    FragmentReader, FragmentStatus, FragmentWindow, HeicTrack, HevcEntry, Jpeg2000Entry,
    Jpeg2000Track, JpegEntry, JpegTrack, MetadataSample, MixedTrack, PacketData, PacketSource,
    PlayerExport, PlayerExportOptions, ReaderPacketIndex, SampleMetadata, SequenceConfig,
    SequenceDecodingOptions, SequenceDescriptions, SequenceEdit, SequenceEditList, SequenceEntry,
    SequenceFrameTiming, SequenceLimits, SequenceMovie, SequenceMuxer, SequencePlays,
    SequenceReference, SequenceSample, SequenceSamples, SequenceTrack, SequenceTrackKind,
    SequenceWriter, TIMED_DEPTH_CALIBRATION_URI, TrackMetadata, VisualDescription, VisualEntry,
    VisualHandler, VisualTrack, VvcTrack,
};
pub use sequence::{
    SequenceCodec, SequenceDecodeBudget, SequenceFrameTiming as AvifFrameTiming,
    SequenceSample as AvifSample, SequenceTrackKind as AvifTrackKind,
};
pub use single::{SingleImage, SingleImageWriter};
