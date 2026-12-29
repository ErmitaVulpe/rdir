use std::str::FromStr;

use bitcode::{Decode, Encode};
use derive_more::{AsRef, Display, Error};

pub const MAX_SHARE_NAME_LENGTH: usize = 256;

#[derive(Encode, Decode, AsRef, Clone, Debug, Display, PartialEq, Eq, PartialOrd, Ord)]
pub struct ShareName(String);

impl FromStr for ShareName {
    type Err = ValueTooLong;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.len() > MAX_SHARE_NAME_LENGTH {
            return Err(ValueTooLong(MAX_SHARE_NAME_LENGTH));
        }

        Ok(Self(s.to_string()))
    }
}

#[derive(Encode, Decode, Clone, Debug, Display, Error, PartialEq, Eq)]
#[display("Name of a share cannot exceed {_0} characters")]
pub struct ValueTooLong(#[error(ignore)] usize);
