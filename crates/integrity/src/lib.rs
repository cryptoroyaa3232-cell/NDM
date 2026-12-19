//! Integrity layer: byte-range bookkeeping, hashing and safe finalization.
//!
//! A download is only publishable after [`finalize`] has verified size (and the
//! hash when a trustworthy reference exists) and renamed the temp file.

mod finalize;
mod ranges;

pub use finalize::{FinalizeError, FinalizeOptions, finalize, sha256_file};
pub use ranges::{ByteRange, RangeError, RangeSet};
