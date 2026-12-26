//! What can go wrong reading or writing an image: [`Error`], and the [`ErrorKind`] it falls under.

use std::borrow::Cow;
use std::error::Error as StdError;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::Kind;

/// What can go wrong reading or writing an image.
///
/// Match on [`kind`](Self::kind) to tell failures apart; the message is for people and may change.
/// [`path`](Self::path) names the file being read, when the error came from one, and [`file`](Self::file) the kind of
/// file it was read as.
///
/// The message is lowercase without a trailing period, prefixed by the path when there is one. It ends with the
/// source's own message, so printing the error alone says why it failed.
pub struct Error(Box<Inner>);

struct Inner {
    kind: ErrorKind,
    message: Cow<'static, str>,
    path: Option<PathBuf>,
    file: Option<Kind>,
    source: Option<Box<dyn StdError + Send + Sync>>,
}

/// The kind of an [`Error`]: what a caller can do about it. Every reader reports the same failure the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// Neither the bytes nor the name are of a kind of file any reader reads, or the bytes aren't the kind they were
    /// read as.
    UnknownFormat,
    /// There is a reader for the file, but this build was compiled without its Cargo feature, which the message names.
    FeatureDisabled,
    /// A valid file in a version or variant that isn't read, or pixels that can't be turned into what was asked for.
    Unsupported,
    /// The data contradicts itself.
    Corrupt,
    /// The data ends before anything worth keeping. A file cut short later than that is read, and
    /// [`Image::is_whole`](crate::Image::is_whole) is false.
    Truncated,
    /// The file has no bytes, or no pixels.
    Empty,
    /// The image is over the [`Loader`](crate::Loader)'s limit.
    LimitExceeded,
    /// Reading a file failed.
    Io,
    /// The caller asked for something that can't be done: a frame that isn't there, pixels that don't fit a shape.
    Invalid,
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnknownFormat => "unknown format",
            Self::FeatureDisabled => "feature disabled",
            Self::Unsupported => "unsupported",
            Self::Corrupt => "corrupt data",
            Self::Truncated => "truncated data",
            Self::Empty => "no pixels",
            Self::LimitExceeded => "limit exceeded",
            Self::Io => "i/o error",
            Self::Invalid => "invalid argument",
        })
    }
}

impl Error {
    /// An error of `kind` that says `message`.
    #[cold]
    pub fn new(kind: ErrorKind, message: impl Into<Cow<'static, str>>) -> Self {
        Self(Box::new(Inner {
            kind,
            message: message.into(),
            path: None,
            file: None,
            source: None,
        }))
    }

    /// An error of `kind` that says `message`, caused by `source`.
    #[cold]
    pub fn caused(
        kind: ErrorKind,
        message: impl Into<Cow<'static, str>>,
        source: impl StdError + Send + Sync + 'static,
    ) -> Self {
        let mut e = Self::new(kind, message);
        e.0.source = Some(Box::new(source));
        e
    }

    #[cold]
    pub(crate) fn from_args(kind: ErrorKind, args: fmt::Arguments<'_>) -> Self {
        match args.as_str() {
            Some(s) => Self::new(kind, s),
            None => Self::new(kind, fmt::format(args)),
        }
    }

    /// The file ends before the part being read.
    #[cold]
    pub(crate) fn short() -> Self {
        Self::new(ErrorKind::Truncated, "the file is cut short")
    }

    /// The kind of error this is.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.0.kind
    }

    /// The file being read when this went wrong, when it was read by path.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.0.path.as_deref()
    }

    /// The kind of file it was read as, when it got that far.
    #[must_use]
    pub fn file(&self) -> Option<Kind> {
        self.0.file
    }

    #[cfg(feature = "fs")]
    #[cold]
    pub(crate) fn at(mut self, path: &Path) -> Self {
        self.0.path.get_or_insert_with(|| path.to_path_buf());
        self
    }

    #[cold]
    pub(crate) fn reading(mut self, file: Kind) -> Self {
        self.0.file.get_or_insert(file);
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = &*self.0;
        if let Some(path) = &inner.path {
            write!(f, "{}: ", path.display())?;
        }
        if let Some(file) = inner.file {
            write!(f, "{file}: ")?;
        }
        f.write_str(&inner.message)?;
        if let Some(source) = &inner.source {
            if !inner.message.is_empty() {
                f.write_str(": ")?;
            }
            write!(f, "{source}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = &*self.0;
        f.debug_struct("Error")
            .field("kind", &inner.kind)
            .field("message", &inner.message)
            .field("path", &inner.path)
            .field("file", &inner.file)
            .field("source", &inner.source)
            .finish()
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.0.source.as_ref().map(|s| &**s as &(dyn StdError + 'static))
    }
}

/// A result with [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// `Err` with an [`Error`] of a kind and a formatted message.
macro_rules! bail {
    ($kind:ident, $($t:tt)*) => {
        return Err($crate::Error::from_args($crate::ErrorKind::$kind, format_args!($($t)*)))
    };
}
pub(crate) use bail;

/// [`bail!`] unless a condition holds.
macro_rules! ensure {
    ($cond:expr, $kind:ident, $($t:tt)*) => {
        if !$cond {
            $crate::error::bail!($kind, $($t)*)
        }
    };
}
pub(crate) use ensure;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_says_where_what_and_why() {
        let e = Error::caused(ErrorKind::Corrupt, "bad row", std::io::Error::other("gone")).reading(Kind::Png);
        assert_eq!(e.to_string(), "PNG: bad row: gone");
        assert_eq!(e.kind(), ErrorKind::Corrupt);
        assert_eq!(e.file(), Some(Kind::Png));
        assert!(e.source().is_some());
        assert_eq!(size_of::<Error>(), size_of::<usize>());
    }
}
