use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use aiproxy_protobuf::{
    decode_protobuf, BodyAvailability, DecodeLimits, DecodeRequest, InputMetadata,
    ParsedDescriptorSet, ProjectionMode, SensitiveKeyRedactor, TypeResolution,
};
use prost::Message;
use prost_types::{
    field_descriptor_proto::{Label, Type},
    DescriptorProto, FieldDescriptorProto, FileDescriptorProto, FileDescriptorSet,
};

struct TrackingAllocator;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn record_alloc(size: usize) {
    let current = CURRENT.fetch_add(size, Ordering::Relaxed) + size;
    let mut peak = PEAK.load(Ordering::Relaxed);
    while current > peak {
        match PEAK.compare_exchange_weak(peak, current, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(observed) => peak = observed,
        }
    }
}

unsafe impl GlobalAlloc for TrackingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            record_alloc(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        CURRENT.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.dealloc(pointer, layout) };
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let next = unsafe { System.realloc(pointer, layout, new_size) };
        if !next.is_null() {
            if new_size >= layout.size() {
                record_alloc(new_size - layout.size());
            } else {
                CURRENT.fetch_sub(layout.size() - new_size, Ordering::Relaxed);
            }
        }
        next
    }
}

#[global_allocator]
static ALLOCATOR: TrackingAllocator = TrackingAllocator;

fn field(
    name: &str,
    number: i32,
    kind: Type,
    label: Label,
    type_name: Option<&str>,
) -> FieldDescriptorProto {
    FieldDescriptorProto {
        name: Some(name.into()),
        number: Some(number),
        label: Some(label as i32),
        r#type: Some(kind as i32),
        type_name: type_name.map(str::to_string),
        json_name: Some(name.into()),
        ..Default::default()
    }
}

fn descriptor_bytes() -> Vec<u8> {
    let empty = DescriptorProto {
        name: Some("Empty".into()),
        ..Default::default()
    };
    let message = DescriptorProto {
        name: Some("Dense".into()),
        field: vec![
            field("packed", 1, Type::Int32, Label::Repeated, None),
            field(
                "empties",
                2,
                Type::Message,
                Label::Repeated,
                Some(".test.Dense.Empty"),
            ),
        ],
        nested_type: vec![empty],
        ..Default::default()
    };
    FileDescriptorSet {
        file: vec![FileDescriptorProto {
            name: Some("dense.proto".into()),
            package: Some("test".into()),
            message_type: vec![message],
            syntax: Some("proto3".into()),
            ..Default::default()
        }],
    }
    .encode_to_vec()
}

fn dense_payload() -> Vec<u8> {
    // Both counts stay below the conservative allocation pre-scan limits but
    // are deliberately dense (48,999 packed elements + 1,000 empty messages,
    // plus the packed field occurrence itself = 50,000 repeated occurrences).
    let mut payload = vec![0x0a];
    prost::encoding::encode_varint(48_999, &mut payload);
    payload.extend(std::iter::repeat_n(0u8, 48_999));
    for _ in 0..1_000 {
        payload.extend_from_slice(&[0x12, 0x00]);
    }
    payload
}

#[test]
fn worst_allowed_dense_sample_peak_memory_is_bounded_with_concurrency_two() {
    let bytes = descriptor_bytes();
    let descriptor = Arc::new(ParsedDescriptorSet::parse(&bytes).expect("valid descriptor"));
    let payload = Arc::new(dense_payload());
    let baseline = CURRENT.load(Ordering::Relaxed);
    PEAK.store(baseline, Ordering::Relaxed);

    let mut handles = Vec::new();
    for _ in 0..aiproxy_protobuf::MAX_CONCURRENT_DECODES {
        let descriptor = Arc::clone(&descriptor);
        let payload = Arc::clone(&payload);
        handles.push(std::thread::spawn(move || {
            let mut request = DecodeRequest::new(
                aiproxy_protobuf::Direction::Request,
                InputMetadata {
                    mime_type: Some("application/x-protobuf".into()),
                    body_layer_source: Some(aiproxy_protobuf::BodyLayerSource::Identity),
                    ..Default::default()
                },
                Some(payload.as_slice()),
                Some(descriptor.as_ref()),
            );
            request.requested_message_type = Some("test.Dense");
            request.allow_unconfirmed_preview = true;
            request.projection_mode = ProjectionMode::RedactedText;
            request.limits = DecodeLimits::default();
            let result = decode_protobuf(&request, &SensitiveKeyRedactor).expect("bounded decode");
            assert_eq!(result.resolution, TypeResolution::Candidate);
            assert_eq!(result.body_availability, BodyAvailability::Present);
            assert!(
                result.body_coverage.complete,
                "dense sample should stay within limits: {:?} frame_error={:?}",
                result.body_coverage.reasons,
                result.frames.first().and_then(|frame| frame.error.clone())
            );
            assert_eq!(result.frames.len(), 1);
        }));
    }
    for handle in handles {
        handle.join().expect("worker decoded dense sample");
    }

    let peak = PEAK.load(Ordering::Relaxed);
    let delta_bytes = peak.saturating_sub(baseline);
    eprintln!(
        "protobuf_dense_peak_alloc_bytes={} concurrency={}",
        delta_bytes,
        aiproxy_protobuf::MAX_CONCURRENT_DECODES
    );
    // Recorded acceptance baseline: two concurrent worst-allowed dense frames
    // stay well below 24 MiB of transient allocations in an unoptimized build.
    let limit_bytes = 24 * 1024 * 1024;
    assert!(
        delta_bytes < limit_bytes,
        "peak allocation {delta_bytes} exceeded baseline limit {limit_bytes}"
    );
}
