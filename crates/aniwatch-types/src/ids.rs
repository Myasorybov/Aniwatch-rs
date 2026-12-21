use std::fmt;
use std::num::{NonZeroU16, NonZeroU32};

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

/// Errors produced when validating untrusted boundary values.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ValidationError {
    #[error("{0} must be non-zero")]
    ZeroId(&'static str),
    #[error("{0} out of range: {1}")]
    OutOfRange(&'static str, i64),
    #[error("score must be 0..=100, got {0}")]
    InvalidScore(u16),
    #[error("invalid image URL: {0}")]
    InvalidImageUrl(&'static str),
    #[error("invalid OAuth token: {0}")]
    InvalidToken(&'static str),
    #[error("invalid format for {0}")]
    InvalidFormat(&'static str),
}

macro_rules! define_nonzero_u32_id {
    ($name:ident, $label:expr) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "u32", into = "u32")]
        pub struct $name(NonZeroU32);

        impl $name {
            #[inline]
            pub const fn new(value: NonZeroU32) -> Self {
                Self(value)
            }

            #[inline]
            pub const fn get(self) -> u32 {
                self.0.get()
            }

            #[inline]
            pub const fn as_nonzero(self) -> NonZeroU32 {
                self.0
            }
        }

        impl TryFrom<u32> for $name {
            type Error = ValidationError;

            #[inline]
            fn try_from(value: u32) -> Result<Self, Self::Error> {
                NonZeroU32::new(value)
                    .map(Self)
                    .ok_or(ValidationError::ZeroId($label))
            }
        }

        impl TryFrom<i64> for $name {
            type Error = ValidationError;

            #[inline]
            fn try_from(value: i64) -> Result<Self, Self::Error> {
                let raw = u32::try_from(value)
                    .map_err(|_| ValidationError::OutOfRange($label, value))?;
                Self::try_from(raw)
            }
        }

        impl From<$name> for u32 {
            #[inline]
            fn from(value: $name) -> Self {
                value.0.get()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

define_nonzero_u32_id!(MediaId, "MediaId");
define_nonzero_u32_id!(MalId, "MalId");
define_nonzero_u32_id!(ImageId, "ImageId");

/// Validated 0..=100 score.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct Score100(u8);

impl Score100 {
    pub const MAX: u8 = 100;

    #[inline]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl TryFrom<u8> for Score100 {
    type Error = ValidationError;

    #[inline]
    fn try_from(value: u8) -> Result<Self, Self::Error> {
        if value <= Self::MAX {
            Ok(Self(value))
        } else {
            Err(ValidationError::InvalidScore(u16::from(value)))
        }
    }
}

impl TryFrom<u16> for Score100 {
    type Error = ValidationError;

    #[inline]
    fn try_from(value: u16) -> Result<Self, Self::Error> {
        let raw = u8::try_from(value).map_err(|_| ValidationError::InvalidScore(value))?;
        Self::try_from(raw)
    }
}

impl TryFrom<i64> for Score100 {
    type Error = ValidationError;

    #[inline]
    fn try_from(value: i64) -> Result<Self, Self::Error> {
        let raw = u8::try_from(value)
            .map_err(|_| ValidationError::OutOfRange("Score100", value))?;
        Self::try_from(raw)
    }
}

impl From<Score100> for u8 {
    #[inline]
    fn from(value: Score100) -> Self {
        value.0
    }
}

/// Validated non-zero episode number (`1..=u16::MAX`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "u16", into = "u16")]
pub struct EpisodeNumber(NonZeroU16);

impl EpisodeNumber {
    #[inline]
    pub const fn new(value: NonZeroU16) -> Self {
        Self(value)
    }

    #[inline]
    pub const fn get(self) -> u16 {
        self.0.get()
    }
}

impl TryFrom<u16> for EpisodeNumber {
    type Error = ValidationError;

    #[inline]
    fn try_from(value: u16) -> Result<Self, Self::Error> {
        NonZeroU16::new(value)
            .map(Self)
            .ok_or(ValidationError::ZeroId("EpisodeNumber"))
    }
}

impl TryFrom<i64> for EpisodeNumber {
    type Error = ValidationError;

    #[inline]
    fn try_from(value: i64) -> Result<Self, Self::Error> {
        let raw = u16::try_from(value)
            .map_err(|_| ValidationError::OutOfRange("EpisodeNumber", value))?;
        Self::try_from(raw)
    }
}

impl From<EpisodeNumber> for u16 {
    #[inline]
    fn from(value: EpisodeNumber) -> Self {
        value.0.get()
    }
}

/// Validated HTTPS image URL (`<= 2048` bytes, no whitespace/control chars, non-empty host).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SafeImageUrl(Box<str>);

impl SafeImageUrl {
    pub const MAX_LEN: usize = 2048;

    #[inline]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn validate(raw: &str) -> Result<(), ValidationError> {
        if raw.is_empty() {
            return Err(ValidationError::InvalidImageUrl("empty URL"));
        }
        if raw.len() > Self::MAX_LEN {
            return Err(ValidationError::InvalidImageUrl("URL exceeds 2048 bytes"));
        }
        if raw.bytes().any(|b| b.is_ascii_control() || b == b' ') {
            return Err(ValidationError::InvalidImageUrl(
                "URL contains whitespace or control bytes",
            ));
        }
        let rest = raw
            .strip_prefix("https://")
            .ok_or(ValidationError::InvalidImageUrl("URL must use https://"))?;
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");
        if host.is_empty() || host.starts_with('.') || host.contains("..") {
            return Err(ValidationError::InvalidImageUrl("invalid host"));
        }
        Ok(())
    }
}

impl TryFrom<&str> for SafeImageUrl {
    type Error = ValidationError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::validate(value)?;
        Ok(Self(value.into()))
    }
}

impl TryFrom<String> for SafeImageUrl {
    type Error = ValidationError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::validate(&value)?;
        Ok(Self(value.into_boxed_str()))
    }
}

impl From<SafeImageUrl> for String {
    fn from(value: SafeImageUrl) -> Self {
        value.0.into_string()
    }
}

impl Serialize for SafeImageUrl {
    #[inline]
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for SafeImageUrl {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SafeImageUrlVisitor;

        impl Visitor<'_> for SafeImageUrlVisitor {
            type Value = SafeImageUrl;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a validated https:// image URL string")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                SafeImageUrl::try_from(v).map_err(de::Error::custom)
            }

            fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
                SafeImageUrl::try_from(v).map_err(de::Error::custom)
            }
        }

        deserializer.deserialize_str(SafeImageUrlVisitor)
    }
}

