//! Writing images: KTX2, which holds anything an [`Image`](crate::Image) can be, and PNG, to look at.

#[cfg(feature = "ktx2")]
pub(crate) mod ktx2;
#[cfg(feature = "png")]
mod png;
