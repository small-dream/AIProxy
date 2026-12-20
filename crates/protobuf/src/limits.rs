/// Conservative constants applied before reads, allocations, decompression,
/// decoding, and output. They are public so tests and callers can lock the
/// contract without duplicating numbers.
pub const MAX_DESCRIPTOR_SET_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_DECOMPRESSED_FRAME_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_TOTAL_DECOMPRESSED_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_FRAMES: usize = 4096;
pub const MAX_WIRE_FIELDS: usize = 100_000;
pub const MAX_REPEATED_ELEMENTS: usize = 50_000;
pub const MAX_MESSAGE_NODES: usize = 20_000;
pub const MAX_NESTING_DEPTH: usize = 64;
pub const MAX_DECODED_STRING_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
pub const MAX_CONCURRENT_DECODES: usize = 2;
pub const DEFAULT_BATCH_DECODE_BUDGET_BYTES: usize = 32 * 1024 * 1024;

/// Everything the decoder allocates against for one call.
#[derive(Debug, Clone)]
pub struct DecodeLimits {
    pub max_frame_bytes: usize,
    pub max_decompressed_frame_bytes: usize,
    pub max_total_decompressed_bytes: usize,
    pub max_frames: usize,
    pub max_wire_fields: usize,
    pub max_repeated_elements: usize,
    pub max_message_nodes: usize,
    pub max_nesting_depth: usize,
    pub max_decoded_string_bytes: usize,
    pub max_output_bytes: usize,
}

impl Default for DecodeLimits {
    fn default() -> Self {
        Self {
            max_frame_bytes: MAX_FRAME_BYTES,
            max_decompressed_frame_bytes: MAX_DECOMPRESSED_FRAME_BYTES,
            max_total_decompressed_bytes: MAX_TOTAL_DECOMPRESSED_BYTES,
            max_frames: MAX_FRAMES,
            max_wire_fields: MAX_WIRE_FIELDS,
            max_repeated_elements: MAX_REPEATED_ELEMENTS,
            max_message_nodes: MAX_MESSAGE_NODES,
            max_nesting_depth: MAX_NESTING_DEPTH,
            max_decoded_string_bytes: MAX_DECODED_STRING_BYTES,
            max_output_bytes: MAX_OUTPUT_BYTES,
        }
    }
}