/// Validated non-empty OAuth bearer/code secret (`<= 4096` bytes, no control/whitespace-only).
/// Always redacts its value in `Debug` output so secrets cannot leak into logs or error reports.
#[derive(Clone, PartialEq, Eq)]
pub struct OAuthToken(Box<str>);

impl OAuthToken {
    pub const MAX_LEN: usize = 4096;

    /// Returns the raw secret for `Authorization` header construction only.
    #[inline]
    #[must_use]
    pub fn expose_secret(&self) -> &str {
        &self.0
    }

    fn validate(raw: &str) -> Result<(), ValidationError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(ValidationError::InvalidToken("empty or whitespace-only"));
        }
        if raw.len() > Self::MAX_LEN {
            return Err(ValidationError::InvalidToken("exceeds 4096 bytes"));
        }
        if raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return Err(ValidationError::InvalidToken("contains control bytes"));
        }
        Ok(())
    }
}

impl fmt::Debug for OAuthToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OAuthToken([REDACTED])")
    }
}

impl TryFrom<&str> for OAuthToken {
    type Error = ValidationError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::validate(value)?;
        Ok(Self(value.trim().into()))
    }
}

impl TryFrom<String> for OAuthToken {
    type Error = ValidationError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::validate(&value)?;
        let trimmed = value.trim();
        if trimmed.len() == value.len() {
            Ok(Self(value.into_boxed_str()))
        } else {
            Ok(Self(trimmed.into()))
        }
    }
}

impl From<OAuthToken> for String {
    fn from(value: OAuthToken) -> Self {
        value.0.into_string()
    }
}

impl Serialize for OAuthToken {
    #[inline]
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for OAuthToken {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OAuthTokenVisitor;

        impl Visitor<'_> for OAuthTokenVisitor {
            type Value = OAuthToken;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a validated OAuth token string")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                OAuthToken::try_from(v).map_err(de::Error::custom)
            }

            fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
                OAuthToken::try_from(v).map_err(de::Error::custom)
            }
        }

        deserializer.deserialize_str(OAuthTokenVisitor)
    }
}

const _: () = assert!(std::mem::size_of::<OAuthToken>() == 16);
const _: () = assert!(std::mem::size_of::<Option<OAuthToken>>() == 16);

const _: () = assert!(std::mem::size_of::<MediaId>() == 4);
const _: () = assert!(std::mem::size_of::<Option<MediaId>>() == 4);
const _: () = assert!(std::mem::size_of::<MalId>() == 4);
const _: () = assert!(std::mem::size_of::<ImageId>() == 4);
const _: () = assert!(std::mem::size_of::<EpisodeNumber>() == 2);
const _: () = assert!(std::mem::size_of::<Option<EpisodeNumber>>() == 2);
const _: () = assert!(std::mem::size_of::<Score100>() == 1);
const _: () = assert!(std::mem::size_of::<SafeImageUrl>() == 16);
const _: () = assert!(std::mem::size_of::<Option<SafeImageUrl>>() == 16);
