#![cfg_attr(docsrs, feature(doc_cfg))]

//! # Rust types and traits definitions to implement Bazel's Build event protcol.
//!
//! To learn what does what check out [bazel's docs](https://bazel.build/remote/bep)

pub use prost;
pub use prost_types;

pub mod types {
    pub mod build_event_stream {
        pub use crate::build_event_stream::*;
    }
}

// NOTE: `build_event_stream(.serde).rs` has some failing clippy lints
#[allow(clippy::all)]
pub(crate) mod build_event_stream {
    include!(concat!(env!("OUT_DIR"), "/build_event_stream.rs"));
    include!(concat!(env!("OUT_DIR"), "/build_event_stream.serde.rs"));
}
